//! MariaDB and MySQL driver for SondaSQL, built on `mysql_async` with TLS
//! through rustls.

mod collation;
mod design;
mod objects;
mod sql;
mod structure;
mod users;
mod values;

use std::collections::BTreeMap;
use std::time::Duration;

use mysql_async::prelude::Queryable;
use sondasql_core::diagram::TableParts;
use sondasql_core::{
    BoxFuture, ColumnInfo, ConnectParams, Connection, DbObject, Driver, Error, ForeignKeyInfo,
    IndexInfo, ObjectKind, Page, PageQuery, Product, QueryOutcome, ResultSet, ServerInfo, TlsMode,
};

/// How long connecting may take before it is given up.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The MariaDB / MySQL driver.
#[derive(Debug, Default, Clone, Copy)]
pub struct MySqlDriver;

impl Driver for MySqlDriver {
    fn id(&self) -> &'static str {
        "mysql"
    }

    fn name(&self) -> &'static str {
        "MariaDB / MySQL"
    }

    fn default_port(&self) -> u16 {
        3306
    }

    fn dialect(&self) -> &'static dyn sondasql_core::edit::Dialect {
        &sql::MySqlDialect
    }

    fn connect<'a>(
        &'a self,
        params: &'a ConnectParams,
    ) -> BoxFuture<'a, Result<Box<dyn Connection>, Error>> {
        Box::pin(async move {
            let connection = tokio::time::timeout(CONNECT_TIMEOUT, connect(params))
                .await
                .map_err(|_| Error::Timeout(CONNECT_TIMEOUT.as_secs()))??;
            Ok(Box::new(connection) as Box<dyn Connection>)
        })
    }

    fn cancel<'a>(
        &'a self,
        params: &'a ConnectParams,
        connection_id: u64,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            let address = params.address();
            let helper = ConnectParams {
                database: None,
                ..params.clone()
            };
            let kill = async {
                let mut conn = open(&helper).await?;
                let result = conn
                    .query_drop(format!("KILL QUERY {connection_id}"))
                    .await
                    .map_err(|e| map_error(e, &address));
                if let Err(error) = conn.disconnect().await {
                    tracing::debug!("closing the cancel connection failed: {error}");
                }
                result
            };
            tokio::time::timeout(CONNECT_TIMEOUT, kill)
                .await
                .map_err(|_| Error::Timeout(CONNECT_TIMEOUT.as_secs()))?
        })
    }
}

/// Opens a server connection. Checking only the authority of the
/// server's certificate (`TlsMode::VerifiedCa`) cannot be asked of
/// mysql_async with this rustls: its option looks for an older wording of
/// the error. So a certificate refused only for its name is checked again
/// for the name it is for, which still checks its authority.
async fn open(params: &ConnectParams) -> Result<mysql_async::Conn, Error> {
    let address = params.address();
    match mysql_async::Conn::new(options(params)).await {
        Err(error) if params.tls == TlsMode::VerifiedCa => {
            let Some(name) = certificate_name(&error.to_string()) else {
                return Err(map_error(error, &address));
            };
            let again = ConnectParams {
                tls: TlsMode::Verified,
                tls_host: Some(name),
                ..params.clone()
            };
            mysql_async::Conn::new(options(&again))
                .await
                .map_err(|e| map_error(e, &address))
        }
        result => result.map_err(|e| map_error(e, &address)),
    }
}

/// The first name a certificate is valid for, from rustls's error for a
/// certificate of another name.
fn certificate_name(error: &str) -> Option<String> {
    let start = error.find("not valid for name")?;
    let rest = &error[start..];
    let at = rest.find("DnsName(\"")? + "DnsName(\"".len();
    let end = rest[at..].find('"')?;
    Some(rest[at..at + end].to_owned())
}

