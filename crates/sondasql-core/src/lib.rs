//! Shared types, the `Driver` interface and everything else of SondaSQL
//! that is not user interface: settings, saved sessions, passwords, query
//! history, texts of the user interface, SQL text handling, export and the
//! background worker that talks to the
//! servers.
//! Database specific crates implement the interface; the user interface
//! only knows this crate.

pub mod clipboard;
pub mod config;
pub mod copy;
pub mod csv_import;
pub mod data_compare;
pub mod design;
pub mod diagram;
pub mod drivers;
pub mod dump;
pub mod edit;
pub mod editors;
pub mod excel;
pub mod explain;
pub mod export;
pub mod favorites;
pub mod heidisql;
pub mod history;
pub mod i18n;
pub mod import;
pub mod log;
pub mod maintenance;
pub mod namespace;
pub mod objects;
pub mod paths;
pub mod private;
pub mod search;
pub mod secrets;
pub mod sql;
pub mod sql_file;
pub mod ssh;
pub mod structure;
pub mod summary;
pub mod table_guess;
pub mod update;
pub mod users;
pub mod worker;
pub mod xlsx;

use std::fmt;
use std::future::Future;
use std::pin::Pin;

use serde::{Deserialize, Serialize};

/// Name of the application shown in the window title, menus and dialogs,
/// and used for its data folder and the password store.
pub const APP_NAME: &str = "SondaSQL";

/// Home page of the project.
pub const REPOSITORY_URL: &str = "https://github.com/Pascold/SondaSQL";

/// Author shown in the About window.
pub const AUTHOR: &str = "Pascal Walski (Pascold)";

/// A boxed future that can move between threads. Driver methods return it so
/// that drivers can be used as trait objects.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Errors reported by drivers.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum Error {
    /// The server could not be reached, or the connection broke.
    #[error("cannot connect to {address}: {message}")]
    Connect { address: String, message: String },
    /// The server answered with an error.
    #[error("{message} (error {code})")]
    Server { code: u32, message: String },
    /// The TLS handshake failed, for example because of the certificate.
    #[error("TLS: {0}")]
    Tls(String),
    /// The server did not answer in time.
    #[error("no answer within {0} seconds")]
    Timeout(u64),
    #[error("{0}")]
    Other(String),
}

/// How the connection is encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TlsMode {
    /// Plain connection.
    #[default]
    Disabled,
    /// Encrypted, but the server certificate is not checked. Protects
    /// against eavesdropping, not against an impostor server.
    Unverified,
    /// Encrypted, and the certificate must be valid for the host name.
    Verified,
    /// Encrypted, and the certificate must come from a trusted authority,
    /// whatever host name it is for.
    VerifiedCa,
    /// Encrypted from the first byte, with a valid certificate: the strict
    /// mode of SQL Server 2022 and later.
    Strict,
}

/// Certificates of a TLS connection besides the system's: files in PEM.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TlsFiles {
    /// The authority that signed the server's certificate, trusted next to
    /// the usual ones; empty for none.
    pub ca: String,
    /// The certificate and private key the client shows, for servers that
    /// ask for one; empty for none.
    pub cert: String,
    pub key: String,
}

/// What runs on every new connection of a session, after it opens.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionSetup {
    /// Use the time zone of this computer for dates and times.
    pub client_time_zone: bool,
    /// Statements stop after this many seconds; 0 for no limit.
    pub query_timeout: u32,
    /// A file of SQL statements run on every new connection; empty for
    /// none.
    pub startup_script: String,
    /// Seconds without work after which the connection is checked, so it
    /// stays open; 0 for never.
    pub keepalive: u32,
    /// Start in manual commit mode, see [`worker::Command::SetManualCommit`].
    pub manual_commit: bool,
    /// Where statements are written down, if anywhere.
    pub log: Option<log::QueryLog>,
}

impl SessionSetup {
    /// The offset of this computer's time zone now, such as `+01:00`.
    pub fn utc_offset() -> String {
        let seconds = jiff::ZonedDateTime::now().offset().seconds();
        let sign = if seconds < 0 { '-' } else { '+' };
        let minutes = seconds.unsigned_abs() / 60;
        format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
    }

    /// The name of this computer's time zone, such as `Europe/Warsaw`, if
    /// the system tells it.
    pub fn time_zone_name() -> Option<String> {
        jiff::tz::TimeZone::system().iana_name().map(str::to_owned)
    }
}

/// Everything a driver needs to open a connection. It can be read from the
/// user interface, but never written back, so the password does not travel
/// further than needed.
#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectParams {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    /// Database selected after connecting.
    pub database: Option<String>,
    pub tls: TlsMode,
    /// Only statements that read are run, and the server refuses writes
    /// (`SET SESSION TRANSACTION READ ONLY` in MariaDB and MySQL).
    #[serde(default)]
    pub read_only: bool,
    /// The SSH server the connection goes through; `host` and `port` are
    /// then the database server as the SSH server sees it.
    #[serde(default)]
    pub ssh: Option<ssh::SshParams>,
    /// The name the server's certificate must be valid for when `host` is
    /// not it, as through an SSH tunnel; set by the worker.
    #[serde(skip)]
    pub tls_host: Option<String>,
    #[serde(default)]
    pub tls_files: TlsFiles,
    /// Compress what goes between client and server (MariaDB and MySQL).
    #[serde(default)]
    pub compress: bool,
    /// Allow sending the password in clear text when the server asks for it,
    /// as with PAM or LDAP (MariaDB and MySQL); only safe with TLS.
    #[serde(default)]
    pub cleartext_auth: bool,
    #[serde(default)]
    pub setup: SessionSetup,
}

