//! Microsoft SQL Server driver for SondaSQL. The messages of its protocol
//! come from `tds-protocol`, the connection and TLS (through rustls) are
//! made here. The tree shows databases, their schemas and the objects in
//! them; a schema is named by its namespace `database.schema` wherever
//! SondaSQL asks for a database.

mod catalog;
mod ddl;
mod design;
mod objects;
mod sql;
mod tds;
mod tls;
mod udt;
mod users;
mod value;
mod words;

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use sondasql_core::diagram::TableParts;
use sondasql_core::namespace;
use sondasql_core::sql::run::{self, ONE_STATEMENT};
use sondasql_core::sql::{tsql, SqlSyntax};
use sondasql_core::{
    BoxFuture, Column, ColumnInfo, ColumnSource, ConnectParams, Connection, DbObject, Driver,
    DumpExtras, Error, ForeignKeyInfo, IndexInfo, ObjectKind, Page, PageQuery, Product,
    QueryOutcome, ResultSet, Schema, ServerInfo,
};
use tds_protocol::token::ServerError;

use crate::sql::{full_name, quote, text_literal};
use crate::tds::{Note, Sender, Tds};
use crate::value::Meta;

pub use sql::SqlServerDialect;

/// How long connecting may take before it is given up.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// The SQL Server driver.
#[derive(Debug, Default, Clone, Copy)]
pub struct SqlServerDriver;

/// The sending sides of the open connections, for cancels.
fn senders() -> &'static Mutex<HashMap<u64, Arc<Sender>>> {
    static MAP: OnceLock<Mutex<HashMap<u64, Arc<Sender>>>> = OnceLock::new();
    MAP.get_or_init(Mutex::default)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Driver for SqlServerDriver {
    fn id(&self) -> &'static str {
        "mssql"
    }

    fn name(&self) -> &'static str {
        "Microsoft SQL Server"
    }

    fn default_port(&self) -> u16 {
        1433
    }

    fn schemas(&self) -> bool {
        true
    }

    fn dumps_privileges(&self) -> bool {
        true
    }

    fn object_kinds(&self) -> &'static [ObjectKind] {
        &[
            ObjectKind::Table,
            ObjectKind::View,
            ObjectKind::Procedure,
            ObjectKind::Function,
            ObjectKind::Trigger,
            ObjectKind::Sequence,
            ObjectKind::Type,
        ]
    }

    fn dialect(&self) -> &'static dyn sondasql_core::edit::Dialect {
        &SqlServerDialect
    }

    fn connect<'a>(
        &'a self,
        params: &'a ConnectParams,
    ) -> BoxFuture<'a, Result<Box<dyn Connection>, Error>> {
        Box::pin(async move {
            let connection = tokio::time::timeout(CONNECT_TIMEOUT, MsConnection::open(params))
                .await
                .map_err(|_| Error::Timeout(CONNECT_TIMEOUT.as_secs()))??;
            Ok(Box::new(connection) as Box<dyn Connection>)
        })
    }

    fn cancel<'a>(
        &'a self,
        _params: &'a ConnectParams,
        connection_id: u64,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            let Some(sender) = lock(senders()).get(&connection_id).cloned() else {
                return Ok(());
            };
            sender
                .cancel()
                .await
                .map_err(|e| Error::Other(e.to_string()))
        })
    }
}

/// An error of the server. In a batch it has the line in the batch; that of
/// an error in a procedure or trigger is a line of the procedure.
pub(crate) fn server_error(error: &ServerError, in_batch: bool) -> Error {
    let place = match (error.procedure.is_empty(), in_batch && error.line > 0) {
        (_, false) => String::new(),
        (true, true) => format!("{}{}", run::LINE_MARK, error.line),
        (false, true) => format!(" ({}, line {})", error.procedure, error.line),
    };
    Error::Server {
        code: u32::try_from(error.number).unwrap_or_default(),
        message: format!("{}{place}", error.message.trim_end()),
    }
}

/// Messages that say nothing: the database or the language was changed, and
/// that the statement with the error before has ended.
const SILENT: [i32; 3] = [5701, 5703, 3621];

