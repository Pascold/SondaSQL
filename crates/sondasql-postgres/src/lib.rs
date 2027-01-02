//! PostgreSQL driver for SondaSQL, built on `tokio-postgres` with TLS
//! through rustls. The tree shows databases, their schemas and the
//! objects in them; a schema is named by its namespace `database.schema`
//! wherever SondaSQL asks for a database. One connection of SondaSQL keeps
//! a server connection for each database it opened.

mod design;
mod dump;
mod objects;
mod sql;
mod tls;
mod users;

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use futures_util::{pin_mut, TryStreamExt};
use sondasql_core::diagram::TableParts;
use sondasql_core::namespace;
use sondasql_core::{
    BoxFuture, Column, ColumnInfo, ColumnSource, ConnectParams, Connection, DbObject, Driver,
    DumpExtras, Error, ForeignKeyInfo, IndexInfo, ObjectKind, Page, PageQuery, Product,
    QueryOutcome, ResultSet, Schema, ServerInfo, TlsMode, Value,
};
use tokio_postgres::types::Type;
use tokio_postgres::{Client, SimpleQueryMessage};

pub use sondasql_core::namespace::{join as namespace, split as split_namespace};
pub use sql::PostgresDialect;

/// How long connecting may take before it is given up.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The PostgreSQL driver.
#[derive(Debug, Default, Clone, Copy)]
pub struct PostgresDriver;

/// What a cancel needs: the token of the server connection that runs the
/// statement, and how to reach it.
#[derive(Clone)]
struct Canceller {
    token: tokio_postgres::CancelToken,
    tls: TlsMode,
    tls_host: Option<String>,
    tls_files: sondasql_core::TlsFiles,
}

fn cancellers() -> &'static Mutex<HashMap<u64, Canceller>> {
    static MAP: OnceLock<Mutex<HashMap<u64, Canceller>>> = OnceLock::new();
    MAP.get_or_init(Mutex::default)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Driver for PostgresDriver {
    fn id(&self) -> &'static str {
        "postgres"
    }

    fn name(&self) -> &'static str {
        "PostgreSQL"
    }

    fn default_port(&self) -> u16 {
        5432
    }

    fn dumps_privileges(&self) -> bool {
        true
    }

    fn schemas(&self) -> bool {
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
            ObjectKind::Extension,
        ]
    }

    fn dialect(&self) -> &'static dyn sondasql_core::edit::Dialect {
        &sql::PostgresDialect
    }

    fn connect<'a>(
        &'a self,
        params: &'a ConnectParams,
    ) -> BoxFuture<'a, Result<Box<dyn Connection>, Error>> {
        Box::pin(async move {
            let connection = tokio::time::timeout(CONNECT_TIMEOUT, PgConnection::open(params))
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
            let Some(canceller) = lock(cancellers()).get(&connection_id).cloned() else {
                return Ok(());
            };
            canceller.cancel().await
        })
    }
}

impl Canceller {
    /// Asks the server to stop what the server connection runs.
    async fn cancel(&self) -> Result<(), Error> {
        let result = match self.tls {
            TlsMode::Disabled => self.token.cancel_query(tokio_postgres::NoTls).await,
            mode => {
                let tls = tls::connector(mode, self.tls_host.as_deref(), &self.tls_files)?;
                self.token.cancel_query(tls).await
            }
        };
        result.map_err(|e| Error::Other(e.to_string()))
    }
}

/// The error of a statement that was cancelled.
fn is_cancelled(error: &tokio_postgres::Error) -> bool {
    error.code() == Some(&tokio_postgres::error::SqlState::QUERY_CANCELED)
}

/// The line of the statement an error position falls on, the way MySQL
/// reports it, so the editor can show it.
fn at_line(sql: &str, position: Option<&tokio_postgres::error::ErrorPosition>) -> String {
    let Some(tokio_postgres::error::ErrorPosition::Original(position)) = position else {
        return String::new();
    };
    let line = sql
        .chars()
        .take(*position as usize)
        .filter(|c| *c == '\n')
        .count()
        + 1;
    format!(" at line {line}")
}

pub(crate) fn map_error(error: tokio_postgres::Error, sql: &str, address: &str) -> Error {
    if let Some(db) = error.as_db_error() {
        let mut message = db.message().to_owned();
        if let Some(detail) = db.detail() {
            message.push_str(&format!(" ({detail})"));
        }
        return Error::Other(format!(
            "{message} [{}]{}",
            db.code().code(),
            at_line(sql, db.position())
        ));
    }
    if error.is_closed() || error.to_string().contains("connect") {
        return Error::Connect {
            address: address.to_owned(),
            message: error.to_string(),
        };
    }
    Error::Other(error.to_string())
}

/// The leading `major.minor` of `SHOW server_version`.
fn version_number(version: &str) -> String {
    version
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .trim_end_matches('.')
        .to_owned()
}

/// A text value of the simple protocol as SondaSQL shows it, by the type
/// of its column.
fn value(text: Option<&str>, kind: Option<&Type>) -> Value {
    let Some(text) = text else {
        return Value::Null;
    };
    let Some(kind) = kind else {
        return Value::Text(text.to_owned());
    };
    match *kind {
        Type::INT2 | Type::INT4 | Type::INT8 | Type::OID => text
            .parse()
            .map(Value::Int)
            .unwrap_or_else(|_| Value::Text(text.to_owned())),
        Type::FLOAT4 | Type::FLOAT8 => text
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Value::Float)
            .unwrap_or_else(|| Value::Text(text.to_owned())),
        Type::NUMERIC => {
            if text
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
            {
                Value::Decimal(text.to_owned())
            } else {
                Value::Text(text.to_owned())
            }
        }
        Type::BYTEA => text
            .strip_prefix("\\x")
            .and_then(|hex| {
                (0..hex.len())
                    .step_by(2)
                    .map(|i| {
                        hex.get(i..i + 2)
                            .and_then(|b| u8::from_str_radix(b, 16).ok())
                    })
                    .collect::<Option<Vec<u8>>>()
            })
            .map(Value::Bytes)
            .unwrap_or_else(|| Value::Text(text.to_owned())),
        Type::DATE => Value::Date(text.to_owned()),
        Type::TIME | Type::TIMETZ => Value::Time(text.to_owned()),
        Type::TIMESTAMP | Type::TIMESTAMPTZ => Value::DateTime(text.to_owned()),
        Type::BOOL => Value::Text(if text == "t" { "true" } else { "false" }.to_owned()),
        _ => Value::Text(text.to_owned()),
    }
}

