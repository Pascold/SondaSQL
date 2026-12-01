//! Shared types and the `Driver` interface used by the SondaSQL user
//! interface. Database specific crates implement the interface; the user
//! interface only knows this crate.

pub mod edit;
pub mod export;

use std::fmt;
use std::future::Future;
use std::pin::Pin;

/// A boxed future that can move between threads. Driver methods return it so
/// that drivers can be used as trait objects.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Errors reported by drivers.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The server could not be reached, or the connection broke.
    #[error("cannot connect to {address}: {message}")]
    Connect { address: String, message: String },
    /// The server answered with an error.
    #[error("{message} (error {code})")]
    Server { code: u16, message: String },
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TlsMode {
    /// Plain connection.
    #[default]
    Disabled,
    /// Encrypted, but the server certificate is not checked. Protects
    /// against eavesdropping, not against an impostor server.
    Unverified,
    /// Encrypted, and the certificate must be valid for the host name.
    Verified,
}

/// Everything a driver needs to open a connection.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectParams {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    /// Database selected after connecting.
    pub database: Option<String>,
    pub tls: TlsMode,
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
            .finish()
    }
}

/// The database server product behind a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Product {
    MariaDb,
    MySql,
}

impl Product {
    pub fn name(self) -> &'static str {
        match self {
            Product::MariaDb => "MariaDB",
            Product::MySql => "MySQL",
        }
    }
}

/// What the server told about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ObjectKind {
    Table,
    View,
    Procedure,
    Function,
}

/// A table, view or routine inside a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbObject {
    pub name: String,
    pub kind: ObjectKind,
}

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

/// A column of a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// Type as the server names it, for example `VARCHAR` or `INT UNSIGNED`.
    pub type_name: String,
}

/// Rows of a query.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResultSet {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Value>>,
}

/// Sorting of a table page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortOrder {
    pub column: String,
    pub descending: bool,
}

/// One page of a table's rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageQuery {
    pub database: String,
    pub table: String,
    /// A `WHERE` condition written by the user, without the keyword.
    pub filter: Option<String>,
    pub order: Option<SortOrder>,
    pub offset: u64,
    pub limit: u64,
}

/// The answer to a [`PageQuery`].
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub rows: ResultSet,
    /// More rows follow this page.
    pub has_more: bool,
}

/// A column of a table or view, as the server describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// An index of a table.
#[derive(Debug, Clone, PartialEq, Eq)]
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
#[derive(Debug, Clone, PartialEq, Eq)]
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
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TableStructure {
    pub columns: Vec<ColumnInfo>,
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    /// The `CREATE` statement the server shows for the object.
    pub create_statement: String,
}

/// What one result of a statement was.
#[derive(Debug, Clone, PartialEq)]
pub enum QueryOutcome {
    /// A result with rows, such as from `SELECT`.
    Rows {
        rows: ResultSet,
        /// The server sent more rows than were kept.
        truncated: bool,
        /// How many rows the server sent.
        total: u64,
    },
    /// A statement without rows, such as `UPDATE`.
    Affected {
        rows: u64,
        last_insert_id: Option<u64>,
        warnings: u16,
    },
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

    /// Makes `database` the default database of this connection.
    fn use_database<'a>(&'a mut self, database: &'a str) -> BoxFuture<'a, Result<(), Error>>;

    /// Runs one statement. A statement can give several results (a
    /// procedure call, for example); each keeps at most `max_rows` rows.
    fn execute<'a>(
        &'a mut self,
        sql: &'a str,
        max_rows: usize,
    ) -> BoxFuture<'a, Result<Vec<QueryOutcome>, Error>>;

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

    /// The `CREATE` statement of a table, view or routine.
    fn create_statement<'a>(
        &'a mut self,
        database: &'a str,
        name: &'a str,
        kind: ObjectKind,
    ) -> BoxFuture<'a, Result<String, Error>>;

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
        }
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
}
