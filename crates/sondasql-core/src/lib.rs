//! Shared types and the `Driver` interface used by the SondaSQL user
//! interface. Database specific crates implement the interface; the user
//! interface only knows this crate.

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