async fn connect(params: &ConnectParams) -> Result<MySqlConnection, Error> {
    let address = params.address();
    let mut conn = open(params).await?;
    // A server can start its sessions without autocommit.
    let first: Option<(String, bool)> = conn
        .query_first("SELECT VERSION(), @@autocommit")
        .await
        .map_err(|e| map_error(e, &address))?;
    let (version_string, autocommit) = first.unwrap_or_else(|| (String::new(), true));
    if params.read_only {
        // The server refuses what slips past the check of each statement,
        // such as a WITH that deletes.
        conn.query_drop(READ_ONLY_SQL)
            .await
            .map_err(|e| map_error(e, &address))?;
    }
    let info = ServerInfo {
        product: product(&version_string),
        version: version_number(&version_string),
        version_string,
        tls: params.tls != TlsMode::Disabled,
    };
    for sql in setup_statements(&params.setup, info.product) {
        conn.query_drop(&sql)
            .await
            .map_err(|e| map_error(e, &address))?;
    }
    tracing::debug!(%address, server = %info, "connected");
    Ok(MySqlConnection {
        conn,
        params: params.clone(),
        transaction: None,
        transactions: 0,
        autocommit,
        info,
        address,
    })
}

/// What a session sets on each connection: its time zone and how long a
/// statement may run (MariaDB counts seconds of any statement, MySQL
/// milliseconds of a SELECT).
fn setup_statements(setup: &sondasql_core::SessionSetup, product: Product) -> Vec<String> {
    let mut out = Vec::new();
    if setup.client_time_zone {
        out.push(format!(
            "SET time_zone = '{}'",
            sondasql_core::SessionSetup::utc_offset()
        ));
    }
    if setup.query_timeout > 0 {
        out.push(match product {
            Product::MariaDb => format!("SET SESSION max_statement_time = {}", setup.query_timeout),
            _ => format!(
                "SET SESSION max_execution_time = {}",
                u64::from(setup.query_timeout) * 1000
            ),
        });
    }
    out
}

fn options(params: &ConnectParams) -> mysql_async::Opts {
    let ssl = match params.tls {
        TlsMode::Disabled => None,
        TlsMode::Unverified => Some(
            mysql_async::SslOpts::default()
                .with_danger_accept_invalid_certs(true)
                .with_danger_skip_domain_validation(true),
        ),
        // Through an SSH tunnel the host is the local end of the tunnel;
        // the certificate is checked against the database server's name.
        TlsMode::Verified | TlsMode::Strict => Some(match &params.tls_host {
            Some(host) => mysql_async::SslOpts::default()
                .with_danger_tls_hostname_override(Some(host.clone())),
            None => mysql_async::SslOpts::default(),
        }),
        // See [`open`]: the name is checked again for the certificate's own.
        TlsMode::VerifiedCa => Some(mysql_async::SslOpts::default()),
    };
    // Certificates of the session: its own authority, and the client's.
    let files = &params.tls_files;
    let ssl = ssl.map(|mut ssl| {
        if !files.ca.is_empty() {
            ssl = ssl.with_root_certs(vec![std::path::PathBuf::from(&files.ca).into()]);
        }
        if !files.cert.is_empty() && !files.key.is_empty() {
            ssl = ssl.with_client_identity(Some(mysql_async::ClientIdentity::new(
                std::path::PathBuf::from(&files.cert).into(),
                std::path::PathBuf::from(&files.key).into(),
            )));
        }
        ssl
    });
    mysql_async::OptsBuilder::default()
        .ip_or_hostname(params.host.clone())
        .tcp_port(params.port)
        .user(Some(params.user.clone()))
        .pass(Some(params.password.clone()))
        .db_name(params.database.clone().filter(|db| !db.is_empty()))
        // TCP only: a local socket would bypass the host and port the user
        // entered.
        .prefer_socket(false)
        // Affected rows of an UPDATE count matched rows, also when the new
        // values equal the old ones; saving edits relies on it.
        .client_found_rows(true)
        .ssl_opts(ssl)
        .compression(params.compress.then(mysql_async::Compression::default))
        .enable_cleartext_plugin(params.cleartext_auth)
        .into()
}

/// MariaDB says so in its version string (`11.4.4-MariaDB-ubu2404`);
/// everything else is treated as MySQL.
fn product(version_string: &str) -> Product {
    if version_string.to_ascii_lowercase().contains("mariadb") {
        Product::MariaDb
    } else {
        Product::MySql
    }
}

/// The leading `major.minor.patch` of a version string.
fn version_number(version_string: &str) -> String {
    version_string
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .trim_end_matches('.')
        .to_owned()
}

