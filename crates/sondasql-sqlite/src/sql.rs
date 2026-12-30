//! How SQLite writes names, values and the statements SondaSQL makes.

use sondasql_core::csv_import::InsertMode;
use sondasql_core::design::TableDesign;
use sondasql_core::edit::Dialect;
use sondasql_core::maintenance::{Maintenance, MaintenanceKind};
use sondasql_core::objects::{ObjectDesign, ObjectStatements};
use sondasql_core::sql::SqlSyntax;
use sondasql_core::table_guess::ColumnKind;
use sondasql_core::{ObjectKind, PageQuery, Value};

/// `name` in double quotes, inner quotes doubled.
pub(crate) fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub(crate) fn literal(value: &Value) -> String {
    match value {
        Value::Null => "NULL".into(),
        Value::Int(v) => v.to_string(),
        Value::UInt(v) => v.to_string(),
        Value::Float(v) if v.is_finite() => format!("{v:?}"),
        // SQLite reads a number out of range as infinity; NaN is NULL to it.
        Value::Float(v) if v.is_nan() => "NULL".into(),
        Value::Float(v) if *v > 0.0 => "9e999".into(),
        Value::Float(_) => "-9e999".into(),
        Value::Decimal(s) if is_number(s) => s.clone(),
        Value::Bytes(bytes) => {
            let mut text = String::with_capacity(3 + bytes.len() * 2);
            text.push_str("X'");
            for byte in bytes {
                text.push_str(&format!("{byte:02X}"));
            }
            text.push('\'');
            text
        }
        Value::Decimal(s)
        | Value::Text(s)
        | Value::Date(s)
        | Value::Time(s)
        | Value::DateTime(s) => text(s),
    }
}

/// A statement ends at a NUL character, so those are made by `char()`.
fn text(s: &str) -> String {
    let quoted = format!("'{}'", s.replace('\'', "''"));
    if s.contains('\0') {
        format!("({})", quoted.replace('\0', "' || char(0) || '"))
    } else {
        quoted
    }
}

fn is_number(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
        && digits.matches('.').count() <= 1
}

/// `SELECT` of one page, with one row more than the page holds.
pub(crate) fn page_sql(query: &PageQuery) -> String {
    let mut sql = format!(
        "SELECT {} FROM {}",
        sondasql_core::column_list(query.dump.as_deref(), quote_ident),
        SqliteDialect.qualify(&query.database, &query.table)
    );
    if let Some(filter) = query.filter.as_deref().map(str::trim) {
        if !filter.is_empty() {
            sql.push_str(&format!("\nWHERE (\n{filter}\n)"));
        }
    }
    sql.push_str(&query.order_by(quote_ident));
    sql.push_str(&format!(
        "\nLIMIT {} OFFSET {}",
        query.limit.saturating_add(1),
        query.offset
    ));
    sql
}

/// The start of a `CREATE TABLE` statement up to the opening parenthesis
/// replaced by `CREATE TABLE <name>`; indexes after it are left out.
fn renamed_create(create: &str, name: &str) -> Option<String> {
    let table = create.split(";\n").next()?;
    let open = table.find('(')?;
    Some(format!("CREATE TABLE {name} {}", &table[open..]))
}

/// Names and values, and the statements of SQLite.
#[derive(Debug, Default, Clone, Copy)]
pub struct SqliteDialect;

impl Dialect for SqliteDialect {
    fn quote_identifier(&self, name: &str) -> String {
        quote_ident(name)
    }

    fn literal(&self, value: &Value) -> String {
        literal(value)
    }

