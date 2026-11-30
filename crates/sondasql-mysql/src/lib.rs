//! MariaDB and MySQL driver for SondaSQL, built on `mysql_async` with TLS
//! through rustls.

use std::time::Duration;

use mysql_async::prelude::Queryable;
use sondasql_core::{
    BoxFuture, ConnectParams, Connection, Driver, Error, Product, ServerInfo, TlsMode,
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
}

async fn connect(params: &ConnectParams) -> Result<MySqlConnection, Error> {
    let address = params.address();
    let mut conn = mysql_async::Conn::new(options(params))
        .await
        .map_err(|e| map_error(e, &address))?;
    let version_string: Option<String> = conn
        .query_first("SELECT VERSION()")
        .await
        .map_err(|e| map_error(e, &address))?;
    let version_string = version_string.unwrap_or_default();
    let info = ServerInfo {
        product: product(&version_string),
        version: version_number(&version_string),
        version_string,
        tls: params.tls != TlsMode::Disabled,
    };
    tracing::debug!(%address, server = %info, "connected");
    Ok(MySqlConnection { conn, info })
}

fn options(params: &ConnectParams) -> mysql_async::Opts {
    let ssl = match params.tls {
        TlsMode::Disabled => None,
        TlsMode::Unverified => Some(
            mysql_async::SslOpts::default()
                .with_danger_accept_invalid_certs(true)
                .with_danger_skip_domain_validation(true),
        ),
        TlsMode::Verified => Some(mysql_async::SslOpts::default()),
    };
    mysql_async::OptsBuilder::default()
        .ip_or_hostname(params.host.clone())
        .tcp_port(params.port)
        .user(Some(params.user.clone()))
        .pass(Some(params.password.clone()))
        .db_name(params.database.clone().filter(|db| !db.is_empty()))
        // TCP only: a local socket would bypass the host and port the user
        // entered.
        .prefer_socket(false)
        .ssl_opts(ssl)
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
            code: e.code,
            message: e.message,
        },
        mysql_async::Error::Io(mysql_async::IoError::Tls(e)) => Error::Tls(e.to_string()),
        mysql_async::Error::Io(mysql_async::IoError::Io(e)) => Error::Connect {
            address: address.to_owned(),
            message: e.to_string(),
        },
        other => Error::Other(other.to_string()),
    }
}

struct MySqlConnection {
    conn: mysql_async::Conn,
    info: ServerInfo,
}

impl Connection for MySqlConnection {
    fn server_info(&self) -> &ServerInfo {
        &self.info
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
        };
        let error = MySqlDriver.connect(&params).await.err().expect("must fail");
        assert!(
            matches!(error, Error::Connect { .. } | Error::Timeout(_)),
            "{error:?}"
        );
    }
}
