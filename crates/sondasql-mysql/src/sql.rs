//! SQL text for MariaDB and MySQL.

use sondasql_core::csv_import::InsertMode;
use sondasql_core::edit::{is_binary_type, typed_bytes, Dialect};
use sondasql_core::maintenance::{Maintenance, MaintenanceKind};
use sondasql_core::objects::{ObjectDesign, ObjectStatements};
use sondasql_core::search::{like_pattern, SearchMatch};
use sondasql_core::table_guess::ColumnKind;
use sondasql_core::users::UserDialect;
use sondasql_core::{ObjectKind, PageQuery, Value};

/// `name` as an identifier: in backticks, with backticks doubled.
pub(crate) fn quote_ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

/// True if `sql` commits the open transaction before it runs, as MariaDB
/// and MySQL do for statements that change the schema, users or locks.
/// Statements that may not commit (`UNLOCK TABLES`) do not count: the
/// transaction is rather taken as open too long than closed too soon.
pub(crate) fn commits_implicitly(sql: &str) -> bool {
    // Most statements of an import, some of them very long.
    if matches!(
        sondasql_core::sql::run::first_word(sql).as_str(),
        "INSERT" | "REPLACE" | "UPDATE" | "DELETE" | "SELECT"
    ) {
        return false;
    }
    let words = sondasql_core::sql::run::words(sql);
    let second = words.get(1).map(String::as_str);
    match words.first().map(String::as_str) {
        Some("CREATE" | "DROP") => second != Some("TEMPORARY"),
        Some(
            "ALTER" | "RENAME" | "TRUNCATE" | "GRANT" | "REVOKE" | "LOCK" | "INSTALL" | "UNINSTALL"
            | "ANALYZE" | "CACHE" | "CHECK" | "FLUSH" | "OPTIMIZE" | "REPAIR" | "RESET",
        ) => true,
        Some("LOAD") => second == Some("INDEX"),
        Some("SET") => second == Some("PASSWORD"),
        _ => false,
    }
}

/// What `sql` sets the autocommit of the session to, if it does:
/// `SET autocommit = 0`, also with `SESSION`, `@@` or among others.
/// `SET GLOBAL` is about later sessions.
pub(crate) fn sets_autocommit(sql: &str) -> Option<bool> {
    if sondasql_core::sql::run::first_word(sql) != "SET" {
        return None;
    }
    let words = sondasql_core::sql::run::words(sql);
    if words.first().map(String::as_str) != Some("SET") {
        return None;
    }
    let mut found = None;
    for assignment in words[1..].split(|w| w == ",") {
        let text: String = assignment.concat();
        let name_and_value = ["@@SESSION.", "@@LOCAL.", "@@", "SESSION", "LOCAL"]
            .iter()
            .find_map(|scope| text.strip_prefix(scope))
            .unwrap_or(&text);
        let Some(value) = name_and_value.strip_prefix("AUTOCOMMIT") else {
            continue;
        };
        let value = value
            .trim_start_matches(':')
            .trim_start_matches('=')
            .trim_end_matches(';')
            .trim_matches(['\'', '"']);
        match value {
            "0" | "OFF" | "FALSE" => found = Some(false),
            "1" | "ON" | "TRUE" => found = Some(true),
            _ => {}
        }
    }
    found
}

/// True if `sql` may change rows, so that without autocommit it opens a
/// transaction with something to commit.
pub(crate) fn changes_data(sql: &str) -> bool {
    let words = sondasql_core::sql::run::words(sql);
    !sondasql_core::sql::run::reads_only(sql, sondasql_core::sql::SqlSyntax::MySql)
        && !matches!(
            words.first().map(String::as_str),
            None | Some("SET" | "SAVEPOINT" | "RELEASE" | "ROLLBACK" | "KILL" | "UNLOCK")
        )
}

/// Names and values for MariaDB and MySQL.
#[derive(Debug, Default, Clone, Copy)]
pub struct MySqlDialect;