/// What every connection starts with: what SQL Server Management Studio
/// sets too, as indexed views and computed columns need it, and texts of
/// any length.
const SETUP: &str = "SET ANSI_NULLS, ANSI_PADDING, ANSI_WARNINGS, ARITHABORT, \
     CONCAT_NULL_YIELDS_NULL, QUOTED_IDENTIFIER, ANSI_NULL_DFLT_ON ON; \
     SET NUMERIC_ROUNDABORT, IMPLICIT_TRANSACTIONS OFF; SET TEXTSIZE -1";

const INFO_SQL: &str =
    "SELECT CONVERT(nvarchar(128), SERVERPROPERTY('ProductVersion')), @@VERSION, \
     CONVERT(int, SERVERPROPERTY('EngineEdition'))";

/// `DONE` of a `SELECT`.
const SELECT: u16 = 0xC1;

/// How a request is read.
#[derive(Clone, Copy)]
struct Reading {
    max_rows: usize,
    /// The types of the CLR as their bytes, and values of `sql_variant`
    /// with their types, for a dump.
    raw: bool,
    /// After this many rows the rest is not wanted.
    stop_at: Option<u64>,
}

impl Reading {
    fn rows(max_rows: usize) -> Self {
        Self {
            max_rows,
            raw: false,
            stop_at: None,
        }
    }
}

/// The results of a request as they come in.
#[derive(Default)]
struct Outcomes {
    done: Vec<QueryOutcome>,
    /// The result being read.
    open: Option<(ResultSet, u64, Vec<Meta>)>,
    /// Rows changed by the statements of a procedure or trigger, until it
    /// is known which one it is.
    pending: Vec<u64>,
    stopped: bool,
}

impl Outcomes {
    fn close(&mut self) {
        if let Some((rows, total, _)) = self.open.take() {
            self.done.push(QueryOutcome::Rows {
                truncated: total > rows.rows.len() as u64,
                rows,
                total,
                stopped: self.stopped,
            });
        }
    }

    fn affected(&mut self, rows: u64) {
        self.done.push(QueryOutcome::Affected {
            rows,
            last_insert_id: None,
            warnings: 0,
        });
    }

    fn message(&mut self, text: String) {
        if let Some(QueryOutcome::Messages { lines }) = self.done.last_mut() {
            lines.push(text);
        } else {
            self.done.push(QueryOutcome::Messages { lines: vec![text] });
        }
    }

    /// The counts of a procedure's statements are results of their own.
    fn procedure_ended(&mut self) {
        for rows in std::mem::take(&mut self.pending) {
            self.affected(rows);
        }
    }
}

struct MsConnection {
    tds: Tds,
    info: ServerInfo,
    id: u64,
    /// `host:port`, for messages.
    address: String,
    read_only: bool,
    autocommit: bool,
    /// The major version of the server: 15 is SQL Server 2019.
    major: u32,
    /// See [`Connection::take_partial`].
    partial: Vec<QueryOutcome>,
}

impl Drop for MsConnection {
    fn drop(&mut self) {
        lock(senders()).remove(&self.id);
    }
}

/// A row of a catalog query.
type Texts = Vec<Option<String>>;

impl MsConnection {
    async fn open(params: &ConnectParams) -> Result<Self, Error> {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let (database, _) = namespace::split(params.database.as_deref().unwrap_or_default());
        let (tds, _) = Tds::open(params, &database).await?;
        let id = LAST.fetch_add(1, Ordering::Relaxed) + 1;
        lock(senders()).insert(id, tds.sender.clone());
        let mut connection = Self {
            tds,
            info: ServerInfo {
                product: Product::SqlServer,
                version: String::new(),
                version_string: String::new(),
                tls: params.tls != sondasql_core::TlsMode::Disabled,
            },
            id,
            address: params.address(),
            read_only: params.read_only,
            autocommit: true,
            major: 0,
            partial: Vec::new(),
        };
        connection.run(SETUP, Reading::rows(0)).await?;
        let row = connection.rows(INFO_SQL).await?.pop().unwrap_or_default();
        let text = |k: usize| row.get(k).cloned().flatten().unwrap_or_default();
        connection.info.version = text(0);
        connection.info.version_string = text(1).lines().next().unwrap_or_default().to_owned();
        connection.major = text(0)
            .split('.')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or_default();
        Ok(connection)
    }