    /// A transaction that writes has the file for itself.
    fn lock_rows(&self) -> &'static str {
        ""
    }

    fn syntax(&self) -> SqlSyntax {
        SqlSyntax::Sqlite
    }

    fn explain(&self) -> &'static str {
        "EXPLAIN QUERY PLAN"
    }

    fn insert_prefix(&self, mode: InsertMode) -> Option<&'static str> {
        Some(match mode {
            InsertMode::Insert => "INSERT INTO",
            InsertMode::Ignore => "INSERT OR IGNORE INTO",
            InsertMode::Replace => "INSERT OR REPLACE INTO",
        })
    }

    fn qualify(&self, database: &str, name: &str) -> String {
        let database = if database.is_empty() {
            "main"
        } else {
            database
        };
        format!("{}.{}", quote_ident(database), quote_ident(name))
    }

    fn create_and_use(&self, _database: &str) -> Option<String> {
        None
    }

    fn dump_prologue(&self) -> String {
        "PRAGMA foreign_keys = OFF;\nBEGIN;\n".into()
    }

    fn dump_epilogue(&self) -> String {
        "\nCOMMIT;\nPRAGMA foreign_keys = ON;\n".into()
    }

    fn empty_table(&self, database: &str, table: &str) -> String {
        format!("DELETE FROM {}", self.qualify(database, table))
    }

    fn rename_table(&self, database: &str, table: &str, name: &str) -> String {
        format!(
            "ALTER TABLE {} RENAME TO {}",
            self.qualify(database, table),
            quote_ident(name)
        )
    }

    fn copy_table(
        &self,
        database: &str,
        table: &str,
        name: &str,
        data: bool,
        columns: &[String],
    ) -> Vec<String> {
        let target = self.qualify(database, name);
        let source = self.qualify(database, table);
        let mut out = vec![format!(
            "CREATE TABLE {target} AS SELECT * FROM {source} WHERE 0"
        )];
        if data {
            let list = if columns.is_empty() {
                "*".to_owned()
            } else {
                columns
                    .iter()
                    .map(|c| quote_ident(c))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let into = if columns.is_empty() {
                String::new()
            } else {
                format!(" ({list})")
            };
            out.push(format!(
                "INSERT INTO {target}{into} SELECT {list} FROM {source}"
            ));
        }
        out
    }

    fn copy_table_like(
        &self,
        database: &str,
        table: &str,
        name: &str,
        data: bool,
        columns: &[String],
        create: &str,
    ) -> Vec<String> {
        let Some(made) = renamed_create(create, &self.qualify(database, name)) else {
            return self.copy_table(database, table, name, data, columns);
        };
        let mut out = vec![made];
        if data {
            let list = if columns.is_empty() {
                "*".to_owned()
            } else {
                columns
                    .iter()
                    .map(|c| quote_ident(c))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let into = if columns.is_empty() {
                String::new()
            } else {
                format!(" ({list})")
            };
            out.push(format!(
                "INSERT INTO {}{into} SELECT {list} FROM {}",
                self.qualify(database, name),
                self.qualify(database, table)
            ));
        }
        out
    }

    fn maintenance_kinds(&self) -> &'static [MaintenanceKind] {
        &MaintenanceKind::ALL
    }

    fn maintenance(&self, database: &str, tables: &[String], task: &Maintenance) -> Vec<String> {
        let db = quote_ident(if database.is_empty() {
            "main"
        } else {
            database
        });
        match task.kind {
            MaintenanceKind::Analyze => tables
                .iter()
                .map(|t| format!("ANALYZE {}", self.qualify(database, t)))
                .collect(),
            MaintenanceKind::Check => tables
                .iter()
                .map(|t| {
                    let word = if task.option.as_deref() == Some("QUICK") {
                        "quick_check"
                    } else {
                        "integrity_check"
                    };
                    format!("PRAGMA {db}.{word}({})", quote_ident(t))
                })
                .collect(),
            // VACUUM works on the whole database file.
            MaintenanceKind::Optimize => vec![format!("VACUUM {db}")],
            MaintenanceKind::Repair => tables
                .iter()
                .map(|t| format!("REINDEX {}", self.qualify(database, t)))
                .collect(),
        }
    }

    fn maintenance_options(&self, kind: MaintenanceKind) -> &'static [&'static str] {
        match kind {
            MaintenanceKind::Check => &["QUICK"],
            _ => &[],
        }
    }

    fn search_columns(&self, database: &str) -> Option<String> {
        let db = if database.is_empty() {
            "main"
        } else {
            database
        };
        Some(format!(
            "SELECT m.name, p.name, p.type FROM {}.sqlite_schema m \
             JOIN pragma_table_info(m.name, {}) p \
             WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
             ORDER BY m.name, p.cid",
            quote_ident(db),
            literal(&Value::Text(db.to_owned()))
        ))
    }

    fn search_match(
        &self,
        column: &str,
        text: &str,
        matching: sondasql_core::search::SearchMatch,
    ) -> String {
        use sondasql_core::search::{like_pattern, SearchMatch};
        let quoted = |text: String| literal(&Value::Text(text));
        match matching {
            SearchMatch::Exact => format!("{column} = {}", quoted(text.to_owned())),
            SearchMatch::Regex => format!("{column} REGEXP {}", quoted(text.to_owned())),
            SearchMatch::Contains | SearchMatch::StartsWith => format!(
                "{column} LIKE {} ESCAPE '!'",
                quoted(like_pattern(text, matching))
            ),
        }
    }

    fn drop_object(&self, kind: ObjectKind, database: &str, name: &str) -> String {
        let word = match kind {
            ObjectKind::View => "VIEW",
            ObjectKind::Trigger => "TRIGGER",
            _ => "TABLE",
        };
        format!("DROP {word} {}", self.qualify(database, name))
    }

    fn new_object(&self, kind: ObjectKind, table: &str) -> ObjectDesign {
        crate::objects::new_object(kind, table)
    }

    fn parse_object(&self, kind: ObjectKind, create: &str) -> Option<ObjectDesign> {
        crate::objects::parse(kind, create)
    }

    fn object_statements(
        &self,
        database: &str,
        original: Option<&ObjectDesign>,
        design: &ObjectDesign,
    ) -> ObjectStatements {
        crate::objects::statements(database, original, design)
    }

    fn parse_table(&self, create: &str) -> Option<TableDesign> {
        crate::design::parse(create)
    }

    fn table_statements(
        &self,
        database: &str,
        original: Option<&TableDesign>,
        design: &TableDesign,
    ) -> Vec<String> {
        crate::design::statements(database, original, design)
    }

    fn table_problems(
        &self,
        original: &TableDesign,
        design: &TableDesign,
    ) -> Vec<sondasql_core::design::DesignProblem> {
        crate::design::problems(original, design)
    }

    fn comments(&self) -> bool {
        false
    }

    /// Dates and times are texts here; the type of a date tells people what
    /// it is.
    fn types_for(&self, kinds: &[ColumnKind]) -> Vec<(String, String)> {
        let of = |kind: &ColumnKind| match kind {
            ColumnKind::Integer { .. } => "integer",
            ColumnKind::Decimal { .. } => "decimal",
            ColumnKind::Float => "real",
            ColumnKind::Date => "date",
            ColumnKind::DateTime { .. } => "datetime",
            ColumnKind::Time { .. } | ColumnKind::Text { .. } => "text",
        };
        let types = kinds.iter().map(of);
        types.map(|name| (name.to_owned(), String::new())).collect()
    }

    fn data_types(&self) -> &'static [&'static str] {
        &[
            "integer", "text", "real", "blob", "numeric", "int", "bigint", "varchar", "char",
            "boolean", "date", "datetime", "decimal", "double", "float",
        ]
    }

    fn server_variables(&self) -> Option<(&'static str, &'static str)> {
        Some((
            "SELECT 'application_id', application_id FROM pragma_application_id \
             UNION ALL SELECT 'auto_vacuum', auto_vacuum FROM pragma_auto_vacuum \
             UNION ALL SELECT 'busy_timeout', timeout FROM pragma_busy_timeout \
             UNION ALL SELECT 'cache_size', cache_size FROM pragma_cache_size \
             UNION ALL SELECT 'encoding', encoding FROM pragma_encoding \
             UNION ALL SELECT 'foreign_keys', foreign_keys FROM pragma_foreign_keys \
             UNION ALL SELECT 'journal_mode', journal_mode FROM pragma_journal_mode \
             UNION ALL SELECT 'page_size', page_size FROM pragma_page_size \
             UNION ALL SELECT 'synchronous', synchronous FROM pragma_synchronous \
             UNION ALL SELECT 'user_version', user_version FROM pragma_user_version",
            "SELECT 'sqlite_version', sqlite_version() \
             UNION ALL SELECT 'page_count', page_count FROM pragma_page_count \
             UNION ALL SELECT 'freelist_count', freelist_count FROM pragma_freelist_count \
             UNION ALL SELECT 'compile_option', compile_options FROM pragma_compile_options",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_values() {
        assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(literal(&Value::Text("it's".into())), "'it''s'");
        assert_eq!(literal(&Value::Text("C:\\".into())), "'C:\\'");
        assert_eq!(literal(&Value::Bytes(vec![0, 255])), "X'00FF'");
        assert_eq!(literal(&Value::Float(1.0)), "1.0");
        assert_eq!(SqliteDialect.qualify("", "t"), "\"main\".\"t\"");
        assert_eq!(
            renamed_create(
                "CREATE TABLE \"a\" (id INTEGER PRIMARY KEY);\nCREATE INDEX i ON a (id)",
                "\"main\".\"b\""
            )
            .unwrap(),
            "CREATE TABLE \"main\".\"b\" (id INTEGER PRIMARY KEY)"
        );
    }
}
