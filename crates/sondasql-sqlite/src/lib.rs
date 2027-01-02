//! SQLite driver for SondaSQL, built on `rusqlite` with SQLite compiled
//! in. A session's host is the path of the database file; attached
//! databases show next to `main`.

mod design;
mod objects;
mod sql;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rusqlite::types::ValueRef;
use rusqlite::{functions::FunctionFlags, OpenFlags};
use sondasql_core::{
    BoxFuture, Column, ColumnInfo, ColumnSource, ConnectParams, Connection, DbObject, Driver,
    DriverKind, Error, ForeignKeyInfo, IndexInfo, ObjectKind, Page, PageQuery, Product,
    QueryOutcome, ResultSet, ServerInfo, Value,
};

pub use sql::SqliteDialect;

/// How long a statement waits for a lock another program holds.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// The SQLite driver.
#[derive(Debug, Default, Clone, Copy)]
pub struct SqliteDriver;

/// Interrupt handles of the open connections, by their id, so a cancel
/// from another task can stop a running statement.
fn interrupts() -> &'static Mutex<HashMap<u64, rusqlite::InterruptHandle>> {
    static HANDLES: OnceLock<Mutex<HashMap<u64, rusqlite::InterruptHandle>>> = OnceLock::new();
    HANDLES.get_or_init(Mutex::default)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Driver for SqliteDriver {
    fn id(&self) -> &'static str {
        "sqlite"
    }

    fn name(&self) -> &'static str {
        "SQLite"
    }

    fn default_port(&self) -> u16 {
        0
    }

    fn kind(&self) -> DriverKind {
        DriverKind::File
    }

    fn object_kinds(&self) -> &'static [ObjectKind] {
        &[ObjectKind::Table, ObjectKind::View, ObjectKind::Trigger]
    }

    fn creates_databases(&self) -> bool {
        false
    }

    fn dialect(&self) -> &'static dyn sondasql_core::edit::Dialect {
        &sql::SqliteDialect
    }

    fn connect<'a>(
        &'a self,
        params: &'a ConnectParams,
    ) -> BoxFuture<'a, Result<Box<dyn Connection>, Error>> {
        let params = params.clone();
        Box::pin(async move {
            let connection = blocking(move || open(&params)).await?;
            Ok(Box::new(connection) as Box<dyn Connection>)
        })
    }

    fn cancel<'a>(
        &'a self,
        _params: &'a ConnectParams,
        connection_id: u64,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            if let Some(handle) = lock(interrupts()).get(&connection_id) {
                handle.interrupt();
            }
            Ok(())
        })
    }
}

/// Runs blocking SQLite work off the async threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| Error::Other(e.to_string()))?
}

pub(crate) fn map_error(error: rusqlite::Error) -> Error {
    match error {
        rusqlite::Error::SqliteFailure(failure, message) => Error::Server {
            code: u32::try_from(failure.extended_code.get()).unwrap_or(u32::MAX),
            message: message.unwrap_or_else(|| failure.to_string()),
        },
        other => Error::Other(other.to_string()),
    }
}

/// Opens the file of `params.host`, made if it does not exist; read-only
/// sessions open it read-only.
fn open(params: &ConnectParams) -> Result<SqliteConnection, Error> {
    let path = params.host.trim();
    if path.is_empty() {
        return Err(Error::Other("no database file is given".into()));
    }
    let flags = if params.read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_URI
    } | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = rusqlite::Connection::open_with_flags(path, flags).map_err(|e| Error::Connect {
        address: path.to_owned(),
        message: e.to_string(),
    })?;
    conn.busy_timeout(BUSY_TIMEOUT).map_err(map_error)?;
    // Foreign keys are checked, as a server database does.
    conn.execute_batch("PRAGMA foreign_keys = ON")
        .map_err(map_error)?;
    if params.read_only {
        conn.execute_batch("PRAGMA query_only = ON")
            .map_err(map_error)?;
    }
    register_regexp(&conn)?;
    let version: String = conn
        .query_row("SELECT sqlite_version()", [], |row| row.get(0))
        .map_err(map_error)?;
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    lock(interrupts()).insert(id, conn.get_interrupt_handle());
    Ok(SqliteConnection {
        conn: Arc::new(Mutex::new(conn)),
        id,
        transaction: None,
        transactions: 0,
        info: ServerInfo {
            product: Product::Sqlite,
            version_string: format!("SQLite {version}"),
            version,
            tls: false,
        },
    })
}