fn map_error(error: mysql_async::Error, address: &str) -> Error {
    match error {
        mysql_async::Error::Server(e) => Error::Server {
            code: e.code.into(),
            message: e.message,
        },
        mysql_async::Error::Io(mysql_async::IoError::Tls(e)) => Error::Tls(e.to_string()),
        mysql_async::Error::Io(mysql_async::IoError::Io(e)) => Error::Connect {
            address: address.to_owned(),
            message: e.to_string(),
        },
        // The server or the network closed the connection.
        mysql_async::Error::Driver(e @ mysql_async::DriverError::ConnectionClosed) => {
            Error::Connect {
                address: address.to_owned(),
                message: e.to_string(),
            }
        }
        other => Error::Other(other.to_string()),
    }
}

/// The settings an object of a dump is made in. NO_AUTO_CREATE_USER does
/// nothing in a routine, and MySQL 8 does not know it any more.
fn code_settings(
    kind: ObjectKind,
    name: String,
    mode: &str,
    zone: Option<&str>,
) -> sondasql_core::CodeSettings {
    let text = |s: &str| sql::literal(&sondasql_core::Value::Text(s.to_owned()));
    let mode = mode
        .split(',')
        .filter(|m| *m != "NO_AUTO_CREATE_USER")
        .collect::<Vec<_>>()
        .join(",");
    let mut before = format!(
        "SET @SAVED_SQL_MODE = @@SQL_MODE, SQL_MODE = {}",
        text(&mode)
    );
    let mut after = "SET SQL_MODE = @SAVED_SQL_MODE".to_owned();
    if let Some(zone) = zone {
        before += &format!(
            ", @SAVED_TIME_ZONE = @@TIME_ZONE, TIME_ZONE = {}",
            text(zone)
        );
        after += ", TIME_ZONE = @SAVED_TIME_ZONE";
    }
    sondasql_core::CodeSettings {
        kind,
        name,
        before,
        after,
    }
}

/// The values of a row, converted by the kinds of its columns.
fn convert_row(row: mysql_async::Row, kinds: &[values::Kind]) -> Vec<sondasql_core::Value> {
    // `Row::unwrap` hands out the raw values; it does not panic.
    row.unwrap()
        .into_iter()
        .zip(kinds)
        .map(|(value, kind)| values::value(value, *kind))
        .collect()
}

/// Makes the server refuse writes.
const READ_ONLY_SQL: &str = "SET SESSION TRANSACTION READ ONLY";

struct MySqlConnection {
    conn: mysql_async::Conn,
    /// The open transaction, see [`Connection::transaction`].
    transaction: Option<u64>,
    /// Transactions started so far.
    transactions: u64,
    /// The session commits every statement by itself; off after
    /// `SET autocommit = 0`.
    autocommit: bool,
    /// Where it is connected, to stop a statement from another connection.
    params: ConnectParams,
    info: ServerInfo,
    /// `host:port`, for error messages.
    address: String,
}

const TABLES_SQL: &str = "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES \
     WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME";
const ROUTINES_SQL: &str = "SELECT ROUTINE_NAME, ROUTINE_TYPE FROM information_schema.ROUTINES \
     WHERE ROUTINE_SCHEMA = ? ORDER BY ROUTINE_NAME";
const TRIGGERS_SQL: &str = "SELECT TRIGGER_NAME FROM information_schema.TRIGGERS \
     WHERE TRIGGER_SCHEMA = ? ORDER BY TRIGGER_NAME";
const EVENTS_SQL: &str = "SELECT EVENT_NAME FROM information_schema.EVENTS \
     WHERE EVENT_SCHEMA = ? ORDER BY EVENT_NAME";

/// Kind of a row of `information_schema.TABLES` (`BASE TABLE`, `VIEW`,
/// `SYSTEM VIEW`, MariaDB's `SEQUENCE`, ...).
fn table_kind(table_type: &str) -> ObjectKind {
    if table_type.to_ascii_uppercase().contains("VIEW") {
        ObjectKind::View
    } else {
        ObjectKind::Table
    }
}

/// Kind of a row of `information_schema.ROUTINES`; `None` for kinds the
/// tree does not show (MariaDB packages).
fn routine_kind(routine_type: &str) -> Option<ObjectKind> {
    match routine_type.to_ascii_uppercase().as_str() {
        "PROCEDURE" => Some(ObjectKind::Procedure),
        "FUNCTION" => Some(ObjectKind::Function),
        _ => None,
    }
}