impl ConnectParams {
    /// `host:port`, for messages.
    pub fn address(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// Never prints the password, so parameters can be logged safely.
impl fmt::Debug for ConnectParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectParams")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("password", &"***")
            .field("database", &self.database)
            .field("tls", &self.tls)
            .field("read_only", &self.read_only)
            .field("ssh", &self.ssh)
            .field("tls_host", &self.tls_host)
            .field("tls_files", &self.tls_files)
            .field("compress", &self.compress)
            .field("cleartext_auth", &self.cleartext_auth)
            .field("setup", &self.setup)
            .finish()
    }
}

/// The database server product behind a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Product {
    MariaDb,
    MySql,
    PostgreSql,
    Sqlite,
    SqlServer,
}

impl Product {
    pub fn name(self) -> &'static str {
        match self {
            Product::MariaDb => "MariaDB",
            Product::MySql => "MySQL",
            Product::PostgreSql => "PostgreSQL",
            Product::Sqlite => "SQLite",
            Product::SqlServer => "Microsoft SQL Server",
        }
    }
}

/// Where a driver's database lives.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DriverKind {
    /// A server reached by host and port, with a user and a password.
    #[default]
    Server,
    /// A file on this computer (SQLite); the session's host is its path.
    File,
}

/// A schema inside a database, for drivers whose databases have them
/// (PostgreSQL). `namespace` names it wherever a database is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schema {
    pub name: String,
    pub namespace: String,
}

/// What the server told about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub product: Product,
    /// Version number, for example `11.4.4`.
    pub version: String,
    /// The full version string, for example `11.4.4-MariaDB-ubu2404`.
    pub version_string: String,
    /// Whether the connection is encrypted.
    pub tls: bool,
}

impl fmt::Display for ServerInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.product.name(), self.version)
    }
}

/// Kind of a database object.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ObjectKind {
    Table,
    #[default]
    View,
    Procedure,
    Function,
    Trigger,
    /// A statement the server runs on a schedule (MySQL and MariaDB events).
    Event,
    /// A sequence of numbers that no column owns (PostgreSQL, SQL Server).
    Sequence,
    /// A type of its own: an enum, a domain, a composite type or a range
    /// (PostgreSQL).
    Type,
    /// An extension installed in a schema (PostgreSQL).
    Extension,
}

/// A table, view or routine inside a database.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbObject {
    pub name: String,
    pub kind: ObjectKind,
    /// What else the tree tells about it, empty for nothing:
    /// [`DETAIL_MATERIALIZED`] for a view, [`DETAIL_AGGREGATE`] for a
    /// function, `enum`, `domain`, `composite` or
    /// `range` for a type.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// The [`DbObject::detail`] of a materialized view.
pub const DETAIL_MATERIALIZED: &str = "materialized";

/// The [`DbObject::detail`] of an aggregate function.
pub const DETAIL_AGGREGATE: &str = "aggregate";

/// A value in a result. Dates and times keep the server's text, so values
/// such as `0000-00-00` survive unchanged.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    UInt(u64),
    Float(f64),
    /// Exact decimal number as text, for example `12.50`.
    Decimal(String),
    Text(String),
    Bytes(Vec<u8>),
    Date(String),
    Time(String),
    DateTime(String),
}

impl Value {
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// Numbers are shown right-aligned.
    pub fn is_number(&self) -> bool {
        matches!(
            self,
            Value::Int(_) | Value::UInt(_) | Value::Float(_) | Value::Decimal(_)
        )
    }

    /// The full value as text: `NULL` for null, `0x…` hex for bytes.
    pub fn to_text(&self) -> String {
        match self {
            Value::Null => "NULL".into(),
            Value::Int(v) => v.to_string(),
            Value::UInt(v) => v.to_string(),
            Value::Float(v) => v.to_string(),
            Value::Decimal(s)
            | Value::Text(s)
            | Value::Date(s)
            | Value::Time(s)
            | Value::DateTime(s) => s.clone(),
            Value::Bytes(bytes) => {
                let mut text = String::with_capacity(2 + bytes.len() * 2);
                text.push_str("0x");
                for byte in bytes {
                    text.push_str(&format!("{byte:02X}"));
                }
                text
            }
        }
    }

    /// A short single-line text for a grid cell: line breaks become
    /// spaces, and long texts and byte strings are cut.
    pub fn to_cell_text(&self, max_chars: usize) -> String {
        let text = match self {
            Value::Bytes(bytes) if bytes.len() > max_chars / 2 => {
                let shown = Value::Bytes(bytes[..max_chars / 2].to_vec()).to_text();
                return format!("{shown}… ({} B)", bytes.len());
            }
            other => other.to_text(),
        };
        let mut line: String = text
            .chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .take(max_chars)
            .collect();
        if text.chars().count() > max_chars {
            line.push('…');
        }
        line
    }
}

