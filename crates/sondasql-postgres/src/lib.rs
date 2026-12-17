//! PostgreSQL driver for SondaSQL, built on `tokio-postgres` with TLS
//! through rustls. The tree shows databases, their schemas and the
//! objects in them; a schema is named by its namespace `database.schema`
//! wherever SondaSQL asks for a database. One connection of SondaSQL keeps
//! a server connection for each database it opened.

mod design;
mod namespace;
mod objects;
mod sql;
mod tls;
mod users;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use futures_util::{pin_mut, TryStreamExt};
use sondasql_core::{
    BoxFuture, Column, ColumnInfo, ColumnSource, ConnectParams, Connection, DbObject, Driver,
    DumpExtras, Error, ForeignKeyInfo, IndexInfo, ObjectKind, Page, PageQuery, Product,
    QueryOutcome, ResultSet, Schema, ServerInfo, TlsMode, Value,
};
use tokio_postgres::types::Type;
use tokio_postgres::{Client, SimpleQueryMessage};

pub use namespace::{join as namespace, split as split_namespace};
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
            let result = match canceller.tls {
                TlsMode::Disabled => canceller.token.cancel_query(tokio_postgres::NoTls).await,
                mode => {
                    let tls =
                        tls::connector(mode, canceller.tls_host.as_deref(), &canceller.tls_files)?;
                    canceller.token.cancel_query(tls).await
                }
            };
            result.map_err(|e| Error::Other(e.to_string()))
        })
    }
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
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct PgConnection {
    params: ConnectParams,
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
    if params.read_only {
        client
            .batch_execute("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY")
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
    client: &Client,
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
    client: &Client,
    sql: &str,
    params: &[&str],
    address: &str,
) -> Result<Vec<Vec<Option<String>>>, Error> {
    let params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = params
        .iter()
        .map(|p| p as &(dyn tokio_postgres::types::ToSql + Sync))
        .collect();
    let rows = client
        .query(sql, &params)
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
            &server.client,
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
            self.servers.remove(&database);
        }
        if !self.servers.contains_key(&database) {
            let server = open_server(&self.params, &database).await?;
            self.servers.insert(database.clone(), server);
        }
        Ok(self.servers.get(&database).expect("opened"))
    }

    /// The client of a namespace's database and the schema.
    async fn at(&mut self, namespace: &str) -> Result<(&Client, String), Error> {
        let (database, schema) = namespace::split(namespace);
        let server = self.server(&database).await?;
        Ok((
            &server.client,
            schema.unwrap_or_else(|| "public".to_owned()),
        ))
    }

    /// Statements run in the database of `namespace`, finding names in its
    /// schema first.
    async fn switch(&mut self, namespace: &str) -> Result<(), Error> {
        let (database, schema) = namespace::split(namespace);
        let address = self.address.clone();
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

    /// Runs one statement on the current database: its column types from a
    /// prepared statement, its rows as text.
    async fn run(&mut self, sql: &str, max_rows: usize) -> Result<Vec<QueryOutcome>, Error> {
        let address = self.address.clone();
        let current = self.current.clone();
        let client = &self.server(&current).await?.client;
        // Statements with parameters or several commands cannot be prepared;
        // their columns are text then.
        let mut origins: Vec<Option<(u32, i16)>> = Vec::new();
        let types: Vec<(String, Type)> = match client.prepare(sql).await {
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
        let sources = column_sources(client, &current, &origins, &address).await;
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
        while let Some(message) = stream
            .try_next()
            .await
            .map_err(|e| map_error(e, sql, &address))?
        {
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
            let client = &self.server(&current).await?.client;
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
            let client = &self.server(database).await?.client;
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
            Ok(rows
                .into_iter()
                .map(|r| ForeignKeyInfo {
                    name: r[0].clone().unwrap_or_default(),
                    columns: list(r[1].as_ref()),
                    referenced_database: namespace::join(&db, r[2].as_deref().unwrap_or_default()),
                    referenced_table: r[3].clone().unwrap_or_default(),
                    referenced_columns: list(r[4].as_ref()),
                    on_update: sql::action(r[5].as_deref()),
                    on_delete: sql::action(r[6].as_deref()),
                })
                .collect())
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
            Ok(rows
                .into_iter()
                .map(|r| ForeignKeyInfo {
                    name: r[0].clone().unwrap_or_default(),
                    columns: list(r[1].as_ref()),
                    referenced_database: namespace::join(&db, r[2].as_deref().unwrap_or_default()),
                    referenced_table: r[3].clone().unwrap_or_default(),
                    referenced_columns: list(r[4].as_ref()),
                    on_update: sql::action(r[5].as_deref()),
                    on_delete: sql::action(r[6].as_deref()),
                })
                .collect())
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
                ObjectKind::Table => sql::create_table(client, &schema, name, &address).await,
                ObjectKind::View => {
                    found(texts(client, sql::VIEW_SQL, &[&schema, name], &address).await?)
                }
                ObjectKind::Procedure | ObjectKind::Function => {
                    found(texts(client, sql::ROUTINE_SQL, &[&schema, name], &address).await?)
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
        tables: &'a [String],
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
                for (table, statements) in sql::hypertables(&schema, &dimensions) {
                    if tables.contains(&table) {
                        after_table.insert(table, statements);
                    }
                }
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