    fn broken(&self, error: &std::io::Error) -> Error {
        Error::Connect {
            address: self.address.clone(),
            message: error.to_string(),
        }
    }

    /// Runs a batch and reads all it gives. What came before an error is
    /// kept in `partial`.
    async fn run(&mut self, sql: &str, reading: Reading) -> Result<Vec<QueryOutcome>, Error> {
        self.partial.clear();
        let mut outcomes = Outcomes::default();
        let mut errors: Vec<ServerError> = Vec::new();
        let read = self.read(sql, reading, &mut outcomes, &mut errors).await;
        outcomes.close();
        outcomes.procedure_ended();
        let cancelled = match read {
            Ok(cancelled) => cancelled,
            Err(error) => {
                // A bad error ends the connection, and says why.
                self.partial = outcomes.done;
                return Err(match errors.first() {
                    Some(first) => server_error(first, true),
                    None => self.broken(&error),
                });
            }
        };
        if let Some(first) = errors.first() {
            let error = server_error(first, true);
            self.partial = outcomes.done;
            let more: Vec<String> = errors[1..]
                .iter()
                .map(|e| server_error(e, true).to_string())
                .collect();
            return Err(match error {
                // The first error says where to look; the rest follow it.
                Error::Server { code, message } if !more.is_empty() => {
                    Error::Other(format!("{message} (error {code})\n{}", more.join("\n")))
                }
                error => error,
            });
        }
        if cancelled && !outcomes.stopped {
            self.partial = outcomes.done;
            return Err(Error::Other("the statement was cancelled".into()));
        }
        if outcomes.done.is_empty() {
            outcomes.affected(0);
        }
        Ok(outcomes.done)
    }

    /// True if the request was cancelled.
    async fn read(
        &mut self,
        sql: &str,
        reading: Reading,
        out: &mut Outcomes,
        errors: &mut Vec<ServerError>,
    ) -> std::io::Result<bool> {
        self.tds.batch(sql).await?;
        while let Some(token) = self.tds.token().await? {
            match token {
                0x81 => {
                    let columns = value::columns(&mut self.tds).await?;
                    out.close();
                    if !columns.is_empty() {
                        let shown = columns.iter().map(column).collect();
                        let rows = ResultSet {
                            columns: shown,
                            rows: Vec::new(),
                        };
                        out.open = Some((rows, 0, columns));
                    }
                }
                0xD1 | 0xD2 => {
                    let Some((rows, total, columns)) = out.open.as_mut() else {
                        self.tds.broken = true;
                        return Err(std::io::Error::other("rows without columns"));
                    };
                    let row =
                        value::row(&mut self.tds, columns, token == 0xD2, reading.raw).await?;
                    *total += 1;
                    if rows.rows.len() < reading.max_rows {
                        rows.rows.push(row);
                    }
                    if reading.stop_at.is_some_and(|at| *total >= at) {
                        out.stopped = true;
                        self.tds.sender.cancel().await?;
                        break;
                    }
                }
                0xAA | 0xAB => match self.tds.note(token).await? {
                    Note::Error(error) => errors.push(error),
                    Note::Info(info) if SILENT.contains(&info.number) => {}
                    Note::Info(info) => {
                        out.close();
                        out.message(info.message);
                    }
                },
                0xE3 => {
                    self.tds.environment().await?;
                }
                0xAC => value::return_value(&mut self.tds).await?,
                0xFD..=0xFF => {
                    let done = self.tds.done().await?;
                    let was_open = out.open.is_some();
                    out.close();
                    match (token, done.rows) {
                        // Of a statement of the batch: what its triggers
                        // changed is no result of it.
                        (0xFD, rows) => {
                            out.pending.clear();
                            if let Some(rows) = rows.filter(|_| !was_open && !done.error) {
                                out.affected(rows);
                            }
                        }
                        (0xFE, _) => out.procedure_ended(),
                        (_, Some(rows)) if !was_open && done.command != SELECT => {
                            out.pending.push(rows);
                        }
                        _ => {}
                    }
                }
                other => self.tds.skip_token(other).await?,
            }
        }
        self.tds.finish().await
    }

