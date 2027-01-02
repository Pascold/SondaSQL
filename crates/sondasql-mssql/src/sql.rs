//! How SQL Server writes names and values, and the statements SondaSQL
//! makes for it.

use sondasql_core::design::TableDesign;
use sondasql_core::edit::{roomy, Dialect};
use sondasql_core::maintenance::{Maintenance, MaintenanceKind};
use sondasql_core::namespace;
use sondasql_core::objects::{ObjectDesign, ObjectStatements};
use sondasql_core::search::{like_pattern, SearchMatch};
use sondasql_core::sql::tokens::{tokenize_with, TokenKind};
use sondasql_core::sql::SqlSyntax;
use sondasql_core::table_guess::ColumnKind;
use sondasql_core::{ColumnInfo, ObjectKind, PageQuery, Value};

use crate::value::VARIANT_MARK;

/// The schema of a database without another one.
pub(crate) const DBO: &str = "dbo";

/// `name` in brackets, closing ones doubled.
pub(crate) fn quote(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

pub(crate) fn qualified(schema: &str, name: &str) -> String {
    format!("{}.{}", quote(schema), quote(name))
}

pub(crate) fn full_name(database: &str, schema: &str, name: &str) -> String {
    format!("{}.{}", quote(database), qualified(schema, name))
}

/// The schema of a namespace, `dbo` for a database alone.
pub(crate) fn schema_of(namespace: &str) -> String {
    namespace::split(namespace)
        .1
        .unwrap_or_else(|| DBO.to_owned())
}

/// A text of any characters. SQL Server leaves out a backslash at the end of
/// a line together with the line break, so the two go into texts of their
/// own, put together as a long one.
pub(crate) fn text_literal(text: &str) -> String {
    let quoted = text.replace('\'', "''");
    if !(quoted.contains("\\\n") || quoted.contains("\\\r")) {
        return format!("N'{quoted}'");
    }
    let split = quoted
        .replace("\\\r", "\\' + N'\r")
        .replace("\\\n", "\\' + N'\n");
    format!("(CAST(N'' AS nvarchar(max)) + N'{split}')")
}

/// Types a value of `sql_variant` can have, as their text in a dump says.
fn variant_type(name: &str) -> bool {
    let base = name.split('(').next().unwrap_or_default();
    let sizes = name.get(base.len()..).unwrap_or_default();
    base.chars().all(|c| c.is_ascii_alphanumeric())
        && !base.is_empty()
        && (sizes.is_empty()
            || (sizes.ends_with(')')
                && sizes[1..sizes.len() - 1]
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == ',' || c == ' ')))
}

fn is_number(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    digits.starts_with(|c: char| c.is_ascii_digit())
        && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
        && digits.matches('.').count() <= 1
}

/// A date with its time, which reads the same whatever the language of the
/// session is.
pub(crate) fn iso(text: &str) -> String {
    let mut parts = text.splitn(3, ' ');
    let (date, time, offset) = (parts.next(), parts.next(), parts.next());
    match (date, time) {
        (Some(date), Some(time)) => {
            let seconds = if time.len() == 5 { ":00" } else { "" };
            format!("{date}T{time}{seconds}{}", offset.unwrap_or_default())
        }
        _ => format!("{text}T00:00:00"),
    }
}

pub(crate) fn literal(value: &Value) -> String {
    match value {
        Value::Null => "NULL".into(),
        Value::Int(v) => v.to_string(),
        Value::UInt(v) => v.to_string(),
        // With an exponent it is a float and not a decimal number.
        Value::Float(v) if v.is_finite() => format!("{v:e}"),
        Value::Float(_) => "NULL".into(),
        Value::Decimal(s) if is_number(s) => s.clone(),
        Value::Bytes(bytes) => {
            let mut text = String::with_capacity(2 + bytes.len() * 2);
            text.push_str("0x");
            for byte in bytes {
                text.push_str(&format!("{byte:02X}"));
            }
            text
        }
        Value::DateTime(s) => text_literal(&iso(s)),
        Value::Text(s) => match s
            .strip_prefix(VARIANT_MARK)
            .and_then(|s| s.split_once('\0'))
            .filter(|(name, _)| variant_type(name))
        {
            Some((name, value)) => {
                let bytes = value.strip_prefix("0x").is_some_and(|hex| {
                    hex.bytes().all(|b| b.is_ascii_hexdigit())
                        && name.to_ascii_lowercase().contains("binary")
                });
                let value = if bytes {
                    value.to_owned()
                } else {
                    text_literal(value)
                };
                format!("CAST(CAST({value} AS {name}) AS sql_variant)")
            }
            None => text_literal(s),
        },
        Value::Decimal(s) | Value::Date(s) | Value::Time(s) => text_literal(s),
    }
}