/// The form of a [`Value`] outside Rust: `{"type": "int", "value": "-5"}`.
/// Whole numbers are text, because JavaScript numbers lose precision above
/// 2^53, and bytes are hex text without `0x`.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "lowercase")]
enum ValueRepr<'a> {
    Null,
    Int(std::borrow::Cow<'a, str>),
    UInt(std::borrow::Cow<'a, str>),
    Float(f64),
    Decimal(std::borrow::Cow<'a, str>),
    Text(std::borrow::Cow<'a, str>),
    Bytes(std::borrow::Cow<'a, str>),
    Date(std::borrow::Cow<'a, str>),
    Time(std::borrow::Cow<'a, str>),
    DateTime(std::borrow::Cow<'a, str>),
}

impl Serialize for Value {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use std::borrow::Cow::{Borrowed, Owned};
        let repr = match self {
            Value::Null => ValueRepr::Null,
            Value::Int(v) => ValueRepr::Int(Owned(v.to_string())),
            Value::UInt(v) => ValueRepr::UInt(Owned(v.to_string())),
            Value::Float(v) => ValueRepr::Float(*v),
            Value::Decimal(s) => ValueRepr::Decimal(Borrowed(s)),
            Value::Text(s) => ValueRepr::Text(Borrowed(s)),
            Value::Bytes(_) => ValueRepr::Bytes(Owned(self.to_text().split_off(2))),
            Value::Date(s) => ValueRepr::Date(Borrowed(s)),
            Value::Time(s) => ValueRepr::Time(Borrowed(s)),
            Value::DateTime(s) => ValueRepr::DateTime(Borrowed(s)),
        };
        repr.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        Ok(match ValueRepr::deserialize(deserializer)? {
            ValueRepr::Null => Value::Null,
            ValueRepr::Int(s) => Value::Int(s.parse().map_err(D::Error::custom)?),
            ValueRepr::UInt(s) => Value::UInt(s.parse().map_err(D::Error::custom)?),
            ValueRepr::Float(v) => Value::Float(v),
            ValueRepr::Decimal(s) => Value::Decimal(s.into_owned()),
            ValueRepr::Text(s) => Value::Text(s.into_owned()),
            ValueRepr::Bytes(s) => Value::Bytes(from_hex(&s).map_err(D::Error::custom)?),
            ValueRepr::Date(s) => Value::Date(s.into_owned()),
            ValueRepr::Time(s) => Value::Time(s.into_owned()),
            ValueRepr::DateTime(s) => Value::DateTime(s.into_owned()),
        })
    }
}

/// The bytes of hexadecimal digits, as [`Value::Bytes`] is written.
pub fn from_hex(text: &str) -> Result<Vec<u8>, String> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        let start: String = text.chars().take(40).collect();
        return Err(format!("not a hex byte string: {start}"));
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|e| e.to_string()))
        .collect()
}

/// A column of a result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub name: String,
    /// Type as the server names it, for example `VARCHAR` or `INT UNSIGNED`.
    pub type_name: String,
    /// The column of a table the values come from, where the server says
    /// so; `None` for expressions and where it does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ColumnSource>,
    /// The server fills it and takes no value for it: an identity, a
    /// computed column or a row version of SQL Server.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

/// The column of a table that a column of a result shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnSource {
    /// The database of the table as the tree names it (in PostgreSQL its
    /// database and schema, see [`Connection::list_objects`]).
    pub database: String,
    pub table: String,
    /// The column's name in the table.
    pub column: String,
}

/// The table whose rows a result shows, if its rows can be edited by the
/// columns of that table: every column comes from the same table under its
/// own name, and no column comes twice.
pub fn source_table(columns: &[Column]) -> Option<(&str, &str)> {
    let first = columns.first()?.source.as_ref()?;
    let mut seen = std::collections::BTreeSet::new();
    for column in columns {
        let source = column.source.as_ref()?;
        if source.database != first.database
            || source.table != first.table
            || !source.column.eq_ignore_ascii_case(&column.name)
            || !seen.insert(source.column.to_lowercase())
        {
            return None;
        }
    }
    Some((&first.database, &first.table))
}

/// Rows of a query.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultSet {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Value>>,
}

/// Sorting of a table page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SortOrder {
    pub column: String,
    pub descending: bool,
}

/// One page of a table's rows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageQuery {
    pub database: String,
    pub table: String,
    /// A `WHERE` condition written by the user, without the keyword.
    pub filter: Option<String>,
    pub order: Option<SortOrder>,
    /// The primary key, which makes the order of the rows certain: without
    /// it a server may send them in another order each time, and pages
    /// repeat or miss rows. Empty for the key the worker finds.
    #[serde(default)]
    pub key: Vec<String>,
    /// For a dump: only these columns, and only the rows the table keeps
    /// itself, without those of its partitions.
    #[serde(skip)]
    pub dump: Option<Vec<String>>,
    pub offset: u64,
    pub limit: u64,
}