/// `x REGEXP y`, which SQLite leaves to the application.
fn register_regexp(conn: &rusqlite::Connection) -> Result<(), Error> {
    conn.create_scalar_function(
        "regexp",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let pattern: String = ctx.get(0)?;
            // Numbers match as their text.
            let text = match ctx.get_raw(1) {
                ValueRef::Null => None,
                ValueRef::Integer(v) => Some(v.to_string()),
                ValueRef::Real(v) => Some(v.to_string()),
                ValueRef::Text(t) | ValueRef::Blob(t) => {
                    Some(String::from_utf8_lossy(t).into_owned())
                }
            };
            let regex = regex_lite::Regex::new(&pattern)
                .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
            Ok(text.is_some_and(|t| regex.is_match(&t)))
        },
    )
    .map_err(map_error)
}

/// A value as SondaSQL shows it.
fn value(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(v) => Value::Int(v),
        ValueRef::Real(v) => Value::Float(v),
        ValueRef::Text(bytes) => match std::str::from_utf8(bytes) {
            Ok(text) => Value::Text(text.to_owned()),
            Err(_) => Value::Bytes(bytes.to_vec()),
        },
        ValueRef::Blob(bytes) => Value::Bytes(bytes.to_vec()),
    }
}

/// A database name as `PRAGMA` and `sqlite_schema` want it.
pub(crate) fn schema(database: &str) -> String {
    sql::quote_ident(if database.is_empty() {
        "main"
    } else {
        database
    })
}

/// The columns of the result of `statement`.
fn columns(statement: &rusqlite::Statement<'_>) -> Vec<Column> {
    let sources = statement.columns_with_metadata().map(|c| {
        Some(ColumnSource {
            database: c.database_name()?.to_owned(),
            table: c.table_name()?.to_owned(),
            column: c.origin_name()?.to_owned(),
        })
    });
    statement
        .columns()
        .zip(sources)
        .map(|(c, source)| Column {
            name: c.name().to_owned(),
            type_name: c.decl_type().unwrap_or_default().to_ascii_uppercase(),
            source,
            read_only: false,
        })
        .collect()
}

/// Reads every row of `table` and sends them, `chunk` at a time, until
/// nobody takes them.
fn read_table(
    conn: &rusqlite::Connection,
    sql: &str,
    chunk: usize,
    parts: &tokio::sync::mpsc::Sender<ResultSet>,
) -> Result<(), rusqlite::Error> {
    let mut statement = conn.prepare(sql)?;
    let columns = columns(&statement);
    let width = columns.len();
    let part = |rows| ResultSet {
        columns: columns.clone(),
        rows,
    };
    let mut rows = Vec::with_capacity(chunk);
    let mut cursor = statement.query([])?;
    while let Some(row) = cursor.next()? {
        let mut values = Vec::with_capacity(width);
        for k in 0..width {
            values.push(value(row.get_ref(k)?));
        }
        rows.push(values);
        if rows.len() == chunk
            && parts
                .blocking_send(part(std::mem::take(&mut rows)))
                .is_err()
        {
            return Ok(());
        }
    }
    // Also without rows, for the names of the columns.
    let _ = parts.blocking_send(part(rows));
    Ok(())
}