/// Tables and views first, then routines, triggers and events; each group
/// by name.
fn sort_objects(objects: &mut [DbObject]) {
    let group = |kind: ObjectKind| match kind {
        ObjectKind::Table | ObjectKind::View => 0,
        ObjectKind::Procedure | ObjectKind::Function => 1,
        ObjectKind::Trigger => 2,
        ObjectKind::Event => 3,
        ObjectKind::Sequence | ObjectKind::Type | ObjectKind::Extension => 4,
    };
    objects.sort_by(|a, b| {
        (group(a.kind), a.name.to_lowercase()).cmp(&(group(b.kind), b.name.to_lowercase()))
    });
}

impl MySqlConnection {
    /// Before a statement of a read-only session: it must be a single one,
    /// and the server refuses writes again, whatever a variable or a
    /// statement before switched on.
    async fn guard_read_only(&mut self, sql: &[u8]) -> Result<(), Error> {
        use sondasql_core::sql::{run, SqlSyntax};
        if !self.params.read_only {
            return Ok(());
        }
        if !run::one_statement(&String::from_utf8_lossy(sql), SqlSyntax::MySql) {
            return Err(Error::Other(run::ONE_STATEMENT.into()));
        }
        self.conn
            .query_drop(READ_ONLY_SQL)
            .await
            .map_err(|e| map_error(e, &self.address))
    }

    /// Runs `sql` and reads all its results.
    async fn run_bytes(&mut self, sql: &[u8], max_rows: usize) -> Result<Vec<QueryOutcome>, Error> {
        let address = &self.address;
        let stop_at = std::str::from_utf8(sql).ok().and_then(|sql| {
            sondasql_core::sql::run::stop_reading_at(
                sql,
                max_rows,
                sondasql_core::sql::SqlSyntax::MySql,
            )
        });
        let id = u64::from(self.conn.id());
        let mut result = self
            .conn
            .query_iter(sql)
            .await
            .map_err(|e| map_error(e, address))?;
        let mut outcomes = Vec::new();
        loop {
            let columns: Vec<mysql_async::Column> = result
                .columns()
                .map(|columns| columns.to_vec())
                .unwrap_or_default();
            if columns.is_empty() {
                outcomes.push(QueryOutcome::Affected {
                    rows: result.affected_rows(),
                    last_insert_id: result.last_insert_id().filter(|id| *id > 0),
                    warnings: result.warnings(),
                });
                // Moves on to the next result, if there is one.
                result
                    .for_each(drop)
                    .await
                    .map_err(|e| map_error(e, address))?;
            } else {
                let kinds: Vec<values::Kind> = columns.iter().map(values::Kind::of).collect();
                let mut rows = Vec::new();
                let mut total = 0u64;
                let mut asked_to_stop = false;
                let mut stopped = false;
                loop {
                    let row = match result.next().await {
                        Ok(Some(row)) => row,
                        Ok(None) => break,
                        // The end of the statement that was stopped here.
                        Err(mysql_async::Error::Server(e)) if asked_to_stop && e.code == 1317 => {
                            stopped = true;
                            break;
                        }
                        Err(e) => return Err(map_error(e, address)),
                    };
                    total += 1;
                    if rows.len() < max_rows {
                        rows.push(convert_row(row, &kinds));
                    }
                    if stop_at == Some(total) {
                        // Without the cancel the result is read to its end.
                        match MySqlDriver.cancel(&self.params, id).await {
                            Ok(()) => asked_to_stop = true,
                            Err(error) => {
                                tracing::debug!("a long result could not be stopped: {error}");
                            }
                        }
                    }
                }
                outcomes.push(QueryOutcome::Rows {
                    rows: ResultSet {
                        columns: columns.iter().map(values::column).collect(),
                        rows,
                    },
                    truncated: total > max_rows as u64,
                    total,
                    stopped,
                });
                if stopped {
                    break;
                }
            }
            if result.is_empty() {
                break;
            }
        }
        Ok(outcomes)
    }