/// The code of `sql`: text, kind, start and end.
fn code(sql: &str) -> Vec<(&str, TokenKind, usize, usize)> {
    tokenize_with(sql, SqlSyntax::TSql)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|t| (&sql[t.start..t.end], t.kind, t.start, t.end))
        .collect()
}

/// True if the parenthesis `expression` starts with closes at its end.
pub(crate) fn closes_at_end(expression: &str) -> bool {
    let tokens = code(expression);
    let mut depth = 0usize;
    for (k, (text, ..)) in tokens.iter().enumerate() {
        match *text {
            "(" => depth += 1,
            ")" => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return k + 1 == tokens.len();
                }
            }
            _ => {}
        }
    }
    false
}

pub(crate) fn make_schema(schema: &str) -> String {
    format!(
        "IF SCHEMA_ID({}) IS NULL EXEC ({})",
        text_literal(schema),
        text_literal(&format!("CREATE SCHEMA {}", quote(schema)))
    )
}

/// The batch whose plan `EXPLAIN …` asks for.
pub(crate) fn explained(sql: &str) -> Option<&str> {
    let (word, _, _, end) = *code(sql).first()?;
    word.eq_ignore_ascii_case("EXPLAIN")
        .then(|| sql[end..].trim_start())
}

/// What the worker says in the words of other databases, in those of SQL
/// Server; `None` for what needs no statement.
pub(crate) fn transact(sql: &str) -> Option<String> {
    let trimmed = sql.trim().trim_end_matches(';').trim_end();
    let words: Vec<&str> = trimmed.split_whitespace().take(5).collect();
    let is = |k: usize, word: &str| words.get(k).is_some_and(|w| w.eq_ignore_ascii_case(word));
    match words.as_slice() {
        [_] if is(0, "BEGIN") => Some("BEGIN TRANSACTION".into()),
        [_, name] if is(0, "SAVEPOINT") => Some(format!("SAVE TRANSACTION {name}")),
        [_, _, _] if is(0, "RELEASE") && is(1, "SAVEPOINT") => None,
        [_, _, _, name] if is(0, "ROLLBACK") && is(1, "TO") && is(2, "SAVEPOINT") => {
            Some(format!("ROLLBACK TRANSACTION {name}"))
        }
        _ => Some(sql.to_owned()),
    }
}

/// True if `sql` can change whether statements commit by themselves.
pub(crate) fn sets_implicit(sql: &str) -> bool {
    sql.len() < 1 << 20
        && code(sql).iter().any(|(text, ..)| {
            text.eq_ignore_ascii_case("IMPLICIT_TRANSACTIONS")
                || text.eq_ignore_ascii_case("ANSI_DEFAULTS")
        })
}