/// Runs one statement on a locked connection.
fn run(
    conn: &rusqlite::Connection,
    sql: &str,
    max_rows: usize,
) -> Result<Vec<QueryOutcome>, rusqlite::Error> {
    // Several statements in one piece, such as the script that rebuilds a
    // table: all of them or none. (Preparing them would compile the later
    // ones before the earlier ones ran.)
    if sondasql_core::sql::split::split_with(sql, sondasql_core::sql::SqlSyntax::Sqlite).len() > 1 {
        return run_batch(conn, sql);
    }
    let mut statement = conn.prepare(sql)?;
    let columns = columns(&statement);
    if columns.is_empty() {
        let before = conn.total_changes();
        statement.raw_execute()?;
        let rows = conn.total_changes().saturating_sub(before);
        let inserts = sql
            .split_whitespace()
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("INSERT") || w.eq_ignore_ascii_case("REPLACE"));
        let last_insert_id = (inserts && rows > 0)
            .then(|| u64::try_from(conn.last_insert_rowid()).ok())
            .flatten();
        return Ok(vec![QueryOutcome::Affected {
            rows,
            last_insert_id,
            warnings: 0,
        }]);
    }
    let width = columns.len();
    let mut rows = Vec::new();
    let mut total = 0u64;
    let stop_at = sondasql_core::sql::run::stop_reading_at(
        sql,
        max_rows,
        sondasql_core::sql::SqlSyntax::Sqlite,
    );
    let mut stopped = false;
    let mut cursor = statement.raw_query();
    while let Some(row) = cursor.next()? {
        total += 1;
        if stop_at.is_some_and(|at| total > at) {
            stopped = true;
            break;
        }
        if rows.len() < max_rows {
            let mut values = Vec::with_capacity(width);
            for k in 0..width {
                values.push(value(row.get_ref(k)?));
            }
            rows.push(values);
        }
    }
    Ok(vec![QueryOutcome::Rows {
        rows: ResultSet { columns, rows },
        truncated: total > max_rows as u64,
        total,
        stopped,
    }])
}

/// A script of several statements: it runs whole or is rolled back.
fn run_batch(conn: &rusqlite::Connection, sql: &str) -> Result<Vec<QueryOutcome>, rusqlite::Error> {
    let before = conn.total_changes();
    // A transaction open before the script is the user's, not the script's.
    let own = conn.is_autocommit();
    if let Err(error) = conn.execute_batch(sql) {
        if own && !conn.is_autocommit() {
            let _ = conn.execute_batch("ROLLBACK");
        }
        // A script that switched foreign keys off for its work switches
        // them on again.
        let _ = conn.execute_batch("PRAGMA foreign_keys = ON");
        return Err(error);
    }
    Ok(vec![QueryOutcome::Affected {
        rows: conn.total_changes().saturating_sub(before),
        last_insert_id: None,
        warnings: 0,
    }])
}

struct SqliteConnection {
    conn: Arc<Mutex<rusqlite::Connection>>,
    id: u64,
    /// The open transaction, see [`Connection::transaction`].
    transaction: Option<u64>,
    /// Transactions started so far.
    transactions: u64,
    info: ServerInfo,
}

impl Drop for SqliteConnection {
    fn drop(&mut self) {
        lock(interrupts()).remove(&self.id);
    }
}

impl SqliteConnection {
    /// Runs `work` with the connection on a blocking thread.
    fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&rusqlite::Connection) -> Result<T, rusqlite::Error> + Send + 'static,
    ) -> BoxFuture<'static, Result<T, Error>> {
        let conn = self.conn.clone();
        Box::pin(blocking(move || work(&lock(&conn)).map_err(map_error)))
    }
}

/// Text rows of a query with parameters.
fn strings(
    conn: &rusqlite::Connection,
    sql: &str,
    params: &[&dyn rusqlite::ToSql],
    width: usize,
) -> Result<Vec<Vec<Option<String>>>, rusqlite::Error> {
    let mut statement = conn.prepare(sql)?;
    let mut rows = statement.query(params)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let mut values = Vec::with_capacity(width);
        for k in 0..width {
            values.push(match row.get_ref(k)? {
                ValueRef::Null => None,
                ValueRef::Integer(v) => Some(v.to_string()),
                ValueRef::Real(v) => Some(v.to_string()),
                ValueRef::Text(t) | ValueRef::Blob(t) => {
                    Some(String::from_utf8_lossy(t).into_owned())
                }
            });
        }
        out.push(values);
    }
    Ok(out)
}