/// The columns of a `SELECT`: `columns`, or all.
pub fn column_list(columns: Option<&[String]>, quote: impl Fn(&str) -> String) -> String {
    match columns {
        Some(columns) if !columns.is_empty() => {
            let quoted: Vec<String> = columns.iter().map(|c| quote(c)).collect();
            quoted.join(", ")
        }
        _ => "*".into(),
    }
}

impl PageQuery {
    /// The `ORDER BY` line: the column the user sorts by, then the key, in
    /// the same direction so that one index can serve both. Empty when
    /// there is nothing to sort by.
    pub fn order_by(&self, quote: impl Fn(&str) -> String) -> String {
        let descending = self.order.as_ref().is_some_and(|o| o.descending);
        let direction = if descending { "DESC" } else { "ASC" };
        let chosen = self.order.as_ref().map(|o| o.column.as_str());
        let key = self.key.iter().map(String::as_str);
        let columns: Vec<String> = chosen
            .into_iter()
            .chain(key.filter(|column| Some(*column) != chosen))
            .map(|column| format!("{} {direction}", quote(column)))
            .collect();
        if columns.is_empty() {
            String::new()
        } else {
            format!("\nORDER BY {}", columns.join(", "))
        }
    }
}

/// The answer to a [`PageQuery`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub rows: ResultSet,
    /// More rows follow this page.
    pub has_more: bool,
}

/// A column of a table or view, as the server describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    /// Full type, for example `varchar(50)` or `int(10) unsigned`.
    pub data_type: String,
    pub nullable: bool,
    /// Default as the server shows it; `None` when there is none.
    pub default: Option<String>,
    /// For example `auto_increment` or `on update current_timestamp()`.
    pub extra: String,
    pub collation: Option<String>,
    pub comment: String,
}

impl ColumnInfo {
    /// The server computes the value, so none can be written. A default
    /// (`DEFAULT_GENERATED` of MySQL) and an identity take values.
    pub fn is_generated(&self) -> bool {
        let extra = self.extra.to_ascii_uppercase();
        [
            "STORED GENERATED",
            "VIRTUAL GENERATED",
            "PERSISTENT GENERATED",
            "GENERATED STORED",
            "GENERATED VIRTUAL",
            "GENERATED ALWAYS AS (",
            "GENERATED ALWAYS AS ROW",
            "GENERATED ALWAYS AS TRANSACTION_ID",
            "GENERATED ALWAYS AS SEQUENCE_NUMBER",
            "ROWVERSION",
        ]
        .iter()
        .any(|words| extra.contains(words))
    }
}

/// An index of a table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub primary: bool,
    pub unique: bool,
    /// Index method, for example `BTREE` or `FULLTEXT`.
    pub method: String,
    /// Columns in index order; an expression index shows its expression.
    pub columns: Vec<String>,
}

/// A foreign key of a table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub referenced_database: String,
    pub referenced_table: String,
    pub referenced_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
}

/// Everything the Structure tab shows of an object.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableStructure {
    pub columns: Vec<ColumnInfo>,
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    /// Foreign keys of other tables that point at this one (see
    /// [`Connection::table_references`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_by: Vec<ForeignKeyInfo>,
    /// The `CREATE` statement the server shows for the object.
    pub create_statement: String,
    /// The statements that make the triggers of a table, for databases
    /// whose table designer rebuilds tables (SQLite); empty otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<String>,
}

/// What a dump needs besides the objects it writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DumpExtras {
    /// Statements before every object, such as the extensions the tables
    /// use.
    pub before: Vec<String>,
    /// Statements right after the `CREATE` of a table, by table, such as
    /// making it a hypertable of TimescaleDB.
    pub after_table: std::collections::BTreeMap<String, Vec<String>>,
    /// Statements after all rows, such as attaching partitions, with the
    /// tables each one needs.
    pub at_end: Vec<(Vec<String>, String)>,
    /// Statements that set the counters of a table once it has its rows, by
    /// table.
    pub counters: std::collections::BTreeMap<String, Vec<String>>,
    /// Statements after everything else, such as row level security, with
    /// the objects each one needs.
    pub protection: Vec<(Vec<String>, String)>,
    /// Statements that give the privileges on the objects, with the objects
    /// each one needs: none for those of the whole database.
    pub privileges: Vec<(Vec<String>, String)>,
    /// Tables whose rows are in others, each with one of those: a
    /// partitioned table and a partition of it. They are written together
    /// and the partitioned table first.
    pub parts: Vec<(String, String)>,
    /// Tables that another one makes and fills, such as those behind a
    /// full-text table of SQLite.
    pub skip: Vec<String>,
    /// Triggers in the order they fire in; empty when it does not matter.
    pub triggers: Vec<String>,
    /// What the session needs while a routine, trigger or event is made.
    pub settings: Vec<CodeSettings>,
}

/// The statements around the `CREATE` of an object that keeps settings of
/// the session it is made in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeSettings {
    pub kind: ObjectKind,
    pub name: String,
    pub before: String,
    pub after: String,
}