    /// The rows of a catalog query, as texts.
    async fn rows(&mut self, sql: &str) -> Result<Vec<Texts>, Error> {
        let outcomes = self.run(sql, Reading::rows(usize::MAX)).await?;
        let rows = outcomes.into_iter().find_map(|o| match o {
            QueryOutcome::Rows { rows, .. } => Some(rows.rows),
            _ => None,
        });
        Ok(rows
            .unwrap_or_default()
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|v| (!v.is_null()).then(|| v.to_text()))
                    .collect()
            })
            .collect())
    }

    /// Statements run in the database of `namespace`.
    async fn switch(&mut self, namespace: &str) -> Result<(), Error> {
        let (database, _) = namespace::split(namespace);
        if !database.is_empty() && database != self.tds.database {
            self.run(&format!("USE {}", quote(&database)), Reading::rows(0))
                .await?;
        }
        Ok(())
    }

    /// The database and the schema a namespace names.
    fn place(&self, namespace: &str) -> (String, String) {
        let (database, schema) = namespace::split(namespace);
        let database = if database.is_empty() {
            self.tds.database.clone()
        } else {
            database
        };
        (database, schema.unwrap_or_else(|| sql::DBO.to_owned()))
    }

    /// Runs what the user, or the worker, wrote.
    async fn statement(&mut self, sql: &str, max_rows: usize) -> Result<Vec<QueryOutcome>, Error> {
        if tsql::runs_too_often(sql) {
            return Err(Error::Other(tsql::TOO_OFTEN.into()));
        }
        if let Some(plan) = sql::explained(sql) {
            return self.explain(plan).await;
        }
        let Some(sql) = sql::transact(sql) else {
            return Ok(Vec::new());
        };
        if self.read_only && !run::reads_only(&sql, SqlSyntax::TSql) {
            return Err(Error::Other("this session only reads".into()));
        }
        let reading = Reading {
            stop_at: if self.tds.transaction == 0 && self.autocommit {
                run::stop_reading_at(&sql, max_rows, SqlSyntax::TSql)
            } else {
                None
            },
            ..Reading::rows(max_rows)
        };
        let sources =
            if max_rows > 0 && self.autocommit && run::selects_one_table(&sql, SqlSyntax::TSql) {
                self.sources(&sql).await
            } else {
                Vec::new()
            };
        let result = self.run(&sql, reading).await;
        if sql::sets_implicit(&sql) && !self.tds.broken {
            let partial = std::mem::take(&mut self.partial);
            self.autocommit = self
                .rows("SELECT @@OPTIONS & 2")
                .await?
                .first()
                .and_then(|r| r[0].as_deref().map(|bits| bits == "0"))
                .unwrap_or(true);
            self.partial = partial;
        }
        if result.is_err() && sql.contains(design::ALL_OR_NOTHING) && !self.tds.broken {
            let partial = std::mem::take(&mut self.partial);
            self.run("SET XACT_ABORT OFF", Reading::rows(0)).await?;
            self.partial = partial;
        }
        let mut outcomes = result?;
        if let Some(QueryOutcome::Rows { rows, .. }) = outcomes
            .iter_mut()
            .find(|o| matches!(o, QueryOutcome::Rows { .. }))
        {
            if rows.columns.len() == sources.len() {
                for (column, source) in rows.columns.iter_mut().zip(sources) {
                    column.source = source;
                }
            }
        }
        Ok(outcomes)
    }

    /// The plan of a batch, which the server writes instead of running it.
    async fn explain(&mut self, sql: &str) -> Result<Vec<QueryOutcome>, Error> {
        self.run("SET SHOWPLAN_ALL ON", Reading::rows(0)).await?;
        let plan = self.run(sql, Reading::rows(usize::MAX)).await;
        let partial = std::mem::take(&mut self.partial);
        let end = self.run("SET SHOWPLAN_ALL OFF", Reading::rows(0)).await;
        self.partial = partial;
        let plan = plan?;
        end?;
        Ok(plan)
    }

    /// Where the columns of the query `sql` come from, if the server can
    /// tell; empty for a view, whose rows are not those of its table.
    async fn sources(&mut self, sql: &str) -> Vec<Option<ColumnSource>> {
        let Some(table) = sql::selected_table(sql) else {
            return Vec::new();
        };
        let found = self
            .rows(&format!(
                "SELECT source_database, source_schema, source_table, source_column \
                 FROM sys.dm_exec_describe_first_result_set({}, NULL, 1) \
                 WHERE is_hidden = 0 AND error_number IS NULL \
                 AND OBJECTPROPERTY(OBJECT_ID({}), 'IsUserTable') = 1 ORDER BY column_ordinal",
                text_literal(sql),
                text_literal(&table)
            ))
            .await;
        self.partial.clear();
        let current = self.tds.database.clone();
        match found {
            Ok(rows) => rows
                .into_iter()
                .map(|r| {
                    let mut r = r.into_iter();
                    let mut next = || r.next().flatten();
                    let (database, schema, table, column) = (next(), next(), next(), next());
                    Some(ColumnSource {
                        database: namespace::join(
                            database.as_deref().unwrap_or(&current),
                            schema.as_deref()?,
                        ),
                        table: table?,
                        column: column?,
                    })
                })
                .collect(),
            Err(error) => {
                tracing::debug!("the sources of a result are not known: {error}");
                Vec::new()
            }
        }
    }

    /// Reads the rows of `sql` and hands them on, `chunk` at a time.
    async fn stream(
        &mut self,
        sql: &str,
        raw: bool,
        chunk: usize,
        take: &mut (dyn FnMut(ResultSet) -> bool + Send),
    ) -> Result<(), Error> {
        let mut errors = Vec::new();
        let result = self.stream_rows(sql, raw, chunk, take, &mut errors).await;
        match (errors.first(), result) {
            (Some(error), _) => Err(server_error(error, true)),
            (None, Err(error)) => Err(self.broken(&error)),
            (None, Ok(())) => Ok(()),
        }
    }

    async fn stream_rows(
        &mut self,
        sql: &str,
        raw: bool,
        chunk: usize,
        take: &mut (dyn FnMut(ResultSet) -> bool + Send),
        errors: &mut Vec<ServerError>,
    ) -> std::io::Result<()> {
        self.tds.batch(sql).await?;
        let mut metas = Vec::new();
        let mut rows = ResultSet::default();
        let mut wanted = true;
        while let Some(token) = self.tds.token().await? {
            match token {
                0x81 => {
                    metas = value::columns(&mut self.tds).await?;
                    rows.columns = metas.iter().map(column).collect();
                }
                0xD1 | 0xD2 => {
                    let row = value::row(&mut self.tds, &metas, token == 0xD2, raw).await?;
                    rows.rows.push(row);
                    if rows.rows.len() >= chunk {
                        let next = ResultSet {
                            columns: rows.columns.clone(),
                            rows: Vec::with_capacity(chunk),
                        };
                        if !take(std::mem::replace(&mut rows, next)) {
                            wanted = false;
                            self.tds.sender.cancel().await?;
                            break;
                        }
                    }
                }
                0xAA | 0xAB => {
                    if let Note::Error(error) = self.tds.note(token).await? {
                        errors.push(error);
                    }
                }
                0xE3 => {
                    self.tds.environment().await?;
                }
                other => self.tds.skip_token(other).await?,
            }
        }
        let cancelled = self.tds.finish().await?;
        if wanted && errors.is_empty() {
            if cancelled {
                return Err(std::io::Error::other("the statement was cancelled"));
            }
            take(rows);
        }
        Ok(())
    }
}