/// Columns of a table as `pragma_table_xinfo` lists them: name, type,
/// not null, default, primary key position, hidden.
fn table_info(
    conn: &rusqlite::Connection,
    database: &str,
    table: &str,
) -> Result<Vec<Vec<Option<String>>>, rusqlite::Error> {
    strings(
        conn,
        "SELECT name, type, \"notnull\", dflt_value, pk, hidden FROM pragma_table_xinfo(?1, ?2) ORDER BY cid",
        &[&table, &database_or_main(database)],
        6,
    )
}

fn database_or_main(database: &str) -> String {
    if database.is_empty() {
        "main".into()
    } else {
        database.to_owned()
    }
}

/// The foreign keys of `table`, by their place in its `CREATE` statement.
fn foreign_keys(
    conn: &rusqlite::Connection,
    database: &str,
    table: &str,
) -> rusqlite::Result<Vec<ForeignKeyInfo>> {
    let (database, table) = (database.to_owned(), table.to_owned());
    let rows = strings(
        conn,
        "SELECT id, \"table\", \"from\", \"to\", on_update, on_delete \
         FROM pragma_foreign_key_list(?1, ?2) ORDER BY id, seq",
        &[&table, &database],
        6,
    )?;
    let create = object_sql(conn, &database, &table)?.unwrap_or_default();
    let names = design::foreign_key_names(&create);
    let mut keys: Vec<(String, ForeignKeyInfo)> = Vec::new();
    for r in rows {
        let id = r[0].clone().unwrap_or_default();
        let referenced = r[1].clone().unwrap_or_default();
        let from = r[2].clone().unwrap_or_default();
        let to = r[3].clone();
        if keys.last().is_none_or(|(last, _)| *last != id) {
            let number: usize = id.parse().unwrap_or(0);
            // SQLite lists the keys from the last one written.
            let name = names
                .len()
                .checked_sub(number + 1)
                .and_then(|k| names.get(k).cloned())
                .flatten()
                .unwrap_or_else(|| format!("fk_{}_{}", table, number + 1));
            keys.push((
                id.clone(),
                ForeignKeyInfo {
                    name,
                    columns: Vec::new(),
                    referenced_database: database.clone(),
                    referenced_table: referenced.clone(),
                    referenced_columns: Vec::new(),
                    on_update: r[4].clone().unwrap_or_default(),
                    on_delete: r[5].clone().unwrap_or_default(),
                },
            ));
        }
        let key = &mut keys.last_mut().expect("pushed").1;
        key.columns.push(from);
        let to = match to {
            Some(to) => to,
            // A key on the primary key of the other table.
            None => primary_columns(&table_info(conn, &database, &referenced)?)
                .get(key.columns.len() - 1)
                .cloned()
                .unwrap_or_default(),
        };
        key.referenced_columns.push(to);
    }
    Ok(keys.into_iter().map(|(_, key)| key).collect())
}

/// The `CREATE` statement of an object as SQLite keeps it.
fn object_sql(
    conn: &rusqlite::Connection,
    database: &str,
    name: &str,
) -> Result<Option<String>, rusqlite::Error> {
    let rows = strings(
        conn,
        &format!(
            "SELECT sql FROM {}.sqlite_schema WHERE name = ?1",
            schema(database)
        ),
        &[&name],
        1,
    )?;
    Ok(rows.into_iter().next().and_then(|mut r| r.remove(0)))
}

fn primary_columns(rows: &[Vec<Option<String>>]) -> Vec<String> {
    let mut keyed: Vec<(i64, String)> = rows
        .iter()
        .filter_map(|r| {
            let position: i64 = r[4].as_deref()?.parse().ok()?;
            (position > 0).then(|| (position, r[0].clone().unwrap_or_default()))
        })
        .collect();
    keyed.sort();
    keyed.into_iter().map(|(_, name)| name).collect()
}

impl Connection for SqliteConnection {
    fn server_info(&self) -> &ServerInfo {
        &self.info
    }