/// What one result of a statement was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum QueryOutcome {
    /// A result with rows, such as from `SELECT`.
    Rows {
        rows: ResultSet,
        /// The server sent more rows than were kept.
        truncated: bool,
        /// How many rows the server sent.
        total: u64,
        /// Reading stopped before the end, see
        /// [`sql::run::stop_reading_at`]: there are more than `total`.
        #[serde(default)]
        stopped: bool,
    },
    /// A statement without rows, such as `UPDATE`.
    Affected {
        rows: u64,
        last_insert_id: Option<u64>,
        warnings: u16,
    },
    /// What the server said meanwhile, such as the texts of `PRINT` in
    /// SQL Server.
    Messages { lines: Vec<String> },
}

/// An open connection to a server.
pub trait Connection: Send {
    fn server_info(&self) -> &ServerInfo;

    /// Names of the databases (schemas) the user can see, in the server's
    /// order.
    fn list_databases(&mut self) -> BoxFuture<'_, Result<Vec<String>, Error>>;

    /// Tables, views and routines of `database`: tables and views first,
    /// each group sorted by name.
    fn list_objects<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<Vec<DbObject>, Error>>;

    /// One page of a table or view.
    fn select_page<'a>(&'a mut self, query: &'a PageQuery) -> BoxFuture<'a, Result<Page, Error>>;

    /// Server-side id of this connection, used to cancel its query from
    /// another connection.
    fn connection_id(&self) -> u64;

    /// The transaction open on this connection, if any: started by `BEGIN`
    /// and ended by `COMMIT`, `ROLLBACK` or whatever the server ends it
    /// with (in MySQL a `CREATE`, `ALTER` or `DROP` commits it). The number
    /// tells a new transaction from the one before.
    fn transaction(&self) -> Option<u64> {
        None
    }

    /// The server commits every statement by itself; false after
    /// `SET autocommit = 0` in MariaDB and MySQL.
    fn autocommit(&self) -> bool {
        true
    }

    /// Prepares the connection for an import of many statements. True if
    /// they should run in transactions of many, as the server waits for the
    /// disk at each commit.
    fn begin_import(&mut self) -> BoxFuture<'_, Result<bool, Error>> {
        Box::pin(async { Ok(false) })
    }

    /// Reads every row of `table` with one statement and hands them to
    /// `take`, `chunk` at a time, until it returns false. False if this
    /// connection cannot do it, and nothing was read. `dump` is as in
    /// [`PageQuery::dump`].
    fn read_table<'a>(
        &'a mut self,
        _database: &'a str,
        _table: &'a str,
        _dump: Option<&'a [String]>,
        _chunk: usize,
        _take: &'a mut (dyn FnMut(ResultSet) -> bool + Send),
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async { Ok(false) })
    }

    /// Starts a transaction that only reads and sees `database` as it is
    /// now, for an export: what others change meanwhile does not show.
    fn begin_snapshot<'a>(&'a mut self, _database: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }

    /// Ends the transaction of [`Connection::begin_snapshot`].
    fn end_snapshot<'a>(&'a mut self, _database: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }

    /// Makes `database` the default database of this connection.
    fn use_database<'a>(&'a mut self, database: &'a str) -> BoxFuture<'a, Result<(), Error>>;

    /// Runs one statement. A statement can give several results (a
    /// procedure call, for example); each keeps at most `max_rows` rows.
    fn execute<'a>(
        &'a mut self,
        sql: &'a str,
        max_rows: usize,
    ) -> BoxFuture<'a, Result<Vec<QueryOutcome>, Error>>;

    /// The results a statement gave before it failed, where a statement can
    /// (a batch of SQL Server goes through many); asked for after an error.
    fn take_partial(&mut self) -> Vec<QueryOutcome> {
        Vec::new()
    }

    /// Runs one statement given as bytes: a script can hold text that is not
    /// UTF-8, such as binary data in a dump. Drivers that cannot send bytes
    /// run UTF-8 statements and refuse the rest.
    fn execute_bytes<'a>(
        &'a mut self,
        sql: &'a [u8],
        max_rows: usize,
    ) -> BoxFuture<'a, Result<Vec<QueryOutcome>, Error>> {
        match std::str::from_utf8(sql) {
            Ok(text) => self.execute(text, max_rows),
            Err(_) => Box::pin(async {
                Err(Error::Other(
                    "this database type cannot run statements that are not UTF-8 text".into(),
                ))
            }),
        }
    }

    /// Every (table, column) of `database`, for completing names in the
    /// editor: tables by name, columns in their order.
    fn database_columns<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<Vec<(String, String)>, Error>>;

    /// Columns of a table or view, in their order.
    fn table_columns<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ColumnInfo>, Error>>;

    /// Indexes of a table: the primary key first, then by name.
    fn table_indexes<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<IndexInfo>, Error>>;

    /// Foreign keys of a table, by name.
    fn table_foreign_keys<'a>(
        &'a mut self,
        database: &'a str,
        table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ForeignKeyInfo>, Error>>;

    /// Foreign keys of other tables that point at `table`, for going from
    /// a row to the rows that refer to it. In each, `columns` are those of
    /// the other table, `referenced_database` and `referenced_table` name
    /// the other table and `referenced_columns` are those of `table`.
    fn table_references<'a>(
        &'a mut self,
        _database: &'a str,
        _table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ForeignKeyInfo>, Error>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// The tables of `database` with their columns, unique indexes and
    /// foreign keys, for the relation diagram. This reads one table after
    /// another; drivers of servers read all at once.
    fn database_tables<'a>(
        &'a mut self,
        database: &'a str,
    ) -> BoxFuture<'a, Result<std::collections::BTreeMap<String, diagram::TableParts>, Error>> {
        Box::pin(async move {
            let mut tables = std::collections::BTreeMap::new();
            for object in self.list_objects(database).await? {
                if object.kind != ObjectKind::Table {
                    continue;
                }
                let columns = self.table_columns(database, &object.name).await?;
                let mut unique = self.table_indexes(database, &object.name).await?;
                // A partial index leaves out rows.
                unique.retain(|index| index.unique && index.method != "PARTIAL");
                for column in unique.iter_mut().flat_map(|index| &mut index.columns) {
                    if let Some(name) = column.strip_suffix(" DESC") {
                        *column = name.to_owned();
                    }
                }
                let parts = diagram::TableParts {
                    columns: columns
                        .into_iter()
                        .map(|c| (c.name, c.data_type, c.nullable))
                        .collect(),
                    unique,
                    keys: self.table_foreign_keys(database, &object.name).await?,
                };
                tables.insert(object.name, parts);
            }
            Ok(tables)
        })
    }

    /// The `CREATE` statement of a table, view or routine.
    fn create_statement<'a>(
        &'a mut self,
        database: &'a str,
        name: &'a str,
        kind: ObjectKind,
    ) -> BoxFuture<'a, Result<String, Error>>;

    /// Schemas of `database`, for drivers whose databases have them; see
    /// [`Driver::schemas`].
    fn list_schemas<'a>(
        &'a mut self,
        _database: &'a str,
    ) -> BoxFuture<'a, Result<Vec<Schema>, Error>> {
        Box::pin(async { Err(Error::Other("this database type has no schemas".into())) })
    }

    /// The statements that make the triggers of a table, for databases
    /// whose table designer rebuilds tables and so drops them (SQLite).
    fn table_triggers<'a>(
        &'a mut self,
        _database: &'a str,
        _table: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, Error>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// What a dump of the `tables` of `database` needs besides them.
    fn dump_extras<'a>(
        &'a mut self,
        _database: &'a str,
    ) -> BoxFuture<'a, Result<DumpExtras, Error>> {
        Box::pin(async { Ok(DumpExtras::default()) })
    }

    /// The `CREATE` statement of an object for a dump, which may be loaded
    /// into another database: names of its own database stand alone.
    fn dump_statement<'a>(
        &'a mut self,
        database: &'a str,
        name: &'a str,
        kind: ObjectKind,
    ) -> BoxFuture<'a, Result<String, Error>> {
        self.create_statement(database, name, kind)
    }

    /// Closes the connection politely.
    fn close(self: Box<Self>) -> BoxFuture<'static, Result<(), Error>>;
}