/// The table a query reads first, as it is written.
pub(crate) fn selected_table(sql: &str) -> Option<String> {
    let tokens = code(sql);
    let mut depth = 0usize;
    let from = tokens.iter().position(|(text, ..)| {
        match *text {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && text.eq_ignore_ascii_case("FROM")
    })?;
    let first = tokens.get(from + 1)?;
    let mut last = from + 1;
    while tokens.get(last + 1).is_some_and(|t| t.0 == ".") {
        last += if tokens.get(last + 2).is_some_and(|t| t.0 == ".") {
            1
        } else {
            2
        };
    }
    let end = tokens.get(last)?.3;
    (first.0 != "(" && !first.0.starts_with(['#', '@'])).then(|| sql[first.2..end].to_owned())
}

/// `SELECT` of one page, with one row more than the page holds. `OFFSET`
/// needs an order: that of the user and the key, else `locator`, else none
/// in particular.
pub(crate) fn page_sql(query: &PageQuery, locator: Option<String>) -> String {
    let (database, schema) = namespace::split(&query.database);
    let schema = schema.unwrap_or_else(|| DBO.to_owned());
    let mut sql = format!(
        "SELECT {} FROM {}",
        sondasql_core::column_list(query.dump.as_deref(), quote),
        if database.is_empty() {
            qualified(&schema, &query.table)
        } else {
            full_name(&database, &schema, &query.table)
        }
    );
    if let Some(filter) = query.filter.as_deref().map(str::trim) {
        if !filter.is_empty() {
            sql.push_str(&format!("\nWHERE (\n{filter}\n)"));
        }
    }
    let order = query.order_by(quote);
    match (order.is_empty(), locator) {
        (true, Some(locator)) => sql.push_str(&format!("\nORDER BY {locator}")),
        (true, None) => sql.push_str("\nORDER BY (SELECT NULL)"),
        (false, Some(locator)) => {
            sql.push_str(&order);
            // A column may be in the order only once.
            let sorted = query.order.as_ref().map(|o| quote(&o.column));
            let more: Vec<&str> = locator
                .split(", ")
                .filter(|part| {
                    sorted
                        .as_ref()
                        .is_none_or(|s| !part.starts_with(s.as_str()))
                })
                .collect();
            if !more.is_empty() {
                sql.push_str(&format!(", {}", more.join(", ")));
            }
        }
        (false, None) => sql.push_str(&order),
    }
    sql.push_str(&format!(
        "\nOFFSET {} ROWS FETCH NEXT {} ROWS ONLY",
        query.offset,
        query.limit.saturating_add(1)
    ));
    sql
}

/// The types of the designer's list.
const TYPES: &[&str] = &[
    "bigint",
    "binary",
    "bit",
    "char",
    "date",
    "datetime",
    "datetime2",
    "datetimeoffset",
    "decimal",
    "float",
    "geography",
    "geometry",
    "hierarchyid",
    "image",
    "int",
    "json",
    "money",
    "nchar",
    "ntext",
    "numeric",
    "nvarchar",
    "real",
    "rowversion",
    "smalldatetime",
    "smallint",
    "smallmoney",
    "sql_variant",
    "text",
    "time",
    "tinyint",
    "uniqueidentifier",
    "varbinary",
    "varchar",
    "vector",
    "xml",
];

/// A batch that drops the table, if it is there, with what keeps it: the
/// foreign keys that point at it, views and functions bound to it, and its
/// history.
fn drop_table(target: &str) -> String {
    let name = text_literal(target);
    format!(
        "DECLARE @id int = OBJECT_ID({name}, N'U'), @sql nvarchar(max) = N'', @history nvarchar(600);\n\
         IF OBJECTPROPERTY(@id, 'TableTemporalType') = 2 SELECT @history = QUOTENAME(OBJECT_SCHEMA_NAME(history_table_id)) \
         + N'.' + QUOTENAME(OBJECT_NAME(history_table_id)) FROM sys.tables WHERE object_id = @id;\n\
         IF @history IS NOT NULL SET @sql = N'ALTER TABLE {} SET (SYSTEM_VERSIONING = OFF); DROP TABLE ' + @history + N'; ';\n\
         SELECT @sql += N'ALTER TABLE ' + QUOTENAME(OBJECT_SCHEMA_NAME(parent_object_id)) + N'.' \
         + QUOTENAME(OBJECT_NAME(parent_object_id)) + N' DROP CONSTRAINT ' + QUOTENAME(name) + N'; ' \
         FROM sys.foreign_keys WHERE referenced_object_id = @id AND parent_object_id <> @id;\n\
         DECLARE @bound TABLE (id int PRIMARY KEY);\n\
         WHILE 1 = 1 BEGIN\n\
         INSERT @bound SELECT DISTINCT d.referencing_id FROM sys.sql_expression_dependencies d \
         JOIN sys.objects o ON o.object_id = d.referencing_id AND o.type IN ('V', 'FN', 'IF', 'TF') \
         WHERE d.is_schema_bound_reference = 1 AND d.referencing_class = 1 \
         AND (d.referenced_id = @id OR d.referenced_id IN (SELECT id FROM @bound)) \
         AND d.referencing_id NOT IN (SELECT id FROM @bound);\n\
         IF @@ROWCOUNT = 0 BREAK;\nEND;\n\
         DECLARE @free TABLE (id int PRIMARY KEY);\n\
         WHILE 1 = 1 BEGIN\n\
         DELETE @free;\n\
         INSERT @free SELECT b.id FROM @bound b WHERE NOT EXISTS (SELECT * FROM sys.sql_expression_dependencies d \
         WHERE d.referenced_id = b.id AND d.is_schema_bound_reference = 1 AND d.referencing_id <> b.id \
         AND d.referencing_id IN (SELECT id FROM @bound));\n\
         IF @@ROWCOUNT = 0 BREAK;\n\
         SELECT @sql += N'DROP ' + CASE o.type WHEN 'V' THEN N'VIEW ' ELSE N'FUNCTION ' END \
         + QUOTENAME(SCHEMA_NAME(o.schema_id)) + N'.' + QUOTENAME(o.name) + N'; ' \
         FROM @free f JOIN sys.objects o ON o.object_id = f.id;\n\
         DELETE @bound WHERE id IN (SELECT id FROM @free);\nEND;\n\
         EXEC (@sql);\n\
         DROP TABLE IF EXISTS {target}",
        target.replace('\'', "''")
    )
}

/// Identity columns among `columns` that a statement gives values.
fn has_identity(columns: &[ColumnInfo], written: &[String]) -> bool {
    columns.iter().any(|c| {
        c.extra.starts_with("identity(")
            && (written.is_empty() || written.iter().any(|w| w.eq_ignore_ascii_case(&c.name)))
    })
}

/// How SQL Server writes names and values.
#[derive(Debug, Default, Clone, Copy)]
pub struct SqlServerDialect;

impl Dialect for SqlServerDialect {
    fn quote_identifier(&self, name: &str) -> String {
        quote(name)
    }

    fn literal(&self, value: &Value) -> String {
        literal(value)
    }

    fn syntax(&self) -> SqlSyntax {
        SqlSyntax::TSql
    }

    /// The schema and the name: a statement runs in its database.
    fn qualify(&self, database: &str, name: &str) -> String {
        qualified(&schema_of(database), name)
    }

    /// SQL Server takes the lock where the table is named.
    fn locking_select(&self, columns: &str, target: &str, condition: &str) -> String {
        format!("SELECT {columns} FROM {target} WITH (UPDLOCK, ROWLOCK) WHERE {condition}")
    }

    fn statement_end(&self) -> &'static str {
        "\nGO"
    }

    fn rows_per_insert(&self) -> usize {
        1000
    }

    fn dump_names_schema(&self) -> bool {
        true
    }

    fn identity_insert(
        &self,
        database: &str,
        table: &str,
        columns: &[ColumnInfo],
        written: &[String],
    ) -> Option<(String, String)> {
        let set = |word: &str| {
            format!(
                "SET IDENTITY_INSERT {} {word}",
                self.qualify(database, table)
            )
        };
        has_identity(columns, written).then(|| (set("ON"), set("OFF")))
    }

    fn create_and_use(&self, database: &str) -> Option<String> {
        let (name, _) = namespace::split(database);
        Some(format!(
            "IF DB_ID({}) IS NULL CREATE DATABASE {}\nGO\nUSE {}\nGO\n",
            text_literal(&name),
            quote(&name),
            quote(&name)
        ))
    }

    fn drop_database(&self, database: &str) -> String {
        format!("USE [master];\nDROP DATABASE {}", quote(database))
    }

    fn first_rows(&self, rows: u32) -> (String, String) {
        (format!("TOP ({rows}) "), String::new())
    }

    /// A lock of the program's own, in the current database. It goes with
    /// its connection.
    fn lock_probe(&self, key: u64) -> Option<(String, String)> {
        Some((
            format!(
                "EXEC sys.sp_getapplock @Resource = N'sondasql_{key}', @LockMode = 'Exclusive', \
                 @LockOwner = 'Session', @LockTimeout = 0"
            ),
            format!(
                "SELECT CASE APPLOCK_TEST(N'public', N'sondasql_{key}', 'Exclusive', 'Session') \
                 WHEN 1 THEN 0 ELSE 1 END"
            ),
        ))
    }

    fn dump_prologue(&self) -> String {
        "SET ANSI_NULLS, ANSI_PADDING, ANSI_WARNINGS, ARITHABORT, CONCAT_NULL_YIELDS_NULL, \
         QUOTED_IDENTIFIER, NOCOUNT ON\nSET NUMERIC_ROUNDABORT OFF\nGO\n"
            .into()
    }

    fn tables_use_functions(&self) -> bool {
        true
    }

    fn defer_in_dump(&self, create: &str) -> (String, Vec<String>) {
        crate::ddl::defer_in_dump(create)
    }

    fn routine_in_script(&self, create: &str) -> String {
        format!("{}\nGO\n", create.trim_end())
    }

    fn drop_in_dump(&self, database: &str, kind: ObjectKind, name: &str) -> String {
        let target = self.qualify(database, name);
        let word = match kind {
            ObjectKind::Table => return drop_table(&target),
            // An aggregate has a word of its own.
            ObjectKind::Function => {
                return format!(
                    "IF OBJECT_ID({}, N'AF') IS NOT NULL DROP AGGREGATE {target}\n\
                     ELSE DROP FUNCTION IF EXISTS {target}",
                    text_literal(&target)
                )
            }
            ObjectKind::View => "VIEW",
            ObjectKind::Procedure => "PROCEDURE",
            ObjectKind::Trigger => "TRIGGER",
            ObjectKind::Sequence => "SEQUENCE",
            _ => "TYPE",
        };
        format!("DROP {word} IF EXISTS {target}")
    }

    fn copy_table(
        &self,
        database: &str,
        table: &str,
        name: &str,
        data: bool,
        columns: &[String],
    ) -> Vec<String> {
        let list = sondasql_core::column_list(Some(columns), quote);
        vec![format!(
            "SELECT {list} INTO {} FROM {}{}",
            self.qualify(database, name),
            self.qualify(database, table),
            if data { "" } else { " WHERE 1 = 0" }
        )]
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
        let Some(design) = crate::design::parse(create) else {
            return self.copy_table(database, table, name, data, columns);
        };
        let identity = design
            .columns
            .iter()
            .any(|c| c.auto_increment && (columns.is_empty() || columns.contains(&c.name)));
        let copy = crate::design::renamed_copy(design, name);
        let mut out = crate::design::statements(&schema_of(database), None, &copy);
        if data {
            let list = sondasql_core::column_list(Some(columns), quote);
            let target = self.qualify(database, name);
            let into = if columns.is_empty() {
                String::new()
            } else {
                format!(" ({list})")
            };
            let insert = format!(
                "INSERT INTO {target}{into} SELECT {list} FROM {}",
                self.qualify(database, table)
            );
            out.push(if identity {
                format!(
                    "SET IDENTITY_INSERT {target} ON;\n{insert};\nSET IDENTITY_INSERT {target} OFF"
                )
            } else {
                insert
            });
        }
        out
    }

    fn rename_table(&self, database: &str, table: &str, name: &str) -> String {
        format!(
            "EXEC sys.sp_rename {}, {}, N'OBJECT'",
            text_literal(&self.qualify(database, table)),
            text_literal(name)
        )
    }

    fn maintenance_kinds(&self) -> &'static [MaintenanceKind] {
        &[
            MaintenanceKind::Analyze,
            MaintenanceKind::Check,
            MaintenanceKind::Optimize,
        ]
    }

    fn maintenance_options(&self, kind: MaintenanceKind) -> &'static [&'static str] {
        match kind {
            MaintenanceKind::Analyze => &["FULLSCAN"],
            MaintenanceKind::Check => &["PHYSICAL_ONLY"],
            MaintenanceKind::Optimize => &["REORGANIZE"],
            MaintenanceKind::Repair => &[],
        }
    }

    fn maintenance(&self, database: &str, tables: &[String], task: &Maintenance) -> Vec<String> {
        let option = task.option.as_deref();
        tables
            .iter()
            .filter_map(|table| {
                let target = self.qualify(database, table);
                Some(match task.kind {
                    MaintenanceKind::Analyze => format!(
                        "UPDATE STATISTICS {target}{}",
                        if option == Some("FULLSCAN") {
                            " WITH FULLSCAN"
                        } else {
                            ""
                        }
                    ),
                    MaintenanceKind::Check => format!(
                        "DBCC CHECKTABLE ({}){}",
                        text_literal(&target),
                        if option == Some("PHYSICAL_ONLY") {
                            " WITH PHYSICAL_ONLY"
                        } else {
                            ""
                        }
                    ),
                    MaintenanceKind::Optimize if option == Some("REORGANIZE") => {
                        format!("ALTER INDEX ALL ON {target} REORGANIZE")
                    }
                    // The rows, then the indexes beside them.
                    MaintenanceKind::Optimize => format!(
                        "ALTER TABLE {target} REBUILD;\nALTER INDEX ALL ON {target} REBUILD"
                    ),
                    MaintenanceKind::Repair => return None,
                })
            })
            .collect()
    }

    /// Without the types that have no text to search.
    fn search_columns(&self, database: &str) -> Option<String> {
        let (name, _) = namespace::split(database);
        let sys = if name.is_empty() {
            "sys".to_owned()
        } else {
            format!("{}.sys", quote(&name))
        };
        Some(format!(
            "SELECT t.name, c.name, y.name FROM {sys}.tables t \
             JOIN {sys}.schemas s ON s.schema_id = t.schema_id \
             JOIN {sys}.columns c ON c.object_id = t.object_id \
             JOIN {sys}.types y ON y.user_type_id = c.system_type_id \
             WHERE s.name = {} AND t.is_ms_shipped = 0 \
             AND y.name NOT IN (N'image', N'binary', N'varbinary', N'timestamp', N'geography', \
             N'geometry', N'hierarchyid') ORDER BY t.name, c.column_id",
            text_literal(&schema_of(database))
        ))
    }

    /// Regular expressions came with SQL Server 2025.
    fn search_regex(&self) -> bool {
        false
    }

    fn search_match(&self, column: &str, text: &str, matching: SearchMatch) -> String {
        let column = format!("CONVERT(nvarchar(max), {column})");
        match matching {
            SearchMatch::Exact => format!("{column} = {}", text_literal(text)),
            SearchMatch::Regex => format!("REGEXP_LIKE({column}, {}, 'i')", text_literal(text)),
            SearchMatch::Contains | SearchMatch::StartsWith => format!(
                "{column} LIKE {} ESCAPE N'!'",
                // `[` starts a set of characters here.
                text_literal(&like_pattern(text, matching).replace('[', "!["))
            ),
        }
    }

    /// Dates people write with a space are read by the language of the
    /// session, but not with a `T`.
    fn typed_value(&self, type_name: &str, text: String) -> Value {
        let base = type_name
            .split('(')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match base.as_str() {
            "datetime" | "smalldatetime" if starts_with_iso_date(&text) => {
                Value::DateTime(text.trim().to_owned())
            }
            "binary" | "varbinary" | "image" => sondasql_core::edit::typed_bytes(true, text),
            _ => Value::Text(text),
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
        crate::objects::statements(&schema_of(database), original, design)
    }

    fn new_object(&self, kind: ObjectKind, table: &str) -> ObjectDesign {
        crate::objects::new_object(kind, table)
    }

    fn users(&self) -> Option<&'static dyn sondasql_core::users::UserDialect> {
        Some(&crate::users::SqlServerUsers)
    }

    fn process_list(&self) -> Option<&'static str> {
        Some(
            "SELECT s.session_id AS [Id], s.login_name AS [User], s.host_name AS [Host], \
             DB_NAME(s.database_id) AS [db], \
             CASE WHEN r.session_id IS NULL THEN 'Sleep' ELSE r.command END AS [Command], \
             DATEDIFF(SECOND, COALESCE(r.start_time, s.last_request_end_time, s.login_time), GETDATE()) AS [Time], \
             COALESCE(r.wait_type, r.status, s.status) AS [State], t.text AS [Info] \
             FROM sys.dm_exec_sessions s \
             LEFT JOIN sys.dm_exec_requests r ON r.session_id = s.session_id \
             OUTER APPLY sys.dm_exec_sql_text(r.sql_handle) t \
             WHERE s.is_user_process = 1 ORDER BY s.session_id",
        )
    }

    /// A statement of another connection only stops with the connection.
    fn kill(&self, id: u64, query_only: bool) -> Option<String> {
        (!query_only).then(|| format!("KILL {id}"))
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
        crate::design::statements(&schema_of(database), original, design)
    }

    fn table_problems(
        &self,
        original: &TableDesign,
        design: &TableDesign,
    ) -> Vec<sondasql_core::design::DesignProblem> {
        crate::design::problems(original, design)
    }

    fn collation_list(&self) -> Option<&'static str> {
        Some("SELECT name AS [collation], '' AS [charset] FROM sys.fn_helpcollations()")
    }

    fn counter_name(&self) -> &'static str {
        "IDENTITY"
    }

    /// Full-text indexes need a catalog and have a statement of their own.
    fn index_kinds(&self) -> &'static [sondasql_core::design::IndexKind] {
        use sondasql_core::design::IndexKind;
        &[
            IndexKind::Primary,
            IndexKind::Unique,
            IndexKind::Index,
            IndexKind::Spatial,
        ]
    }

    fn foreign_key_actions(&self) -> &'static [&'static str] {
        &["NO ACTION", "CASCADE", "SET NULL", "SET DEFAULT"]
    }

    fn moves_columns(&self) -> bool {
        false
    }

    fn data_types(&self) -> &'static [&'static str] {
        TYPES
    }

    fn types_for(&self, kinds: &[ColumnKind]) -> Vec<(String, String)> {
        let types = kinds.iter().map(|kind| match *kind {
            ColumnKind::Integer { big: false } => ("int", String::new()),
            ColumnKind::Integer { big: true } => ("bigint", String::new()),
            ColumnKind::Decimal { whole, places } => {
                ("decimal", format!("{},{places}", whole + places))
            }
            ColumnKind::Float => ("float", String::new()),
            ColumnKind::Date => ("date", String::new()),
            ColumnKind::DateTime { .. } => ("datetime2", String::new()),
            ColumnKind::Time { .. } => ("time", String::new()),
            ColumnKind::Text { chars } => match roomy(chars) {
                size if size > 4000 => ("nvarchar", "max".to_owned()),
                size => ("nvarchar", size.to_string()),
            },
        });
        types
            .map(|(name, length)| (name.to_owned(), length))
            .collect()
    }

    fn server_variables(&self) -> Option<(&'static str, &'static str)> {
        Some((
            "SELECT name, CONVERT(nvarchar(4000), value_in_use) FROM sys.configurations ORDER BY name",
            "SELECT RTRIM(SUBSTRING(object_name, CHARINDEX(':', object_name) + 1, 128)) + N' / ' \
             + RTRIM(counter_name) + CASE WHEN instance_name = N'' THEN N'' \
             ELSE N' / ' + RTRIM(instance_name) END, CONVERT(nvarchar(50), cntr_value) \
             FROM sys.dm_os_performance_counters ORDER BY 1",
        ))
    }
}