    fn list_databases(&mut self) -> BoxFuture<'_, Result<Vec<String>, Error>> {
        self.with(|conn| {
            let rows = strings(
                conn,
                "SELECT name FROM pragma_database_list ORDER BY seq",
                &[],
                1,
            )?;
            Ok(rows
                .into_iter()
                .filter_map(|mut r| r.remove(0))
                .filter(|name| name != "temp")
                .collect())
        })
    }

    fn list_objects<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<Vec<DbObject>, Error>> {
        let sql = format!(
            "SELECT name, type FROM {}.sqlite_schema \
             WHERE type IN ('table', 'view', 'trigger') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
             ORDER BY CASE type WHEN 'trigger' THEN 1 ELSE 0 END, lower(name)",
            schema(database)
        );
        self.with(move |conn| {
            let rows = strings(conn, &sql, &[], 2)?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    let kind = match r[1].as_deref()? {
                        "table" => ObjectKind::Table,
                        "view" => ObjectKind::View,
                        _ => ObjectKind::Trigger,
                    };
                    Some(DbObject {
                        name: r[0].clone()?,
                        kind,
                        ..DbObject::default()
                    })
                })
                .collect())
        })
    }

    fn select_page<'a>(&'a mut self, query: &'a PageQuery) -> BoxFuture<'a, Result<Page, Error>> {
        let sql = sql::page_sql(query);
        let limit = usize::try_from(query.limit).unwrap_or(usize::MAX);
        self.with(move |conn| {
            let outcome = run(conn, &sql, limit.saturating_add(1))?;
            let Some(QueryOutcome::Rows { mut rows, .. }) = outcome.into_iter().next() else {
                return Ok(Page {
                    rows: ResultSet::default(),
                    has_more: false,
                });
            };
            let has_more = rows.rows.len() > limit;
            rows.rows.truncate(limit);
            Ok(Page { rows, has_more })
        })
    }

    fn connection_id(&self) -> u64 {
        self.id
    }

    fn transaction(&self) -> Option<u64> {
        self.transaction
    }

    fn begin_import(&mut self) -> BoxFuture<'_, Result<bool, Error>> {
        Box::pin(async { Ok(true) })
    }

    fn read_table<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
        dump: Option<&'a [String]>,
        chunk: usize,
        take: &'a mut (dyn FnMut(ResultSet) -> bool + Send),
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async move {
            use sondasql_core::edit::Dialect;
            let sql = format!(
                "SELECT {} FROM {}",
                sondasql_core::column_list(dump, sql::quote_ident),
                sql::SqliteDialect.qualify(database, table)
            );
            let (send, mut parts) = tokio::sync::mpsc::channel(2);
            let reading = tokio::spawn(self.with(move |conn| read_table(conn, &sql, chunk, &send)));
            while let Some(part) = parts.recv().await {
                if !take(part) {
                    break;
                }
            }
            drop(parts);
            reading.await.map_err(|e| Error::Other(e.to_string()))??;
            Ok(true)
        })
    }

    fn begin_snapshot<'a>(&'a mut self, _: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        // The first read fixes what the transaction sees.
        self.with(|conn| conn.execute_batch("BEGIN"))
    }

    fn end_snapshot<'a>(&'a mut self, _: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        self.with(|conn| conn.execute_batch("COMMIT"))
    }

    fn use_database<'a>(&'a mut self, database: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        // Names without a database find `main` first, then the attached
        // ones; there is nothing to switch.
        let database = database.to_owned();
        self.with(move |conn| {
            let known = strings(
                conn,
                "SELECT name FROM pragma_database_list WHERE name = ?1",
                &[&database],
                1,
            )?;
            if known.is_empty() {
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(1),
                    Some(format!("unknown database {database}")),
                ));
            }
            Ok(())
        })
    }

    fn execute<'a>(
        &'a mut self,
        sql: &'a str,
        max_rows: usize,
    ) -> BoxFuture<'a, Result<Vec<QueryOutcome>, Error>> {
        let sql = sql.to_owned();
        let conn = self.conn.clone();
        Box::pin(async move {
            let (result, open) = blocking(move || {
                let conn = lock(&conn);
                let result = run(&conn, &sql, max_rows).map_err(map_error);
                Ok((result, !conn.is_autocommit()))
            })
            .await?;
            // SQLite knows whether a transaction is open.
            self.transaction = match (open, self.transaction) {
                (false, _) => None,
                (true, Some(number)) => Some(number),
                (true, None) => {
                    self.transactions += 1;
                    Some(self.transactions)
                }
            };
            result
        })
    }

    fn database_columns<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<Vec<(String, String)>, Error>> {
        let sql = format!(
            "SELECT m.name, p.name FROM {}.sqlite_schema m JOIN pragma_table_info(m.name, ?1) p \
             WHERE m.type IN ('table', 'view') ORDER BY m.name, p.cid",
            schema(database)
        );
        let database = database_or_main(database);
        self.with(move |conn| {
            let rows = strings(conn, &sql, &[&database], 2)?;
            Ok(rows
                .into_iter()
                .filter_map(|r| Some((r[0].clone()?, r[1].clone()?)))
                .collect())
        })
    }

    fn table_columns<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ColumnInfo>, Error>> {
        let (database, table) = (database.to_owned(), table.to_owned());
        self.with(move |conn| {
            let rows = table_info(conn, &database, &table)?;
            let create = object_sql(conn, &database, &table)?.unwrap_or_default();
            let autoincrement = create.to_ascii_uppercase().contains("AUTOINCREMENT");
            Ok(rows
                .into_iter()
                // Those a virtual table hides, as `SELECT *` does too.
                .filter(|r| r[5].as_deref() != Some("1"))
                .map(|r| {
                    let primary = r[4].as_deref().is_some_and(|p| p != "0");
                    let hidden = r[5].as_deref().unwrap_or("0");
                    let mut extra = Vec::new();
                    if primary && autoincrement {
                        extra.push("AUTOINCREMENT");
                    }
                    match hidden {
                        "2" => extra.push("GENERATED VIRTUAL"),
                        "3" => extra.push("GENERATED STORED"),
                        _ => {}
                    }
                    ColumnInfo {
                        name: r[0].clone().unwrap_or_default(),
                        data_type: r[1].clone().unwrap_or_default(),
                        nullable: r[2].as_deref() != Some("1"),
                        default: r[3].clone(),
                        extra: extra.join(" "),
                        collation: None,
                        comment: String::new(),
                    }
                })
                .collect())
        })
    }

    fn table_indexes<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<IndexInfo>, Error>> {
        let (database, table) = (database_or_main(database), table.to_owned());
        self.with(move |conn| {
            let mut indexes = Vec::new();
            let primary = primary_columns(&table_info(conn, &database, &table)?);
            if !primary.is_empty() {
                indexes.push(IndexInfo {
                    name: "PRIMARY".into(),
                    primary: true,
                    unique: true,
                    method: String::new(),
                    columns: primary,
                });
            }
            let list = strings(
                conn,
                "SELECT name, \"unique\", origin, partial FROM pragma_index_list(?1, ?2) ORDER BY name",
                &[&table, &database],
                4,
            )?;
            for index in list {
                let name = index[0].clone().unwrap_or_default();
                if index[2].as_deref() == Some("pk") {
                    continue;
                }
                let columns = strings(
                    conn,
                    "SELECT name, \"desc\" FROM pragma_index_xinfo(?1, ?2) WHERE key = 1 ORDER BY seqno",
                    &[&name, &database],
                    2,
                )?
                .into_iter()
                .map(|c| {
                    let column = c[0].clone().unwrap_or_else(|| "(expression)".into());
                    if c[1].as_deref() == Some("1") {
                        format!("{column} DESC")
                    } else {
                        column
                    }
                })
                .collect();
                indexes.push(IndexInfo {
                    unique: index[1].as_deref() == Some("1"),
                    method: if index[3].as_deref() == Some("1") {
                        "PARTIAL".into()
                    } else {
                        String::new()
                    },
                    primary: false,
                    name,
                    columns,
                });
            }
            Ok(indexes)
        })
    }

    fn table_triggers<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, Error>> {
        let (database, table) = (database_or_main(database), table.to_owned());
        self.with(move |conn| {
            let rows = strings(
                conn,
                &format!(
                    "SELECT sql FROM {}.sqlite_schema WHERE type = 'trigger' AND tbl_name = ?1 \
                     AND sql IS NOT NULL ORDER BY name",
                    schema(&database)
                ),
                &[&table],
                1,
            )?;
            Ok(rows.into_iter().filter_map(|mut r| r.remove(0)).collect())
        })
    }

    fn table_foreign_keys<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ForeignKeyInfo>, Error>> {
        let (database, table) = (database_or_main(database), table.to_owned());
        self.with(move |conn| foreign_keys(conn, &database, &table))
    }

    fn table_references<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ForeignKeyInfo>, Error>> {
        let (database, table) = (database_or_main(database), table.to_owned());
        self.with(move |conn| {
            let schema = format!("{}.sqlite_master", sql::quote_ident(&database));
            let others = strings(
                conn,
                &format!("SELECT name FROM {schema} WHERE type = 'table' ORDER BY name"),
                &[],
                1,
            )?;
            let mut references = Vec::new();
            for other in others.into_iter().filter_map(|r| r[0].clone()) {
                for key in foreign_keys(conn, &database, &other)? {
                    if key.referenced_table.eq_ignore_ascii_case(&table) {
                        references.push(ForeignKeyInfo {
                            referenced_table: other.clone(),
                            ..key
                        });
                    }
                }
            }
            Ok(references)
        })
    }

    fn create_statement<'a>(
        &'a mut self,
        database: &'a str,
        name: &'a str,
        kind: ObjectKind,
    ) -> BoxFuture<'a, Result<String, Error>> {
        let (database, name) = (database_or_main(database), name.to_owned());
        self.with(move |conn| {
            let sql = object_sql(conn, &database, &name)?.ok_or_else(|| {
                rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(1),
                    Some(format!("no object {name} in {database}")),
                )
            })?;
            if kind != ObjectKind::Table {
                return Ok(sql);
            }
            // A table's indexes are objects of their own in SQLite; they go
            // with it, as in the other databases.
            let indexes = strings(
                conn,
                &format!(
                    "SELECT sql FROM {}.sqlite_schema WHERE type = 'index' AND tbl_name = ?1 \
                     AND sql IS NOT NULL ORDER BY name",
                    schema(&database)
                ),
                &[&name],
                1,
            )?;
            let mut out = sql;
            for index in indexes.into_iter().filter_map(|mut r| r.remove(0)) {
                out.push_str(";\n");
                out.push_str(&index);
            }
            Ok(out)
        })
    }

    fn dump_extras<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<sondasql_core::DumpExtras, Error>> {
        let database = database_or_main(database);
        self.with(move |conn| {
            // What a virtual table keeps its data in, it makes itself.
            let skip = strings(
                conn,
                "SELECT name FROM pragma_table_list WHERE schema = ?1 AND type = 'shadow'",
                &[&database],
                1,
            )?;
            let counts = format!("{}.sqlite_sequence", schema(&database));
            // The table is only there once a table counts its rows.
            let at_end = strings(conn, &format!("SELECT name, seq FROM {counts}"), &[], 2)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|mut r| Some((r.remove(0)?, r.remove(0)?)))
                .flat_map(|(table, count)| {
                    let name = sql::literal(&Value::Text(table.clone()));
                    let count = sql::literal(&Value::Text(count));
                    [
                        format!("DELETE FROM sqlite_sequence WHERE name = {name}"),
                        format!("INSERT INTO sqlite_sequence (name, seq) VALUES ({name}, CAST({count} AS INTEGER))"),
                    ]
                    .map(|sql| (vec![table.clone()], sql))
                })
                .collect();
            Ok(sondasql_core::DumpExtras {
                skip: skip.into_iter().filter_map(|mut r| r.remove(0)).collect(),
                at_end,
                ..Default::default()
            })
        })
    }

    fn close(self: Box<Self>) -> BoxFuture<'static, Result<(), Error>> {
        Box::pin(async move {
            drop(self);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