/// A database driver, such as MariaDB / MySQL.
pub trait Driver: Send + Sync {
    /// Stable identifier stored in the configuration, for example `mysql`.
    fn id(&self) -> &'static str;

    /// Name shown in the user interface.
    fn name(&self) -> &'static str;

    /// Port the server usually listens on.
    fn default_port(&self) -> u16;

    /// A server, or a file on this computer.
    fn kind(&self) -> DriverKind {
        DriverKind::Server
    }

    /// The tree shows schemas between databases and objects, and objects
    /// are named by the [`Schema::namespace`] where a database is asked
    /// for.
    fn schemas(&self) -> bool {
        false
    }

    /// The kinds of objects the database has.
    fn object_kinds(&self) -> &'static [ObjectKind] {
        &[
            ObjectKind::Table,
            ObjectKind::View,
            ObjectKind::Procedure,
            ObjectKind::Function,
            ObjectKind::Trigger,
            ObjectKind::Event,
        ]
    }

    /// Databases can be made and dropped from the tree.
    fn creates_databases(&self) -> bool {
        true
    }

    /// An SQL export can have the privileges on its objects.
    fn dumps_privileges(&self) -> bool {
        false
    }

    fn connect<'a>(
        &'a self,
        params: &'a ConnectParams,
    ) -> BoxFuture<'a, Result<Box<dyn Connection>, Error>>;

    /// How this database writes names and values in SQL.
    fn dialect(&self) -> &'static dyn edit::Dialect;

    /// Stops the running statement of the connection `connection_id`,
    /// using a short extra connection with `params`.
    fn cancel<'a>(
        &'a self,
        params: &'a ConnectParams,
        connection_id: u64,
    ) -> BoxFuture<'a, Result<(), Error>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> ConnectParams {
        ConnectParams {
            host: "db.example.com".into(),
            port: 3306,
            user: "tester".into(),
            password: "secret-value".into(),
            database: Some("testdb".into()),
            tls: TlsMode::Unverified,
            read_only: false,
            ..ConnectParams::default()
        }
    }

    #[test]
    fn source_tables_of_results() {
        let column = |name: &str, source: Option<(&str, &str, &str)>| Column {
            name: name.into(),
            type_name: String::new(),
            source: source.map(|(database, table, column)| ColumnSource {
                database: database.into(),
                table: table.into(),
                column: column.into(),
            }),
            read_only: false,
        };
        let shop = |name: &str| column(name, Some(("shop", "orders", name)));
        assert_eq!(
            source_table(&[shop("id"), shop("total")]),
            Some(("shop", "orders"))
        );
        // MySQL keeps the case written in the statement.
        let id = column("ID", Some(("shop", "orders", "id")));
        assert_eq!(source_table(&[id]), Some(("shop", "orders")));
        // An expression, an alias, another table, a column twice, nothing.
        assert_eq!(source_table(&[shop("id"), column("n", None)]), None);
        let alias = column("sum", Some(("shop", "orders", "total")));
        assert_eq!(source_table(&[shop("id"), alias]), None);
        let other = column("name", Some(("shop", "customers", "name")));
        assert_eq!(source_table(&[shop("id"), other]), None);
        assert_eq!(source_table(&[shop("id"), shop("id")]), None);
        assert_eq!(source_table(&[]), None);
    }

    #[test]
    fn debug_hides_the_password() {
        let text = format!("{:?}", params());
        assert!(!text.contains("secret-value"));
        assert!(text.contains("db.example.com"));
    }

    #[test]
    fn address_brackets_ipv6_hosts() {
        assert_eq!(params().address(), "db.example.com:3306");
        let v6 = ConnectParams {
            host: "::1".into(),
            ..params()
        };
        assert_eq!(v6.address(), "[::1]:3306");
    }

    #[test]
    fn server_info_display() {
        let info = ServerInfo {
            product: Product::MariaDb,
            version: "11.4.4".into(),
            version_string: "11.4.4-MariaDB-ubu2404".into(),
            tls: false,
        };
        assert_eq!(info.to_string(), "MariaDB 11.4.4");
    }

    #[test]
    fn value_texts() {
        assert_eq!(Value::Null.to_text(), "NULL");
        assert_eq!(Value::Int(-5).to_text(), "-5");
        assert_eq!(Value::UInt(u64::MAX).to_text(), "18446744073709551615");
        assert_eq!(Value::Float(1.5).to_text(), "1.5");
        assert_eq!(Value::Decimal("12.50".into()).to_text(), "12.50");
        assert_eq!(Value::Bytes(vec![0, 0xAB, 0x10]).to_text(), "0x00AB10");
        assert_eq!(Value::Date("0000-00-00".into()).to_text(), "0000-00-00");
        assert!(Value::Decimal("1".into()).is_number());
        assert!(!Value::Text("1".into()).is_number());
        assert!(Value::Null.is_null());
    }

    #[test]
    fn cell_texts_are_single_line_and_short() {
        let text = Value::Text("Zoë\nŁukasz".into());
        assert_eq!(text.to_cell_text(100), "Zoë Łukasz");
        assert_eq!(text.to_cell_text(3), "Zoë…");
        let bytes = Value::Bytes(vec![1; 100]);
        assert_eq!(bytes.to_cell_text(8), "0x01010101… (100 B)");
        assert_eq!(Value::Bytes(vec![1, 2]).to_cell_text(8), "0x0102");
    }

    #[test]
    fn error_messages() {
        let error = Error::Server {
            code: 1045,
            message: "Access denied for user 'x'@'%'".into(),
        };
        assert_eq!(
            error.to_string(),
            "Access denied for user 'x'@'%' (error 1045)"
        );
        assert_eq!(
            Error::Timeout(10).to_string(),
            "no answer within 10 seconds"
        );
    }

    fn round_trip<T>(value: &T) -> T
    where
        T: Serialize + for<'de> Deserialize<'de>,
    {
        serde_json::from_str(&serde_json::to_string(value).unwrap()).unwrap()
    }

    #[test]
    fn values_as_json() {
        let json = |value: Value| serde_json::to_string(&value).unwrap();
        assert_eq!(json(Value::Null), r#"{"type":"null"}"#);
        assert_eq!(
            json(Value::UInt(u64::MAX)),
            r#"{"type":"uint","value":"18446744073709551615"}"#
        );
        assert_eq!(json(Value::Int(-5)), r#"{"type":"int","value":"-5"}"#);
        assert_eq!(json(Value::Float(1.5)), r#"{"type":"float","value":1.5}"#);
        assert_eq!(
            json(Value::Bytes(vec![0, 0xAB])),
            r#"{"type":"bytes","value":"00AB"}"#
        );
        assert_eq!(
            json(Value::DateTime("0000-00-00 00:00:00".into())),
            r#"{"type":"datetime","value":"0000-00-00 00:00:00"}"#
        );
        let values = vec![
            Value::Null,
            Value::Int(i64::MIN),
            Value::UInt(u64::MAX),
            Value::Float(-0.25),
            Value::Decimal("12.50".into()),
            Value::Text("Zoë \"O'Neil\"".into()),
            Value::Bytes(vec![]),
            Value::Bytes(vec![0, 0xFF, 0x10]),
            Value::Date("2026-12-02".into()),
            Value::Time("-838:59:59".into()),
            Value::DateTime("2026-12-02 10:00:00.5".into()),
        ];
        assert_eq!(round_trip(&values), values);
    }

    #[test]
    fn bad_values_are_rejected() {
        let parse = |text: &str| serde_json::from_str::<Value>(text);
        assert!(parse(r#"{"type":"int","value":"1.5"}"#).is_err());
        assert!(parse(r#"{"type":"uint","value":"-1"}"#).is_err());
        assert!(parse(r#"{"type":"bytes","value":"ABC"}"#).is_err());
        assert!(parse(r#"{"type":"bytes","value":"zz"}"#).is_err());
        assert!(parse(r#"{"type":"bytes","value":"żż"}"#).is_err());
        assert!(parse(r#"{"type":"blob","value":""}"#).is_err());
    }

    #[test]
    fn pages_are_sorted_by_the_column_and_the_key() {
        let order_by = |order: Option<(&str, bool)>, key: &[&str]| {
            PageQuery {
                database: "d".into(),
                table: "t".into(),
                filter: None,
                order: order.map(|(column, descending)| SortOrder {
                    column: column.into(),
                    descending,
                }),
                key: key.iter().map(|k| (*k).to_owned()).collect(),
                dump: None,
                offset: 0,
                limit: 1,
            }
            .order_by(|name| format!("[{name}]"))
        };
        assert_eq!(order_by(None, &[]), "");
        assert_eq!(order_by(None, &["a", "b"]), "\nORDER BY [a] ASC, [b] ASC");
        assert_eq!(
            order_by(Some(("n", true)), &["id"]),
            "\nORDER BY [n] DESC, [id] DESC"
        );
        assert_eq!(
            order_by(Some(("id", false)), &["id"]),
            "\nORDER BY [id] ASC"
        );
    }

    #[test]
    fn results_as_json() {
        let outcome = QueryOutcome::Rows {
            rows: ResultSet {
                columns: vec![Column {
                    name: "id".into(),
                    type_name: "INT".into(),
                    source: None,
                    read_only: false,
                }],
                rows: vec![vec![Value::Int(1)], vec![Value::Null]],
            },
            truncated: false,
            total: 2,
            stopped: false,
        };
        let json = serde_json::to_value(&outcome).unwrap();
        assert_eq!(json["kind"], "rows");
        assert_eq!(json["rows"]["columns"][0]["typeName"], "INT");
        assert_eq!(round_trip(&outcome), outcome);

        let affected = QueryOutcome::Affected {
            rows: 3,
            last_insert_id: Some(7),
            warnings: 0,
        };
        let json = serde_json::to_value(&affected).unwrap();
        assert_eq!(json["kind"], "affected");
        assert_eq!(json["lastInsertId"], 7);
        assert_eq!(round_trip(&affected), affected);
    }

    #[test]
    fn errors_and_server_info_as_json() {
        let error = Error::Server {
            code: 1045,
            message: "Access denied".into(),
        };
        let json = serde_json::to_value(&error).unwrap();
        assert_eq!(json["kind"], "server");
        assert_eq!(json["detail"]["code"], 1045);
        assert_eq!(round_trip(&error), error);
        assert_eq!(round_trip(&Error::Timeout(10)), Error::Timeout(10));

        let info = ServerInfo {
            product: Product::MariaDb,
            version: "11.4.4".into(),
            version_string: "11.4.4-MariaDB".into(),
            tls: true,
        };
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["product"], "mariadb");
        assert_eq!(json["versionString"], "11.4.4-MariaDB");
        assert_eq!(round_trip(&info), info);
    }

    #[test]
    fn connect_params_from_json() {
        let params: ConnectParams = serde_json::from_str(
            r#"{"host":"db.example.com","port":3306,"user":"tester",
                "password":"secret-value","database":"testdb","tls":"unverified"}"#,
        )
        .unwrap();
        assert_eq!(params, super::tests::params());
    }

    #[test]
    fn page_queries_and_structures_round_trip() {
        let query = PageQuery {
            database: "testdb".into(),
            table: "customers".into(),
            filter: Some("id > 1".into()),
            order: Some(SortOrder {
                column: "name".into(),
                descending: true,
            }),
            key: Vec::new(),
            dump: None,
            offset: 1000,
            limit: 1000,
        };
        assert_eq!(round_trip(&query), query);
        let structure = TableStructure {
            columns: vec![ColumnInfo {
                name: "id".into(),
                data_type: "int(11)".into(),
                nullable: false,
                default: None,
                extra: "auto_increment".into(),
                collation: None,
                comment: String::new(),
            }],
            indexes: vec![IndexInfo {
                name: "PRIMARY".into(),
                primary: true,
                unique: true,
                method: "BTREE".into(),
                columns: vec!["id".into()],
            }],
            foreign_keys: vec![],
            referenced_by: vec![],
            create_statement: "CREATE TABLE t (id int)".into(),
            triggers: vec!["CREATE TRIGGER x AFTER INSERT ON t BEGIN SELECT 1; END".into()],
        };
        assert_eq!(round_trip(&structure), structure);
        let objects = vec![DbObject {
            name: "v".into(),
            kind: ObjectKind::View,
            detail: DETAIL_MATERIALIZED.into(),
        }];
        let json = serde_json::to_value(&objects).unwrap();
        assert_eq!(json[0]["kind"], "view");
        assert_eq!(round_trip(&objects), objects);
    }
}