impl Dialect for MySqlDialect {
    fn quote_identifier(&self, name: &str) -> String {
        quote_ident(name)
    }

    fn insert_prefix(&self, mode: InsertMode) -> Option<&'static str> {
        Some(match mode {
            InsertMode::Insert => "INSERT INTO",
            InsertMode::Ignore => "INSERT IGNORE INTO",
            InsertMode::Replace => "REPLACE INTO",
        })
    }

    fn literal(&self, value: &Value) -> String {
        literal(value)
    }

    /// A BIT shows as its number. As text, `'5'` would be the bits of the
    /// character.
    fn typed_value(&self, type_name: &str, text: String) -> Value {
        let name = type_name.split('(').next().unwrap_or_default().trim();
        match text.parse::<u64>() {
            Ok(number) if name.eq_ignore_ascii_case("BIT") => Value::UInt(number),
            _ => typed_bytes(is_binary_type(name), text),
        }
    }

    fn insert_defaults(&self) -> &'static str {
        "() VALUES ()"
    }

    fn single_row_suffix(&self) -> &'static str {
        " LIMIT 1"
    }

    /// The JSON plan: it becomes a tree in the query tab.
    fn explain(&self) -> &'static str {
        "EXPLAIN FORMAT=JSON"
    }

    fn lock_probe(&self, key: u64) -> Option<(String, String)> {
        Some((
            format!("SELECT GET_LOCK('sondasql-{key}', 0)"),
            format!("SELECT IS_USED_LOCK('sondasql-{key}') IS NOT NULL"),
        ))
    }

    fn collations_used(&self, database: &str) -> Option<String> {
        let database = self.literal(&Value::Text(database.to_owned()));
        Some(format!(
            "SELECT TABLE_NAME, TABLE_COLLATION, 0 FROM information_schema.TABLES \
             WHERE TABLE_SCHEMA = {database} AND TABLE_COLLATION IS NOT NULL \
             UNION SELECT TABLE_NAME, COLLATION_NAME, 0 FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = {database} AND COLLATION_NAME IS NOT NULL \
             UNION SELECT SPECIFIC_NAME, COLLATION_NAME, 1 FROM information_schema.PARAMETERS \
             WHERE SPECIFIC_SCHEMA = {database} AND COLLATION_NAME IS NOT NULL"
        ))
    }

    fn code_with_collations(&self, database: &str) -> Vec<String> {
        let database = self.literal(&Value::Text(database.to_owned()));
        let code = |name: &str, code: &str, routine: u8, table: &str, schema: &str| {
            format!(
                "SELECT {name}, {code}, {routine} FROM information_schema.{table} \
                 WHERE {schema} = {database} AND {code} LIKE '%collate%'"
            )
        };
        vec![
            code("TABLE_NAME", "VIEW_DEFINITION", 0, "VIEWS", "TABLE_SCHEMA"),
            code(
                "TABLE_NAME",
                "GENERATION_EXPRESSION",
                0,
                "COLUMNS",
                "TABLE_SCHEMA",
            ),
            code(
                "t.TABLE_NAME",
                "c.CHECK_CLAUSE",
                0,
                "CHECK_CONSTRAINTS c JOIN information_schema.TABLE_CONSTRAINTS t \
                 ON t.CONSTRAINT_SCHEMA = c.CONSTRAINT_SCHEMA \
                 AND t.CONSTRAINT_NAME = c.CONSTRAINT_NAME AND t.CONSTRAINT_TYPE = 'CHECK'",
                "c.CONSTRAINT_SCHEMA",
            ),
            code(
                "ROUTINE_NAME",
                "ROUTINE_DEFINITION",
                1,
                "ROUTINES",
                "ROUTINE_SCHEMA",
            ),
            code(
                "TRIGGER_NAME",
                "ACTION_STATEMENT",
                1,
                "TRIGGERS",
                "TRIGGER_SCHEMA",
            ),
            code(
                "EVENT_NAME",
                "EVENT_DEFINITION",
                1,
                "EVENTS",
                "EVENT_SCHEMA",
            ),
        ]
    }

    fn collation_probe(&self, collation: &str) -> String {
        // The name begins with its character set.
        let charset = collation.split('_').next().unwrap_or(collation);
        format!("SELECT _{charset}'' COLLATE {collation}")
    }

    fn similar_collations(&self, collation: &str) -> Vec<String> {
        crate::collation::similar(collation)
    }

    fn dump_prologue(&self) -> String {
        "SET NAMES utf8mb4;\nSET FOREIGN_KEY_CHECKS = 0;\n\
         SET @OLD_TIME_ZONE = @@TIME_ZONE, TIME_ZONE = '+00:00';\n\
         SET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO,NO_ENGINE_SUBSTITUTION';\n"
            .into()
    }

    /// `TIMESTAMP` values in the zone the script sets, and names in
    /// backticks.
    fn dump_session(&self) -> &'static [&'static str] {
        &[
            "SET SESSION time_zone = '+00:00'",
            "SET SESSION sql_mode = ''",
        ]
    }

    /// Routines keep the mode they are made in.
    fn dump_code_prologue(&self) -> String {
        "SET SQL_MODE = @OLD_SQL_MODE;\n".into()
    }

    fn dump_epilogue(&self) -> String {
        "SET TIME_ZONE = @OLD_TIME_ZONE;\nSET FOREIGN_KEY_CHECKS = 1;\n".into()
    }

    /// Routine bodies contain `;`, so the script switches the delimiter,
    /// as `mysqldump` does.
    fn routine_in_script(&self, create: &str) -> String {
        format!("DELIMITER ;;\n{create} ;;\nDELIMITER ;\n")
    }

    fn process_list(&self) -> Option<&'static str> {
        Some("SHOW FULL PROCESSLIST")
    }

    fn parse_table(&self, create: &str) -> Option<sondasql_core::design::TableDesign> {
        crate::design::parse(create)
    }

    fn table_statements(
        &self,
        database: &str,
        original: Option<&sondasql_core::design::TableDesign>,
        design: &sondasql_core::design::TableDesign,
    ) -> Vec<String> {
        crate::design::statements(database, original, design)
    }

    fn data_types(&self) -> &'static [&'static str] {
        crate::design::DATA_TYPES
    }

    fn types_for(&self, kinds: &[ColumnKind]) -> Vec<(String, String)> {
        crate::design::types_for(kinds)
    }

    /// A `TIMESTAMP` is written in the time zone of the session.
    fn around_rows(&self, types: &[String]) -> (&'static str, &'static str) {
        let zoned = |t: &String| t.to_ascii_lowercase().starts_with("timestamp");
        if types.iter().any(zoned) {
            (
                "SET @OLD_TIME_ZONE = @@TIME_ZONE;\nSET TIME_ZONE = '+00:00';\n",
                "SET TIME_ZONE = @OLD_TIME_ZONE;\n",
            )
        } else {
            ("", "")
        }
    }

    fn table_option_lists(&self) -> Option<(&'static str, &'static str)> {
        Some(("SHOW ENGINES", "SHOW COLLATION"))
    }

    fn server_variables(&self) -> Option<(&'static str, &'static str)> {
        Some(("SHOW GLOBAL VARIABLES", "SHOW GLOBAL STATUS"))
    }

    fn rename_table(&self, database: &str, table: &str, name: &str) -> String {
        format!(
            "RENAME TABLE {}.{} TO {}.{}",
            quote_ident(database),
            quote_ident(table),
            quote_ident(database),
            quote_ident(name)
        )
    }

    /// `CREATE TABLE … LIKE` keeps the columns, indexes and options (not
    /// the foreign keys); the rows follow with `INSERT … SELECT`.
    fn copy_table(
        &self,
        database: &str,
        table: &str,
        name: &str,
        data: bool,
        columns: &[String],
    ) -> Vec<String> {
        let source = format!("{}.{}", quote_ident(database), quote_ident(table));
        let target = format!("{}.{}", quote_ident(database), quote_ident(name));
        let mut statements = vec![format!("CREATE TABLE {target} LIKE {source}")];
        if data {
            statements.push(if columns.is_empty() {
                format!("INSERT INTO {target} SELECT * FROM {source}")
            } else {
                let list = columns
                    .iter()
                    .map(|c| quote_ident(c))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("INSERT INTO {target} ({list}) SELECT {list} FROM {source}")
            });
        }
        statements
    }

    fn maintenance_kinds(&self) -> &'static [MaintenanceKind] {
        &MaintenanceKind::ALL
    }

    fn maintenance(&self, database: &str, tables: &[String], task: &Maintenance) -> Vec<String> {
        let list = tables
            .iter()
            .map(|t| format!("{}.{}", quote_ident(database), quote_ident(t)))
            .collect::<Vec<_>>()
            .join(", ");
        let option = task
            .option
            .as_deref()
            .filter(|o| self.maintenance_options(task.kind).contains(o));
        let word = task.kind.word();
        vec![match option {
            Some("LOCAL") => format!("{word} LOCAL TABLE {list}"),
            Some(option) => format!("{word} TABLE {list} {option}"),
            None => format!("{word} TABLE {list}"),
        }]
    }

    fn maintenance_options(&self, kind: MaintenanceKind) -> &'static [&'static str] {
        match kind {
            MaintenanceKind::Analyze | MaintenanceKind::Optimize => &["LOCAL"],
            MaintenanceKind::Check => &[
                "QUICK",
                "FAST",
                "MEDIUM",
                "EXTENDED",
                "CHANGED",
                "FOR UPGRADE",
            ],
            MaintenanceKind::Repair => &["QUICK", "EXTENDED", "USE_FRM"],
        }
    }

    fn search_columns(&self, database: &str) -> Option<String> {
        Some(format!(
            "SELECT c.TABLE_NAME, c.COLUMN_NAME, c.DATA_TYPE FROM information_schema.COLUMNS c \
             JOIN information_schema.TABLES t ON t.TABLE_SCHEMA = c.TABLE_SCHEMA \
             AND t.TABLE_NAME = c.TABLE_NAME \
             WHERE c.TABLE_SCHEMA = {} AND t.TABLE_TYPE = 'BASE TABLE' \
             ORDER BY c.TABLE_NAME, c.ORDINAL_POSITION",
            literal(&Value::Text(database.to_owned()))
        ))
    }

    /// Texts with a backslash are written in hex, which is a binary string:
    /// converted back to text, they compare as text.
    fn search_match(&self, column: &str, text: &str, matching: SearchMatch) -> String {
        let text_literal = |text: &str| {
            let quoted = literal(&Value::Text(text.to_owned()));
            if quoted.starts_with("X'") {
                format!("CONVERT({quoted} USING utf8mb4)")
            } else {
                quoted
            }
        };
        match matching {
            SearchMatch::Exact => format!("{column} = {}", text_literal(text)),
            SearchMatch::Regex => format!("{column} REGEXP {}", text_literal(text)),
            SearchMatch::Contains | SearchMatch::StartsWith => format!(
                "{column} LIKE {} ESCAPE '!'",
                text_literal(&like_pattern(text, matching))
            ),
        }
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

    fn users(&self) -> Option<&'static dyn UserDialect> {
        Some(&crate::users::MySqlUsers)
    }

    fn kill(&self, id: u64, query_only: bool) -> Option<String> {
        Some(if query_only {
            format!("KILL QUERY {id}")
        } else {
            format!("KILL {id}")
        })
    }
}

