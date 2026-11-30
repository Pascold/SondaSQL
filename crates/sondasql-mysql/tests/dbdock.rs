//! Integration tests against the MariaDB and MySQL databases of DBDock
//! (<https://github.com/Pascold/DBDock>).
//!
//! Ports, database names and credentials are read from DBDock's
//! `config.toml` (in `DBDOCK_HOME` or DBDock's default data folder). Start
//! both databases in DBDock, then run:
//!
//! ```sh
//! cargo test -p sondasql-mysql -- --ignored
//! ```

use std::path::PathBuf;

use sondasql_core::{ConnectParams, Driver, Error, ObjectKind, Product, TlsMode};
use sondasql_mysql::MySqlDriver;

/// Connection data of one DBDock database.
struct Target {
    port: u16,
    database: String,
    user: String,
    password: String,
}

fn dbdock_config() -> PathBuf {
    let base = match std::env::var_os("DBDOCK_HOME").filter(|v| !v.is_empty()) {
        Some(home) => PathBuf::from(home),
        None => directories::ProjectDirs::from("", "", "DBDock")
            .expect("no home directory")
            .config_dir()
            .to_path_buf(),
    };
    base.join("config.toml")
}

/// The first enabled DBDock database of `engine` (`mariadb` or `mysql`).
fn target(engine: &str) -> Target {
    let path = dbdock_config();
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read the DBDock config {}: {e}", path.display()));
    let config: toml::Table = toml::from_str(&text).expect("invalid DBDock config");
    let databases = config
        .get("databases")
        .and_then(toml::Value::as_array)
        .expect("no [[databases]] in the DBDock config");
    let db = databases
        .iter()
        .filter_map(toml::Value::as_table)
        .find(|db| {
            db.get("engine").and_then(toml::Value::as_str) == Some(engine)
                && db.get("enabled").and_then(toml::Value::as_bool) != Some(false)
        })
        .unwrap_or_else(|| panic!("no enabled {engine} database in DBDock"));
    let text = |key: &str| {
        db.get(key)
            .and_then(toml::Value::as_str)
            .unwrap_or_else(|| panic!("{engine}: missing {key}"))
            .to_owned()
    };
    Target {
        port: db
            .get("port")
            .and_then(toml::Value::as_integer)
            .and_then(|p| u16::try_from(p).ok())
            .unwrap_or_else(|| panic!("{engine}: missing port")),
        database: text("database"),
        user: text("user"),
        password: text("password"),
    }
}

fn params(target: &Target, tls: TlsMode) -> ConnectParams {
    ConnectParams {
        host: "127.0.0.1".into(),
        port: target.port,
        user: target.user.clone(),
        password: target.password.clone(),
        database: Some(target.database.clone()),
        tls,
    }
}

async fn connects(engine: &str, product: Product, tls: TlsMode) {
    let target = target(engine);
    let connection = MySqlDriver
        .connect(&params(&target, tls))
        .await
        .unwrap_or_else(|e| panic!("{engine} ({tls:?}): {e}"));
    let info = connection.server_info().clone();
    assert_eq!(info.product, product, "{}", info.version_string);
    assert!(!info.version.is_empty());
    assert_eq!(info.tls, tls != TlsMode::Disabled);
    connection.close().await.expect("close");
}

/// DBDock creates sample tables and a view (`customers`, `orders`,
/// `v_customer_summary`; older versions used Polish names), so `testdb` has
/// at least one of each.
async fn lists_databases_and_objects(engine: &str) {
    let target = target(engine);
    let mut connection = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .unwrap_or_else(|e| panic!("{engine}: {e}"));
    let databases = connection.list_databases().await.expect("databases");
    assert!(databases.contains(&target.database), "{databases:?}");
    assert!(databases.iter().any(|d| d == "information_schema"));

    let objects = connection
        .list_objects(&target.database)
        .await
        .expect("objects");
    let has = |kind| objects.iter().any(|o| o.kind == kind);
    assert!(
        has(ObjectKind::Table) && has(ObjectKind::View),
        "{objects:?}"
    );

    let system = connection
        .list_objects("information_schema")
        .await
        .expect("information_schema");
    assert!(system.iter().any(|o| o.name.eq_ignore_ascii_case("TABLES")));
    connection.close().await.expect("close");
}

async fn wrong_password_is_a_server_error(engine: &str) {
    let target = target(engine);
    let mut params = params(&target, TlsMode::Disabled);
    params.password.push_str("-wrong");
    let error = MySqlDriver.connect(&params).await.err().expect("must fail");
    assert!(
        matches!(error, Error::Server { code: 1045, .. }),
        "{engine}: {error:?}"
    );
}

async fn unknown_database_is_a_server_error(engine: &str) {
    let target = target(engine);
    let mut params = params(&target, TlsMode::Disabled);
    params.database = Some("sondasql_no_such_database".into());
    let error = MySqlDriver.connect(&params).await.err().expect("must fail");
    // 1044: no access to it, 1049: unknown database.
    assert!(
        matches!(
            error,
            Error::Server {
                code: 1044 | 1049,
                ..
            }
        ),
        "{engine}: {error:?}"
    );
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_plain() {
    connects("mariadb", Product::MariaDb, TlsMode::Disabled).await;
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_tls() {
    connects("mariadb", Product::MariaDb, TlsMode::Unverified).await;
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_errors() {
    wrong_password_is_a_server_error("mariadb").await;
    unknown_database_is_a_server_error("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_plain() {
    connects("mysql", Product::MySql, TlsMode::Disabled).await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_tls() {
    connects("mysql", Product::MySql, TlsMode::Unverified).await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_errors() {
    wrong_password_is_a_server_error("mysql").await;
    unknown_database_is_a_server_error("mysql").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_lists_objects() {
    lists_databases_and_objects("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_lists_objects() {
    lists_databases_and_objects("mysql").await;
}