fn column(meta: &Meta) -> Column {
    Column {
        name: meta.name.clone(),
        type_name: meta.type_name(),
        source: None,
        read_only: meta.read_only,
    }
}

impl Connection for MsConnection {
    fn server_info(&self) -> &ServerInfo {
        &self.info
    }

    fn list_databases(&mut self) -> BoxFuture<'_, Result<Vec<String>, Error>> {
        Box::pin(async move {
            let rows = self.rows(catalog::DATABASES_SQL).await?;
            Ok(rows.into_iter().filter_map(|mut r| r.remove(0)).collect())
        })
    }

    fn list_schemas<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<Vec<Schema>, Error>> {
        Box::pin(async move {
            let (database, _) = self.place(database);
            let sql = catalog::schemas_sql(&database);
            let rows = match self.rows(&sql).await {
                Ok(rows) => rows,
                Err(error) => return Err(self.closed_database(&database, error).await),
            };
            Ok(rows
                .into_iter()
                .filter_map(|mut r| r.remove(0))
                .map(|name| Schema {
                    namespace: namespace::join(&database, &name),
                    name,
                })
                .collect())
        })
    }

    fn list_objects<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<Vec<DbObject>, Error>> {
        Box::pin(async move {
            let (database, schema) = self.place(database);
            let rows = self.rows(&catalog::objects_sql(&database, &schema)).await?;
            Ok(catalog::objects(rows))
        })
    }

    fn select_page<'a>(&'a mut self, query: &'a PageQuery) -> BoxFuture<'a, Result<Page, Error>> {
        Box::pin(async move {
            let before = self.tds.database.clone();
            self.switch(&query.database).await?;
            let sql = sql::page_sql(query, self.identify(query).await);
            // The filter is typed text: a condition and nothing more.
            let result = if tsql::one_query(&sql) {
                let limit = usize::try_from(query.limit).unwrap_or(usize::MAX);
                let reading = Reading {
                    raw: query.dump.is_some(),
                    ..Reading::rows(limit.saturating_add(1))
                };
                self.run(&sql, reading).await
            } else {
                Err(Error::Other(ONE_STATEMENT.into()))
            };
            if !self.tds.broken {
                self.switch(&namespace::join(&before, sql::DBO)).await?;
            }
            let limit = usize::try_from(query.limit).unwrap_or(usize::MAX);
            let Some(QueryOutcome::Rows { mut rows, .. }) = result?.into_iter().next() else {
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
        (self.tds.transaction != 0).then_some(self.tds.transaction)
    }

    fn autocommit(&self) -> bool {
        self.autocommit
    }

    /// A commit waits for the disk, so statements run in groups.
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
            let (database, schema) = self.place(database);
            let sql = format!(
                "SELECT {} FROM {}",
                sondasql_core::column_list(dump, quote),
                full_name(&database, &schema, table)
            );
            self.stream(&sql, dump.is_some(), chunk.max(1), take)
                .await?;
            Ok(true)
        })
    }

    /// Only where the database allows it: the setting
    /// `ALLOW_SNAPSHOT_ISOLATION` is off at first, and reading under locks
    /// instead would keep others from working.
    fn begin_snapshot<'a>(&'a mut self, database: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            let (name, _) = self.place(database);
            let allowed = self
                .rows(&format!(
                    "SELECT 1 FROM sys.databases WHERE name = {} AND snapshot_isolation_state = 1",
                    text_literal(&name)
                ))
                .await?;
            if allowed.is_empty() {
                return Err(Error::Other(format!(
                    "ALLOW_SNAPSHOT_ISOLATION of the database {name} is off"
                )));
            }
            self.switch(database).await?;
            self.run(
                "SET TRANSACTION ISOLATION LEVEL SNAPSHOT; BEGIN TRANSACTION",
                Reading::rows(0),
            )
            .await
            .map(drop)
        })
    }

    fn end_snapshot<'a>(&'a mut self, _database: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            self.run(
                "IF @@TRANCOUNT > 0 COMMIT; SET TRANSACTION ISOLATION LEVEL READ COMMITTED",
                Reading::rows(0),
            )
            .await
            .map(drop)
        })
    }

    fn use_database<'a>(&'a mut self, database: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(self.switch(database))
    }

    fn execute<'a>(
        &'a mut self,
        sql: &'a str,
        max_rows: usize,
    ) -> BoxFuture<'a, Result<Vec<QueryOutcome>, Error>> {
        Box::pin(self.statement(sql, max_rows))
    }

    fn take_partial(&mut self) -> Vec<QueryOutcome> {
        std::mem::take(&mut self.partial)
    }

    fn database_columns<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<Vec<(String, String)>, Error>> {
        Box::pin(async move {
            let (database, schema) = self.place(database);
            let rows = self.rows(&catalog::names_sql(&database, &schema)).await?;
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
        Box::pin(async move {
            let (database, schema) = self.place(database);
            let columns = self.columns(&database, &schema, table).await?;
            Ok(columns.iter().map(ddl::ColumnDef::info).collect())
        })
    }

    fn table_indexes<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<IndexInfo>, Error>> {
        Box::pin(async move {
            let (database, schema) = self.place(database);
            let indexes = self.indexes(&database, &schema, Some(table)).await?;
            Ok(indexes.iter().map(|(_, index)| index.info()).collect())
        })
    }

    fn table_foreign_keys<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ForeignKeyInfo>, Error>> {
        Box::pin(async move {
            let (database, schema) = self.place(database);
            let keys = self
                .foreign_keys(&database, &schema, Some(table), false)
                .await?;
            Ok(keys.iter().map(|(_, key)| key.info(&database)).collect())
        })
    }

    fn table_references<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ForeignKeyInfo>, Error>> {
        Box::pin(async move {
            let (database, schema) = self.place(database);
            let keys = self
                .foreign_keys(&database, &schema, Some(table), true)
                .await?;
            Ok(keys
                .into_iter()
                .map(|((schema, table), key)| ForeignKeyInfo {
                    name: key.name,
                    columns: key.columns,
                    referenced_database: namespace::join(&database, &schema),
                    referenced_table: table,
                    referenced_columns: key.ref_columns,
                    on_update: key.on_update,
                    on_delete: key.on_delete,
                })
                .collect())
        })
    }

    fn database_tables<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<BTreeMap<String, TableParts>, Error>> {
        Box::pin(async move {
            let (database, schema) = self.place(database);
            let mut tables: BTreeMap<String, TableParts> = BTreeMap::new();
            for (table, column) in self.all_columns(&database, &schema, None).await? {
                tables.entry(table).or_default().columns.push((
                    column.name,
                    column.data_type,
                    column.nullable,
                ));
            }
            for (table, index) in self.indexes(&database, &schema, None).await? {
                // A filtered index leaves out rows.
                if let Some(parts) = tables
                    .get_mut(&table)
                    .filter(|_| index.unique && index.filter.is_empty())
                {
                    parts.unique.push(IndexInfo {
                        name: index.name,
                        primary: index.kind == ddl::IndexKind::Primary,
                        unique: true,
                        method: String::new(),
                        columns: index.keys.into_iter().map(|(name, _)| name).collect(),
                    });
                }
            }
            for ((_, table), key) in self.foreign_keys(&database, &schema, None, false).await? {
                if let Some(parts) = tables.get_mut(&table) {
                    parts.keys.push(key.info(&database));
                }
            }
            Ok(tables)
        })
    }

    fn create_statement<'a>(
        &'a mut self,
        database: &'a str,
        name: &'a str,
        kind: ObjectKind,
    ) -> BoxFuture<'a, Result<String, Error>> {
        Box::pin(async move {
            let (database, schema) = self.place(database);
            self.create(&database, &schema, name, kind, false).await
        })
    }

    fn dump_statement<'a>(
        &'a mut self,
        database: &'a str,
        name: &'a str,
        kind: ObjectKind,
    ) -> BoxFuture<'a, Result<String, Error>> {
        Box::pin(async move {
            let (database, schema) = self.place(database);
            self.create(&database, &schema, name, kind, true).await
        })
    }

    fn dump_extras<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<DumpExtras, Error>> {
        Box::pin(async move {
            let (database, schema) = self.place(database);
            self.extras(&database, &schema).await
        })
    }

    fn close(self: Box<Self>) -> BoxFuture<'static, Result<(), Error>> {
        Box::pin(async move {
            // The connection stays registered for cancels until it is gone.
            let mut this = self;
            this.tds
                .close()
                .await
                .map_err(|e| Error::Other(e.to_string()))
        })
    }
}