/// `value` as a literal. Texts with a backslash or a control character are
/// written in hex, which means the same with and without the
/// `NO_BACKSLASH_ESCAPES` mode; other texts in quotes with `'` doubled.
pub(crate) fn literal(value: &Value) -> String {
    match value {
        Value::Null => "NULL".into(),
        Value::Int(v) => v.to_string(),
        Value::UInt(v) => v.to_string(),
        Value::Float(v) if v.is_finite() => format!("{v:?}"),
        Value::Float(_) => "NULL".into(),
        Value::Decimal(s) if is_decimal(s) => s.clone(),
        Value::Bytes(bytes) => hex(bytes),
        Value::Decimal(s)
        | Value::Text(s)
        | Value::Date(s)
        | Value::Time(s)
        | Value::DateTime(s) => {
            if s.chars().any(|c| c == '\\' || c.is_control()) {
                // As text: without the character set it is a binary string,
                // which JSON columns refuse and others store byte by byte.
                format!("_utf8mb4 {}", hex(s.as_bytes()))
            } else {
                format!("'{}'", s.replace('\'', "''"))
            }
        }
    }
}

fn is_decimal(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
        && digits.matches('.').count() <= 1
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(3 + bytes.len() * 2);
    text.push_str("X'");
    for byte in bytes {
        text.push_str(&format!("{byte:02X}"));
    }
    text.push('\'');
    text
}