    /// Follows the transaction after `sql` ran with `result`.
    fn follow_transaction(&mut self, sql: &str, result: &Result<Vec<QueryOutcome>, Error>) {
        use sondasql_core::sql::run::{transaction_control, TransactionControl};
        match result {
            Ok(_) => match transaction_control(sql) {
                // A BEGIN in a transaction commits it and starts another.
                Some(TransactionControl::Begin) => {
                    self.transactions += 1;
                    self.transaction = Some(self.transactions);
                }
                Some(TransactionControl::Commit | TransactionControl::Rollback) => {
                    self.transaction = None;
                }
                None if sql::commits_implicitly(sql) => self.transaction = None,
                None => {
                    if let Some(on) = sql::sets_autocommit(sql) {
                        // Switching it on commits what is open.
                        if on && !self.autocommit {
                            self.transaction = None;
                        }
                        self.autocommit = on;
                    } else if !self.autocommit
                        && self.transaction.is_none()
                        && sql::changes_data(sql)
                    {
                        // Without autocommit a change opens one by itself.
                        self.transactions += 1;
                        self.transaction = Some(self.transactions);
                    }
                }
            },
            // A deadlock rolls the whole transaction back.
            Err(Error::Server { code: 1213, .. }) => self.transaction = None,
            Err(_) => {}
        }
    }
}

impl Connection for MySqlConnection {
    fn server_info(&self) -> &ServerInfo {
        &self.info
    }