/// `2026-12-31 …`
fn starts_with_iso_date(text: &str) -> bool {
    let bytes = text.trim().as_bytes();
    bytes.len() >= 10
        && bytes[..10].iter().enumerate().all(|(k, b)| {
            if k == 4 || k == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sondasql_core::SortOrder;

    #[test]
    fn names_are_quoted() {
        assert_eq!(quote("a]b"), "[a]]b]");
        assert_eq!(quote("a[b\"c'd"), "[a[b\"c'd]");
        assert_eq!(SqlServerDialect.qualify("shop.sales", "t"), "[sales].[t]");
        assert_eq!(SqlServerDialect.qualify("shop", "t"), "[dbo].[t]");
        assert_eq!(full_name("a]", "b", "c"), "[a]]].[b].[c]");
    }

    #[test]
    fn values_as_literals() {
        for (value, expected) in [
            (Value::Null, "NULL"),
            (Value::Int(-5), "-5"),
            (Value::Float(1.5), "1.5e0"),
            (
                Value::Decimal("-12345678901234567890.1200".into()),
                "-12345678901234567890.1200",
            ),
            (Value::Decimal("1); DROP".into()), "N'1); DROP'"),
            (Value::Text("zażółć'; --".into()), "N'zażółć''; --'"),
            (Value::Text("a\\b".into()), "N'a\\b'"),
            (Value::Bytes(vec![0, 255]), "0x00FF"),
            (Value::Bytes(vec![]), "0x"),
            (
                Value::DateTime("2026-12-31 10:20:30.123".into()),
                "N'2026-12-31T10:20:30.123'",
            ),
            (
                Value::DateTime("2026-12-31 10:20:30 +02:00".into()),
                "N'2026-12-31T10:20:30+02:00'",
            ),
            (Value::Date("2026-12-31".into()), "N'2026-12-31'"),
        ] {
            assert_eq!(literal(&value), expected);
        }
        // A backslash before a line break would be lost with it.
        assert_eq!(
            text_literal("a\\\nb\\\r\nc"),
            "(CAST(N'' AS nvarchar(max)) + N'a\\' + N'\nb\\' + N'\r\nc')"
        );
    }

    #[test]
    fn values_of_a_variant_keep_their_type() {
        let marked = |name: &str, value: &str| {
            literal(&Value::Text(format!("{VARIANT_MARK}{name}\0{value}")))
        };
        assert_eq!(
            marked("decimal(10,2)", "1.50"),
            "CAST(CAST(N'1.50' AS decimal(10,2)) AS sql_variant)"
        );
        assert!(marked("int) ; DROP", "1").starts_with("N'"));
    }

    fn page(filter: Option<&str>, order: Option<(&str, bool)>, key: &[&str]) -> PageQuery {
        PageQuery {
            database: "shop.dbo".into(),
            table: "t".into(),
            filter: filter.map(str::to_owned),
            order: order.map(|(column, descending)| SortOrder {
                column: column.into(),
                descending,
            }),
            key: key.iter().map(|k| (*k).to_owned()).collect(),
            dump: None,
            offset: 20,
            limit: 10,
        }
    }

    #[test]
    fn pages_always_have_an_order() {
        let end = "\nOFFSET 20 ROWS FETCH NEXT 11 ROWS ONLY";
        assert_eq!(
            page_sql(&page(None, None, &[]), None),
            format!("SELECT * FROM [shop].[dbo].[t]\nORDER BY (SELECT NULL){end}")
        );
        assert_eq!(
            page_sql(&page(None, None, &[]), Some("%%physloc%%".into())),
            format!("SELECT * FROM [shop].[dbo].[t]\nORDER BY %%physloc%%{end}")
        );
        let keyed = page_sql(&page(Some("a = 1 -- x"), Some(("b", true)), &["id"]), None);
        assert!(keyed.contains("\nWHERE (\na = 1 -- x\n)"), "{keyed}");
        assert!(keyed.contains("ORDER BY [b] DESC, [id] DESC"), "{keyed}");
        let twice = page_sql(
            &page(None, Some(("b", false)), &[]),
            Some("[b], [c] DESC, %%physloc%%".into()),
        );
        assert!(
            twice.contains("ORDER BY [b] ASC, [c] DESC, %%physloc%%"),
            "{twice}"
        );
    }

    #[test]
    fn words_of_other_databases() {
        for (sql, expected) in [
            ("BEGIN", Some("BEGIN TRANSACTION")),
            ("SAVEPOINT x", Some("SAVE TRANSACTION x")),
            ("RELEASE SAVEPOINT x", None),
            ("ROLLBACK TO SAVEPOINT x", Some("ROLLBACK TRANSACTION x")),
            (
                "BEGIN TRY SELECT 1 END TRY",
                Some("BEGIN TRY SELECT 1 END TRY"),
            ),
            ("COMMIT", Some("COMMIT")),
        ] {
            assert_eq!(transact(sql).as_deref(), expected, "{sql}");
        }
        assert_eq!(explained("explain SELECT 1"), Some("SELECT 1"));
        assert_eq!(explained("SELECT 1"), None);
    }

    #[test]
    fn the_table_of_a_query() {
        for (sql, expected) in [
            ("SELECT a FROM [db].[s].[t] x", Some("[db].[s].[t]")),
            (
                "SELECT (SELECT 1 FROM b) FROM db..t WHERE a = 1",
                Some("db..t"),
            ),
            ("SELECT * FROM #temp", None),
            ("SELECT * FROM (SELECT 1 a) x", None),
            ("SELECT 1", None),
        ] {
            assert_eq!(selected_table(sql).as_deref(), expected, "{sql}");
        }
    }

    #[test]
    fn searching_escapes_sets() {
        assert_eq!(
            SqlServerDialect.search_match("[a]", "50%[x]", SearchMatch::Contains),
            "CONVERT(nvarchar(max), [a]) LIKE N'%50!%![x]%' ESCAPE N'!'"
        );
    }
}