/// `SELECT` of one page. It asks for one row more than the page holds, so
/// the caller knows whether more rows follow.
pub(crate) fn page_sql(query: &PageQuery) -> String {
    let mut sql = format!(
        "SELECT {} FROM {}.{}",
        sondasql_core::column_list(query.dump.as_deref(), quote_ident),
        quote_ident(&query.database),
        quote_ident(&query.table)
    );
    if let Some(filter) = query.filter.as_deref().map(str::trim) {
        if !filter.is_empty() {
            // On lines of their own, so a `--` comment in the filter cannot
            // swallow the rest of the statement.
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

#[cfg(test)]
mod tests {
    use sondasql_core::SortOrder;

    use super::*;

    #[test]
    fn typed_text_becomes_the_value_of_its_column() {
        let typed = |type_name: &str, text: &str| MySqlDialect.typed_value(type_name, text.into());
        assert_eq!(typed("BIT", "5"), Value::UInt(5));
        assert_eq!(typed("bit(8)", "5"), Value::UInt(5));
        assert_eq!(typed("BIT", "0x05"), Value::Bytes(vec![5]));
        assert_eq!(typed("varbinary(9)", "0x05"), Value::Bytes(vec![5]));
        assert_eq!(typed("BLOB", "5"), Value::Text("5".into()));
        assert_eq!(typed("INT", "5"), Value::Text("5".into()));
        assert_eq!(typed("TEXT", "0x05"), Value::Text("0x05".into()));
    }

    #[test]
    fn statements_that_set_autocommit() {
        for (sql, on) in [
            ("SET autocommit = 0", Some(false)),
            ("set autocommit=0;", Some(false)),
            ("SET SESSION autocommit = OFF", Some(false)),
            ("SET @@session.autocommit = 0", Some(false)),
            ("SET @@autocommit := 1", Some(true)),
            ("SET names = utf8mb4, autocommit = 'ON'", Some(true)),
            ("SET GLOBAL autocommit = 0", None),
            ("SET @@global.autocommit = 0", None),
            ("SET @autocommit = 0", None),
            ("SET autocommit = @old", None),
            ("SELECT @@autocommit", None),
        ] {
            assert_eq!(sets_autocommit(sql), on, "{sql}");
        }
        assert!(changes_data("UPDATE t SET a = 1") && changes_data("CALL p()"));
        assert!(!changes_data("SELECT 1") && !changes_data("SET @a = 1"));
    }

    #[test]
    fn statements_that_commit() {
        for sql in [
            "CREATE TABLE t (id INT)",
            "drop table t",
            "ALTER TABLE t ADD c INT",
            "TRUNCATE t",
            "RENAME TABLE a TO b",
            "GRANT SELECT ON *.* TO x",
            "LOCK TABLES t WRITE",
            "OPTIMIZE TABLE t",
            "LOAD INDEX INTO CACHE t",
            "SET PASSWORD = x",
        ] {
            assert!(commits_implicitly(sql), "{sql}");
        }
        for sql in [
            "CREATE TEMPORARY TABLE t (id INT)",
            "DROP TEMPORARY TABLE t",
            "UPDATE t SET a = 1",
            "SELECT 1",
            "UNLOCK TABLES",
            "LOAD DATA INFILE x INTO TABLE t",
            "SET @a = 1",
        ] {
            assert!(!commits_implicitly(sql), "{sql}");
        }
    }

    fn query() -> PageQuery {
        PageQuery {
            database: "test`db".into(),
            table: "orders".into(),
            filter: None,
            order: None,
            key: Vec::new(),
            dump: None,
            offset: 0,
            limit: 1000,
        }
    }

    #[test]
    fn literals() {
        assert_eq!(literal(&Value::Null), "NULL");
        assert_eq!(literal(&Value::Int(-3)), "-3");
        assert_eq!(literal(&Value::UInt(u64::MAX)), "18446744073709551615");
        assert_eq!(literal(&Value::Float(0.25)), "0.25");
        assert_eq!(literal(&Value::Float(f64::NAN)), "NULL");
        assert_eq!(literal(&Value::Decimal("-12.50".into())), "-12.50");
        assert_eq!(literal(&Value::Text("it's Zoë".into())), "'it''s Zoë'");
        assert_eq!(literal(&Value::Text("a\\b".into())), "_utf8mb4 X'615C62'");
        assert_eq!(
            literal(&Value::Text("line\nnext".into())),
            "_utf8mb4 X'6C696E650A6E657874'"
        );
        assert_eq!(literal(&Value::Bytes(vec![0, 255])), "X'00FF'");
        assert_eq!(literal(&Value::Bytes(vec![])), "X''");
        assert_eq!(literal(&Value::Date("2026-12-01".into())), "'2026-12-01'");
        // Not a number after all: quoted like text.
        assert_eq!(literal(&Value::Decimal("1e5".into())), "'1e5'");
    }

    #[test]
    fn edit_statements_use_backticks_and_limit() {
        use sondasql_core::edit::{statement, RowEdit};
        let edit = RowEdit::Delete {
            key: vec![("id".into(), Value::Int(1))],
        };
        assert_eq!(
            statement(&MySqlDialect, "db", "t`x", &edit),
            "DELETE FROM `db`.`t``x` WHERE `id` = 1 LIMIT 1"
        );
    }

    #[test]
    fn identifiers_are_quoted() {
        assert_eq!(quote_ident("a"), "`a`");
        assert_eq!(quote_ident("we`ird"), "`we``ird`");
    }

    #[test]
    fn plain_page() {
        assert_eq!(
            page_sql(&query()),
            "SELECT * FROM `test``db`.`orders`\nLIMIT 1001 OFFSET 0"
        );
    }

    #[test]
    fn filtered_sorted_page() {
        let sql = page_sql(&PageQuery {
            filter: Some(" total > 10 -- big ".into()),
            order: Some(SortOrder {
                column: "created at".into(),
                descending: true,
            }),
            dump: None,
            offset: 2000,
            ..query()
        });
        assert_eq!(
            sql,
            "SELECT * FROM `test``db`.`orders`\nWHERE (\ntotal > 10 -- big\n)\n\
             ORDER BY `created at` DESC\nLIMIT 1001 OFFSET 2000"
        );
    }

    #[test]
    fn blank_filter_is_ignored() {
        let sql = page_sql(&PageQuery {
            filter: Some("   ".into()),
            ..query()
        });
        assert!(!sql.contains("WHERE"));
    }
}