/// One server connection, to one database.
struct Server {
    client: Client,
    task: tokio::task::JoinHandle<()>,
    /// The schema its names are looked up in first.
    schema: Option<String>,
    /// A transaction is open on it.
    in_transaction: bool,
}

/// The savepoint that a statement in a transaction runs after.
const GUARD: &str = "sondasql_statement";

impl Server {
    /// Runs `work` on the server connection. In a transaction it runs after
    /// a savepoint and an error rolls back to it: PostgreSQL refuses every
    /// statement of a transaction after an error, but a statement that
    /// failed should not cost the changes before it.
    async fn guarded<T>(
        &self,
        work: impl std::future::Future<Output = Result<T, tokio_postgres::Error>>,
    ) -> Result<T, tokio_postgres::Error> {
        if !self.in_transaction {
            return work.await;
        }
        self.client
            .batch_execute(&format!("SAVEPOINT {GUARD}"))
            .await?;
        let result = work.await;
        let end = match result {
            Ok(_) => format!("RELEASE SAVEPOINT {GUARD}"),
            Err(_) => format!("ROLLBACK TO SAVEPOINT {GUARD}; RELEASE SAVEPOINT {GUARD}"),
        };
        if let Err(error) = self.client.batch_execute(&end).await {
            tracing::warn!("ending the savepoint of a statement failed: {error}");
            if result.is_ok() {
                return Err(error);
            }
        }
        result
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Makes the server refuse writes, and read strings the way statements are
/// told apart here: a backslash that hides the end of one would hide more
/// statements behind it.
const READ_ONLY_SQL: &str = "SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY; \
     SET standard_conforming_strings = on";

struct PgConnection {
    params: ConnectParams,
    /// The database whose snapshot is open, see [`Connection::begin_snapshot`].
    snapshot: Option<String>,
    /// The database of the open transaction, see [`Connection::transaction`].
    transaction: Option<(String, u64)>,
    /// Transactions started so far.
    transactions: u64,
    servers: HashMap<String, Server>,
    /// The database statements run in.
    current: String,
    info: ServerInfo,
    id: u64,
    /// `host:port`, for messages.
    address: String,
}

impl Drop for PgConnection {
    fn drop(&mut self) {
        lock(cancellers()).remove(&self.id);
    }
}

/// An error with the errors that caused it.
fn with_causes(error: &dyn std::error::Error) -> String {
    let mut message = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        let text = next.to_string();
        if !message.contains(&text) {
            message.push_str(": ");
            message.push_str(&text);
        }
        cause = next.source();
    }
    message
}

/// Opens a server connection to `database`.
async fn open_server(params: &ConnectParams, database: &str) -> Result<Server, Error> {
    let address = params.address();
    let mut config = tokio_postgres::Config::new();
    config
        .host(&params.host)
        .port(params.port)
        .user(&params.user)
        .password(&params.password)
        .dbname(database)
        .application_name(sondasql_core::APP_NAME)
        .connect_timeout(CONNECT_TIMEOUT);
    let connect_error = |e: tokio_postgres::Error| match e.as_db_error() {
        Some(_) => map_error(e, "", &address),
        // The cause says what went wrong, such as a certificate for
        // another name.
        None => Error::Connect {
            address: address.clone(),
            message: with_causes(&e),
        },
    };
    let (client, task) = match params.tls {
        TlsMode::Disabled => {
            config.ssl_mode(tokio_postgres::config::SslMode::Disable);
            let (client, connection) = config
                .connect(tokio_postgres::NoTls)
                .await
                .map_err(connect_error)?;
            (
                client,
                tokio::spawn(async move {
                    if let Err(error) = connection.await {
                        tracing::debug!("a PostgreSQL connection ended: {error}");
                    }
                }),
            )
        }
        mode => {
            config.ssl_mode(tokio_postgres::config::SslMode::Require);
            let tls = tls::connector(mode, params.tls_host.as_deref(), &params.tls_files)?;
            let (client, connection) = config.connect(tls).await.map_err(connect_error)?;
            (
                client,
                tokio::spawn(async move {
                    if let Err(error) = connection.await {
                        tracing::debug!("a PostgreSQL connection ended: {error}");
                    }
                }),
            )
        }
    };
    // A role or an old server may have it off; scripts are read with it on.
    client
        .batch_execute("SET standard_conforming_strings = on")
        .await
        .map_err(|e| map_error(e, "", &address))?;
    if params.read_only {
        client
            .batch_execute(READ_ONLY_SQL)
            .await
            .map_err(|e| map_error(e, "", &address))?;
    }
    for sql in setup_statements(&params.setup) {
        client
            .batch_execute(&sql)
            .await
            .map_err(|e| map_error(e, &sql, &address))?;
    }
    Ok(Server {
        client,
        task,
        schema: None,
        in_transaction: false,
    })
}

/// What a session sets on each server connection: its time zone (by
/// name, else by offset) and how long a statement may run.
fn setup_statements(setup: &sondasql_core::SessionSetup) -> Vec<String> {
    let mut out = Vec::new();
    if setup.client_time_zone {
        out.push(match sondasql_core::SessionSetup::time_zone_name() {
            Some(name) => format!("SET TimeZone = {}", sql::quote_text(&name)),
            None => format!(
                "SET TIME ZONE INTERVAL {} HOUR TO MINUTE",
                sql::quote_text(&sondasql_core::SessionSetup::utc_offset())
            ),
        });
    }
    if setup.query_timeout > 0 {
        out.push(format!(
            "SET statement_timeout = {}",
            u64::from(setup.query_timeout) * 1000
        ));
    }
    out
}

/// Text cells of a query with text parameters.
/// The table columns behind the columns of a statement (`origins` are
/// their table and column numbers), where all of them come from one table:
/// the only results whose rows can be edited.
async fn column_sources(
    client: &Server,
    current: &str,
    origins: &[Option<(u32, i16)>],
    address: &str,
) -> Vec<Option<ColumnSource>> {
    let Some(Some((table, _))) = origins.first() else {
        return Vec::new();
    };
    if origins.iter().any(|o| o.is_none_or(|(t, _)| t != *table)) {
        return Vec::new();
    }
    let rows = match texts(
        client,
        "SELECT n.nspname::text, c.relname::text, a.attnum::text, a.attname::text \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_attribute a ON a.attrelid = c.oid \
         WHERE c.oid = $1::text::oid AND a.attnum > 0 AND NOT a.attisdropped",
        &[&table.to_string()],
        address,
    )
    .await
    {
        Ok(rows) => rows,
        Err(error) => {
            tracing::debug!("the table of a result is unknown: {error}");
            return Vec::new();
        }
    };
    let database = namespace::split(current).0;
    origins
        .iter()
        .map(|origin| {
            let (_, number) = (*origin)?;
            let row = rows
                .iter()
                .find(|r| r[2].as_deref() == Some(number.to_string().as_str()))?;
            Some(ColumnSource {
                database: namespace::join(&database, row[0].as_deref()?),
                table: row[1].clone()?,
                column: row[3].clone()?,
            })
        })
        .collect()
}

async fn texts(
    server: &Server,
    sql: &str,
    params: &[&str],
    address: &str,
) -> Result<Vec<Vec<Option<String>>>, Error> {
    let params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = params
        .iter()
        .map(|p| p as &(dyn tokio_postgres::types::ToSql + Sync))
        .collect();
    let rows = server
        .guarded(server.client.query(sql, &params))
        .await
        .map_err(|e| map_error(e, sql, address))?;
    Ok(rows
        .iter()
        .map(|row| {
            (0..row.len())
                .map(|k| row.get::<_, Option<String>>(k))
                .collect()
        })
        .collect())
}

/// A list kept as one text with this separator between its items.
const SEPARATOR: char = '\u{1f}';

fn list(text: Option<&String>) -> Vec<String> {
    text.filter(|t| !t.is_empty())
        .map(|t| t.split(SEPARATOR).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// A row of [`sql::FOREIGN_KEYS_SQL`] and the queries like it, in the
/// database `db`.
fn foreign_key(db: &str, r: &[Option<String>]) -> ForeignKeyInfo {
    ForeignKeyInfo {
        name: r[0].clone().unwrap_or_default(),
        columns: list(r[1].as_ref()),
        referenced_database: namespace::join(db, r[2].as_deref().unwrap_or_default()),
        referenced_table: r[3].clone().unwrap_or_default(),
        referenced_columns: list(r[4].as_ref()),
        on_update: sql::action(r[5].as_deref()),
        on_delete: sql::action(r[6].as_deref()),
    }
}

impl PgConnection {
    async fn open(params: &ConnectParams) -> Result<Self, Error> {
        let database = params
            .database
            .as_deref()
            .map(|d| namespace::split(d).0)
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "postgres".to_owned());
        let server = open_server(params, &database).await?;
        let address = params.address();
        let version = texts(
            &server,
            "SELECT current_setting('server_version')",
            &[],
            &address,
        )
        .await?
        .into_iter()
        .next()
        .and_then(|mut r| r.remove(0))
        .unwrap_or_default();
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut connection = PgConnection {
            params: params.clone(),
            snapshot: None,
            transaction: None,
            transactions: 0,
            servers: HashMap::from([(database.clone(), server)]),
            current: database,
            info: ServerInfo {
                product: Product::PostgreSql,
                version: version_number(&version),
                version_string: format!("PostgreSQL {version}"),
                tls: params.tls != TlsMode::Disabled,
            },
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            address,
        };
        connection.register();
        // A namespace as the default database also chooses its schema.
        if let Some(default) = params.database.as_deref().filter(|d| !d.is_empty()) {
            if namespace::split(default).1.is_some() {
                connection.switch(default).await?;
            }
        }
        Ok(connection)
    }

    /// Cancels go to the server connection statements run on.
    fn register(&self) {
        if let Some(server) = self.servers.get(&self.current) {
            lock(cancellers()).insert(
                self.id,
                Canceller {
                    token: server.client.cancel_token(),
                    tls: self.params.tls,
                    tls_host: self.params.tls_host.clone(),
                    tls_files: self.params.tls_files.clone(),
                },
            );
        }
    }

    /// The server connection of `database`, opened if needed.
    async fn server(&mut self, database: &str) -> Result<&Server, Error> {
        let database = if database.is_empty() {
            self.current.clone()
        } else {
            database.to_owned()
        };
        let broken = self
            .servers
            .get(&database)
            .is_some_and(|s| s.client.is_closed());
        if broken {
            let lost = self
                .servers
                .remove(&database)
                .is_some_and(|s| s.in_transaction);
            // A new server connection would run the next statements
            // outside of the transaction the server rolled back.
            if lost {
                self.transaction = None;
                return Err(Error::Connect {
                    address: self.address.clone(),
                    message: "the connection broke; the server rolled back its transaction".into(),
                });
            }
        }
        if !self.servers.contains_key(&database) {
            let server = open_server(&self.params, &database).await?;
            self.servers.insert(database.clone(), server);
        }
        Ok(self.servers.get(&database).expect("opened"))
    }

    /// The client of a namespace's database and the schema.
    async fn at(&mut self, namespace: &str) -> Result<(&Server, String), Error> {
        let (database, schema) = namespace::split(namespace);
        let server = self.server(&database).await?;
        Ok((server, schema.unwrap_or_else(|| "public".to_owned())))
    }

    /// Statements run in the database of `namespace`, finding names in its
    /// schema first.
    async fn switch(&mut self, namespace: &str) -> Result<(), Error> {
        let (database, schema) = namespace::split(namespace);
        let address = self.address.clone();
        // A transaction is one server connection: its statements cannot
        // go on in another database.
        if let Some((open, _)) = &self.transaction {
            if !database.is_empty() && database != *open {
                return Err(Error::Other(format!(
                    "a transaction is open in the database {open}: commit it or roll it back before running statements in {database}"
                )));
            }
        }
        self.server(&database).await?;
        let database = if database.is_empty() {
            self.current.clone()
        } else {
            database
        };
        let server = self.servers.get_mut(&database).expect("opened");
        if let Some(schema) = schema {
            if server.schema.as_deref() != Some(schema.as_str()) {
                let sql = format!("SET search_path TO {}, public", sql::quote_ident(&schema));
                server
                    .client
                    .batch_execute(&sql)
                    .await
                    .map_err(|e| map_error(e, &sql, &address))?;
                server.schema = Some(schema);
            }
        }
        self.current = database;
        self.register();
        Ok(())
    }

    /// Runs one statement on the current database. In a transaction it
    /// runs after a savepoint, see [`Server::guarded`]; statements that
    /// begin or end a transaction are followed.
    async fn run(&mut self, sql: &str, max_rows: usize) -> Result<Vec<QueryOutcome>, Error> {
        use sondasql_core::sql::run::{first_word, transaction_control, words, TransactionControl};
        let control = transaction_control(sql);
        let current = self.current.clone();
        // Savepoints of the user stay theirs.
        let own_savepoint = match first_word(sql).as_str() {
            "SAVEPOINT" | "RELEASE" => true,
            "ROLLBACK" => words(sql).iter().any(|w| w == "TO"),
            _ => false,
        };
        let guard = control.is_none()
            && !own_savepoint
            && self.servers.get(&current).is_some_and(|s| s.in_transaction);
        let result = if guard {
            let address = self.address.clone();
            self.server(&current)
                .await?
                .client
                .batch_execute(&format!("SAVEPOINT {GUARD}"))
                .await
                .map_err(|e| map_error(e, sql, &address))?;
            let result = self.run_unguarded(sql, max_rows).await;
            // A query whose reading stopped was cancelled: an error for the
            // server too.
            let whole = result.as_ref().is_ok_and(|outcomes| {
                !outcomes
                    .iter()
                    .any(|o| matches!(o, QueryOutcome::Rows { stopped: true, .. }))
            });
            let end = if whole {
                format!("RELEASE SAVEPOINT {GUARD}")
            } else {
                format!("ROLLBACK TO SAVEPOINT {GUARD}; RELEASE SAVEPOINT {GUARD}")
            };
            let ended = match self.servers.get(&current) {
                Some(server) => server.client.batch_execute(&end).await,
                None => Ok(()),
            };
            match ended {
                Err(error) if result.is_ok() => Err(map_error(error, &end, &address)),
                _ => result,
            }
        } else {
            self.run_unguarded(sql, max_rows).await
        };
        match control {
            Some(TransactionControl::Begin) if result.is_ok() => {
                if let Some(server) = self.servers.get_mut(&current) {
                    server.in_transaction = true;
                }
                if self.transaction.is_none() {
                    self.transactions += 1;
                    self.transaction = Some((current, self.transactions));
                }
            }
            // A commit that fails rolls the transaction back.
            Some(TransactionControl::Commit | TransactionControl::Rollback) => {
                if let Some(server) = self.servers.get_mut(&current) {
                    server.in_transaction = false;
                }
                if self
                    .transaction
                    .as_ref()
                    .is_some_and(|(db, _)| *db == current)
                {
                    self.transaction = None;
                }
            }
            _ => {}
        }
        result
    }

    /// Runs one statement on the current database: its column types from a
    /// prepared statement, its rows as text.
    async fn run_unguarded(
        &mut self,
        sql: &str,
        max_rows: usize,
    ) -> Result<Vec<QueryOutcome>, Error> {
        // The connection would be of no use after them.
        use sondasql_core::sql::split;
        if split::reads_rows(sql) || split::writes_rows(sql) {
            return Err(Error::Other(
                "COPY with STDIN or STDOUT needs a client that streams its rows, such as psql: \
                 use the CSV import or export, or a dump made with pg_dump --inserts"
                    .into(),
            ));
        }
        let address = self.address.clone();
        let current = self.current.clone();
        let stop_at = sondasql_core::sql::run::stop_reading_at(
            sql,
            max_rows,
            sondasql_core::sql::SqlSyntax::Postgres,
        );
        let (tls, tls_host, tls_files) = (
            self.params.tls,
            self.params.tls_host.clone(),
            self.params.tls_files.clone(),
        );
        let read_only = self.params.read_only;
        let server = self.server(&current).await?;
        let client = &server.client;
        // Whatever a statement before switched on, the server refuses
        // writes again.
        if read_only {
            client
                .batch_execute(READ_ONLY_SQL)
                .await
                .map_err(|e| map_error(e, sql, &address))?;
        }
        // Statements with parameters or several commands cannot be prepared;
        // their columns are text then. In a transaction a failed prepare
        // must not cost it.
        let mut origins: Vec<Option<(u32, i16)>> = Vec::new();
        let types: Vec<(String, Type)> = match server.guarded(client.prepare(sql)).await {
            Ok(statement) => {
                origins = statement
                    .columns()
                    .iter()
                    .map(|c| {
                        c.table_oid()
                            .zip(c.column_id())
                            .filter(|(t, k)| *t != 0 && *k > 0)
                    })
                    .collect();
                statement
                    .columns()
                    .iter()
                    .map(|c| (c.name().to_owned(), c.type_().clone()))
                    .collect()
            }
            Err(error)
                if error.as_db_error().is_some_and(|db| {
                    db.code().code() == "42601" || db.code().code() == "42P02"
                }) =>
            {
                // A syntax error is the statement's error; let it come from
                // running it, with its position.
                Vec::new()
            }
            Err(_) => Vec::new(),
        };
        let sources = column_sources(server, &current, &origins, &address).await;
        let stream = client
            .simple_query_raw(sql)
            .await
            .map_err(|e| map_error(e, sql, &address))?;
        pin_mut!(stream);
        let mut outcomes = Vec::new();
        let mut columns: Option<Vec<Column>> = None;
        let mut kinds: Vec<Option<Type>> = Vec::new();
        let mut rows = Vec::new();
        let mut total = 0u64;
        let mut asked_to_stop = false;
        loop {
            let message = match stream.try_next().await {
                Ok(Some(message)) => message,
                Ok(None) => break,
                // The end of the query that was stopped here.
                Err(error) if asked_to_stop && is_cancelled(&error) => {
                    asked_to_stop = false;
                    outcomes.push(QueryOutcome::Rows {
                        rows: ResultSet {
                            columns: columns.take().unwrap_or_default(),
                            rows: std::mem::take(&mut rows),
                        },
                        truncated: true,
                        total,
                        stopped: true,
                    });
                    break;
                }
                Err(error) => return Err(map_error(error, sql, &address)),
            };
            match message {
                SimpleQueryMessage::RowDescription(described) => {
                    kinds = described
                        .iter()
                        .enumerate()
                        .map(|(k, c)| {
                            types
                                .get(k)
                                .filter(|(name, _)| name == c.name())
                                .map(|(_, t)| t.clone())
                        })
                        .collect();
                    columns = Some(
                        described
                            .iter()
                            .zip(&kinds)
                            .enumerate()
                            .map(|(k, (c, kind))| Column {
                                name: c.name().to_owned(),
                                type_name: kind
                                    .as_ref()
                                    .map(|t| t.name().to_ascii_uppercase())
                                    .unwrap_or_default(),
                                source: kind
                                    .is_some()
                                    .then(|| sources.get(k).cloned().flatten())
                                    .flatten(),
                                read_only: false,
                            })
                            .collect(),
                    );
                }
                SimpleQueryMessage::Row(row) => {
                    total += 1;
                    if rows.len() < max_rows {
                        rows.push(
                            (0..row.len())
                                .map(|k| value(row.get(k), kinds.get(k).and_then(Option::as_ref)))
                                .collect(),
                        );
                    }
                    if stop_at == Some(total) {
                        let canceller = Canceller {
                            token: client.cancel_token(),
                            tls,
                            tls_host: tls_host.clone(),
                            tls_files: tls_files.clone(),
                        };
                        // Without the cancel the result is read to its end.
                        match canceller.cancel().await {
                            Ok(()) => asked_to_stop = true,
                            Err(error) => {
                                tracing::debug!("a long result could not be stopped: {error}");
                            }
                        }
                    }
                }
                SimpleQueryMessage::CommandComplete(count) => {
                    match columns.take() {
                        Some(columns) => outcomes.push(QueryOutcome::Rows {
                            rows: ResultSet {
                                columns,
                                rows: std::mem::take(&mut rows),
                            },
                            truncated: total > max_rows as u64,
                            total,
                            stopped: false,
                        }),
                        None => outcomes.push(QueryOutcome::Affected {
                            rows: count,
                            last_insert_id: None,
                            warnings: 0,
                        }),
                    }
                    total = 0;
                }
                _ => {}
            }
        }
        // The query ended before the cancel reached it: the cancel is caught
        // here, or it would stop the next statement.
        if asked_to_stop {
            for _ in 0..3 {
                let wait = server.guarded(client.batch_execute("SELECT pg_sleep(0.1)"));
                match wait.await {
                    Err(error) if is_cancelled(&error) => break,
                    _ => {}
                }
            }
        }
        if outcomes.is_empty() {
            outcomes.push(QueryOutcome::Affected {
                rows: 0,
                last_insert_id: None,
                warnings: 0,
            });
        }
        Ok(outcomes)
    }
}

impl Connection for PgConnection {
    fn server_info(&self) -> &ServerInfo {
        &self.info
    }

    fn list_databases(&mut self) -> BoxFuture<'_, Result<Vec<String>, Error>> {
        Box::pin(async move {
            let address = self.address.clone();
            let current = self.current.clone();
            let client = self.server(&current).await?;
            let rows = texts(
                client,
                "SELECT datname::text FROM pg_database WHERE datallowconn AND NOT datistemplate ORDER BY datname",
                &[],
                &address,
            )
            .await?;
            Ok(rows.into_iter().filter_map(|mut r| r.remove(0)).collect())
        })
    }

    fn list_schemas<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<Vec<Schema>, Error>> {
        Box::pin(async move {
            let address = self.address.clone();
            let client = self.server(database).await?;
            let rows = texts(
                client,
                // Schemas of extensions (TimescaleDB keeps its catalog
                // and chunks in some) stay out, as their functions do.
                "SELECT n.nspname::text FROM pg_namespace n \
                 WHERE n.nspname NOT LIKE 'pg\\_%' AND n.nspname <> 'information_schema' \
                 AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_namespace'::regclass \
                   AND d.objid = n.oid AND d.deptype = 'e') \
                 ORDER BY n.nspname = 'public' DESC, n.nspname",
                &[],
                &address,
            )
            .await?;
            Ok(rows
                .into_iter()
                .filter_map(|mut r| r.remove(0))
                .map(|name| Schema {
                    namespace: namespace::join(database, &name),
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
            let address = self.address.clone();
            let (client, schema) = self.at(database).await?;
            let rows = texts(client, sql::OBJECTS_SQL, &[&schema], &address).await?;
            let mut objects: Vec<DbObject> = rows
                .into_iter()
                .filter_map(|r| {
                    let kind = match r[1].as_deref()? {
                        "table" => ObjectKind::Table,
                        "view" => ObjectKind::View,
                        "procedure" => ObjectKind::Procedure,
                        "function" => ObjectKind::Function,
                        "sequence" => ObjectKind::Sequence,
                        "type" => ObjectKind::Type,
                        "extension" => ObjectKind::Extension,
                        _ => ObjectKind::Trigger,
                    };
                    Some(DbObject {
                        name: r[0].clone()?,
                        kind,
                        detail: r[2].clone().unwrap_or_default(),
                    })
                })
                .collect();
            let group = |kind: ObjectKind| match kind {
                ObjectKind::Table | ObjectKind::View => 0,
                ObjectKind::Procedure | ObjectKind::Function => 1,
                ObjectKind::Trigger | ObjectKind::Event => 2,
                ObjectKind::Sequence => 3,
                ObjectKind::Type => 4,
                ObjectKind::Extension => 5,
            };
            objects.sort_by(|a, b| {
                (group(a.kind), a.name.to_lowercase()).cmp(&(group(b.kind), b.name.to_lowercase()))
            });
            Ok(objects)
        })
    }

    fn select_page<'a>(&'a mut self, query: &'a PageQuery) -> BoxFuture<'a, Result<Page, Error>> {
        Box::pin(async move {
            let (database, _) = namespace::split(&query.database);
            let before = self.current.clone();
            if !database.is_empty() {
                self.server(&database).await?;
                self.current = database;
            }
            let sql = sql::page_sql(query);
            // The filter is typed text: a condition and nothing more.
            let syntax = sondasql_core::sql::SqlSyntax::Postgres;
            if sondasql_core::sql::split::split_with(&sql, syntax).len() > 1 {
                self.current = before;
                return Err(Error::Other(sondasql_core::sql::run::ONE_STATEMENT.into()));
            }
            let limit = usize::try_from(query.limit).unwrap_or(usize::MAX);
            let result = self.run(&sql, limit.saturating_add(1)).await;
            self.current = before;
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
        self.transaction.as_ref().map(|(_, number)| *number)
    }

    /// Statements do not wait for the disk one by one; each still commits by
    /// itself, so a failed one costs only itself.
    fn begin_import(&mut self) -> BoxFuture<'_, Result<bool, Error>> {
        Box::pin(async move {
            self.run("SET synchronous_commit = off", 0).await?;
            Ok(false)
        })
    }

    /// Through a cursor, which needs the transaction of the snapshot.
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
            let (home, _) = namespace::split(database);
            let home = if home.is_empty() {
                self.current.clone()
            } else {
                home
            };
            if self.snapshot.as_ref() != Some(&home) {
                return Ok(false);
            }
            let before = std::mem::replace(&mut self.current, home);
            let result = async {
                let from = sql::PostgresDialect.qualify(database, table);
                self.run(
                    &format!(
                        "DECLARE sondasql_rows NO SCROLL CURSOR FOR SELECT {} FROM {}{from}",
                        sondasql_core::column_list(dump, sql::quote_ident),
                        if dump.is_some() { "ONLY " } else { "" }
                    ),
                    0,
                )
                .await?;
                let fetch = format!("FETCH {chunk} FROM sondasql_rows");
                loop {
                    let outcome = self.run(&fetch, chunk).await?.into_iter().next();
                    let Some(QueryOutcome::Rows { rows, .. }) = outcome else {
                        break;
                    };
                    let last = rows.rows.len() < chunk;
                    if !take(rows) || last {
                        break;
                    }
                }
                self.run("CLOSE sondasql_rows", 0).await?;
                Ok(true)
            }
            .await;
            self.current = before;
            result
        })
    }

    /// Not followed as a transaction of the user: an error ends the export
    /// anyway, so its statements need no savepoints.
    fn begin_snapshot<'a>(&'a mut self, database: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            let address = self.address.clone();
            let (server, _) = self.at(database).await?;
            for sql in [
                // A table without a key is read in the order it is stored in,
                // from its start, also while others read it.
                "SET synchronize_seqscans = off",
                "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY",
            ] {
                server
                    .client
                    .batch_execute(sql)
                    .await
                    .map_err(|e| map_error(e, sql, &address))?;
            }
            let (home, _) = namespace::split(database);
            self.snapshot = Some(if home.is_empty() {
                self.current.clone()
            } else {
                home
            });
            Ok(())
        })
    }

    fn end_snapshot<'a>(&'a mut self, database: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            self.snapshot = None;
            let address = self.address.clone();
            let (server, _) = self.at(database).await?;
            server
                .client
                .batch_execute("COMMIT")
                .await
                .map_err(|e| map_error(e, "COMMIT", &address))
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
        Box::pin(self.run(sql, max_rows))
    }

    fn database_columns<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<Vec<(String, String)>, Error>> {
        Box::pin(async move {
            let address = self.address.clone();
            let (client, schema) = self.at(database).await?;
            let rows = texts(
                client,
                "SELECT table_name::text, column_name::text FROM information_schema.columns \
                 WHERE table_schema = $1 ORDER BY table_name, ordinal_position",
                &[&schema],
                &address,
            )
            .await?;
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
            let address = self.address.clone();
            let (client, schema) = self.at(database).await?;
            let rows = texts(client, sql::COLUMNS_SQL, &[&schema, table], &address).await?;
            Ok(rows.into_iter().map(sql::column).collect())
        })
    }

    fn table_indexes<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<IndexInfo>, Error>> {
        Box::pin(async move {
            let address = self.address.clone();
            let (client, schema) = self.at(database).await?;
            let rows = texts(client, sql::INDEXES_SQL, &[&schema, table], &address).await?;
            Ok(rows
                .into_iter()
                .map(|r| IndexInfo {
                    name: r[0].clone().unwrap_or_default(),
                    primary: r[1].as_deref() == Some("true"),
                    unique: r[2].as_deref() == Some("true"),
                    method: r[3].clone().unwrap_or_default().to_ascii_uppercase(),
                    columns: list(r[4].as_ref()),
                })
                .collect())
        })
    }

    fn table_foreign_keys<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ForeignKeyInfo>, Error>> {
        Box::pin(async move {
            let address = self.address.clone();
            let (db, _) = namespace::split(database);
            let db = if db.is_empty() {
                self.current.clone()
            } else {
                db
            };
            let (client, schema) = self.at(database).await?;
            let rows = texts(client, sql::FOREIGN_KEYS_SQL, &[&schema, table], &address).await?;
            Ok(rows.into_iter().map(|r| foreign_key(&db, &r)).collect())
        })
    }

    fn table_references<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ForeignKeyInfo>, Error>> {
        Box::pin(async move {
            let address = self.address.clone();
            let (db, _) = namespace::split(database);
            let db = if db.is_empty() {
                self.current.clone()
            } else {
                db
            };
            let (client, schema) = self.at(database).await?;
            let rows = texts(client, sql::REFERENCES_SQL, &[&schema, table], &address).await?;
            Ok(rows.into_iter().map(|r| foreign_key(&db, &r)).collect())
        })
    }

    fn database_tables<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<BTreeMap<String, TableParts>, Error>> {
        Box::pin(async move {
            let address = self.address.clone();
            let (db, _) = namespace::split(database);
            let db = if db.is_empty() {
                self.current.clone()
            } else {
                db
            };
            let (client, schema) = self.at(database).await?;
            let mut tables: BTreeMap<String, TableParts> = BTreeMap::new();
            for r in texts(client, sql::DIAGRAM_COLUMNS_SQL, &[&schema], &address).await? {
                let parts = tables.entry(r[0].clone().unwrap_or_default()).or_default();
                if let Some(name) = r[1].clone() {
                    let data_type = r[2].clone().unwrap_or_default();
                    let nullable = r[3].as_deref() == Some("true");
                    parts.columns.push((name, data_type, nullable));
                }
            }
            for r in texts(client, sql::DIAGRAM_UNIQUE_SQL, &[&schema], &address).await? {
                if let Some(parts) = r[0].as_ref().and_then(|table| tables.get_mut(table)) {
                    parts.unique.push(IndexInfo {
                        name: r[1].clone().unwrap_or_default(),
                        primary: r[2].as_deref() == Some("true"),
                        unique: true,
                        method: String::new(),
                        columns: list(r[3].as_ref()),
                    });
                }
            }
            for r in texts(client, sql::DIAGRAM_KEYS_SQL, &[&schema], &address).await? {
                if let Some(parts) = r[7].as_ref().and_then(|table| tables.get_mut(table)) {
                    parts.keys.push(foreign_key(&db, &r));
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
            let address = self.address.clone();
            let (client, schema) = self.at(database).await?;
            let found = |rows: Vec<Vec<Option<String>>>| {
                rows.into_iter()
                    .next()
                    .and_then(|mut r| r.remove(0))
                    .ok_or_else(|| Error::Other(format!("no object {name} in {database}")))
            };
            match kind {
                ObjectKind::Table => {
                    sql::create_table(client, &schema, name, &address, false).await
                }
                ObjectKind::View => {
                    found(texts(client, sql::VIEW_SQL, &[&schema, name], &address).await?)
                }
                ObjectKind::Procedure | ObjectKind::Function => {
                    let mut rows =
                        texts(client, sql::ROUTINE_SQL, &[&schema, name], &address).await?;
                    let aggregate = rows
                        .first_mut()
                        .filter(|r| r[0].is_none())
                        .and_then(|r| r[1].take());
                    if let Some(oid) = aggregate {
                        rows = texts(client, &sql::aggregate_sql(false), &[&oid], &address).await?;
                    }
                    found(rows)
                }
                ObjectKind::Trigger => {
                    found(texts(client, sql::TRIGGER_SQL, &[&schema, name], &address).await?)
                }
                ObjectKind::Sequence => {
                    found(texts(client, sql::SEQUENCE_SQL, &[&schema, name], &address).await?)
                }
                ObjectKind::Type => {
                    found(texts(client, sql::TYPE_SQL, &[&schema, name], &address).await?)
                }
                ObjectKind::Extension => {
                    found(texts(client, sql::EXTENSION_SQL, &[&schema, name], &address).await?)
                }
                ObjectKind::Event => Err(Error::Other("PostgreSQL has no events".into())),
            }
        })
    }

    fn dump_extras<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<DumpExtras, Error>> {
        Box::pin(async move {
            let address = self.address.clone();
            let (client, schema) = self.at(database).await?;
            let mut extensions: Vec<String> =
                texts(client, sql::EXTENSIONS_USED_SQL, &[&schema], &address)
                    .await?
                    .into_iter()
                    .filter_map(|mut r| r.remove(0))
                    .collect();
            let mut after_table = std::collections::BTreeMap::new();
            let (mut parts, mut at_end) = (Vec::new(), Vec::new());
            for r in texts(client, sql::PARTS_SQL, &[&schema], &address).await? {
                let (Some(whole), Some(part)) = (r[0].clone(), r[1].clone()) else {
                    continue;
                };
                let (from, to) = (sql::quote_ident(&whole), sql::quote_ident(&part));
                let statement = match &r[2] {
                    Some(bounds) => {
                        format!("ALTER TABLE {from} ATTACH PARTITION {to} {bounds}")
                    }
                    None => format!("ALTER TABLE {to} INHERIT {from}"),
                };
                at_end.push((vec![whole.clone(), part.clone()], statement));
                parts.push((whole, part));
            }
            let timescale = !texts(
                client,
                "SELECT 1::text FROM pg_extension WHERE extname = 'timescaledb'",
                &[],
                &address,
            )
            .await?
            .is_empty();
            if timescale {
                let dimensions = texts(client, sql::HYPERTABLES_SQL, &[&schema], &address).await?;
                after_table = sql::hypertables(&dimensions);
                if !after_table.is_empty() && !extensions.iter().any(|e| e == "timescaledb") {
                    extensions.push("timescaledb".into());
                }
            }
            Ok(DumpExtras {
                before: extensions
                    .iter()
                    .map(|e| format!("CREATE EXTENSION IF NOT EXISTS {}", sql::quote_ident(e)))
                    .collect(),
                after_table,
                parts,
                at_end,
                counters: dump::counters(client, &schema, &address).await?,
                protection: dump::protection(client, &schema, &address).await?,
                privileges: dump::privileges(client, &schema, &address).await?,
                ..DumpExtras::default()
            })
        })
    }

    fn dump_statement<'a>(
        &'a mut self,
        database: &'a str,
        name: &'a str,
        kind: ObjectKind,
    ) -> BoxFuture<'a, Result<String, Error>> {
        Box::pin(async move {
            let address = self.address.clone();
            let several = |rows: Vec<Vec<Option<String>>>| -> Vec<String> {
                rows.into_iter().filter_map(|mut r| r.remove(0)).collect()
            };
            if kind == ObjectKind::Table {
                let (client, schema) = self.at(database).await?;
                return sql::create_table(client, &schema, name, &address, true).await;
            }
            let create = self.create_statement(database, name, kind).await?;
            let (client, schema) = self.at(database).await?;
            let quoted =
                several(texts(client, "SELECT quote_ident($1)", &[&schema], &address).await?)
                    .remove(0);
            let own = format!("{quoted}.");
            Ok(match kind {
                // The name of the object is the first one in its statement.
                ObjectKind::View => {
                    let mut all = vec![create.replacen(&own, "", 1)];
                    all.extend(several(
                        texts(client, sql::VIEW_EXTRAS_SQL, &[&schema, name], &address).await?,
                    ));
                    all.join(";\n")
                }
                ObjectKind::Function if create.contains(" AGGREGATE ") => {
                    let rows = texts(client, sql::ROUTINE_SQL, &[&schema, name], &address).await?;
                    let oid = rows.into_iter().next().filter(|r| r[0].is_none());
                    match oid.and_then(|mut r| r.remove(1)) {
                        Some(oid) => several(
                            texts(client, &sql::aggregate_sql(true), &[&oid], &address).await?,
                        )
                        .remove(0),
                        None => create.replacen(&own, "", 1),
                    }
                }
                ObjectKind::Procedure | ObjectKind::Function | ObjectKind::Type => {
                    create.replacen(&own, "", 1)
                }
                // Once more in the call that sets its value.
                ObjectKind::Sequence => create.replacen(&own, "", 2),
                _ => create,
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
mod tests {
    use super::*;

    #[test]
    fn values_by_type() {
        assert_eq!(value(Some("42"), Some(&Type::INT4)), Value::Int(42));
        assert_eq!(
            value(Some("1.50"), Some(&Type::NUMERIC)),
            Value::Decimal("1.50".into())
        );
        assert_eq!(
            value(Some("NaN"), Some(&Type::NUMERIC)),
            Value::Text("NaN".into())
        );
        assert_eq!(
            value(Some("\\x00ff"), Some(&Type::BYTEA)),
            Value::Bytes(vec![0, 255])
        );
        assert_eq!(
            value(Some("t"), Some(&Type::BOOL)),
            Value::Text("true".into())
        );
        assert_eq!(value(None, Some(&Type::TEXT)), Value::Null);
        assert_eq!(
            value(Some("2024-01-02 03:04:05+01"), Some(&Type::TIMESTAMPTZ)),
            Value::DateTime("2024-01-02 03:04:05+01".into())
        );
        assert_eq!(version_number("18.1 (Debian 18.1-1.pgdg13+2)"), "18.1");
        assert_eq!(
            at_line(
                "SELECT\n  x\nFROM",
                Some(&tokio_postgres::error::ErrorPosition::Original(10))
            ),
            " at line 2"
        );
    }
}