    fn list_databases(&mut self) -> BoxFuture<'_, Result<Vec<String>, Error>> {
        Box::pin(async move {
            self.conn
                .query::<String, _>("SHOW DATABASES")
                .await
                .map_err(|e| map_error(e, &self.address))
        })
    }

    fn list_objects<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<Vec<DbObject>, Error>> {
        Box::pin(async move {
            let tables: Vec<(String, String)> = self
                .conn
                .exec(TABLES_SQL, (database,))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            let routines: Vec<(String, String)> = self
                .conn
                .exec(ROUTINES_SQL, (database,))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            let triggers: Vec<String> = self
                .conn
                .exec(TRIGGERS_SQL, (database,))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            let events: Vec<String> = self
                .conn
                .exec(EVENTS_SQL, (database,))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            let mut objects: Vec<DbObject> = tables
                .into_iter()
                .map(|(name, kind)| DbObject {
                    name,
                    kind: table_kind(&kind),
                    ..DbObject::default()
                })
                .chain(routines.into_iter().filter_map(|(name, kind)| {
                    routine_kind(&kind).map(|kind| DbObject {
                        name,
                        kind,
                        ..DbObject::default()
                    })
                }))
                .chain(triggers.into_iter().map(|name| DbObject {
                    name,
                    kind: ObjectKind::Trigger,
                    ..DbObject::default()
                }))
                .chain(events.into_iter().map(|name| DbObject {
                    name,
                    kind: ObjectKind::Event,
                    ..DbObject::default()
                }))
                .collect();
            sort_objects(&mut objects);
            Ok(objects)
        })
    }

    fn select_page<'a>(&'a mut self, query: &'a PageQuery) -> BoxFuture<'a, Result<Page, Error>> {
        Box::pin(async move {
            let sql = sql::page_sql(query);
            // The filter is typed text: a condition and nothing more.
            let syntax = sondasql_core::sql::SqlSyntax::MySql;
            if sondasql_core::sql::split::split_with(&sql, syntax).len() > 1 {
                return Err(Error::Other(sondasql_core::sql::run::ONE_STATEMENT.into()));
            }
            self.guard_read_only(sql.as_bytes()).await?;
            let address = &self.address;
            let result = self
                .conn
                .query_iter(sql)
                .await
                .map_err(|e| map_error(e, address))?;
            let columns: Vec<mysql_async::Column> = result
                .columns()
                .map(|columns| columns.to_vec())
                .unwrap_or_default();
            let raw_rows: Vec<mysql_async::Row> = result
                .collect_and_drop()
                .await
                .map_err(|e| map_error(e, address))?;
            let kinds: Vec<values::Kind> = columns.iter().map(values::Kind::of).collect();
            let limit = usize::try_from(query.limit).unwrap_or(usize::MAX);
            let has_more = raw_rows.len() > limit;
            let rows = raw_rows
                .into_iter()
                .take(limit)
                .map(|row| convert_row(row, &kinds))
                .collect();
            Ok(Page {
                rows: ResultSet {
                    columns: columns.iter().map(values::column).collect(),
                    rows,
                },
                has_more,
            })
        })
    }

    fn connection_id(&self) -> u64 {
        u64::from(self.conn.id())
    }

    fn transaction(&self) -> Option<u64> {
        self.transaction
    }

    fn autocommit(&self) -> bool {
        self.autocommit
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
            let address = &self.address;
            // The query timeout of the session is for queries, not for a
            // table that takes long to write to a file.
            let no_limit = match self.info.product {
                Product::MariaDb => "SET SESSION max_statement_time = 0",
                _ => "SET SESSION max_execution_time = 0",
            };
            if let Err(error) = self.conn.query_drop(no_limit).await {
                tracing::debug!("the query timeout stays for the export: {error}");
            }
            let id = u64::from(self.conn.id());
            let sql = format!(
                "SELECT {} FROM {}.{}",
                sondasql_core::column_list(dump, sql::quote_ident),
                sql::quote_ident(database),
                sql::quote_ident(table)
            );
            let mut result = self
                .conn
                .query_iter(sql)
                .await
                .map_err(|e| map_error(e, address))?;
            let columns: Vec<mysql_async::Column> = result
                .columns()
                .map(|columns| columns.to_vec())
                .unwrap_or_default();
            let kinds: Vec<values::Kind> = columns.iter().map(values::Kind::of).collect();
            let shown: Vec<sondasql_core::Column> = columns.iter().map(values::column).collect();
            let part = |rows| ResultSet {
                columns: shown.clone(),
                rows,
            };
            let mut rows = Vec::with_capacity(chunk);
            while let Some(row) = result.next().await.map_err(|e| map_error(e, address))? {
                rows.push(convert_row(row, &kinds));
                if rows.len() == chunk && !take(part(std::mem::take(&mut rows))) {
                    // The rest would still have to be read.
                    MySqlDriver.cancel(&self.params, id).await?;
                    while let Ok(Some(_)) = result.next().await {}
                    return Ok(true);
                }
            }
            // Also without rows, for the names of the columns.
            take(part(rows));
            Ok(true)
        })
    }

    fn begin_snapshot<'a>(&'a mut self, _: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            for sql in [
                "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ",
                "START TRANSACTION WITH CONSISTENT SNAPSHOT",
            ] {
                self.conn
                    .query_drop(sql)
                    .await
                    .map_err(|e| map_error(e, &self.address))?;
            }
            Ok(())
        })
    }

    fn end_snapshot<'a>(&'a mut self, _: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            self.conn
                .query_drop("COMMIT")
                .await
                .map_err(|e| map_error(e, &self.address))
        })
    }

    fn use_database<'a>(&'a mut self, database: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            self.conn
                .query_drop(format!("USE {}", sql::quote_ident(database)))
                .await
                .map_err(|e| map_error(e, &self.address))
        })
    }

    fn execute<'a>(
        &'a mut self,
        sql: &'a str,
        max_rows: usize,
    ) -> BoxFuture<'a, Result<Vec<QueryOutcome>, Error>> {
        self.execute_bytes(sql.as_bytes(), max_rows)
    }

    fn execute_bytes<'a>(
        &'a mut self,
        sql: &'a [u8],
        max_rows: usize,
    ) -> BoxFuture<'a, Result<Vec<QueryOutcome>, Error>> {
        Box::pin(async move {
            self.guard_read_only(sql).await?;
            let result = self.run_bytes(sql, max_rows).await;
            self.follow_transaction(&String::from_utf8_lossy(sql), &result);
            result
        })
    }

    fn database_columns<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<Vec<(String, String)>, Error>> {
        Box::pin(async move {
            self.conn
                .exec(structure::DATABASE_COLUMNS_SQL, (database,))
                .await
                .map_err(|e| map_error(e, &self.address))
        })
    }

    fn table_columns<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ColumnInfo>, Error>> {
        Box::pin(async move {
            let rows: Vec<structure::ColumnRow> = self
                .conn
                .exec(structure::COLUMNS_SQL, (database, table))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            Ok(rows.into_iter().map(structure::column).collect())
        })
    }

    fn table_indexes<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<IndexInfo>, Error>> {
        Box::pin(async move {
            let rows: Vec<structure::IndexRow> = self
                .conn
                .exec(structure::INDEXES_SQL, (database, table))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            Ok(structure::indexes(rows))
        })
    }

    fn table_foreign_keys<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ForeignKeyInfo>, Error>> {
        Box::pin(async move {
            let rows: Vec<structure::ForeignKeyRow> = self
                .conn
                .exec(structure::FOREIGN_KEYS_SQL, (database, table))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            Ok(structure::foreign_keys(rows))
        })
    }

    fn table_references<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ForeignKeyInfo>, Error>> {
        Box::pin(async move {
            let rows: Vec<structure::ForeignKeyRow> = self
                .conn
                .exec(structure::REFERENCES_SQL, (database, table))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            Ok(structure::references(rows))
        })
    }

    fn database_tables<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<BTreeMap<String, TableParts>, Error>> {
        Box::pin(async move {
            let names: Vec<(String, String)> = self
                .conn
                .exec(TABLES_SQL, (database,))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            let mut tables = names
                .into_iter()
                .filter(|(_, kind)| table_kind(kind) == ObjectKind::Table)
                .map(|(name, _)| (name, TableParts::default()))
                .collect();
            let columns = self
                .conn
                .exec(structure::DIAGRAM_COLUMNS_SQL, (database,))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            let unique = self
                .conn
                .exec(structure::DIAGRAM_UNIQUE_SQL, (database,))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            let keys = self
                .conn
                .exec(structure::DIAGRAM_KEYS_SQL, (database,))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            let rules = self
                .conn
                .exec(structure::DIAGRAM_RULES_SQL, (database,))
                .await
                .map_err(|e| map_error(e, &self.address))?;
            structure::fill_tables(&mut tables, columns, unique, keys, rules);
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
            let qualified = format!("{}.{}", sql::quote_ident(database), sql::quote_ident(name));
            let (statement, column) = structure::show_create(kind, &qualified);
            let row: Option<mysql_async::Row> = self
                .conn
                .query_first(statement)
                .await
                .map_err(|e| map_error(e, &self.address))?;
            // Without enough rights the server answers with NULL.
            row.and_then(|row| row.get::<Option<String>, _>(column).flatten())
                .ok_or_else(|| {
                    Error::Other(format!("the server did not show the {column} statement"))
                })
        })
    }

    fn dump_extras<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<sondasql_core::DumpExtras, Error>> {
        Box::pin(async move {
            // Several triggers of one event fire in the order they were
            // made in, unless they say otherwise.
            let triggers = self
                .conn
                .exec(
                    "SELECT TRIGGER_NAME FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = ? \
                     ORDER BY EVENT_OBJECT_TABLE, EVENT_MANIPULATION, ACTION_TIMING, ACTION_ORDER",
                    (database,),
                )
                .await
                .map_err(|e| map_error(e, &self.address))?;
            // Each keeps the mode it was made in, an event its time zone too.
            let modes: Vec<(String, String, String, Option<String>)> = self
                .conn
                .exec(
                    "SELECT ROUTINE_TYPE, ROUTINE_NAME, SQL_MODE, NULL \
                     FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ? \
                     UNION ALL SELECT 'TRIGGER', TRIGGER_NAME, SQL_MODE, NULL \
                     FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = ? \
                     UNION ALL SELECT 'EVENT', EVENT_NAME, SQL_MODE, TIME_ZONE \
                     FROM information_schema.EVENTS WHERE EVENT_SCHEMA = ?",
                    (database, database, database),
                )
                .await
                .map_err(|e| map_error(e, &self.address))?;
            let settings = modes
                .into_iter()
                .filter_map(|(kind, name, mode, zone)| {
                    let kind = match kind.as_str() {
                        "PROCEDURE" => ObjectKind::Procedure,
                        "FUNCTION" => ObjectKind::Function,
                        "TRIGGER" => ObjectKind::Trigger,
                        "EVENT" => ObjectKind::Event,
                        _ => return None,
                    };
                    Some(code_settings(kind, name, &mode, zone.as_deref()))
                })
                .collect();
            Ok(sondasql_core::DumpExtras {
                settings,
                triggers,
                ..Default::default()
            })
        })
    }

    fn close(self: Box<Self>) -> BoxFuture<'static, Result<(), Error>> {
        Box::pin(async move {
            self.conn
                .disconnect()
                .await
                .map_err(|e| Error::Other(e.to_string()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_product() {
        assert_eq!(product("11.4.4-MariaDB-ubu2404"), Product::MariaDb);
        assert_eq!(product("10.6.21-mariadb-log"), Product::MariaDb);
        assert_eq!(product("8.4.3"), Product::MySql);
        assert_eq!(product("8.0.40-0ubuntu0.24.04.1"), Product::MySql);
    }

    #[test]
    fn object_kinds() {
        assert_eq!(table_kind("BASE TABLE"), ObjectKind::Table);
        assert_eq!(table_kind("VIEW"), ObjectKind::View);
        assert_eq!(table_kind("SYSTEM VIEW"), ObjectKind::View);
        assert_eq!(table_kind("SEQUENCE"), ObjectKind::Table);
        assert_eq!(routine_kind("PROCEDURE"), Some(ObjectKind::Procedure));
        assert_eq!(routine_kind("function"), Some(ObjectKind::Function));
        assert_eq!(routine_kind("PACKAGE"), None);
    }

    #[test]
    fn names_of_certificates_from_errors() {
        assert_eq!(
            certificate_name(
                "invalid peer certificate: certificate not valid for name \"127.0.0.1\"; \
                 certificate is only valid for DnsName(\"db.example.test\") or DnsName(\"db\")"
            )
            .as_deref(),
            Some("db.example.test")
        );
        assert_eq!(
            certificate_name("invalid peer certificate: UnknownIssuer"),
            None
        );
    }

    #[test]
    fn objects_are_grouped_and_sorted() {
        let object = |name: &str, kind| DbObject {
            name: name.into(),
            kind,
            ..DbObject::default()
        };
        let mut objects = vec![
            object("zeta", ObjectKind::Procedure),
            object("orders", ObjectKind::Table),
            object("Customers", ObjectKind::Table),
            object("alpha", ObjectKind::Function),
            object("v_summary", ObjectKind::View),
        ];
        sort_objects(&mut objects);
        let names: Vec<_> = objects.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, ["Customers", "orders", "v_summary", "alpha", "zeta"]);
    }

    #[test]
    fn extracts_the_version_number() {
        assert_eq!(version_number("11.4.4-MariaDB-ubu2404"), "11.4.4");
        assert_eq!(version_number("8.4.3"), "8.4.3");
        assert_eq!(version_number("8.0.40-0ubuntu0.24.04.1"), "8.0.40");
        assert_eq!(version_number(""), "");
    }

    #[test]
    fn options_follow_the_parameters() {
        let params = ConnectParams {
            host: "db".into(),
            port: 3307,
            user: "tester".into(),
            password: "pw".into(),
            database: Some(String::new()),
            tls: TlsMode::Unverified,
            read_only: false,
            ..ConnectParams::default()
        };
        let opts = options(&params);
        assert_eq!(opts.ip_or_hostname(), "db");
        assert_eq!(opts.tcp_port(), 3307);
        assert_eq!(opts.user(), Some("tester"));
        assert_eq!(opts.db_name(), None, "an empty database means none");
        assert!(!opts.prefer_socket());
        let ssl = opts.ssl_opts().expect("TLS requested");
        assert!(ssl.accept_invalid_certs());

        let plain = options(&ConnectParams {
            tls: TlsMode::Disabled,
            ..params
        });
        assert!(plain.ssl_opts().is_none());
    }

    #[tokio::test]
    async fn unreachable_server_is_a_connect_error() {
        // Port 9 (discard) is closed on practically every machine.
        let params = ConnectParams {
            host: "127.0.0.1".into(),
            port: 9,
            user: "tester".into(),
            password: String::new(),
            database: None,
            tls: TlsMode::Disabled,
            read_only: false,
            ..ConnectParams::default()
        };
        let error = MySqlDriver.connect(&params).await.err().expect("must fail");
        assert!(
            matches!(error, Error::Connect { .. } | Error::Timeout(_)),
            "{error:?}"
        );
    }
}
