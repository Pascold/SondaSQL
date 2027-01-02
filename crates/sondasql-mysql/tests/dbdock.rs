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

use sondasql_core::{ConnectParams, Driver, Error, ObjectKind, PageQuery, Product, TlsMode};
use sondasql_mysql::MySqlDriver;

/// Connection data of one DBDock database.
struct Target {
    port: u16,
    database: String,
    user: String,
    password: String,
    /// The password of `root`, if DBDock has one.
    admin_password: Option<String>,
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
    // Another server than DBDock's, such as one version of a test matrix:
    // SONDASQL_TEST_PORT and, for what needs an administrator,
    // SONDASQL_TEST_ADMIN_PASSWORD (user, password and database are
    // DBDock's defaults unless SONDASQL_TEST_USER, _PASSWORD, _DATABASE).
    if let Some(port) = std::env::var("SONDASQL_TEST_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
    {
        let var =
            |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.to_owned());
        return Target {
            port,
            database: var("SONDASQL_TEST_DATABASE", "testdb"),
            user: var("SONDASQL_TEST_USER", "tester"),
            password: var("SONDASQL_TEST_PASSWORD", "tester123"),
            admin_password: std::env::var("SONDASQL_TEST_ADMIN_PASSWORD")
                .ok()
                .filter(|p| !p.is_empty()),
        };
    }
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
        admin_password: db
            .get("admin_password")
            .and_then(toml::Value::as_str)
            .filter(|p| !p.is_empty())
            .map(str::to_owned),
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
        ..ConnectParams::default()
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
    // A table and a view of its own, also on a server without DBDock's
    // sample data.
    for sql in [
        "CREATE TABLE IF NOT EXISTS sondasql_list_t (id INT PRIMARY KEY)",
        "CREATE OR REPLACE VIEW sondasql_list_v AS SELECT id FROM sondasql_list_t",
    ] {
        connection
            .execute(sql, 1)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }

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

/// Creates a table with many column types in `testdb`, reads it page by
/// page and removes it again.
async fn reads_pages_with_typed_values(engine: &str) {
    use mysql_async::prelude::Queryable;
    use sondasql_core::{PageQuery, SortOrder, Value};

    let target = target(engine);
    let table = "sondasql_types_test";
    let opts = mysql_async::OptsBuilder::default()
        .ip_or_hostname("127.0.0.1")
        .tcp_port(target.port)
        .user(Some(target.user.clone()))
        .pass(Some(target.password.clone()))
        .db_name(Some(target.database.clone()))
        .prefer_socket(false);
    let mut setup = mysql_async::Conn::new(opts)
        .await
        .expect("setup connection");
    setup
        .query_drop(format!(
            "DROP TABLE IF EXISTS {table};
             CREATE TABLE {table} (
               id INT PRIMARY KEY,
               big BIGINT UNSIGNED,
               price DECIMAL(10,2),
               ratio DOUBLE,
               name VARCHAR(50),
               born DATE,
               seen DATETIME(3),
               took TIME,
               data VARBINARY(10),
               note TEXT
             ) DEFAULT CHARSET = utf8mb4;
             INSERT INTO {table} VALUES
               (1, 18446744073709551615, 12.50, 0.25, 'Zoë Łukasz', '2026-11-30',
                '2026-11-30 08:05:03.120', '-01:02:03', 0x00FF, NULL),
               (2, 0, -1.00, -2.5, 'b', NULL, NULL, NULL, NULL, 'x'),
               (3, 7, 0.00, 0, 'c', NULL, NULL, NULL, NULL, 'y');"
        ))
        .await
        .expect("create the test table");

    let mut connection = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .unwrap_or_else(|e| panic!("{engine}: {e}"));
    let query = PageQuery {
        database: target.database.clone(),
        table: table.into(),
        filter: None,
        order: Some(SortOrder {
            column: "id".into(),
            descending: false,
        }),
        key: Vec::new(),
        dump: None,
        offset: 0,
        limit: 2,
    };
    let page = connection.select_page(&query).await.expect("first page");
    assert!(page.has_more);
    assert_eq!(page.rows.rows.len(), 2);
    let names: Vec<_> = page.rows.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names[..3], ["id", "big", "price"]);
    assert_eq!(page.rows.columns[1].type_name, "BIGINT UNSIGNED");
    assert_eq!(
        page.rows.rows[0],
        vec![
            Value::Int(1),
            Value::UInt(u64::MAX),
            Value::Decimal("12.50".into()),
            Value::Float(0.25),
            Value::Text("Zoë Łukasz".into()),
            Value::Date("2026-11-30".into()),
            Value::DateTime("2026-11-30 08:05:03.120".into()),
            Value::Time("-01:02:03".into()),
            Value::Bytes(vec![0x00, 0xFF]),
            Value::Null,
        ]
    );

    let last = connection
        .select_page(&PageQuery {
            dump: None,
            offset: 2,
            ..query.clone()
        })
        .await
        .expect("second page");
    assert!(!last.has_more);
    assert_eq!(last.rows.rows.len(), 1);
    assert_eq!(last.rows.rows[0][0], Value::Int(3));

    let filtered = connection
        .select_page(&PageQuery {
            filter: Some("note IS NULL -- comment".into()),
            order: Some(SortOrder {
                column: "id".into(),
                descending: true,
            }),
            ..query.clone()
        })
        .await
        .expect("filtered page");
    assert_eq!(filtered.rows.rows.len(), 1);
    assert_eq!(filtered.rows.rows[0][0], Value::Int(1));

    let error = connection
        .select_page(&PageQuery {
            filter: Some("no_such_column = 1".into()),
            ..query
        })
        .await
        .expect_err("a bad filter must fail");
    assert!(
        matches!(error, Error::Server { code: 1054, .. }),
        "{error:?}"
    );

    connection.close().await.expect("close");
    setup
        .query_drop(format!("DROP TABLE {table}"))
        .await
        .expect("drop the test table");
    setup.disconnect().await.expect("disconnect");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_reads_pages() {
    reads_pages_with_typed_values("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_reads_pages() {
    reads_pages_with_typed_values("mysql").await;
}

async fn executes_statements(engine: &str) {
    use sondasql_core::{QueryOutcome, Value};

    let target = target(engine);
    let params = params(&target, TlsMode::Disabled);
    let mut connection = MySqlDriver
        .connect(&params)
        .await
        .unwrap_or_else(|e| panic!("{engine}: {e}"));

    // Two results from one call, the second cut to one row.
    let outcomes = connection
        .execute("SELECT 1 AS a; SELECT 'x' AS b UNION ALL SELECT 'y'", 1)
        .await
        .expect("two selects");
    assert_eq!(outcomes.len(), 2, "{outcomes:?}");
    match &outcomes[1] {
        QueryOutcome::Rows {
            rows,
            truncated,
            total,
            stopped,
        } => {
            assert!(!stopped);
            assert_eq!(rows.columns[0].name, "b");
            assert_eq!(rows.rows, vec![vec![Value::Text("x".into())]]);
            assert!(*truncated);
            assert_eq!(*total, 2);
        }
        other => panic!("{other:?}"),
    }

    connection
        .use_database(&target.database)
        .await
        .expect("use database");
    connection
        .execute("CREATE TEMPORARY TABLE sondasql_tmp (x INT)", 10)
        .await
        .expect("create");
    let outcomes = connection
        .execute("INSERT INTO sondasql_tmp VALUES (1), (2), (3)", 10)
        .await
        .expect("insert");
    assert!(
        matches!(outcomes[..], [QueryOutcome::Affected { rows: 3, .. }]),
        "{outcomes:?}"
    );

    let error = connection
        .execute("SELECT 1\nFRM dual", 10)
        .await
        .expect_err("syntax error");
    match error {
        Error::Server { code, message } => {
            assert_eq!(code, 1064);
            assert!(message.contains("at line 2"), "{message}");
        }
        other => panic!("{other:?}"),
    }

    // KILL QUERY from a second connection stops SLEEP(10) early.
    let id = connection.connection_id();
    assert!(id > 0);
    let started = std::time::Instant::now();
    let (slept, cancelled) = tokio::join!(connection.execute("SELECT SLEEP(10)", 10), async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        MySqlDriver.cancel(&params, id).await
    });
    cancelled.expect("cancel");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "not cancelled: {slept:?}"
    );
    // The connection is still usable afterwards.
    let outcomes = connection
        .execute("SELECT 2", 10)
        .await
        .expect("after cancel");
    assert_eq!(outcomes.len(), 1);
    connection.close().await.expect("close");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_executes() {
    executes_statements("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_executes() {
    executes_statements("mysql").await;
}

/// Creates two related tables, a view and a procedure in `testdb`, reads
/// their structure and removes them again.
async fn reads_structure(engine: &str) {
    use mysql_async::prelude::Queryable;

    let target = target(engine);
    let opts = mysql_async::OptsBuilder::default()
        .ip_or_hostname("127.0.0.1")
        .tcp_port(target.port)
        .user(Some(target.user.clone()))
        .pass(Some(target.password.clone()))
        .db_name(Some(target.database.clone()))
        .prefer_socket(false);
    let mut setup = mysql_async::Conn::new(opts)
        .await
        .expect("setup connection");
    let cleanup = "DROP VIEW IF EXISTS sondasql_v; DROP PROCEDURE IF EXISTS sondasql_p; \
                   DROP TABLE IF EXISTS sondasql_child; DROP TABLE IF EXISTS sondasql_parent;";
    setup.query_drop(cleanup).await.expect("cleanup before");
    setup
        .query_drop(
            "CREATE TABLE sondasql_parent (
               id INT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
               code VARCHAR(10) NOT NULL,
               UNIQUE KEY uq_code (code)
             ) ENGINE = InnoDB DEFAULT CHARSET = utf8mb4;
             CREATE TABLE sondasql_child (
               id INT NOT NULL,
               parent_id INT UNSIGNED NULL DEFAULT NULL COMMENT 'owner',
               last_name VARCHAR(40) NOT NULL DEFAULT 'x',
               first_name VARCHAR(40) NULL,
               PRIMARY KEY (id),
               KEY idx_name (last_name, first_name),
               CONSTRAINT fk_parent FOREIGN KEY (parent_id) REFERENCES sondasql_parent (id)
                 ON DELETE CASCADE
             ) ENGINE = InnoDB DEFAULT CHARSET = utf8mb4;
             CREATE VIEW sondasql_v AS SELECT id, code FROM sondasql_parent;
             CREATE PROCEDURE sondasql_p() SELECT 1;",
        )
        .await
        .expect("create the test objects");

    let mut connection = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .unwrap_or_else(|e| panic!("{engine}: {e}"));
    let db = target.database.as_str();

    let columns = connection
        .table_columns(db, "sondasql_child")
        .await
        .expect("columns");
    let names: Vec<_> = columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "parent_id", "last_name", "first_name"]);
    assert!(columns[1].data_type.starts_with("int"), "{columns:?}");
    assert!(columns[1].data_type.contains("unsigned"));
    assert!(!columns[0].nullable && columns[1].nullable);
    assert_eq!(columns[1].comment, "owner");
    assert!(columns[2].default.as_deref().unwrap().contains('x'));
    assert!(columns[2].collation.is_some());

    let indexes = connection
        .table_indexes(db, "sondasql_child")
        .await
        .expect("indexes");
    assert!(indexes[0].primary, "{indexes:?}");
    let by_name = |name: &str| indexes.iter().find(|i| i.name == name).cloned();
    assert_eq!(
        by_name("idx_name").expect("idx_name").columns,
        ["last_name", "first_name"]
    );
    let parent_indexes = connection
        .table_indexes(db, "sondasql_parent")
        .await
        .expect("parent indexes");
    assert!(parent_indexes
        .iter()
        .any(|i| i.name == "uq_code" && i.unique));

    let keys = connection
        .table_foreign_keys(db, "sondasql_child")
        .await
        .expect("foreign keys");
    assert_eq!(keys.len(), 1, "{keys:?}");
    assert_eq!(keys[0].name, "fk_parent");
    assert_eq!(keys[0].columns, ["parent_id"]);
    assert_eq!(keys[0].referenced_table, "sondasql_parent");
    assert_eq!(keys[0].referenced_columns, ["id"]);
    assert_eq!(keys[0].on_delete, "CASCADE");
    let references = connection
        .table_references(db, "sondasql_parent")
        .await
        .expect("references");
    assert_eq!(references.len(), 1, "{references:?}");
    assert_eq!(references[0].referenced_table, "sondasql_child");
    assert_eq!(references[0].referenced_database, db);
    assert_eq!(references[0].columns, ["parent_id"]);
    assert_eq!(references[0].referenced_columns, ["id"]);

    // The same in one go, for the relation diagram.
    let tables = connection.database_tables(db).await.expect("tables");
    assert!(!tables.contains_key("sondasql_v"));
    let child = &tables["sondasql_child"];
    assert_eq!(child.keys, keys);
    assert_eq!(child.columns.len(), 4);
    assert_eq!(child.columns[1].0, "parent_id");
    assert!(!child.columns[0].2 && child.columns[1].2);
    assert_eq!(child.unique.len(), 1);
    assert!(child.unique[0].primary);
    assert_eq!(tables["sondasql_parent"].unique.len(), 2);
    let diagram = sondasql_core::diagram::Diagram::new(db, tables);
    let child = diagram
        .tables
        .iter()
        .find(|t| t.name == "sondasql_child")
        .expect("in the diagram");
    assert!(child.keys[0].optional && !child.keys[0].unique);

    let table = connection
        .create_statement(db, "sondasql_child", ObjectKind::Table)
        .await
        .expect("create table");
    assert!(
        table.starts_with("CREATE TABLE `sondasql_child`"),
        "{table}"
    );
    assert!(table.contains("fk_parent"));
    let view = connection
        .create_statement(db, "sondasql_v", ObjectKind::View)
        .await
        .expect("create view");
    assert!(view.contains("VIEW `sondasql_v`"), "{view}");
    let procedure = connection
        .create_statement(db, "sondasql_p", ObjectKind::Procedure)
        .await
        .expect("create procedure");
    assert!(procedure.contains("PROCEDURE `sondasql_p`"), "{procedure}");
    let all = connection
        .database_columns(db)
        .await
        .expect("database columns");
    let child: Vec<&str> = all
        .iter()
        .filter(|(table, _)| table == "sondasql_child")
        .map(|(_, column)| column.as_str())
        .collect();
    assert_eq!(child, ["id", "parent_id", "last_name", "first_name"]);
    assert!(all.iter().any(|(table, _)| table == "sondasql_v"));

    let view_columns = connection
        .table_columns(db, "sondasql_v")
        .await
        .expect("view columns");
    assert_eq!(view_columns.len(), 2);

    connection.close().await.expect("close");
    setup.query_drop(cleanup).await.expect("cleanup after");
    setup.disconnect().await.expect("disconnect");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_reads_structure() {
    reads_structure("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_reads_structure() {
    reads_structure("mysql").await;
}

/// Generated INSERT, UPDATE and DELETE statements write exactly what was
/// asked, also for texts with quotes, backslashes and line breaks.
async fn applies_row_edits(engine: &str) {
    use sondasql_core::edit::{statement, RowEdit};
    use sondasql_core::{QueryOutcome, Value};

    let target = target(engine);
    let mut connection = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .unwrap_or_else(|e| panic!("{engine}: {e}"));
    let db = target.database.clone();
    let table = "sondasql_edit_test";
    let dialect = MySqlDriver.dialect();
    connection
        .execute(&format!("DROP TABLE IF EXISTS {table}"), 1)
        .await
        .expect("drop before");
    connection
        .execute(
            &format!(
                "CREATE TABLE {db}.{table} (id INT PRIMARY KEY, txt TEXT, n INT) \
                 DEFAULT CHARSET = utf8mb4"
            ),
            1,
        )
        .await
        .expect("create");
    let tricky = "it's \\ a \"test\"\nZażółć";
    let affected = |outcomes: Vec<QueryOutcome>| match outcomes.as_slice() {
        [QueryOutcome::Affected { rows, .. }] => *rows,
        other => panic!("{other:?}"),
    };
    let sql = |edit: RowEdit| statement(dialect, &db, table, &edit);

    let insert = sql(RowEdit::Insert {
        values: vec![
            ("id".into(), Value::Int(1)),
            ("txt".into(), Value::Text(tricky.into())),
        ],
    });
    assert_eq!(
        affected(connection.execute(&insert, 1).await.expect("insert")),
        1
    );
    let key = vec![("id".to_owned(), Value::Int(1))];
    // Same value again: found rows count, so this is still one row.
    let update = sql(RowEdit::Update {
        key: key.clone(),
        set: vec![("txt".into(), Value::Text(tricky.into()))],
    });
    assert_eq!(
        affected(connection.execute(&update, 1).await.expect("update")),
        1
    );
    let set_null = sql(RowEdit::Update {
        key: key.clone(),
        set: vec![("n".into(), Value::Null)],
    });
    connection.execute(&set_null, 1).await.expect("set null");

    let outcomes = connection
        .execute(&format!("SELECT txt, n FROM {db}.{table} WHERE id = 1"), 1)
        .await
        .expect("select");
    match &outcomes[0] {
        QueryOutcome::Rows { rows, .. } => {
            assert_eq!(rows.rows[0], vec![Value::Text(tricky.into()), Value::Null]);
        }
        other => panic!("{other:?}"),
    }

    let delete = sql(RowEdit::Delete { key });
    assert_eq!(
        affected(connection.execute(&delete, 1).await.expect("delete")),
        1
    );
    connection
        .execute(&format!("DROP TABLE {db}.{table}"), 1)
        .await
        .expect("drop after");
    connection.close().await.expect("close");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_applies_row_edits() {
    applies_row_edits("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_applies_row_edits() {
    applies_row_edits("mysql").await;
}

/// Row count and a checksum over every value of the export test table.
async fn checksum(
    connection: &mut dyn sondasql_core::Connection,
    table: &str,
) -> Vec<sondasql_core::Value> {
    let sql = format!(
        "SELECT COUNT(*), CRC32(GROUP_CONCAT(id, '|', IFNULL(note, '-'), '|', amount, '|', HEX(data) ORDER BY id SEPARATOR '#')) FROM {table}"
    );
    match &connection.execute(&sql, 1).await.expect("checksum")[0] {
        sondasql_core::QueryOutcome::Rows { rows, .. } => rows.rows[0].clone(),
        other => panic!("{other:?}"),
    }
}

/// Exports a table to an SQL script, drops it, runs the script and finds
/// the same rows again.
async fn export_round_trip(engine: &str) {
    use std::sync::atomic::AtomicBool;

    use sondasql_core::dump::{self, DumpOptions, ExportJob};
    use sondasql_core::import::{self, ImportOptions};
    use sondasql_core::sql::split::split;

    /// The digits 0 to 9; four of them joined count to 9999.
    const DIGITS: &str = "(SELECT 0 d UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 \
                          UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 \
                          UNION ALL SELECT 8 UNION ALL SELECT 9)";

    let target = target(engine);
    let db = target.database.clone();
    let table = "sondasql_export_test";
    let driver = MySqlDriver;
    let mut connection = driver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .expect("connect");
    connection
        .execute(&format!("DROP TABLE IF EXISTS {table}"), 1)
        .await
        .expect("drop before");
    connection
        .execute(
            &format!(
                "CREATE TABLE {table} (id INT PRIMARY KEY, note TEXT NULL, amount DECIMAL(10,2), data VARBINARY(8))"
            ),
            1,
        )
        .await
        .expect("create");
    connection
        .execute(
            &format!(
                "INSERT INTO {table} \
                 SELECT i, IF(i % 3 = 0, NULL, CONCAT('O''Neil \\\\ ', i, '\n;')), i * 1.25, UNHEX('00FF') \
                 FROM (SELECT a.d + 10 * b.d + 100 * c.d + 1000 * e.d + 1 AS i \
                       FROM {DIGITS} a, {DIGITS} b, {DIGITS} c, {DIGITS} e) n \
                 WHERE i <= 2500"
            ),
            1,
        )
        .await
        .expect("fill");

    let job = ExportJob::Sql {
        database: db.clone(),
        options: DumpOptions {
            objects: vec![table.into()],
            routines: false,
            ..DumpOptions::default()
        },
    };
    let mut out = Vec::new();
    let summary = dump::run(
        connection.as_mut(),
        driver.dialect(),
        &job,
        &mut out,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .expect("export");
    assert_eq!(summary.rows, 2500);
    let script = String::from_utf8(out).expect("UTF-8 script");
    assert!(script.contains("DROP TABLE IF EXISTS `sondasql_export_test`;"));

    connection
        .execute("SET SESSION group_concat_max_len = 10000000", 1)
        .await
        .expect("group_concat_max_len");
    let before = checksum(connection.as_mut(), table).await;
    connection
        .execute(&format!("DROP TABLE {table}"), 1)
        .await
        .expect("drop");
    // The dump comes back through the import of SQL files.
    let imported = import::run(
        connection.as_mut(),
        import::Source::new(
            std::io::Cursor::new(script.clone().into_bytes()),
            script.len() as u64,
        ),
        &ImportOptions {
            database: Some(db.clone()),
            stop_on_error: true,
            ..ImportOptions::default()
        },
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap_or_else(|e| panic!("import: {e:?}"));
    assert_eq!(imported.errors, 0);
    assert_eq!(imported.statements as usize, split(&script).len());
    let after = checksum(connection.as_mut(), table).await;
    assert_eq!(before, after);
    assert_eq!(after[0], sondasql_core::Value::Int(2500));

    connection
        .execute(&format!("DROP TABLE {table}"), 1)
        .await
        .expect("drop after");
    connection.close().await.expect("close");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_export_round_trip() {
    export_round_trip("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_export_round_trip() {
    export_round_trip("mysql").await;
}

/// What a new query tab asks of a connection, many times on several TLS
/// connections at once through the worker, with cancelled statements in
/// between: every request must get its answer.
fn query_tabs_get_answers(engine: &str) {
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    use sondasql_core::drivers::Drivers;
    use sondasql_core::secrets::MemoryStore;
    use sondasql_core::worker::{Command, Event, Worker};

    const CONNECTIONS: u64 = 3;
    const ROUNDS: u64 = 25;

    let target = target(engine);
    let (tx, events) = mpsc::channel();
    let worker = Worker::start(
        Drivers::new(vec![Arc::new(MySqlDriver)]),
        Arc::new(MemoryStore::default()),
        move |event| {
            let _ = tx.send(event);
        },
    )
    .expect("worker");
    let next = |what: &str| {
        events
            .recv_timeout(Duration::from_secs(15))
            .unwrap_or_else(|_| panic!("no answer while waiting for {what}"))
    };

    for conn in 1..=CONNECTIONS {
        worker.send(Command::Connect {
            conn,
            driver: MySqlDriver.id().into(),
            params: params(&target, TlsMode::Unverified),
        });
    }
    let mut connected = 0;
    while connected < CONNECTIONS {
        if let Event::Connected { result, .. } = next("connections") {
            result.expect("connect");
            connected += 1;
        }
    }

    let database = target.database.clone();
    let mut pending = std::collections::BTreeSet::new();
    let mut request = 0;
    for round in 0..ROUNDS {
        // A cancel stops whatever the connection runs, so a round that
        // cancels runs only its statement.
        let slow = round % 5 == 4;
        for conn in 1..=CONNECTIONS {
            if !slow {
                request += 1;
                pending.insert(request);
                worker.send(Command::ListObjects {
                    conn,
                    request,
                    database: database.clone(),
                });
                request += 1;
                pending.insert(request);
                worker.send(Command::LoadCompletions {
                    conn,
                    request,
                    database: database.clone(),
                });
            }
            request += 1;
            pending.insert(request);
            let statements = if slow {
                vec!["SELECT SLEEP(3)".to_owned(), "SELECT 1".to_owned()]
            } else {
                vec![
                    "SELECT 1".to_owned(),
                    "SHOW TABLES".to_owned(),
                    "SELECT SLEEP(0.02)".to_owned(),
                ]
            };
            worker.send(Command::Execute {
                conn,
                request,
                database: Some(database.clone()),
                statements,
                max_rows: 1000,
                user: false,
            });
            if slow {
                std::thread::sleep(Duration::from_millis(100));
                worker.send(Command::Cancel {
                    conn,
                    request: None,
                });
            }
        }
        while !pending.is_empty() {
            let done = match next(&format!("requests {pending:?} in round {round}")) {
                Event::Objects {
                    request, result, ..
                } => {
                    result.expect("objects");
                    request
                }
                Event::Completions {
                    request, result, ..
                } => {
                    result.expect("completions");
                    request
                }
                Event::Executed { request, .. } => request,
                Event::Statement { result, .. } => {
                    if let Err(error) = result {
                        panic!("statement failed: {error:?}");
                    }
                    continue;
                }
                Event::CancelFailed { error, .. } => panic!("cancel failed: {error}"),
                _ => continue,
            };
            pending.remove(&done);
        }
    }
    for conn in 1..=CONNECTIONS {
        worker.send(Command::Disconnect { conn });
    }
}

/// A cancel that reaches the server after its statement ended must not
/// stop the next statement of the connection.
fn late_cancels_stop_nothing(engine: &str) {
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    use sondasql_core::drivers::Drivers;
    use sondasql_core::secrets::MemoryStore;
    use sondasql_core::worker::{Command, Event, Worker};

    let target = target(engine);
    let (tx, events) = mpsc::channel();
    let worker = Worker::start(
        Drivers::new(vec![Arc::new(MySqlDriver)]),
        Arc::new(MemoryStore::default()),
        move |event| {
            let _ = tx.send(event);
        },
    )
    .expect("worker");
    let next = || {
        events
            .recv_timeout(Duration::from_secs(15))
            .expect("an answer")
    };
    worker.send(Command::Connect {
        conn: 1,
        driver: MySqlDriver.id().into(),
        params: params(&target, TlsMode::Disabled),
    });
    loop {
        if let Event::Connected { result, .. } = next() {
            result.expect("connect");
            break;
        }
    }
    let run = |request: u64, sql: &str| {
        worker.send(Command::Execute {
            conn: 1,
            request,
            database: None,
            statements: vec![sql.to_owned()],
            max_rows: 10,
            user: false,
        });
    };
    for round in 0..5u64 {
        // The statement ends long before the KILL QUERY of the cancel
        // reaches the server over a connection of its own, while the next
        // statement runs.
        run(round * 2 + 1, "SELECT 1");
        worker.send(Command::Cancel {
            conn: 1,
            request: None,
        });
        run(round * 2 + 2, "SELECT SLEEP(1)");
        loop {
            match next() {
                Event::Statement {
                    request,
                    result: Err(error),
                    ..
                } if request == round * 2 + 2 => {
                    panic!("round {round}: the next statement failed: {error}");
                }
                Event::Executed {
                    request, cancelled, ..
                } if request == round * 2 + 2 => {
                    assert!(!cancelled, "round {round}");
                    break;
                }
                Event::CancelFailed { error, .. } => panic!("cancel failed: {error}"),
                _ => {}
            }
        }
    }
    worker.send(Command::Disconnect { conn: 1 });
}

#[test]
#[ignore = "needs the DBDock MariaDB database"]
fn mariadb_late_cancels_stop_nothing() {
    late_cancels_stop_nothing("mariadb");
}

#[test]
#[ignore = "needs the DBDock MySQL database"]
fn mysql_late_cancels_stop_nothing() {
    late_cancels_stop_nothing("mysql");
}

#[test]
#[ignore = "needs the DBDock MariaDB database"]
fn mariadb_query_tabs_get_answers() {
    query_tabs_get_answers("mariadb");
}

#[test]
#[ignore = "needs the DBDock MySQL database"]
fn mysql_query_tabs_get_answers() {
    query_tabs_get_answers("mysql");
}

/// A dump written without `--hex-blob` has binary data as raw bytes in its
/// strings; they arrive unchanged.
async fn imports_raw_binary_data(engine: &str) {
    use std::sync::atomic::AtomicBool;

    use sondasql_core::import::{self, ImportOptions};

    let target = target(engine);
    let mut connection = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .expect("connect");
    let mut script: Vec<u8> = b"DROP TABLE IF EXISTS sondasql_raw_test;\n\
        CREATE TABLE sondasql_raw_test (id INT PRIMARY KEY, data VARBINARY(16), note VARCHAR(10));\n\
        INSERT INTO sondasql_raw_test VALUES (1, '"
        .to_vec();
    // Every byte that mysqldump writes as it is, and its escapes.
    script.extend_from_slice(b"\xFF\xFE\x80\xC3\\0\\'\\\\;\x01");
    script.extend_from_slice("', 'zażółć');\n".as_bytes());
    let total = script.len() as u64;
    let summary = import::run(
        connection.as_mut(),
        import::Source::new(std::io::Cursor::new(script), total),
        &ImportOptions {
            database: Some(target.database.clone()),
            stop_on_error: true,
            ..ImportOptions::default()
        },
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap_or_else(|e| panic!("import: {e:?}"));
    assert_eq!(summary.statements, 3);
    let outcome = connection
        .execute(
            "SELECT HEX(data), note FROM sondasql_raw_test WHERE id = 1",
            1,
        )
        .await
        .expect("select");
    let sondasql_core::QueryOutcome::Rows { rows, .. } = &outcome[0] else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        rows.rows[0],
        vec![
            sondasql_core::Value::Text("FFFE80C300275C3B01".into()),
            sondasql_core::Value::Text("zażółć".into()),
        ]
    );
    connection
        .execute("DROP TABLE sondasql_raw_test", 1)
        .await
        .expect("drop");
    connection.close().await.expect("close");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_imports_raw_binary_data() {
    imports_raw_binary_data("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_imports_raw_binary_data() {
    imports_raw_binary_data("mysql").await;
}

/// The statements written for the tree and the process list run on the
/// server: a database made and dropped, a table emptied and dropped, the
/// ready queries of a table, and a statement stopped from the list.
async fn tool_statements_run(engine: &str) {
    use sondasql_core::sql::templates::{query, Operation, QueryKind};

    let target = target(engine);
    let driver = MySqlDriver;
    let dialect = driver.dialect();
    let mut connection = driver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .expect("connect");
    let db = target.database.clone();
    connection
        .execute("DROP TABLE IF EXISTS sondasql_tools_test", 1)
        .await
        .expect("drop before");
    connection
        .execute(
            "CREATE TABLE sondasql_tools_test (id INT AUTO_INCREMENT PRIMARY KEY, \
             name VARCHAR(20) NOT NULL, note TEXT NULL, price DECIMAL(6,2) NOT NULL DEFAULT 1)",
            1,
        )
        .await
        .expect("create");
    let columns = connection
        .table_columns(&db, "sondasql_tools_test")
        .await
        .expect("columns");
    let key = vec!["id".to_owned()];
    for kind in [
        QueryKind::Insert,
        QueryKind::Update,
        QueryKind::Select,
        QueryKind::Delete,
    ] {
        let sql = query(
            dialect,
            None,
            "sondasql_tools_test",
            &columns,
            Some(&key),
            kind,
        );
        connection
            .execute(&sql, 10)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }
    let empty = Operation::EmptyTable {
        database: db.clone(),
        table: "sondasql_tools_test".into(),
    };
    let drop = Operation::DropTable {
        database: db.clone(),
        table: "sondasql_tools_test".into(),
    };
    for operation in [empty, drop] {
        connection
            .execute(&operation.statements(dialect)[0], 1)
            .await
            .unwrap_or_else(|e| panic!("{operation:?}: {e}"));
    }

    // The test user may not create databases; that is the server's answer.
    let create = Operation::CreateDatabase {
        database: "sondasql_tools_db".into(),
    };
    if connection
        .execute(&create.statements(dialect)[0], 1)
        .await
        .is_ok()
    {
        let drop = Operation::DropDatabase {
            database: "sondasql_tools_db".into(),
        };
        connection
            .execute(&drop.statements(dialect)[0], 1)
            .await
            .expect("drop database");
    }

    // A sleeping statement on another connection is stopped from the list.
    let mut sleeper = driver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .expect("connect sleeper");
    let sleeper_id = sleeper.connection_id();
    let sleeping = tokio::spawn(async move {
        let result = sleeper.execute("SELECT SLEEP(20)", 1).await;
        (sleeper, result)
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let list = connection
        .execute(dialect.process_list().expect("a process list"), 1000)
        .await
        .expect("process list");
    let sondasql_core::QueryOutcome::Rows { rows, .. } = &list[0] else {
        panic!("{list:?}");
    };
    let id_column = rows
        .columns
        .iter()
        .position(|c| c.name.eq_ignore_ascii_case("id"))
        .expect("an Id column");
    assert!(rows.rows.iter().any(|row| match &row[id_column] {
        sondasql_core::Value::UInt(id) => *id == sleeper_id,
        sondasql_core::Value::Int(id) => *id as u64 == sleeper_id,
        other => panic!("{other:?}"),
    }));
    let (variables, status) = dialect.server_variables().expect("variables");
    for sql in [variables, status] {
        let outcome = connection.execute(sql, 5000).await.expect(sql);
        let sondasql_core::QueryOutcome::Rows { rows, .. } = &outcome[0] else {
            panic!("{sql}: {outcome:?}");
        };
        assert_eq!(rows.columns.len(), 2, "{sql}");
        assert!(rows.rows.len() > 10, "{sql}");
    }
    let started = std::time::Instant::now();
    connection
        .execute(&dialect.kill(sleeper_id, true).expect("kill"), 1)
        .await
        .expect("kill query");
    let (sleeper, _) = sleeping.await.expect("sleeper");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    sleeper.close().await.expect("close sleeper");
    connection.close().await.expect("close");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_tool_statements_run() {
    tool_statements_run("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_tool_statements_run() {
    tool_statements_run("mysql").await;
}

/// A read-only session reads, and the server refuses its writes.
async fn read_only_sessions_cannot_write(engine: &str) {
    let target = target(engine);
    let mut writer = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .expect("connect");
    writer
        .execute("DROP TABLE IF EXISTS sondasql_read_only_test", 1)
        .await
        .expect("drop before");
    writer
        .execute(
            "CREATE TABLE sondasql_read_only_test (id INT PRIMARY KEY)",
            1,
        )
        .await
        .expect("create");
    let mut reader = MySqlDriver
        .connect(&ConnectParams {
            read_only: true,
            ..params(&target, TlsMode::Disabled)
        })
        .await
        .expect("connect read-only");
    reader
        .execute("SELECT * FROM sondasql_read_only_test", 10)
        .await
        .expect("select");
    let error = reader
        .execute("INSERT INTO sondasql_read_only_test VALUES (1)", 1)
        .await
        .expect_err("the insert is refused");
    assert!(matches!(error, Error::Server { code: 1792, .. }), "{error}");
    // Nor does it get writable by a variable or a second statement.
    reader
        .execute("SET SESSION transaction_read_only = 0", 1)
        .await
        .ok();
    let error = reader
        .execute("INSERT INTO sondasql_read_only_test VALUES (2)", 1)
        .await
        .expect_err("the insert is still refused");
    assert!(matches!(error, Error::Server { code: 1792, .. }), "{error}");
    reader
        .execute("SET SESSION sql_mode = 'NO_BACKSLASH_ESCAPES'", 1)
        .await
        .expect("sql mode");
    reader
        .execute(
            r"SELECT '\'; SET SESSION TRANSACTION READ WRITE; INSERT INTO sondasql_read_only_test VALUES (3); -- '",
            1,
        )
        .await
        .expect_err("two statements in one are refused");
    assert_eq!(
        count(
            writer.as_mut(),
            "SELECT COUNT(*) FROM sondasql_read_only_test"
        )
        .await,
        0
    );
    // A filter is a condition and nothing more, in any session.
    let page = PageQuery {
        database: target.database.clone(),
        table: "sondasql_read_only_test".into(),
        filter: Some("1 = 1); INSERT INTO sondasql_read_only_test VALUES (4); -- ".into()),
        key: Vec::new(),
        order: None,
        dump: None,
        offset: 0,
        limit: 10,
    };
    writer
        .select_page(&page)
        .await
        .expect_err("a second statement in the filter");
    assert_eq!(
        count(
            writer.as_mut(),
            "SELECT COUNT(*) FROM sondasql_read_only_test"
        )
        .await,
        0
    );
    reader.close().await.expect("close reader");
    writer
        .execute("DROP TABLE sondasql_read_only_test", 1)
        .await
        .expect("drop");
    writer.close().await.expect("close");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_read_only_sessions_cannot_write() {
    read_only_sessions_cannot_write("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_read_only_sessions_cannot_write() {
    read_only_sessions_cannot_write("mysql").await;
}

async fn show_create(c: &mut dyn sondasql_core::Connection, db: &str, name: &str) -> String {
    c.create_statement(db, name, ObjectKind::Table)
        .await
        .expect("show create")
}

/// The table designer on a real server: a table read from `SHOW CREATE
/// TABLE` is made again as a copy that the server shows the same way, and
/// a set of changes runs and reads back as designed.
async fn table_designer_round_trip(engine: &str) {
    use sondasql_core::design::{ColumnDesign, DefaultValue, IndexColumn, IndexDesign, IndexKind};

    let target = target(engine);
    let driver = MySqlDriver;
    let dialect = driver.dialect();
    let db = target.database.clone();
    let mut c = driver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .expect("connect");
    for sql in [
        "DROP TABLE IF EXISTS sd_kids",
        "DROP TABLE IF EXISTS sd_copy",
        "DROP TABLE IF EXISTS sd_child",
        "DROP TABLE IF EXISTS sd_parent",
        "CREATE TABLE sd_parent (id INT UNSIGNED NOT NULL AUTO_INCREMENT, code CHAR(3) NOT NULL, \
         PRIMARY KEY (id), UNIQUE KEY uq_code (code)) ENGINE=InnoDB COMMENT='Parents'",
        "CREATE TABLE sd_child (id BIGINT NOT NULL AUTO_INCREMENT, parent_id INT UNSIGNED NULL, \
         name VARCHAR(50) COLLATE utf8mb4_bin NOT NULL DEFAULT 'it''s \\ x', \
         price DECIMAL(10,2) NOT NULL DEFAULT 0.00, kind ENUM('a','b''c') DEFAULT 'a', note TEXT, \
         created TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP, \
         total DECIMAL(12,2) AS (price * 2) VIRTUAL, data VARBINARY(8) DEFAULT NULL COMMENT 'raw ''bytes''', \
         PRIMARY KEY (id), KEY idx_name (name(10), price DESC), FULLTEXT KEY ft_note (note), \
         CONSTRAINT fk_sd_parent FOREIGN KEY (parent_id) REFERENCES sd_parent (id) \
         ON DELETE SET NULL ON UPDATE CASCADE, CONSTRAINT chk_sd_price CHECK (price >= 0)) \
         ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COMMENT='Children'",
    ] {
        c.execute(sql, 1).await.unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }
    let child_sql = show_create(c.as_mut(), &db, "sd_child").await;
    let original = dialect.parse_table(&child_sql).expect("parsed");
    assert_eq!(original.columns.len(), 9, "{child_sql}");
    assert!(dialect
        .table_statements(&db, Some(&original), &original)
        .is_empty());

    // A copy made from the design looks the same to the server.
    let mut copy = original.clone();
    copy.name = "sd_copy".into();
    for key in &mut copy.foreign_keys {
        key.name = "fk_sd_copy_parent".into();
    }
    for other in &mut copy.other_definitions {
        *other = other.replace("chk_sd_price", "chk_sd_copy_price");
    }
    for sql in dialect.table_statements(&db, None, &copy) {
        c.execute(&sql, 1)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }
    let copy_sql = show_create(c.as_mut(), &db, "sd_copy").await;
    let mut read_copy = dialect.parse_table(&copy_sql).expect("copy parsed");
    read_copy.name = "sd_child".into();
    for key in &mut read_copy.foreign_keys {
        key.name = "fk_sd_parent".into();
        key.original = Some("fk_sd_parent".into());
    }
    for other in &mut read_copy.other_definitions {
        *other = other.replace("chk_sd_copy_price", "chk_sd_price");
    }
    assert_eq!(read_copy, original, "{copy_sql}");

    // Changes: rename a column its index and key use, change a type, move
    // a column, drop and add columns, an index and a foreign key, comment,
    // and rename the table.
    let mut design = original.clone();
    let parent = design
        .columns
        .iter_mut()
        .find(|c| c.name == "parent_id")
        .unwrap();
    parent.name = "owner_id".into();
    for index in &mut design.indexes {
        for column in &mut index.columns {
            if column.name == "parent_id" {
                column.name = "owner_id".into();
            }
        }
    }
    design.foreign_keys[0].columns = vec!["owner_id".into()];
    design.foreign_keys[0].on_delete = "CASCADE".into();
    design
        .columns
        .iter_mut()
        .find(|c| c.name == "price")
        .unwrap()
        .length = "12,2".into();
    let at = design
        .columns
        .iter()
        .position(|c| c.name == "note")
        .unwrap();
    let note = design.columns.remove(at);
    design.columns.insert(1, note);
    design.columns.retain(|c| c.name != "data");
    design.columns.push(ColumnDesign {
        name: "slug".into(),
        data_type: "varchar".into(),
        length: "80".into(),
        default: DefaultValue::Text(String::new()),
        ..ColumnDesign::default()
    });
    design.indexes.retain(|i| i.name != "ft_note");
    design.indexes.push(IndexDesign {
        kind: IndexKind::Unique,
        name: "uq_slug".into(),
        columns: vec![IndexColumn {
            name: "slug".into(),
            ..IndexColumn::default()
        }],
        ..IndexDesign::default()
    });
    design.options.comment = "Kids".into();
    design.name = "sd_kids".into();
    assert!(sondasql_core::design::problems(&design).is_empty());
    for sql in dialect.table_statements(&db, Some(&original), &design) {
        c.execute(&sql, 1)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }
    let kids_sql = show_create(c.as_mut(), &db, "sd_kids").await;
    let kids = dialect.parse_table(&kids_sql).expect("kids parsed");
    let names: Vec<&str> = kids.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        ["id", "note", "owner_id", "name", "price", "kind", "created", "total", "slug"],
        "{kids_sql}"
    );
    assert_eq!(kids.columns[4].length, "12,2");
    assert!(kids
        .indexes
        .iter()
        .any(|i| i.name == "uq_slug" && i.kind == IndexKind::Unique));
    assert!(!kids.indexes.iter().any(|i| i.name == "ft_note"));
    assert_eq!(kids.foreign_keys[0].columns, ["owner_id"]);
    assert_eq!(kids.foreign_keys[0].on_delete, "CASCADE");
    assert_eq!(kids.options.comment, "Kids");
    assert_eq!(kids.other_definitions.len(), 1, "{kids_sql}");

    for sql in [
        "DROP TABLE sd_kids",
        "DROP TABLE sd_copy",
        "DROP TABLE sd_parent",
    ] {
        c.execute(sql, 1).await.expect(sql);
    }
    c.close().await.expect("close");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_table_designer_round_trip() {
    table_designer_round_trip("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_table_designer_round_trip() {
    table_designer_round_trip("mysql").await;
}

/// The rows of the first result of `sql`.
async fn rows_of(
    c: &mut dyn sondasql_core::Connection,
    sql: &str,
) -> Vec<Vec<sondasql_core::Value>> {
    let outcome = c
        .execute(sql, 10_000)
        .await
        .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    match outcome.into_iter().next() {
        Some(sondasql_core::QueryOutcome::Rows { rows, .. }) => rows.rows,
        other => panic!("{sql}: {other:?}"),
    }
}

fn text_of(value: &sondasql_core::Value) -> String {
    use sondasql_core::Value;
    match value {
        Value::Text(s) | Value::Decimal(s) => s.clone(),
        Value::Int(i) => i.to_string(),
        Value::UInt(u) => u.to_string(),
        Value::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
        other => format!("{other:?}"),
    }
}

async fn run_all(c: &mut dyn sondasql_core::Connection, statements: &[String]) {
    for sql in statements {
        c.execute(sql, 100)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }
}

/// Root of a DBDock database, for what the test user may not do.
fn root_params(target: &Target) -> Option<ConnectParams> {
    let password = target.admin_password.clone()?;
    Some(ConnectParams {
        user: "root".into(),
        password,
        ..params(target, TlsMode::Disabled)
    })
}

/// Copying and renaming tables, maintenance and finding text.
async fn table_tools_run(engine: &str) {
    use sondasql_core::maintenance::{Maintenance, MaintenanceKind};
    use sondasql_core::search::{plan, SearchColumn, SearchColumns, SearchMatch, SearchOptions};
    use sondasql_core::sql::templates::Operation;
    use sondasql_core::PageQuery;

    let target = target(engine);
    let driver = MySqlDriver;
    let dialect = driver.dialect();
    let db = target.database.clone();
    let mut c = driver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .expect("connect");
    run_all(
        c.as_mut(),
        &[
            "DROP TABLE IF EXISTS tt_src".into(),
            "DROP TABLE IF EXISTS tt_copy".into(),
            "DROP TABLE IF EXISTS tt_moved".into(),
            "CREATE TABLE tt_src (id INT PRIMARY KEY, name VARCHAR(30), note TEXT, n INT, \
             twice INT AS (n * 2) VIRTUAL)"
                .into(),
            "INSERT INTO tt_src (id, name, note, n) VALUES (1, 'Zoë 50%_off', NULL, 7), \
             (2, 'back\\\\slash', 'it''s here', 8), (3, 'plain', 'other', 50)"
                .into(),
        ],
    )
    .await;

    // A copy with its rows, but not the generated column's values.
    let copy = Operation::CopyTable {
        database: db.clone(),
        table: "tt_src".into(),
        name: "tt_copy".into(),
        data: true,
        columns: ["id", "name", "note", "n"].map(String::from).to_vec(),
        create: String::new(),
    };
    run_all(c.as_mut(), &copy.statements(dialect)).await;
    let rename = Operation::RenameTable {
        database: db.clone(),
        table: "tt_copy".into(),
        name: "tt_moved".into(),
    };
    run_all(c.as_mut(), &rename.statements(dialect)).await;
    let counted = rows_of(c.as_mut(), "SELECT COUNT(*), SUM(twice) FROM tt_moved").await;
    assert_eq!(text_of(&counted[0][0]), "3");
    assert_eq!(text_of(&counted[0][1]), "130");

    let tables = ["tt_src".to_owned(), "tt_moved".to_owned()];
    for kind in MaintenanceKind::ALL {
        let options = dialect.maintenance_options(kind);
        for option in std::iter::once(None).chain(options.iter().map(|o| Some(*o))) {
            let task = Maintenance {
                kind,
                option: option.map(str::to_owned),
            };
            let sql = dialect.maintenance(&db, &tables, &task).remove(0);
            // MySQL 8 gives `OPTIMIZE LOCAL` a privilege of its own, which
            // the test user does not have.
            match c.execute(&sql, 100).await {
                Err(Error::Server { code: 1227, .. }) if option == Some("LOCAL") => continue,
                Err(e) => panic!("{sql}\n{e}"),
                Ok(_) => {}
            }
            let rows = rows_of(c.as_mut(), &sql).await;
            assert!(rows.len() >= 2, "{sql}: {rows:?}");
        }
    }

    let columns: Vec<SearchColumn> =
        rows_of(c.as_mut(), &dialect.search_columns(&db).expect("columns"))
            .await
            .iter()
            .map(|row| SearchColumn {
                table: text_of(&row[0]),
                column: text_of(&row[1]),
                data_type: text_of(&row[2]),
            })
            .filter(|c| tables.contains(&c.table))
            .collect();
    let cases = [
        ("50%_", SearchMatch::Contains, SearchColumns::Text, 1),
        ("back\\slash", SearchMatch::Contains, SearchColumns::Text, 1),
        ("zo", SearchMatch::StartsWith, SearchColumns::Text, 1),
        ("PLAIN", SearchMatch::Exact, SearchColumns::Text, 1),
        ("^it", SearchMatch::Regex, SearchColumns::Text, 1),
        ("50", SearchMatch::Exact, SearchColumns::Text, 0),
        ("50", SearchMatch::Exact, SearchColumns::All, 1),
        ("14", SearchMatch::Exact, SearchColumns::All, 1),
        ("e", SearchMatch::Contains, SearchColumns::Text, 3),
    ];
    for (text, matching, scope, expected) in cases {
        let options = SearchOptions {
            text: text.into(),
            matching,
            columns: scope,
        };
        let searches = plan(dialect, &db, &columns, &options);
        assert_eq!(searches.len(), 2, "{text}");
        for search in &searches {
            let rows = rows_of(c.as_mut(), &search.statement).await;
            assert_eq!(
                text_of(&rows[0][0]),
                expected.to_string(),
                "{}",
                search.statement
            );
            // The condition filters the Data tab the same way.
            let page = c
                .select_page(&PageQuery {
                    database: db.clone(),
                    table: search.table.clone(),
                    filter: Some(search.condition.clone()),
                    order: None,
                    key: Vec::new(),
                    dump: None,
                    offset: 0,
                    limit: 100,
                })
                .await
                .expect("filtered page");
            assert_eq!(page.rows.rows.len(), expected, "{}", search.condition);
        }
    }
    run_all(
        c.as_mut(),
        &["DROP TABLE tt_src".into(), "DROP TABLE tt_moved".into()],
    )
    .await;
    c.close().await.expect("close");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_table_tools_run() {
    table_tools_run("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_table_tools_run() {
    table_tools_run("mysql").await;
}

/// Views, routines and triggers made, read back, changed and renamed with
/// the statements of their editor.
async fn object_editors_round_trip(engine: &str) {
    use sondasql_core::objects::{new_object, Parameter};

    let target = target(engine);
    let Some(root) = root_params(&target) else {
        eprintln!("{engine}: no root password in DBDock, skipped");
        return;
    };
    let driver = MySqlDriver;
    let dialect = driver.dialect();
    let db = target.database.clone();
    let mut c = driver.connect(&root).await.expect("connect as root");
    let mut setup: Vec<String> = [
        "DROP TABLE IF EXISTS oe_items",
        "DROP VIEW IF EXISTS oe_v",
        "DROP VIEW IF EXISTS oe_v2",
        "DROP PROCEDURE IF EXISTS oe_p",
        "DROP FUNCTION IF EXISTS oe_f",
        "DROP FUNCTION IF EXISTS oe_f2",
    ]
    .map(String::from)
    .to_vec();
    setup.push(
        "CREATE TABLE oe_items (id INT PRIMARY KEY, name VARCHAR(20), n INT NOT NULL DEFAULT 0)"
            .into(),
    );
    run_all(c.as_mut(), &setup).await;

    let mut view = new_object(ObjectKind::View, "");
    view.name = "oe_v".into();
    view.body = "SELECT id, name FROM oe_items WHERE n >= 0".into();
    view.security = "INVOKER".into();
    view.check_option = "CASCADED".into();
    let mut procedure = new_object(ObjectKind::Procedure, "");
    procedure.name = "oe_p".into();
    procedure.parameters = vec![
        Parameter {
            mode: "IN".into(),
            name: "p_name".into(),
            data_type: "varchar(20)".into(),
        },
        Parameter {
            mode: "OUT".into(),
            name: "p_count".into(),
            data_type: "int".into(),
        },
    ];
    procedure.comment = "It's a test".into();
    procedure.data_access = "MODIFIES SQL DATA".into();
    procedure.body = "BEGIN\n  INSERT INTO oe_items (id, name) VALUES (100, p_name);\n  \
                      SELECT COUNT(*) INTO p_count FROM oe_items;\nEND"
        .into();
    let mut function = new_object(ObjectKind::Function, "");
    function.name = "oe_f".into();
    function.parameters = vec![Parameter {
        mode: String::new(),
        name: "n".into(),
        data_type: "int".into(),
    }];
    function.returns = "varchar(30)".into();
    function.deterministic = true;
    function.body = "RETURN CONCAT('n=', n)".into();
    let mut trigger = new_object(ObjectKind::Trigger, "oe_items");
    trigger.name = "oe_t".into();
    trigger.body = "SET NEW.n = NEW.n + 1".into();

    for design in [&view, &procedure, &function, &trigger] {
        let plan = dialect.object_statements(&db, None, design);
        run_all(c.as_mut(), &plan.statements).await;
    }
    let objects = c.list_objects(&db).await.expect("objects");
    for (kind, name) in [
        (ObjectKind::View, "oe_v"),
        (ObjectKind::Procedure, "oe_p"),
        (ObjectKind::Function, "oe_f"),
        (ObjectKind::Trigger, "oe_t"),
    ] {
        assert!(
            objects.iter().any(|o| o.kind == kind && o.name == name),
            "{kind:?} {name}"
        );
    }

    async fn parsed(
        c: &mut dyn sondasql_core::Connection,
        dialect: &dyn sondasql_core::edit::Dialect,
        db: &str,
        kind: ObjectKind,
        name: &str,
    ) -> sondasql_core::objects::ObjectDesign {
        let create = c
            .create_statement(db, name, kind)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        dialect
            .parse_object(kind, &create)
            .unwrap_or_else(|| panic!("cannot read {create}"))
    }

    // Read back as made; unchanged, nothing runs.
    let v = parsed(c.as_mut(), dialect, &db, ObjectKind::View, "oe_v").await;
    assert_eq!(
        (v.security.as_str(), v.check_option.as_str()),
        ("INVOKER", "CASCADED")
    );
    assert!(v.body.to_lowercase().contains("from"), "{}", v.body);
    assert!(dialect
        .object_statements(&db, Some(&v), &v)
        .statements
        .is_empty());
    let p = parsed(c.as_mut(), dialect, &db, ObjectKind::Procedure, "oe_p").await;
    assert_eq!(p.parameters, procedure.parameters);
    assert_eq!(p.comment, "It's a test");
    assert_eq!(p.data_access, "MODIFIES SQL DATA");
    assert_eq!(p.body, procedure.body);
    let f = parsed(c.as_mut(), dialect, &db, ObjectKind::Function, "oe_f").await;
    assert!(f.deterministic);
    assert!(f.returns.starts_with("varchar(30)"), "{}", f.returns);
    assert_eq!(f.body, function.body);
    let t = parsed(c.as_mut(), dialect, &db, ObjectKind::Trigger, "oe_t").await;
    assert_eq!(
        (t.timing.as_str(), t.event.as_str(), t.table.as_str()),
        ("BEFORE", "INSERT", "oe_items")
    );
    assert_eq!(t.body, trigger.body);

    // Changes: a view in place and renamed, a routine made again, a
    // function renamed, a trigger made again.
    let mut changed = v.clone();
    changed.body = "SELECT id, name, n FROM oe_items".into();
    changed.check_option = String::new();
    run_all(
        c.as_mut(),
        &dialect
            .object_statements(&db, Some(&v), &changed)
            .statements,
    )
    .await;
    let v = parsed(c.as_mut(), dialect, &db, ObjectKind::View, "oe_v").await;
    assert!(v.body.contains("`n`"), "{}", v.body);
    let mut renamed = v.clone();
    renamed.name = "oe_v2".into();
    run_all(
        c.as_mut(),
        &dialect
            .object_statements(&db, Some(&v), &renamed)
            .statements,
    )
    .await;
    parsed(c.as_mut(), dialect, &db, ObjectKind::View, "oe_v2").await;
    assert!(c
        .create_statement(&db, "oe_v", ObjectKind::View)
        .await
        .is_err());

    let mut changed = p.clone();
    changed.body = "BEGIN\n  INSERT INTO oe_items (id, name) VALUES (200, p_name);\n  \
                    SELECT COUNT(*) INTO p_count FROM oe_items;\nEND"
        .into();
    let plan = dialect.object_statements(&db, Some(&p), &changed);
    assert!(plan.drops_first);
    run_all(c.as_mut(), &plan.statements).await;
    run_all(c.as_mut(), &["CALL oe_p('x', @count)".into()]).await;
    let count = rows_of(
        c.as_mut(),
        "SELECT @count, (SELECT n FROM oe_items WHERE id = 200)",
    )
    .await;
    assert_eq!(text_of(&count[0][0]), "1");
    assert_eq!(text_of(&count[0][1]), "1", "the trigger adds one");

    let mut renamed = f.clone();
    renamed.name = "oe_f2".into();
    run_all(
        c.as_mut(),
        &dialect
            .object_statements(&db, Some(&f), &renamed)
            .statements,
    )
    .await;
    let answer = rows_of(c.as_mut(), "SELECT oe_f2(5)").await;
    assert_eq!(text_of(&answer[0][0]), "n=5");

    let mut changed = t.clone();
    changed.body = "SET NEW.n = NEW.n + 10".into();
    run_all(
        c.as_mut(),
        &dialect
            .object_statements(&db, Some(&t), &changed)
            .statements,
    )
    .await;
    run_all(
        c.as_mut(),
        &["INSERT INTO oe_items (id, name) VALUES (300, 'y')".into()],
    )
    .await;
    let n = rows_of(c.as_mut(), "SELECT n FROM oe_items WHERE id = 300").await;
    assert_eq!(text_of(&n[0][0]), "10");

    run_all(
        c.as_mut(),
        &[
            "DROP VIEW oe_v2".into(),
            "DROP PROCEDURE oe_p".into(),
            "DROP FUNCTION oe_f2".into(),
            "DROP TABLE oe_items".into(),
        ],
    )
    .await;
    c.close().await.expect("close");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_object_editors_round_trip() {
    object_editors_round_trip("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_object_editors_round_trip() {
    object_editors_round_trip("mysql").await;
}

/// An account made, read back from its grants, changed and dropped with
/// the statements of the user manager.
async fn user_manager_round_trip(engine: &str) {
    use sondasql_core::users::{statements, Account, Grant, GrantScope, UserDesign};

    let target = target(engine);
    let Some(root) = root_params(&target) else {
        eprintln!("{engine}: no root password in DBDock, skipped");
        return;
    };
    let driver = MySqlDriver;
    let users = driver.dialect().users().expect("a user manager");
    let db = target.database.clone();
    let user = format!("sq_{engine}");
    let mut c = driver.connect(&root).await.expect("connect as root");
    run_all(
        c.as_mut(),
        &[
            format!("DROP USER IF EXISTS '{user}'@'%'"),
            format!("DROP USER IF EXISTS '{user}_2'@'%'"),
            "DROP TABLE IF EXISTS um_items".into(),
            "CREATE TABLE um_items (id INT PRIMARY KEY, name VARCHAR(20))".into(),
        ],
    )
    .await;

    let grant = |scope: GrantScope, privileges: &[&str]| Grant {
        scope,
        privileges: privileges.iter().map(|p| (*p).to_owned()).collect(),
        grant_option: false,
        kept: Vec::new(),
    };
    let database = GrantScope::Database {
        database: db.clone(),
    };
    let table = GrantScope::Table {
        database: db.clone(),
        table: "um_items".into(),
    };
    let design = UserDesign {
        user: user.clone(),
        host: "%".into(),
        password: Some("it's Pa55!".into()),
        grants: vec![
            grant(GrantScope::Global, &["PROCESS"]),
            grant(database.clone(), &["SELECT", "INSERT"]),
            grant(table.clone(), &["SELECT", "UPDATE"]),
        ],
        ..UserDesign::default()
    };
    let run = |list: Vec<sondasql_core::users::UserStatement>| -> Vec<String> {
        list.into_iter().map(|s| s.run).collect()
    };
    run_all(c.as_mut(), &run(statements(users, None, &design))).await;

    async fn read(
        c: &mut dyn sondasql_core::Connection,
        users: &dyn sondasql_core::users::UserDialect,
        account: &Account,
    ) -> UserDesign {
        let lines: Vec<String> = rows_of(c, &users.show_grants(account))
            .await
            .iter()
            .map(|row| text_of(&row[0]))
            .collect();
        users.parse_grants(account, &lines)
    }
    let account = design.account();
    let loaded = read(c.as_mut(), users, &account).await;
    let privileges = |d: &UserDesign, scope: &GrantScope| -> Vec<String> {
        d.grants
            .iter()
            .find(|g| &g.scope == scope)
            .map(|g| g.privileges.clone())
            .unwrap_or_default()
    };
    assert_eq!(privileges(&loaded, &GrantScope::Global), ["PROCESS"]);
    assert_eq!(privileges(&loaded, &database), ["SELECT", "INSERT"]);
    assert_eq!(privileges(&loaded, &table), ["SELECT", "UPDATE"]);
    assert!(statements(users, Some(&loaded), &loaded).is_empty());
    let login = |user: &str, password: &str| ConnectParams {
        user: user.into(),
        password: password.into(),
        ..params(&target, TlsMode::Unverified)
    };
    driver
        .connect(&login(&user, "it's Pa55!"))
        .await
        .expect("the new account logs in")
        .close()
        .await
        .expect("close");
    let accounts = rows_of(c.as_mut(), users.list_accounts()).await;
    assert!(accounts.iter().any(|row| text_of(&row[0]) == user));

    // Renamed, a new password, a privilege less, one more and the grant
    // option on the database; the table's grant goes.
    let mut changed = loaded.clone();
    changed.user = format!("{user}_2");
    changed.password = Some("second".into());
    changed.grants = vec![
        grant(GrantScope::Global, &["PROCESS"]),
        Grant {
            grant_option: true,
            ..grant(database.clone(), &["SELECT", "DELETE"])
        },
    ];
    run_all(c.as_mut(), &run(statements(users, Some(&loaded), &changed))).await;
    let reloaded = read(c.as_mut(), users, &changed.account()).await;
    assert_eq!(privileges(&reloaded, &database), ["SELECT", "DELETE"]);
    assert!(reloaded
        .grants
        .iter()
        .any(|g| g.scope == database && g.grant_option));
    assert!(privileges(&reloaded, &table).is_empty());
    driver
        .connect(&login(&changed.user, "second"))
        .await
        .expect("the new password works")
        .close()
        .await
        .expect("close");

    run_all(
        c.as_mut(),
        &[
            users.drop_user(&changed.account()),
            "DROP TABLE um_items".into(),
        ],
    )
    .await;
    c.close().await.expect("close");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_user_manager_round_trip() {
    user_manager_round_trip("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_user_manager_round_trip() {
    user_manager_round_trip("mysql").await;
}

/// The accounts of MariaDB with an ed25519 password. The server has the
/// plugin, but does not always load it.
#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_logs_in_with_ed25519() {
    let target = target("mariadb");
    let Some(root) = root_params(&target) else {
        eprintln!("mariadb: no root password in DBDock, skipped");
        return;
    };
    let mut c = MySqlDriver.connect(&root).await.expect("connect as root");
    // An error says that it is loaded already.
    let loaded = c.execute("INSTALL SONAME 'auth_ed25519'", 0).await.is_ok();
    run_all(
        c.as_mut(),
        &["CREATE OR REPLACE USER sonda_ed25519@'%' \
             IDENTIFIED VIA ed25519 USING PASSWORD('zażółć 1''2')"
            .into()],
    )
    .await;
    for tls in [TlsMode::Disabled, TlsMode::Unverified] {
        // Images of MariaDB 10 have no certificate.
        if tls != TlsMode::Disabled && MySqlDriver.connect(&params(&target, tls)).await.is_err() {
            continue;
        }
        let login = |password: &str| ConnectParams {
            user: "sonda_ed25519".into(),
            password: password.into(),
            database: None,
            ..params(&target, tls)
        };
        let user = MySqlDriver
            .connect(&login("zażółć 1'2"))
            .await
            .unwrap_or_else(|e| panic!("{tls:?}: {e}"));
        user.close().await.expect("close");
        let refused = MySqlDriver.connect(&login("wrong")).await.err();
        assert!(
            matches!(
                refused,
                Some(sondasql_core::Error::Server { code: 1045, .. })
            ),
            "{tls:?}: {refused:?}"
        );
    }
    run_all(c.as_mut(), &["DROP USER sonda_ed25519@'%'".into()]).await;
    if loaded {
        run_all(c.as_mut(), &["UNINSTALL SONAME 'auth_ed25519'".into()]).await;
    }
    c.close().await.expect("close");
}

/// An event made, read back, altered and renamed with the statements of
/// its editor.
async fn events_round_trip(engine: &str) {
    use sondasql_core::objects::new_object;

    let target = target(engine);
    let Some(root) = root_params(&target) else {
        eprintln!("{engine}: no root password in DBDock, skipped");
        return;
    };
    let driver = MySqlDriver;
    let dialect = driver.dialect();
    let db = target.database.clone();
    let mut c = driver.connect(&root).await.expect("connect as root");
    run_all(
        c.as_mut(),
        &[
            "DROP EVENT IF EXISTS ev_one".into(),
            "DROP EVENT IF EXISTS ev_two".into(),
        ],
    )
    .await;

    let mut event = new_object(ObjectKind::Event, "");
    event.name = "ev_one".into();
    event.schedule = "EVERY 1 HOUR STARTS '2030-01-01 00:00:00'".into();
    event.comment = "It's hourly".into();
    event.body = "SELECT 1".into();
    run_all(
        c.as_mut(),
        &dialect.object_statements(&db, None, &event).statements,
    )
    .await;
    let objects = c.list_objects(&db).await.expect("objects");
    assert!(objects
        .iter()
        .any(|o| o.kind == ObjectKind::Event && o.name == "ev_one"));

    let create = c
        .create_statement(&db, "ev_one", ObjectKind::Event)
        .await
        .expect("show create event");
    let loaded = dialect
        .parse_object(ObjectKind::Event, &create)
        .unwrap_or_else(|| panic!("cannot read {create}"));
    assert!(
        loaded.schedule.starts_with("EVERY 1 HOUR"),
        "{}",
        loaded.schedule
    );
    assert_eq!(loaded.comment, "It's hourly");
    assert_eq!(loaded.status, "ENABLE");
    assert_eq!(loaded.body, "SELECT 1");
    assert!(dialect
        .object_statements(&db, Some(&loaded), &loaded)
        .statements
        .is_empty());

    let mut changed = loaded.clone();
    changed.name = "ev_two".into();
    changed.status = "DISABLE".into();
    changed.preserve = true;
    changed.comment = String::new();
    changed.schedule = "EVERY 2 DAY STARTS '2030-01-01 00:00:00'".into();
    run_all(
        c.as_mut(),
        &dialect
            .object_statements(&db, Some(&loaded), &changed)
            .statements,
    )
    .await;
    assert!(c
        .create_statement(&db, "ev_one", ObjectKind::Event)
        .await
        .is_err());
    let create = c
        .create_statement(&db, "ev_two", ObjectKind::Event)
        .await
        .expect("renamed event");
    let reloaded = dialect.parse_object(ObjectKind::Event, &create).unwrap();
    assert!(
        reloaded.schedule.starts_with("EVERY 2 DAY"),
        "{}",
        reloaded.schedule
    );
    assert_eq!(reloaded.status, "DISABLE");
    assert!(reloaded.preserve);
    assert_eq!(reloaded.comment, "");

    run_all(c.as_mut(), &["DROP EVENT ev_two".into()]).await;
    c.close().await.expect("close");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_events_round_trip() {
    events_round_trip("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_events_round_trip() {
    events_round_trip("mysql").await;
}

/// A CSV file in Windows-1250, with a header, quotes, NULLs and more rows
/// than one statement takes, imported and then imported again over the
/// same keys.
async fn csv_import_round_trip(engine: &str) {
    use std::sync::atomic::AtomicBool;

    use sondasql_core::csv_import::{self, CsvFormat, CsvImport, Encoding, InsertMode};
    use sondasql_core::import::Source;

    let target = target(engine);
    let mut c = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .expect("connect");
    run_all(
        c.as_mut(),
        &[
            "DROP TABLE IF EXISTS csv_people".into(),
            "CREATE TABLE csv_people (id INT PRIMARY KEY, name VARCHAR(40) NOT NULL, \
             born DATE NULL, score DECIMAL(5,2) NULL) DEFAULT CHARSET = utf8mb4"
                .into(),
        ],
    )
    .await;
    // Columns in another order than the table, and one that is skipped.
    let mut file = b"name;id;born;skip;score\r\n\"\xA3ukasz; Jr\";1;2001-02-03;x;12.5\r\n".to_vec();
    file.extend_from_slice(b"\"Zo\x9Cka \"\"Z\"\"\";2;;x;\\N\r\n");
    for id in 3..=2500 {
        file.extend_from_slice(format!("p{id};{id};;x;1\r\n").as_bytes());
    }
    let mut plan = CsvImport {
        format: CsvFormat {
            delimiter: ';',
            quote: Some('"'),
            header: true,
            encoding: Encoding::Windows1250,
            sheet: None,
            decimal_comma: None,
        },
        database: target.database.clone(),
        table: "csv_people".into(),
        columns: vec![
            Some("name".into()),
            Some("id".into()),
            Some("born".into()),
            None,
            Some("score".into()),
        ],
        empty_as_null: true,
        null_text: r"\N".into(),
        mode: InsertMode::Insert,
        stop_on_error: true,
        create: Vec::new(),
    };
    async fn import(
        c: &mut dyn sondasql_core::Connection,
        plan: &CsvImport,
        file: Vec<u8>,
    ) -> Result<sondasql_core::import::ImportSummary, sondasql_core::import::ImportError> {
        let total = file.len() as u64;
        csv_import::run(
            c,
            MySqlDriver.dialect(),
            Source::new(std::io::Cursor::new(file), total),
            plan,
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .await
    }
    let summary = import(c.as_mut(), &plan, file.clone())
        .await
        .unwrap_or_else(|e| panic!("{engine} import: {e:?}"));
    assert_eq!(
        (summary.rows, summary.statements, summary.errors),
        (2500, 3, 0)
    );
    let rows = rows_of(
        c.as_mut(),
        "SELECT id, name, CAST(born AS CHAR), score FROM csv_people WHERE id <= 2 ORDER BY id",
    )
    .await;
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|r| r.iter().map(text_of).collect())
        .collect();
    assert_eq!(
        rows,
        [
            ["1", "Łukasz; Jr", "2001-02-03", "12.50"],
            ["2", "Zośka \"Z\"", "Null", "Null"],
        ]
    );

    // The same keys again: refused, skipped or replaced.
    let error = import(c.as_mut(), &plan, file.clone()).await.unwrap_err();
    assert!(format!("{error:?}").contains("Duplicate"), "{error:?}");
    plan.mode = InsertMode::Ignore;
    let summary = import(c.as_mut(), &plan, file.clone())
        .await
        .expect("ignore");
    assert_eq!(summary.errors, 0);
    plan.mode = InsertMode::Replace;
    let changed = b"name;id;born;skip;score\r\nNowy;1;;x;1\r\n".to_vec();
    import(c.as_mut(), &plan, changed).await.expect("replace");
    let rows = rows_of(
        c.as_mut(),
        "SELECT name, COUNT(*) OVER () FROM csv_people WHERE id = 1",
    )
    .await;
    assert_eq!(text_of(&rows[0][0]), "Nowy");
    let count = rows_of(c.as_mut(), "SELECT COUNT(*) FROM csv_people").await;
    assert_eq!(text_of(&count[0][0]), "2500");

    run_all(c.as_mut(), &["DROP TABLE csv_people".into()]).await;
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_csv_import_round_trip() {
    csv_import_round_trip("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_csv_import_round_trip() {
    csv_import_round_trip("mysql").await;
}

/// What a session sets on each connection: compression, its time zone and
/// a limit on statements.
async fn session_options_apply(engine: &str, product: Product) {
    let target = target(engine);
    let mut options = params(&target, TlsMode::Disabled);
    options.compress = true;
    options.setup.client_time_zone = true;
    options.setup.query_timeout = 7;
    let mut c = MySqlDriver
        .connect(&options)
        .await
        .unwrap_or_else(|e| panic!("{engine}: {e}"));
    let variable = if product == Product::MariaDb {
        "@@max_statement_time"
    } else {
        "@@max_execution_time"
    };
    let outcomes = c
        .execute(&format!("SELECT @@time_zone, {variable}"), 10)
        .await
        .unwrap();
    let sondasql_core::QueryOutcome::Rows { rows, .. } = &outcomes[0] else {
        panic!("{outcomes:?}");
    };
    assert_eq!(
        rows.rows[0][0].to_text(),
        sondasql_core::SessionSetup::utc_offset()
    );
    let limit = rows.rows[0][1].to_text();
    let expected = if product == Product::MariaDb {
        "7"
    } else {
        "7000"
    };
    assert!(limit.starts_with(expected), "{limit}");
    // A statement past the limit is stopped (MySQL stops only SELECT).
    let error = c
        .execute("SELECT SLEEP(10) FROM DUAL WHERE 1 = 1", 1)
        .await
        .err()
        .map(|e| e.to_string());
    if product == Product::MariaDb {
        assert!(error.is_some(), "the limit stops it");
    } else {
        // MySQL ends SLEEP early and returns 1 instead of failing.
        let _ = error;
    }
    c.close().await.unwrap();
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_session_options_apply() {
    session_options_apply("mariadb", Product::MariaDb).await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_session_options_apply() {
    session_options_apply("mysql", Product::MySql).await;
}

/// A server whose certificate comes from an authority of its own, for a
/// name other than the one connected to, that asks a user for a client
/// certificate. SONDASQL_TEST_TLS_DIR holds `ca.pem`, `client.pem` and
/// `client.key`; SONDASQL_TEST_TLS_PORT is the server (root password
/// `rootpw`, user `certuser` / `certpw` REQUIRE X509).
#[tokio::test]
#[ignore = "needs a MariaDB server with certificates of its own"]
async fn certificates_of_the_session() {
    let (Ok(dir), Ok(port)) = (
        std::env::var("SONDASQL_TEST_TLS_DIR"),
        std::env::var("SONDASQL_TEST_TLS_PORT"),
    ) else {
        eprintln!("SONDASQL_TEST_TLS_DIR or _PORT is not set, skipped");
        return;
    };
    let file = |name: &str| std::path::Path::new(&dir).join(name).display().to_string();
    let base = ConnectParams {
        host: "127.0.0.1".into(),
        port: port.parse().unwrap(),
        user: "root".into(),
        password: "rootpw".into(),
        ..ConnectParams::default()
    };
    let with = |tls: TlsMode, ca: bool| ConnectParams {
        tls,
        tls_files: sondasql_core::TlsFiles {
            ca: if ca { file("ca.pem") } else { String::new() },
            ..Default::default()
        },
        ..base.clone()
    };
    // The authority is unknown without its certificate.
    assert!(MySqlDriver
        .connect(&with(TlsMode::Verified, false))
        .await
        .is_err());
    assert!(MySqlDriver
        .connect(&with(TlsMode::VerifiedCa, false))
        .await
        .is_err());
    // Known, but the certificate is for another name.
    let error = MySqlDriver
        .connect(&with(TlsMode::Verified, true))
        .await
        .err()
        .expect("the name does not fit");
    assert!(
        error.to_string().to_lowercase().contains("name")
            || error.to_string().contains("NotValidFor"),
        "{error}"
    );
    // Checking only the authority passes.
    let c = MySqlDriver
        .connect(&with(TlsMode::VerifiedCa, true))
        .await
        .expect("the authority is trusted");
    assert!(c.server_info().tls);
    c.close().await.unwrap();

    // A user that needs a client certificate.
    let user = ConnectParams {
        user: "certuser".into(),
        password: "certpw".into(),
        ..with(TlsMode::VerifiedCa, true)
    };
    assert!(MySqlDriver.connect(&user).await.is_err(), "no certificate");
    let mut user = user;
    user.tls_files.cert = file("client.pem");
    user.tls_files.key = file("client.key");
    let mut c = MySqlDriver
        .connect(&user)
        .await
        .expect("with the certificate");
    let outcomes = c.execute("SELECT CURRENT_USER()", 1).await.unwrap();
    let sondasql_core::QueryOutcome::Rows { rows, .. } = &outcomes[0] else {
        panic!("{outcomes:?}");
    };
    assert!(rows.rows[0][0].to_text().starts_with("certuser@"));
    c.close().await.unwrap();
    // A wrong key file is a clear error.
    let mut broken = user.clone();
    broken.tls_files.key = file("missing.key");
    assert!(MySqlDriver.connect(&broken).await.is_err());
}

/// Results know the table of their columns, so a query of one table can
/// be edited like its Data tab.
async fn table_of(
    connection: &mut dyn sondasql_core::Connection,
    sql: String,
) -> Option<(String, String)> {
    let outcomes = connection.execute(&sql, 10).await.expect(&sql);
    match &outcomes[0] {
        sondasql_core::QueryOutcome::Rows { rows, .. } => {
            sondasql_core::source_table(&rows.columns).map(|(d, t)| (d.to_owned(), t.to_owned()))
        }
        other => panic!("{other:?}"),
    }
}

async fn results_know_their_table(engine: &str) {
    let target = target(engine);
    let mut connection = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .unwrap_or_else(|e| panic!("{engine}: {e}"));
    let db = target.database.clone();
    connection
        .execute(
            &format!(
                "CREATE TABLE IF NOT EXISTS `{db}`.sondasql_source (id INT PRIMARY KEY, name TEXT)"
            ),
            1,
        )
        .await
        .expect("create");
    let own = Some((db.clone(), "sondasql_source".to_owned()));
    let t = format!("`{db}`.sondasql_source");
    assert_eq!(
        table_of(connection.as_mut(), format!("SELECT * FROM {t}")).await,
        own
    );
    assert_eq!(
        table_of(
            connection.as_mut(),
            format!("SELECT ID, name FROM {t} s WHERE id > 0")
        )
        .await,
        own
    );
    assert_eq!(
        table_of(connection.as_mut(), format!("SELECT id AS number FROM {t}")).await,
        None
    );
    assert_eq!(
        table_of(
            connection.as_mut(),
            format!("SELECT id, UPPER(name) AS name FROM {t}")
        )
        .await,
        None
    );
    assert_eq!(
        table_of(
            connection.as_mut(),
            format!(
                "SELECT s.id, x.table_name FROM {t} s JOIN information_schema.tables x ON 1 = 0"
            )
        )
        .await,
        None
    );
    assert_eq!(
        table_of(connection.as_mut(), "SELECT 1 AS id".to_owned()).await,
        None
    );
    connection
        .execute(&format!("DROP TABLE {t}"), 1)
        .await
        .expect("drop");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_results_know_their_table() {
    results_know_their_table("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_results_know_their_table() {
    results_know_their_table("mysql").await;
}

/// Comparing structures on a real server: a table is altered to look like
/// another one, and then they compare the same.
async fn structures_compare_and_align(engine: &str) {
    let target = target(engine);
    let driver = MySqlDriver;
    let dialect = driver.dialect();
    let db = target.database.clone();
    let mut c = driver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .expect("connect");
    for sql in [
        "DROP TABLE IF EXISTS sc_source",
        "DROP TABLE IF EXISTS sc_target",
        "CREATE TABLE sc_source (id INT NOT NULL AUTO_INCREMENT, name VARCHAR(60) NOT NULL, \
         price DECIMAL(10,2) DEFAULT 0.00, added DATE NULL, PRIMARY KEY (id), KEY idx_name (name)) \
         ENGINE=InnoDB",
        "CREATE TABLE sc_target (id INT NOT NULL AUTO_INCREMENT, name VARCHAR(20) NULL, \
         price DECIMAL(10,2) DEFAULT 0.00, legacy INT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
    ] {
        c.execute(sql, 1)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }
    let source = dialect
        .parse_table(&show_create(c.as_mut(), &db, "sc_source").await)
        .expect("source");
    let original = dialect
        .parse_table(&show_create(c.as_mut(), &db, "sc_target").await)
        .expect("target");
    let design = sondasql_core::design::aligned(&source, &original);
    let statements = dialect.table_statements(&db, Some(&original), &design);
    assert!(!statements.is_empty());
    for sql in &statements {
        c.execute(sql, 1)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }
    let changed = dialect
        .parse_table(&show_create(c.as_mut(), &db, "sc_target").await)
        .expect("changed");
    let again = sondasql_core::design::aligned(&source, &changed);
    assert_eq!(
        dialect.table_statements(&db, Some(&changed), &again),
        Vec::<String>::new(),
        "{statements:?}"
    );
    for sql in ["DROP TABLE sc_source", "DROP TABLE sc_target"] {
        c.execute(sql, 1).await.expect("drop");
    }
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_structures_compare_and_align() {
    structures_compare_and_align("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_structures_compare_and_align() {
    structures_compare_and_align("mysql").await;
}

/// The number in the first cell of `sql`.
async fn count(connection: &mut dyn sondasql_core::Connection, sql: &str) -> i64 {
    use sondasql_core::{QueryOutcome, Value};
    match connection.execute(sql, 1).await.expect(sql).remove(0) {
        QueryOutcome::Rows { rows, .. } => match &rows.rows[0][0] {
            Value::Int(n) => *n,
            Value::UInt(n) => i64::try_from(*n).unwrap(),
            other => panic!("{sql}: {other:?}"),
        },
        other => panic!("{sql}: {other:?}"),
    }
}

async fn follows_transactions(engine: &str) {
    let target = target(engine);
    let open = || async {
        MySqlDriver
            .connect(&params(&target, TlsMode::Disabled))
            .await
            .unwrap_or_else(|e| panic!("{engine}: {e}"))
    };
    let (mut c, mut other) = (open().await, open().await);
    let db = target.database.clone();
    let table = format!("{db}.sondasql_tx_test");
    let later = format!("{db}.sondasql_tx_later");
    for sql in [
        format!("DROP TABLE IF EXISTS {table}, {later}"),
        format!("CREATE TABLE {table} (id INT PRIMARY KEY) ENGINE = InnoDB"),
    ] {
        c.execute(&sql, 0).await.expect(&sql);
    }
    let seen = format!("SELECT count(*) FROM {table}");
    assert_eq!(c.transaction(), None);
    c.execute("BEGIN", 0).await.unwrap();
    let first = c.transaction().expect("open");
    c.execute(&format!("INSERT INTO {table} VALUES (1)"), 0)
        .await
        .unwrap();
    assert_eq!(count(other.as_mut(), &seen).await, 0, "{engine}");
    // A failed statement leaves the transaction open.
    assert!(c
        .execute(&format!("INSERT INTO {table} VALUES (1)"), 0)
        .await
        .is_err());
    assert_eq!(c.transaction(), Some(first), "{engine}");
    // CREATE commits it.
    c.execute(&format!("CREATE TABLE {later} (id INT)"), 0)
        .await
        .unwrap();
    assert_eq!(c.transaction(), None, "{engine}");
    assert_eq!(count(other.as_mut(), &seen).await, 1, "{engine}");
    // ROLLBACK undoes.
    c.execute("START TRANSACTION", 0).await.unwrap();
    c.execute(&format!("INSERT INTO {table} VALUES (2)"), 0)
        .await
        .unwrap();
    c.execute("ROLLBACK", 0).await.unwrap();
    assert_eq!(c.transaction(), None);
    assert_eq!(count(other.as_mut(), &seen).await, 1, "{engine}");
    // A BEGIN commits the open one and starts another.
    c.execute("BEGIN", 0).await.unwrap();
    let before = c.transaction();
    c.execute(&format!("INSERT INTO {table} VALUES (3)"), 0)
        .await
        .unwrap();
    c.execute("BEGIN", 0).await.unwrap();
    assert!(c.transaction().is_some() && c.transaction() != before);
    assert_eq!(count(other.as_mut(), &seen).await, 2, "{engine}");
    c.execute("COMMIT", 0).await.unwrap();
    c.execute(&format!("DROP TABLE {table}, {later}"), 0)
        .await
        .unwrap();
    c.close().await.unwrap();
    other.close().await.unwrap();
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_follows_transactions() {
    follows_transactions("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_follows_transactions() {
    follows_transactions("mysql").await;
}

/// Manual commit mode of the worker: statements of the user and edits wait
/// in the transaction for a commit or a rollback.
fn commits_by_hand(engine: &str) {
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    use sondasql_core::drivers::Drivers;
    use sondasql_core::secrets::MemoryStore;
    use sondasql_core::worker::{Command, Event, Worker};

    let target = target(engine);
    let db = target.database.clone();
    let table = format!("{db}.sondasql_manual_test");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut other = runtime.block_on(async {
        MySqlDriver
            .connect(&params(&target, TlsMode::Disabled))
            .await
            .unwrap_or_else(|e| panic!("{engine}: {e}"))
    });
    let mut on_other = |sql: &str| runtime.block_on(count(other.as_mut(), sql));
    let (tx, events) = mpsc::channel();
    let worker = Worker::start(
        Drivers::new(vec![Arc::new(MySqlDriver)]),
        Arc::new(MemoryStore::default()),
        move |event| {
            let _ = tx.send(event);
        },
    )
    .expect("worker");
    let next = || {
        events
            .recv_timeout(Duration::from_secs(15))
            .expect("an answer")
    };
    worker.send(Command::Connect {
        conn: 1,
        driver: MySqlDriver.id().into(),
        params: params(&target, TlsMode::Disabled),
    });
    loop {
        if let Event::Connected { result, .. } = next() {
            result.expect("connect");
            break;
        }
    }
    let run = |request: u64, sql: String, user: bool| {
        worker.send(Command::Execute {
            conn: 1,
            request,
            database: None,
            statements: vec![sql],
            max_rows: 10,
            user,
        });
        loop {
            match next() {
                Event::Statement {
                    request: r,
                    result: Err(error),
                    ..
                } if r == request => panic!("{engine}: {error}"),
                Event::Executed { request: r, .. } if r == request => break,
                _ => {}
            }
        }
    };
    let transaction = || loop {
        if let Event::Transaction { open, changes, .. } = next() {
            return (open, changes);
        }
    };
    run(1, format!("DROP TABLE IF EXISTS {table}"), false);
    run(
        2,
        format!("CREATE TABLE {table} (id INT PRIMARY KEY, n INT) ENGINE = InnoDB"),
        false,
    );
    worker.send(Command::SetManualCommit {
        conn: 1,
        manual: true,
    });
    run(3, format!("INSERT INTO {table} VALUES (10, 0)"), true);
    assert_eq!(transaction(), (true, 1), "{engine}");
    worker.send(Command::ApplyEdits {
        conn: 1,
        request: 4,
        database: None,
        statements: vec![format!("UPDATE {table} SET n = 1 WHERE id = 10")],
        checks: Vec::new(),
    });
    loop {
        if let Event::EditsApplied { result, .. } = next() {
            result.unwrap_or_else(|e| panic!("{engine}: {e:?}"));
            break;
        }
    }
    assert_eq!(transaction(), (true, 2), "{engine}");
    let seen = format!("SELECT count(*) FROM {table} WHERE n = 1");
    assert_eq!(on_other(&seen), 0, "{engine}: not committed yet");
    worker.send(Command::EndTransaction {
        conn: 1,
        request: 5,
        commit: true,
    });
    loop {
        if let Event::TransactionEnded { result, .. } = next() {
            result.expect("commit");
            break;
        }
    }
    assert_eq!(transaction(), (false, 0));
    assert_eq!(on_other(&seen), 1, "{engine}: committed");
    // A rollback undoes.
    run(6, format!("DELETE FROM {table}"), true);
    assert_eq!(transaction(), (true, 1));
    worker.send(Command::EndTransaction {
        conn: 1,
        request: 7,
        commit: false,
    });
    loop {
        if let Event::TransactionEnded { result, .. } = next() {
            result.expect("rollback");
            break;
        }
    }
    assert_eq!(on_other(&format!("SELECT count(*) FROM {table}")), 1);
    worker.send(Command::SetManualCommit {
        conn: 1,
        manual: false,
    });
    run(8, format!("DROP TABLE {table}"), true);
    worker.send(Command::Disconnect { conn: 1 });
}

#[test]
#[ignore = "needs the DBDock MariaDB database"]
fn mariadb_commits_by_hand() {
    commits_by_hand("mariadb");
}

#[test]
#[ignore = "needs the DBDock MySQL database"]
fn mysql_commits_by_hand() {
    commits_by_hand("mysql");
}

async fn stops_long_results(engine: &str) {
    use sondasql_core::QueryOutcome;
    let target = target(engine);
    let mut c = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .unwrap_or_else(|e| panic!("{engine}: {e}"));
    // Ten million rows. (More tables, and MySQL first joins most of them in
    // memory for seconds.)
    let ten = "(SELECT 1 AS n UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL \
               SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL \
               SELECT 9 UNION ALL SELECT 10)";
    let from: Vec<String> = (0..7).map(|k| format!("{ten} t{k}")).collect();
    let long = format!("SELECT t0.n, t6.n AS m FROM {}", from.join(", "));
    c.execute("BEGIN", 0).await.unwrap();
    for round in 0..5 {
        let started = std::time::Instant::now();
        match c.execute(&long, 5).await.expect(engine).remove(0) {
            QueryOutcome::Rows {
                rows,
                truncated,
                stopped,
                ..
            } => {
                assert_eq!(rows.rows.len(), 5);
                assert!(truncated && stopped, "{engine} {round}");
            }
            other => panic!("{other:?}"),
        }
        assert!(started.elapsed().as_secs() < 10, "{engine} {round}");
        // The cancel stops nothing after it, and the transaction stays.
        for n in 0..3 {
            assert_eq!(
                count(c.as_mut(), &format!("SELECT {n} + SLEEP(0.02)")).await,
                n
            );
        }
        assert!(c.transaction().is_some());
    }
    c.execute("ROLLBACK", 0).await.unwrap();
    c.close().await.unwrap();
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_stops_long_results() {
    stops_long_results("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_stops_long_results() {
    stops_long_results("mysql").await;
}

async fn follows_autocommit(engine: &str) {
    let target = target(engine);
    let open = || async {
        MySqlDriver
            .connect(&params(&target, TlsMode::Disabled))
            .await
            .unwrap_or_else(|e| panic!("{engine}: {e}"))
    };
    let (mut c, mut other) = (open().await, open().await);
    let table = format!("{}.sondasql_autocommit_test", target.database);
    for sql in [
        format!("DROP TABLE IF EXISTS {table}"),
        format!("CREATE TABLE {table} (id INT PRIMARY KEY) ENGINE = InnoDB"),
        "SET autocommit = 0".into(),
    ] {
        c.execute(&sql, 0).await.expect(&sql);
    }
    let seen = format!("SELECT count(*) FROM {table}");
    assert_eq!(c.transaction(), None, "nothing to commit yet");
    let insert = |n: i32| format!("INSERT INTO {table} VALUES ({n})");
    c.execute(&insert(1), 0).await.unwrap();
    let first = c.transaction();
    assert!(first.is_some(), "{engine}");
    c.execute(&insert(2), 0).await.unwrap();
    assert_eq!(c.transaction(), first);
    assert_eq!(count(other.as_mut(), &seen).await, 0, "{engine}");
    c.execute("COMMIT", 0).await.unwrap();
    assert_eq!(c.transaction(), None);
    assert_eq!(count(other.as_mut(), &seen).await, 2, "{engine}");
    // Still without autocommit; switching it on commits.
    c.execute(&insert(3), 0).await.unwrap();
    assert!(c.transaction().is_some() && c.transaction() != first);
    c.execute("SET SESSION autocommit = ON", 0).await.unwrap();
    assert_eq!(c.transaction(), None);
    assert_eq!(count(other.as_mut(), &seen).await, 3, "{engine}");
    c.execute(&insert(4), 0).await.unwrap();
    assert_eq!(c.transaction(), None);
    c.execute(&format!("DROP TABLE {table}"), 0).await.unwrap();
    c.close().await.unwrap();
    other.close().await.unwrap();
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_follows_autocommit() {
    follows_autocommit("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_follows_autocommit() {
    follows_autocommit("mysql").await;
}

/// Saving from the grid: a cell someone else changed is not overwritten,
/// and without autocommit the changes wait for a commit.
fn saves_edits_with_care(engine: &str) {
    use std::collections::BTreeSet;
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    use sondasql_core::drivers::Drivers;
    use sondasql_core::edit::{statement, Edits};
    use sondasql_core::secrets::MemoryStore;
    use sondasql_core::worker::{Command, EditError, Event, Worker};
    use sondasql_core::{PageQuery, ResultSet, Value};

    let target = target(engine);
    let db = target.database.clone();
    let table = "sondasql_care_test";
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut other = runtime.block_on(async {
        MySqlDriver
            .connect(&params(&target, TlsMode::Disabled))
            .await
            .unwrap_or_else(|e| panic!("{engine}: {e}"))
    });
    for sql in [
        format!("DROP TABLE IF EXISTS {db}.{table}"),
        format!(
            "CREATE TABLE {db}.{table} (id INT PRIMARY KEY, name VARCHAR(20), f FLOAT, \
             t TIMESTAMP(3) NULL, j JSON, d DECIMAL(8,3), b VARBINARY(9), e ENUM('x','y'), n INT)"
        ),
        format!(
            "INSERT INTO {db}.{table} VALUES (1, 'a ', 0.1, '2026-05-06 07:08:09.123', \
             '{{\"a\": [1, 2.50]}}', 1.5, X'00FF', 'y', NULL), (2, 'b', 0.3, NULL, NULL, 2, NULL, 'x', 5)"
        ),
    ] {
        runtime.block_on(other.execute(&sql, 0)).expect(&sql);
    }
    let (tx, events) = mpsc::channel();
    let worker = Worker::start(
        Drivers::new(vec![Arc::new(MySqlDriver)]),
        Arc::new(MemoryStore::default()),
        move |event| {
            let _ = tx.send(event);
        },
    )
    .expect("worker");
    let next = || {
        events
            .recv_timeout(Duration::from_secs(15))
            .expect("an answer")
    };
    worker.send(Command::Connect {
        conn: 1,
        driver: MySqlDriver.id().into(),
        params: params(&target, TlsMode::Disabled),
    });
    let load = || -> ResultSet {
        worker.send(Command::SelectPage {
            conn: 1,
            request: 1,
            query: PageQuery {
                database: db.clone(),
                table: table.into(),
                filter: None,
                order: None,
                key: Vec::new(),
                dump: None,
                offset: 0,
                limit: 10,
            },
        });
        loop {
            if let Event::Page { result, .. } = next() {
                return result.expect("page").0.rows;
            }
        }
    };
    let save = |rows: &ResultSet, cells: &[(usize, usize, &str)]| {
        let mut edits = Edits::default();
        for (row, column, text) in cells {
            edits.set(rows, *row, *column, Some(Value::Text((*text).into())));
        }
        let key = ["id".to_owned()];
        let dialect = MySqlDriver.dialect();
        worker.send(Command::ApplyEdits {
            conn: 1,
            request: 2,
            database: None,
            statements: edits
                .row_edits(rows, &key, MySqlDriver.dialect())
                .unwrap()
                .iter()
                .map(|edit| statement(dialect, &db, table, edit))
                .collect(),
            checks: edits.checks(rows, &key, &BTreeSet::new(), dialect, &db, table),
        });
        loop {
            if let Event::EditsApplied { result, .. } = next() {
                return result;
            }
        }
    };
    // Every type reads the same twice: no false alarm.
    let rows = load();
    let all = [
        (0, 1, "z"),
        (0, 2, "0.2"),
        (0, 3, "2027-01-01 00:00:00"),
        (0, 4, "[]"),
        (0, 5, "3"),
        (0, 6, "abc"),
        (0, 7, "x"),
        (0, 8, "7"),
        (1, 3, "2027-01-01 00:00:00"),
        (1, 8, "6"),
    ];
    assert_eq!(save(&rows, &all), Ok(2), "{engine}");
    // Someone else changes a cell: another cell of the row still saves,
    // the same one does not.
    let rows = load();
    runtime
        .block_on(other.execute(
            &format!("UPDATE {db}.{table} SET name = 'theirs' WHERE id = 1"),
            0,
        ))
        .unwrap();
    assert_eq!(save(&rows, &[(0, 8, "8")]), Ok(1), "{engine}");
    assert_eq!(
        save(&rows, &[(1, 1, "mine"), (0, 1, "mine")]),
        Err(EditError::Changed {
            index: 0,
            column: "name".into(),
            now: Some("theirs".into())
        }),
        "{engine}"
    );
    // Nor is a row deleted that someone else changed.
    let delete = |rows: &ResultSet| {
        let mut edits = Edits::default();
        edits.deleted.insert(0);
        let key = ["id".to_owned()];
        let dialect = MySqlDriver.dialect();
        worker.send(Command::ApplyEdits {
            conn: 1,
            request: 6,
            database: None,
            statements: vec![statement(
                dialect,
                &db,
                table,
                &edits.row_edits(rows, &key, MySqlDriver.dialect()).unwrap()[0],
            )],
            checks: edits.checks(rows, &key, &BTreeSet::new(), dialect, &db, table),
        });
        loop {
            if let Event::EditsApplied { result, .. } = next() {
                return result;
            }
        }
    };
    assert!(
        matches!(delete(&rows), Err(EditError::Changed { index: 0, .. })),
        "{engine}"
    );
    let mut on_other = |sql: &str| runtime.block_on(count(other.as_mut(), sql));
    let mine = format!("SELECT count(*) FROM {db}.{table} WHERE name = 'mine'");
    assert_eq!(on_other(&mine), 0, "{engine}: nothing is saved");
    // Without autocommit a save waits for the commit.
    worker.send(Command::Execute {
        conn: 1,
        request: 3,
        database: None,
        statements: vec!["SET autocommit = 0".into()],
        max_rows: 1,
        user: true,
    });
    loop {
        if let Event::Autocommit { on, .. } = next() {
            assert!(!on);
            break;
        }
    }
    let rows = load();
    assert_eq!(save(&rows, &[(1, 1, "mine")]), Ok(1), "{engine}");
    assert_eq!(on_other(&mine), 0, "{engine}: not committed yet");
    worker.send(Command::EndTransaction {
        conn: 1,
        request: 4,
        commit: true,
    });
    loop {
        if let Event::TransactionEnded { result, .. } = next() {
            result.expect("commit");
            break;
        }
    }
    assert_eq!(on_other(&mine), 1, "{engine}");
    // A page that takes long stops, and the connection goes on.
    worker.send(Command::SelectPage {
        conn: 1,
        request: 5,
        query: PageQuery {
            database: db.clone(),
            table: table.into(),
            filter: Some("SLEEP(20) = 0".into()),
            order: None,
            key: Vec::new(),
            dump: None,
            offset: 0,
            limit: 10,
        },
    });
    std::thread::sleep(Duration::from_millis(300));
    let started = std::time::Instant::now();
    worker.send(Command::Cancel {
        conn: 1,
        request: Some(5),
    });
    loop {
        if let Event::Page { .. } = next() {
            break;
        }
    }
    assert!(started.elapsed() < Duration::from_secs(4), "{engine}");
    let rows = load();
    assert_eq!(rows.rows.len(), 2);
    // Every type of an unchanged row reads the same: it is deleted.
    assert_eq!(delete(&rows), Ok(1), "{engine}");
    worker.send(Command::Disconnect { conn: 1 });
    runtime
        .block_on(other.execute(&format!("DROP TABLE {db}.{table}"), 0))
        .unwrap();
}

#[test]
#[ignore = "needs the DBDock MariaDB database"]
fn mariadb_saves_edits_with_care() {
    saves_edits_with_care("mariadb");
}

#[test]
#[ignore = "needs the DBDock MySQL database"]
fn mysql_saves_edits_with_care() {
    saves_edits_with_care("mysql");
}

/// An export reads every row once, whatever its key, and sees the
/// database as it was at its start.
async fn exports_whole_tables(engine: &str) {
    use std::sync::atomic::AtomicBool;

    use sondasql_core::dump::{self, ExportJob};

    let target = target(engine);
    let db = target.database.clone();
    let open = || async {
        MySqlDriver
            .connect(&params(&target, TlsMode::Disabled))
            .await
            .unwrap_or_else(|e| panic!("{engine}: {e}"))
    };
    let (mut c, mut other) = (open().await, open().await);
    let digits =
        "(SELECT 0 AS n UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL \
                  SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL \
                  SELECT 8 UNION ALL SELECT 9)";
    let numbers = format!(
        "(SELECT a.n + 10 * b.n + 100 * c.n + 1000 * d.n AS n \
         FROM {digits} a, {digits} b, {digits} c, {digits} d) x WHERE x.n < 3500"
    );
    for (columns, values) in [
        ("id INT PRIMARY KEY", "n"),
        // Letters that are equal but for their case, and a second column.
        (
            "k VARCHAR(20), m INT, PRIMARY KEY (k, m)",
            "CONCAT(IF(n % 2, 'a', 'A'), n DIV 700), n",
        ),
        (
            "e ENUM('z','y','x'), m INT, PRIMARY KEY (e, m)",
            "1 + n % 3, n",
        ),
        ("f FLOAT PRIMARY KEY", "n / 7"),
        ("n INT", "n"),
    ] {
        let table = format!("{db}.sondasql_chunks");
        for sql in [
            format!("DROP TABLE IF EXISTS {table}"),
            format!("CREATE TABLE {table} ({columns}) ENGINE = InnoDB"),
            format!("INSERT INTO {table} SELECT {values} FROM {numbers}"),
        ] {
            other
                .execute(&sql, 0)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
        let mut out = Vec::new();
        dump::run(
            c.as_mut(),
            MySqlDriver.dialect(),
            &ExportJob::Csv {
                database: db.clone(),
                table: "sondasql_chunks".into(),
                options: Default::default(),
            },
            &mut out,
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .await
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().skip(1).collect();
        let unique: std::collections::HashSet<&&str> = lines.iter().collect();
        assert_eq!(
            (lines.len(), unique.len()),
            (3500, 3500),
            "{engine} {columns}"
        );
    }
    let seen = format!("SELECT count(*) FROM {db}.sondasql_chunks");
    c.begin_snapshot(&db).await.unwrap();
    other
        .execute(&format!("DELETE FROM {db}.sondasql_chunks"), 0)
        .await
        .unwrap();
    assert_eq!(count(c.as_mut(), &seen).await, 3500, "{engine}");
    c.end_snapshot(&db).await.unwrap();
    assert_eq!(count(c.as_mut(), &seen).await, 0, "{engine}");
    other
        .execute(&format!("DROP TABLE {db}.sondasql_chunks"), 0)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_exports_whole_tables() {
    exports_whole_tables("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_exports_whole_tables() {
    exports_whole_tables("mysql").await;
}

async fn imports_in_groups(engine: &str) {
    use std::sync::atomic::AtomicBool;

    use sondasql_core::import::{self, ImportOptions, Source};

    let target = target(engine);
    let mut c = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .unwrap_or_else(|e| panic!("{engine}: {e}"));
    c.use_database(&target.database).await.unwrap();
    let inserts = |from: i32, to: i32| -> String {
        (from..to)
            .map(|n| format!("INSERT INTO sondasql_groups VALUES ({n});\n"))
            .collect()
    };
    // An error, a DDL, a transaction of the script and one without
    // autocommit between many inserts.
    let script = format!(
        "DROP TABLE IF EXISTS sondasql_groups;\nCREATE TABLE sondasql_groups (id INT PRIMARY KEY) ENGINE = InnoDB;\n\
         {}INSERT INTO sondasql_groups VALUES (3);\nALTER TABLE sondasql_groups ADD n INT DEFAULT 1;\n\
         INSERT INTO sondasql_groups (id) VALUES (900);\nSTART TRANSACTION;\n\
         INSERT INTO sondasql_groups (id) VALUES (901);\nROLLBACK;\nSET autocommit = 0;\n\
         INSERT INTO sondasql_groups (id) VALUES (902);\nROLLBACK;\nSET autocommit = 1;\n\
         INSERT INTO sondasql_groups (id) VALUES (903);\n",
        inserts(0, 700)
    );
    let started = std::time::Instant::now();
    let summary = import::run(
        c.as_mut(),
        Source::new(
            std::io::Cursor::new(script.clone().into_bytes()),
            script.len() as u64,
        ),
        &ImportOptions::default(),
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap();
    println!("{engine}: 700 inserts {:?}", started.elapsed());
    assert_eq!(summary.errors, 1, "{engine} {:?}", summary.issues);
    assert_eq!(summary.issues[0].line, Some(703), "{engine}");
    assert_eq!(c.transaction(), None);
    // Another connection sees it all: nothing waits for a commit.
    let mut other = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .unwrap();
    let table = format!("{}.sondasql_groups", target.database);
    assert_eq!(
        count(other.as_mut(), &format!("SELECT count(*) FROM {table}")).await,
        702,
        "{engine}"
    );
    let kept = format!("SELECT count(*) FROM {table} WHERE id IN (901, 902)");
    assert_eq!(count(other.as_mut(), &kept).await, 0, "{engine}");
    other
        .execute(&format!("DROP TABLE {table}"), 0)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_imports_in_groups() {
    imports_in_groups("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_imports_in_groups() {
    imports_in_groups("mysql").await;
}

/// One statement reads the same rows as pages do, and can stop.
async fn reads_a_table_at_once(engine: &str) {
    use sondasql_core::{PageQuery, ResultSet};

    let target = target(engine);
    let db = target.database.clone();
    let mut c = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .unwrap_or_else(|e| panic!("{engine}: {e}"));
    let table = format!("{db}.sondasql_at_once");
    for sql in [
        format!("DROP TABLE IF EXISTS {table}"),
        format!(
            "CREATE TABLE {table} (n BIGINT UNSIGNED, f DOUBLE, d DECIMAL(6,2), s VARCHAR(20), b BLOB, \
             t DATETIME(3), j JSON, e ENUM('x','y'), z BIT(9)) ENGINE = InnoDB"
        ),
        format!(
            "INSERT INTO {table} VALUES (18446744073709551615, 0.1, 1.50, 'Żółć', X'00FF', \
             '2026-01-02 03:04:05.678', '[1]', 'y', b'101'), (NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL)"
        ),
    ] {
        c.execute(&sql, 0).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    for _ in 0..12 {
        c.execute(&format!("INSERT INTO {table} SELECT * FROM {table}"), 0)
            .await
            .unwrap();
    }
    let query = PageQuery {
        database: db.clone(),
        table: "sondasql_at_once".into(),
        filter: None,
        order: None,
        key: Vec::new(),
        dump: None,
        offset: 0,
        limit: 10_000,
    };
    let page = c.select_page(&query).await.unwrap().rows;
    let mut parts: Vec<ResultSet> = Vec::new();
    let mut take = |part| {
        parts.push(part);
        true
    };
    assert!(c
        .read_table(&db, "sondasql_at_once", None, 1000, &mut take)
        .await
        .unwrap());
    assert_eq!(parts.len(), 9, "{engine}");
    assert_eq!(parts[0].columns, page.columns);
    let rows: Vec<_> = parts.into_iter().flat_map(|p| p.rows).collect();
    assert_eq!(rows, page.rows, "{engine}");
    // It stops when asked, and the connection goes on.
    let mut left = 2;
    let mut take = |_| {
        left -= 1;
        left > 0
    };
    assert!(c
        .read_table(&db, "sondasql_at_once", None, 1000, &mut take)
        .await
        .unwrap());
    assert_eq!(count(c.as_mut(), "SELECT 5").await, 5);
    // An empty table still has its columns.
    c.execute(&format!("TRUNCATE {table}"), 0).await.unwrap();
    let mut empty = Vec::new();
    let mut take = |part: ResultSet| {
        empty.push((part.columns.len(), part.rows.len()));
        true
    };
    assert!(c
        .read_table(&db, "sondasql_at_once", None, 1000, &mut take)
        .await
        .unwrap());
    assert_eq!(empty, [(9, 0)]);
    c.execute(&format!("DROP TABLE {table}"), 0).await.unwrap();
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_reads_a_table_at_once() {
    reads_a_table_at_once("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_reads_a_table_at_once() {
    reads_a_table_at_once("mysql").await;
}

/// Statements of a database with everything that is easy to lose on the
/// way through a dump.
const HARD_DATABASE: &[&str] = &[
    "SET SESSION sql_mode = 'NO_AUTO_VALUE_ON_ZERO'",
    "CREATE TABLE types (id INT NOT NULL PRIMARY KEY, ti TINYINT, tu TINYINT UNSIGNED, b1 TINYINT(1), \
     big BIGINT, bigu BIGINT UNSIGNED, d DECIMAL(65,30), f FLOAT, db DOUBLE, bi BIT(1), bits BIT(64), dt DATE, \
     t TIME(6), dtm DATETIME(6), ts TIMESTAMP(6) NULL, y YEAR, c CHAR(5), vc VARCHAR(200), bn BINARY(4), \
     vb VARBINARY(20), bl BLOB, lt LONGTEXT, e ENUM('a','ż''ó','\\\\') , s SET('x','y','z'), j JSON, g GEOMETRY) CHARSET utf8mb4",
    "INSERT INTO types VALUES (1, -128, 255, 1, -9223372036854775808, 18446744073709551615, \
     -99999999999999999999999999999999999.999999999999999999999999999999, 3.4e38, 1.7976931348623157e308, 1, \
     18446744073709551615, '9999-12-31', '-838:59:59', '9999-12-31 23:59:59.999999', '2038-01-19 03:14:07.123456', \
     2155, 'ab', 'Zażółć 😀 ''\"`', X'00FF', X'275C00', X'DEADBEEF00', REPEAT('długi\\\\\\n', 5000), 'ż''ó', 'x,z', \
     '{\"a\": \"q\\\\\"\\\\\\\\ż\", \"n\": 1.5}', ST_GeomFromText('POINT(1 2)', 4326)), \
     (2, 127, 0, 0, 9223372036854775807, 0, 0.000000000000000000000000000001, 1.17549e-38, 2.2250738585072014e-308, \
     0, 0, '0000-00-00', '00:00:00', '0000-00-00 00:00:00', '1970-01-01 00:00:01', 0000, '', '', '', '', '', '', \
     '\\\\', '', '[]', NULL), \
     (3, NULL, NULL, NULL, NULL, NULL, NULL, 0.1, 0.1, NULL, 5, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, \
     NULL, NULL, NULL, NULL, NULL, NULL), \
     (4, 0, 0, 0, 0, 0, 0, 0, -1e-300, NULL, NULL, '2024-02-29', '838:59:59', '2024-03-31 02:30:00', NULL, 1901, \
     ' a', ' \t\r\n\\\\'' ', NULL, NULL, NULL, '\\0\\Z', NULL, NULL, 'null', NULL)",
    "CREATE TABLE latin (a VARCHAR(50) CHARACTER SET latin1, b VARCHAR(50) CHARACTER SET latin2, \
     c VARCHAR(20) CHARACTER SET utf16, d VARCHAR(20) CHARACTER SET cp1250, id INT PRIMARY KEY)",
    "INSERT INTO latin VALUES ('Zoë\\\\ü', 'ż\\\\ó', 'x\\ny😀', 'ąć\\tę', 1), ('é', 'ł', 'z', 'ś', 2)",
    "CREATE TABLE zero (id INT AUTO_INCREMENT PRIMARY KEY, v VARCHAR(10))",
    "INSERT INTO zero VALUES (0, 'zero'), (1, 'one'), (7, 'seven')",
    "CREATE TABLE `gen` (a INT, `sum``of` INT AS (a + 1) STORED, v INT AS (a * 2) VIRTUAL, id INT PRIMARY KEY)",
    "INSERT INTO gen (a, id) VALUES (1, 1), (2, 2)",
    "CREATE TABLE `we``ird \"n'ame` (`select` INT, `a b` INT, `x``y` VARCHAR(20) DEFAULT 'it''s', `żó` INT, \
     UNIQUE KEY `k ``1` (`a b`)) COMMENT 'co''mment \\\\ ; x'",
    "INSERT INTO `we``ird \"n'ame` VALUES (1, 2, 'x', 3), (NULL, NULL, NULL, NULL)",
    "CREATE TABLE child (id INT, pid INT, CONSTRAINT `fk 1` FOREIGN KEY (pid) REFERENCES zero (id) ON DELETE CASCADE)",
    "INSERT INTO child VALUES (1, 0), (2, 7), (3, NULL)",
    "CREATE TABLE empty_one (a INT)",
    "CREATE TABLE `x\nDROP TABLE zero;\n--` (a INT)",
    "CREATE PROCEDURE `y\nDROP TABLE zero;\n--`() SELECT 1",
    "CREATE TABLE `part` (id INT, y INT) PARTITION BY RANGE (y) (PARTITION p0 VALUES LESS THAN (10), PARTITION p1 VALUES LESS THAN MAXVALUE)",
    "INSERT INTO `part` VALUES (1, 5), (2, 50)",
    "CREATE FUNCTION zf(a INT) RETURNS INT DETERMINISTIC RETURN a * 2",
    "CREATE VIEW a_view AS SELECT v.a FROM (SELECT 1 AS a) v",
    "CREATE VIEW b_base AS SELECT id, v FROM zero",
    "CREATE OR REPLACE VIEW a_view AS SELECT id, zf(id) AS twice FROM b_base",
    "CREATE PROCEDURE `p ``1`(IN a INT, OUT b VARCHAR(10)) COMMENT 'x;y' BEGIN DECLARE c INT DEFAULT 1; IF a > 1 THEN SET b = ';;'; END IF; END",
    "CREATE TRIGGER trg BEFORE INSERT ON zero FOR EACH ROW BEGIN SET NEW.v = CONCAT(NEW.v, '!'); END",
    "CREATE TRIGGER trg2 BEFORE INSERT ON zero FOR EACH ROW FOLLOWS trg SET NEW.v = CONCAT(NEW.v, '?')",
    "CREATE EVENT ev ON SCHEDULE EVERY 1 DAY STARTS '2030-01-01 00:00:00' DISABLE DO DELETE FROM empty_one",
];

/// A dump of a hard database comes back whole in an empty one.
async fn hard_databases_round_trip(engine: &str) {
    use std::sync::atomic::AtomicBool;

    use sondasql_core::dump::{self, DumpOptions, ExportJob};
    use sondasql_core::import::{self, ImportOptions};

    let target = target(engine);
    let Some(password) = target.admin_password.clone() else {
        eprintln!("no admin password in DBDock, skipped");
        return;
    };
    let admin = ConnectParams {
        user: "root".into(),
        password,
        database: None,
        ..params(&target, TlsMode::Disabled)
    };
    let (from, to) = ("sondasql_hard_a", "sondasql_hard_b");
    let mut c = MySqlDriver.connect(&admin).await.expect("connect as root");
    for db in [from, to] {
        c.execute(&format!("DROP DATABASE IF EXISTS {db}"), 1)
            .await
            .unwrap();
        c.execute(&format!("CREATE DATABASE {db} CHARACTER SET utf8mb4"), 1)
            .await
            .unwrap();
    }
    c.use_database(from).await.unwrap();
    let mut invisible = vec![
        "CREATE TABLE hidden (id INT PRIMARY KEY, a INT INVISIBLE DEFAULT 7, b INT)",
        "INSERT INTO hidden (id, a, b) VALUES (1, 2, 3)",
    ];
    if engine == "mariadb" {
        invisible.extend([
            "CREATE SEQUENCE seq START WITH 5 INCREMENT BY 3",
            "SELECT NEXTVAL(seq)",
            "CREATE TABLE uu (id INT PRIMARY KEY, u UUID, i6 INET6)",
            "INSERT INTO uu VALUES (1, UUID(), '::1')",
        ]);
    }
    if c.execute("SELECT CAST(UUID() AS UUID)", 1).await.is_err() {
        // MariaDB has the type since 10.7.
        invisible.retain(|sql| !sql.contains(" uu "));
    }
    for sql in HARD_DATABASE.iter().chain(&invisible) {
        c.execute(sql, 1)
            .await
            .unwrap_or_else(|e| panic!("{e}: {sql}"));
    }

    // Another connection, as the export makes one.
    let mut out = Vec::new();
    let mut exporter = MySqlDriver.connect(&admin).await.unwrap();
    dump::run(
        exporter.as_mut(),
        MySqlDriver.dialect(),
        &ExportJob::Sql {
            database: from.into(),
            options: DumpOptions::default(),
        },
        &mut out,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .expect("export");
    exporter.close().await.unwrap();
    let script = String::from_utf8(out).unwrap();
    if let Ok(path) = std::env::var("SONDASQL_TEST_DUMP") {
        std::fs::write(format!("{path}-{engine}.sql"), &script).unwrap();
    }
    let mut importer = MySqlDriver.connect(&admin).await.unwrap();
    let result = import::run(
        importer.as_mut(),
        import::Source::new(
            std::io::Cursor::new(script.clone().into_bytes()),
            script.len() as u64,
        ),
        &ImportOptions {
            database: Some(to.into()),
            stop_on_error: false,
            ..ImportOptions::default()
        },
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .expect("import");
    importer.close().await.unwrap();
    let mut wrong: Vec<String> = result
        .issues
        .iter()
        .map(|i| format!("import: {} in {:?}", i.message, i.statement))
        .collect();

    // The new database is the same, object by object and row by row.
    let objects = c.list_objects(from).await.unwrap();
    let copied = c.list_objects(to).await.unwrap();
    if objects != copied {
        wrong.push(format!("objects {objects:?}\n  became {copied:?}"));
    }
    for object in &objects {
        // In its own database, a view shows names without the database.
        c.use_database(from).await.unwrap();
        let there = c
            .create_statement(from, &object.name, object.kind)
            .await
            .unwrap();
        c.use_database(to).await.unwrap();
        match c.create_statement(to, &object.name, object.kind).await {
            Ok(here) if here.replace(to, from) == there => {}
            other => wrong.push(format!("{}: {there}\n  became {other:?}", object.name)),
        }
        if object.kind != ObjectKind::Table {
            continue;
        }
        let columns = c.table_columns(from, &object.name).await.unwrap();
        for column in columns {
            let name = format!("`{}`", column.name.replace('`', "``"));
            let table = format!("`{}`", object.name.replace('`', "``"));
            let mut both = Vec::new();
            for db in [from, to] {
                // HEX shows the stored bytes whatever the character set.
                let sql =
                    format!("SELECT HEX(CAST({name} AS CHAR)), HEX({name}) FROM {db}.{table}");
                both.push(match c.execute(&sql, 1000).await {
                    Ok(mut outcomes) => format!("{:?}", outcomes.pop()),
                    Err(e) => e.to_string(),
                });
            }
            let cut = |s: &String| {
                s.split("rows:")
                    .nth(1)
                    .unwrap_or(s)
                    .chars()
                    .take(600)
                    .collect::<String>()
            };
            if cut(&both[0]) != cut(&both[1]) || both[0].len() != both[1].len() {
                wrong.push(format!(
                    "{}.{name}: {}\n  became {}",
                    object.name,
                    cut(&both[0]),
                    cut(&both[1])
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for db in [from, to] {
        c.execute(&format!("DROP DATABASE {db}"), 1).await.unwrap();
    }
    c.close().await.unwrap();
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_hard_databases_round_trip() {
    hard_databases_round_trip("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_hard_databases_round_trip() {
    hard_databases_round_trip("mysql").await;
}

/// Saving a routine or a trigger drops the old one: what the server would
/// refuse must show before, and the new one keeps the `sql_mode`.
async fn saving_keeps_objects_safe(engine: &str) {
    let target = target(engine);
    let Some(root) = root_params(&target) else {
        eprintln!("{engine}: no root password in DBDock, skipped");
        return;
    };
    let dialect = MySqlDriver.dialect();
    let mut admin = MySqlDriver.connect(&root).await.unwrap();
    let mut user = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .unwrap();
    let db = target.database.as_str();
    let made = [
        "DROP FUNCTION IF EXISTS sondasql_safe_f",
        "DROP TABLE IF EXISTS sondasql_safe_t",
        "CREATE TABLE sondasql_safe_t (a VARCHAR(9))",
        "INSERT INTO sondasql_safe_t VALUES ('x')",
        "SET SESSION sql_mode = 'ANSI_QUOTES,PIPES_AS_CONCAT'",
        "CREATE FUNCTION sondasql_safe_f() RETURNS TEXT READS SQL DATA \
         RETURN (SELECT \"a\" || '!' FROM \"sondasql_safe_t\" LIMIT 1)",
        "CREATE TRIGGER sondasql_safe_g BEFORE INSERT ON sondasql_safe_t FOR EACH ROW \
         SET NEW.\"a\" = NEW.\"a\" || '?'",
    ];
    for sql in made {
        admin
            .execute(sql, 1)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }
    admin
        .execute("SET SESSION sql_mode = DEFAULT", 1)
        .await
        .unwrap();
    for (kind, name) in [
        (ObjectKind::Function, "sondasql_safe_f"),
        (ObjectKind::Trigger, "sondasql_safe_g"),
    ] {
        let create = admin.create_statement(db, name, kind).await.unwrap();
        let old = dialect.parse_object(kind, &create).expect(&create);
        assert_eq!(old.name, name);
        let mut new = old.clone();
        new.body.push_str(" /* new */");
        let plan = dialect.object_statements(db, Some(&old), &new);
        assert!(plan.drops_first);
        let check = plan.check.clone().unwrap();
        // The definer is root: another user may not make it.
        for sql in plan.before.iter().chain(&check.prepare) {
            user.execute(sql, 1)
                .await
                .unwrap_or_else(|e| panic!("{sql}\n{e}"));
        }
        assert!(user.execute(&check.make, 1).await.is_err(), "{name}");
        if check.prepare.is_some() {
            user.execute(&check.clean, 1).await.unwrap();
        }
        // The administrator may.
        let all = (plan.before.iter().chain(&check.prepare))
            .chain([&check.make, &check.clean])
            .chain(&plan.statements)
            .chain(&plan.after);
        for sql in all {
            admin
                .execute(sql, 1)
                .await
                .unwrap_or_else(|e| panic!("{sql}\n{e}"));
        }
        let kept = admin.create_statement(db, name, kind).await.unwrap();
        assert!(kept.contains("new"), "{kept}");
    }
    admin
        .execute("INSERT INTO sondasql_safe_t VALUES ('y')", 1)
        .await
        .unwrap();
    let rows = rows_of(
        admin.as_mut(),
        "SELECT sondasql_safe_f(), (SELECT MAX(a) FROM sondasql_safe_t)",
    )
    .await;
    assert_eq!(text_of(&rows[0][0]), "x!");
    assert_eq!(text_of(&rows[0][1]), "y?");
    let left = admin.list_objects(db).await.unwrap();
    assert!(!left.iter().any(|o| o.name.starts_with("sondasql_check")));
    for sql in [
        "DROP FUNCTION sondasql_safe_f",
        "DROP TABLE sondasql_safe_t",
    ] {
        admin.execute(sql, 1).await.unwrap();
    }
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_saving_keeps_objects_safe() {
    saving_keeps_objects_safe("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_saving_keeps_objects_safe() {
    saving_keeps_objects_safe("mysql").await;
}

/// Rows written as CSV and read into an empty table are the same rows:
/// bytes, bits, line breaks, quotes and rows with nothing in them.
async fn csv_goes_out_and_in(engine: &str) {
    use sondasql_core::csv_import::{self, CsvFormat, CsvImport, Encoding, InsertMode};
    use sondasql_core::export::{csv, CsvOptions};
    use sondasql_core::import::{ImportError, Source};
    use std::sync::atomic::AtomicBool;

    let target = target(engine);
    let mut c = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .unwrap();
    async fn import(
        c: &mut dyn sondasql_core::Connection,
        database: &str,
        table: &str,
        columns: &[&str],
        text: String,
    ) -> Result<u64, ImportError> {
        let total = text.len() as u64;
        let plan = CsvImport {
            format: CsvFormat {
                delimiter: ',',
                quote: Some('"'),
                header: true,
                encoding: Encoding::Utf8,
                sheet: None,
                decimal_comma: None,
            },
            database: database.into(),
            table: table.into(),
            columns: columns.iter().map(|c| Some(c.to_string())).collect(),
            empty_as_null: false,
            null_text: r"\N".into(),
            mode: InsertMode::Insert,
            stop_on_error: true,
            create: Vec::new(),
        };
        csv_import::run(
            c,
            MySqlDriver.dialect(),
            Source::new(std::io::Cursor::new(text.into_bytes()), total),
            &plan,
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .await
        .map(|summary| summary.rows)
    }
    run_all(
        c.as_mut(),
        &[
            "DROP TABLE IF EXISTS csv_from, csv_to, csv_one".into(),
            "CREATE TABLE csv_from (id INT PRIMARY KEY, b LONGBLOB, v VARBINARY(9), bits BIT(12), \
             t TEXT, f DOUBLE, d DATETIME(6), n DECIMAL(30,10)) DEFAULT CHARSET = utf8mb4"
                .into(),
            "CREATE TABLE csv_to LIKE csv_from".into(),
            "CREATE TABLE csv_one (t TEXT) DEFAULT CHARSET = utf8mb4".into(),
            "INSERT INTO csv_from VALUES (1, X'00FF27', X'', 5, 'a\\r\\n\"b\", c', 0.1, \
             '2024-02-29 01:02:03.000004', 12345678901234567890.0123456789), \
             (2, NULL, NULL, NULL, NULL, NULL, NULL, NULL), \
             (3, '0xZZ', '5', b'111111111111', '😀 żółć 0x41', -1e300, NULL, 0), \
             (4, '', '', 0, '', 0, NULL, -1)"
                .into(),
        ],
    )
    .await;
    let options = CsvOptions {
        null: r"\N".into(),
        ..CsvOptions::default()
    };
    let outcomes = c.execute("SELECT * FROM csv_from ORDER BY id", 100).await;
    let Some(sondasql_core::QueryOutcome::Rows { rows, .. }) = outcomes.unwrap().pop() else {
        panic!("no rows");
    };
    let names: Vec<&str> = rows.columns.iter().map(|c| c.name.as_str()).collect();
    let db = target.database.as_str();
    let count = import(c.as_mut(), db, "csv_to", &names, csv(&rows, &options)).await;
    assert_eq!(count.unwrap(), 4);
    let back = rows_of(c.as_mut(), "SELECT * FROM csv_to ORDER BY id").await;
    assert_eq!(back, rows.rows);

    // One column: an empty text is a row too.
    let count = import(
        c.as_mut(),
        db,
        "csv_one",
        &["t"],
        "t\r\n\"\"\r\nx\r\n".into(),
    )
    .await;
    assert_eq!(count.unwrap(), 2);
    // A stray quote takes the rest of the file: that is no row.
    let error = import(c.as_mut(), db, "csv_one", &["t"], "t\na\n\"b\nc\n".into()).await;
    let ImportError::Failed(issue) = error.unwrap_err() else {
        panic!("cancelled");
    };
    assert_eq!(issue.line, Some(3));
    run_all(c.as_mut(), &["DROP TABLE csv_from, csv_to, csv_one".into()]).await;
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_csv_goes_out_and_in() {
    csv_goes_out_and_in("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_csv_goes_out_and_in() {
    csv_goes_out_and_in("mysql").await;
}

/// A routine keeps the `sql_mode` it was made in, which changes what it
/// does, and an event its time zone.
async fn exports_keep_the_mode_of_code(engine: &str) {
    use sondasql_core::dump::{self, DumpOptions, ExportJob};
    use sondasql_core::import::{self, ImportOptions, Source};
    use std::sync::atomic::AtomicBool;

    let Some(admin) = root_params(&target(engine)) else {
        eprintln!("no admin password in DBDock, skipped");
        return;
    };
    let mut root = MySqlDriver.connect(&admin).await.expect("connect as root");
    let (from, to) = ("sondasql_mode_a", "sondasql_mode_b");
    run_all(
        root.as_mut(),
        &[
            format!("DROP DATABASE IF EXISTS {from}"),
            format!("DROP DATABASE IF EXISTS {to}"),
            format!("CREATE DATABASE {from}"),
            format!("CREATE DATABASE {to}"),
            format!("CREATE TABLE {from}.t (v TINYINT)"),
            "SET SESSION sql_mode = 'PIPES_AS_CONCAT,ANSI_QUOTES'".into(),
            format!(
                "CREATE FUNCTION {from}.f() RETURNS VARCHAR(9) DETERMINISTIC \
                 BEGIN DECLARE \"a b\" INT DEFAULT 1; RETURN 'x' || \"a b\"; END"
            ),
            "SET SESSION sql_mode = 'STRICT_ALL_TABLES'".into(),
            format!("CREATE PROCEDURE {from}.p() INSERT INTO t VALUES (1000)"),
            "SET SESSION sql_mode = ''".into(),
            format!("CREATE PROCEDURE {from}.loose() INSERT INTO t VALUES (1000)"),
            "SET SESSION time_zone = '+05:00'".into(),
            format!(
                "CREATE EVENT {from}.e ON SCHEDULE EVERY 1 DAY STARTS '2030-01-01 10:00:00' \
                 DISABLE DO SELECT 1"
            ),
            "SET SESSION time_zone = '+00:00'".into(),
        ],
    )
    .await;
    let mut out = Vec::new();
    dump::run(
        root.as_mut(),
        MySqlDriver.dialect(),
        &ExportJob::Sql {
            database: from.into(),
            options: DumpOptions::default(),
        },
        &mut out,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap();
    let script = String::from_utf8(out).unwrap();
    let total = script.len() as u64;
    import::run(
        root.as_mut(),
        Source::new(std::io::Cursor::new(script.clone().into_bytes()), total),
        &ImportOptions {
            database: Some(to.into()),
            stop_on_error: true,
            ..ImportOptions::default()
        },
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap_or_else(|e| panic!("{engine}: {e:?}\n{script}"));
    let made = |db: &str| {
        format!(
            "SELECT EVENT_NAME, STARTS, TIME_ZONE, SQL_MODE FROM information_schema.EVENTS \
             WHERE EVENT_SCHEMA = '{db}'"
        )
    };
    let old = rows_of(root.as_mut(), &made(from)).await;
    assert_eq!(rows_of(root.as_mut(), &made(to)).await, old, "{engine}");
    let text = rows_of(root.as_mut(), &format!("SELECT {to}.f()")).await;
    assert_eq!(text_of(&text[0][0]), "x1", "{engine}");
    assert!(
        root.execute(&format!("CALL {to}.p()"), 1).await.is_err(),
        "{engine}: the strict procedure refuses a number too large"
    );
    root.execute(&format!("CALL {to}.loose()"), 1)
        .await
        .unwrap();
    run_all(
        root.as_mut(),
        &[
            format!("DROP DATABASE {from}"),
            format!("DROP DATABASE {to}"),
        ],
    )
    .await;
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_exports_keep_the_mode_of_code() {
    exports_keep_the_mode_of_code("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_exports_keep_the_mode_of_code() {
    exports_keep_the_mode_of_code("mysql").await;
}

/// Tables go to another database of the server, and never onto themselves.
async fn tables_are_copied(engine: &str) {
    use sondasql_core::copy::{self, CopyError, CopyJob};
    use sondasql_core::dump::DumpContent;

    let target = target(engine);
    let Some(root) = root_params(&target) else {
        eprintln!("{engine}: no root password in DBDock, skipped");
        return;
    };
    let mut c = MySqlDriver.connect(&root).await.expect("connect as root");
    let clean = [
        "DROP DATABASE IF EXISTS sondasql_copy_a".to_owned(),
        "DROP DATABASE IF EXISTS sondasql_copy_b".to_owned(),
    ];
    run_all(c.as_mut(), &clean).await;
    let blob = "REPEAT(UNHEX('00FF275C'), 50000)";
    run_all(
        c.as_mut(),
        &[
            "CREATE DATABASE sondasql_copy_a".into(),
            "CREATE DATABASE sondasql_copy_b".into(),
            "CREATE TABLE sondasql_copy_a.parent (id INT PRIMARY KEY AUTO_INCREMENT, big LONGBLOB, t TIMESTAMP(6) NULL)".into(),
            "CREATE TABLE sondasql_copy_a.child (id INT PRIMARY KEY, p INT, note TEXT, l VARCHAR(9) CHARACTER SET latin1 COLLATE latin1_bin, u CHAR(3) CHARACTER SET ucs2, \
             FOREIGN KEY (p) REFERENCES sondasql_copy_a.parent (id))"
                .into(),
            format!(
                "INSERT INTO sondasql_copy_a.parent (big, t) VALUES {}",
                vec![format!("({blob}, '2024-05-06 07:08:09.123456')"); 60].join(", ")
            ),
            "INSERT INTO sondasql_copy_a.child (id, p, note) VALUES (1, 1, 'Zażółć ''\\\\ 😀'), (2, NULL, NULL)".into(),
            "CREATE TABLE sondasql_copy_b.other (id INT)".into(),
        ],
    )
    .await;
    let job = |to: &str, content, objects: &[&str], replace| CopyJob {
        database: "sondasql_copy_a".into(),
        to_database: to.into(),
        content,
        objects: objects.iter().map(|o| (*o).to_owned()).collect(),
        routines: false,
        replace,
        collations: Default::default(),
    };
    let copy = |job: CopyJob| async {
        // Another name of the same server.
        let elsewhere = ConnectParams {
            host: "localhost".into(),
            ..root.clone()
        };
        copy::run(
            MySqlDriver.connect(&root).await.expect("source"),
            MySqlDriver.connect(&elsewhere).await.expect("target"),
            MySqlDriver.dialect(),
            job,
            |_| {},
            Default::default(),
        )
        .await
    };
    let both = DumpContent::StructureAndData;
    for name in ["sondasql_copy_a", "Sondasql_Copy_A"] {
        match copy(job(name, both, &["child"], true)).await {
            Err(CopyError::Failed(issue)) => assert!(
                issue.message.contains("onto themselves")
                    || issue.message.contains("nknown database"),
                "{issue:?}"
            ),
            other => panic!("{other:?}"),
        }
    }
    let count = "SELECT COUNT(*) FROM sondasql_copy_a.child";
    assert_eq!(rows_of(c.as_mut(), count).await[0][0].to_text(), "2");

    let done = copy(job("sondasql_copy_b", both, &[], false))
        .await
        .unwrap();
    assert_eq!((done.objects, done.rows), (2, 62), "{:?}", done.issues);
    for table in ["parent", "child"] {
        let sum = |db: &str| {
            format!(
                "SELECT COUNT(*), SUM(CRC32(CONCAT_WS('|', t.id, {}))) FROM {db}.{table} t",
                if table == "parent" {
                    "t.big, t.t"
                } else {
                    "t.p, t.note"
                }
            )
        };
        assert_eq!(
            rows_of(c.as_mut(), &sum("sondasql_copy_a")).await,
            rows_of(c.as_mut(), &sum("sondasql_copy_b")).await,
        );
    }
    match copy(job("sondasql_copy_b", both, &["child"], false)).await {
        Err(CopyError::Failed(issue)) => {
            assert_eq!(issue.message, "the target already has child");
        }
        other => panic!("{other:?}"),
    }
    copy(job("sondasql_copy_b", both, &["child"], true))
        .await
        .unwrap();
    // What was not chosen stays.
    let names = c.list_objects("sondasql_copy_b").await.unwrap();
    assert_eq!(names.len(), 3);
    run_all(c.as_mut(), &clean).await;
    c.close().await.expect("close");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_copies_tables() {
    tables_are_copied("mariadb").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_copies_tables() {
    tables_are_copied("mysql").await;
}

/// A table exported to Excel comes back the same from its sheet.
async fn excel_goes_out_and_in(engine: &str) {
    use sondasql_core::csv_import::{self, CsvImport, InsertMode};

    let target = target(engine);
    let mut c = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .expect("connect");
    let columns = "id INT PRIMARY KEY, name VARCHAR(40), price DECIMAL(12,4), part DOUBLE, \
                   born DATE, at DATETIME(3), took TIME, yes TINYINT(1)";
    let drop = "DROP TABLE IF EXISTS excel_out, excel_in";
    run_all(
        c.as_mut(),
        &[
            drop.into(),
            format!("CREATE TABLE excel_out ({columns}) DEFAULT CHARSET = utf8mb4"),
            format!("CREATE TABLE excel_in ({columns}) DEFAULT CHARSET = utf8mb4"),
            "INSERT INTO excel_out VALUES \
             (1, 'Zażółć 😀', 12345678.1234, 0.1e0 + 0.2e0, '2024-02-29', '2024-02-29 13:05:09.250', '26:05:09', 1), \
             (2, '0012', -0.5, 1e300, '1999-12-31', '2024-02-29 00:00:00', '00:00:00', 0), \
             (3, NULL, NULL, NULL, NULL, NULL, NULL, NULL)"
                .into(),
        ],
    )
    .await;
    let outcome = c.execute("SELECT * FROM excel_out", 100).await.unwrap();
    let Some(sondasql_core::QueryOutcome::Rows { rows, .. }) = outcome.into_iter().next() else {
        panic!("no rows");
    };
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("out.xlsx");
    let (bytes, _) = sondasql_core::xlsx::workbook(&rows, "excel_out").unwrap();
    std::fs::write(&file, bytes).unwrap();

    let preview = csv_import::preview(&file, None, Default::default()).unwrap();
    let plan = CsvImport {
        columns: preview.header.unwrap().into_iter().map(Some).collect(),
        format: preview.format,
        database: target.database.clone(),
        table: "excel_in".into(),
        empty_as_null: true,
        null_text: String::new(),
        mode: InsertMode::Insert,
        stop_on_error: true,
        create: Vec::new(),
    };
    let mut last = None;
    let summary = csv_import::run_sheet(
        c.as_mut(),
        MySqlDriver.dialect(),
        &file,
        &plan,
        &mut |progress| last = Some(progress),
        &Default::default(),
    )
    .await
    .unwrap_or_else(|e| panic!("{engine}: {e:?}"));
    assert_eq!((summary.rows, summary.errors), (3, 0));
    let last = last.expect("progress");
    assert_eq!((last.bytes, last.rows), (last.total, 3));
    let all = |table: &str| format!("SELECT * FROM {table} ORDER BY id");
    assert_eq!(
        rows_of(c.as_mut(), &all("excel_out")).await,
        rows_of(c.as_mut(), &all("excel_in")).await
    );
    // The same keys again: the row of the sheet is told.
    let error = csv_import::run_sheet(
        c.as_mut(),
        MySqlDriver.dialect(),
        &file,
        &plan,
        &mut |_| {},
        &Default::default(),
    )
    .await
    .unwrap_err();
    assert!(format!("{error:?}").contains("line: Some(2)"), "{error:?}");
    run_all(c.as_mut(), &[drop.into()]).await;
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_excel_goes_out_and_in() {
    excel_goes_out_and_in("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_excel_goes_out_and_in() {
    excel_goes_out_and_in("mysql").await;
}

/// Tables with a collation of MariaDB go to MySQL, or to the server at
/// SONDASQL_TEST_COPY_PORT, such as an older MariaDB: only after a yes, and
/// with every row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the DBDock MariaDB and MySQL databases"]
async fn mariadb_copies_unknown_collations() {
    use sondasql_core::copy::{self, CopyError, CopyJob};
    use sondasql_core::dump::DumpContent;

    let source = root_params(&target("mariadb"));
    let mut other = root_params(&target("mysql"));
    let port = std::env::var("SONDASQL_TEST_COPY_PORT").ok();
    if let (Some(other), Some(port)) = (&mut other, &port) {
        other.port = port.parse().expect("a port");
        if let Ok(password) = std::env::var("SONDASQL_TEST_COPY_PASSWORD") {
            other.password = password;
        }
    } else if std::env::var("SONDASQL_TEST_PORT").is_ok() {
        eprintln!("one server only, skipped");
        return;
    }
    let (Some(source), Some(other)) = (source, other) else {
        eprintln!("no root password in DBDock, skipped");
        return;
    };
    let mut from = MySqlDriver.connect(&source).await.expect("source");
    let mut to = MySqlDriver.connect(&other).await.expect("target");
    let known = "SELECT _utf8mb4'' COLLATE utf8mb4_uca1400_ai_ci";
    if from.execute(known, 1).await.is_err() || to.execute(known, 1).await.is_ok() {
        eprintln!("both servers have the same collations, skipped");
        return;
    }
    let drop = "DROP DATABASE IF EXISTS sondasql_collations".to_owned();
    let create = "CREATE DATABASE sondasql_collations CHARACTER SET utf8mb4".to_owned();
    run_all(from.as_mut(), &[drop.clone(), create.clone()]).await;
    run_all(to.as_mut(), &[drop.clone(), create]).await;
    from.use_database("sondasql_collations").await.unwrap();
    run_all(
        from.as_mut(),
        &[
            "CREATE TABLE words (w VARCHAR(20) COLLATE utf8mb4_uca1400_polish_as_cs UNIQUE, \
             note TEXT) COLLATE utf8mb4_uca1400_ai_ci COMMENT 'utf8mb4_uca1400_ai_ci'"
                .into(),
            "INSERT INTO words VALUES ('a', 'utf8mb4_uca1400_ai_ci'), ('A', '😀'), ('ą', NULL)"
                .into(),
            "CREATE VIEW some AS SELECT w FROM words WHERE note COLLATE utf8mb4_uca1400_ai_ci <> ''"
                .into(),
            "CREATE FUNCTION same(t VARCHAR(9) CHARSET utf8mb4 COLLATE utf8mb4_uca1400_ai_ci) \
             RETURNS VARCHAR(9) CHARSET utf8mb4 COLLATE utf8mb4_uca1400_ai_ci DETERMINISTIC \
             RETURN t"
                .into(),
            // Collations that only the code of a view, a column or a
            // procedure names.
            "CREATE VIEW seen AS SELECT note COLLATE utf8mb4_uca1400_german2_ai_ci AS n FROM words"
                .into(),
            "CREATE TABLE made (a VARCHAR(9) COLLATE utf8mb4_bin, \
             b INT AS (a COLLATE utf8mb4_uca1400_czech_ai_ci = 'x'))"
                .into(),
            "CREATE PROCEDURE say() SELECT 'x' COLLATE 'utf8mb4_uca1400_swedish_ai_ci' AS s".into(),
        ],
    )
    .await;
    let mut job = CopyJob {
        database: "sondasql_collations".into(),
        to_database: "sondasql_collations".into(),
        content: DumpContent::StructureAndData,
        objects: Vec::new(),
        routines: true,
        replace: true,
        collations: Default::default(),
    };
    let copy = |job: CopyJob| async {
        copy::run(
            MySqlDriver.connect(&source).await.expect("source"),
            MySqlDriver.connect(&other).await.expect("target"),
            MySqlDriver.dialect(),
            job,
            |_| {},
            Default::default(),
        )
        .await
    };
    let changes = match copy(job.clone()).await {
        Err(CopyError::Collations(changes)) => changes,
        other => panic!("{other:?}"),
    };
    let users: Vec<_> = changes
        .iter()
        .map(|c| (c.from.as_str(), c.objects.join(" ")))
        .collect();
    assert_eq!(
        users,
        [
            ("utf8mb4_uca1400_ai_ci", "made same some words".to_owned()),
            ("utf8mb4_uca1400_czech_ai_ci", "made".to_owned()),
            ("utf8mb4_uca1400_german2_ai_ci", "seen".to_owned()),
            ("utf8mb4_uca1400_polish_as_cs", "some words".to_owned()),
            ("utf8mb4_uca1400_swedish_ai_ci", "say".to_owned()),
        ]
    );
    let there = to.list_objects("sondasql_collations").await.unwrap();
    assert!(there.is_empty(), "nothing is written before a yes");
    job.collations = changes.into_iter().map(|c| (c.from, c.to)).collect();
    println!("{:?}", job.collations);
    let done = copy(job).await.unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!((done.objects, done.rows), (6, 3), "{:?}", done.issues);
    let said = rows_of(to.as_mut(), "CALL sondasql_collations.say()").await;
    assert!(format!("{said:?}").contains("Text(\"x\")"), "{said:?}");
    let rows = "SELECT HEX(w), note, (SELECT COUNT(*) FROM sondasql_collations.some) \
                FROM sondasql_collations.words ORDER BY HEX(w)";
    assert_eq!(
        rows_of(from.as_mut(), rows).await,
        rows_of(to.as_mut(), rows).await
    );
    let create = to
        .create_statement("sondasql_collations", "words", ObjectKind::Table)
        .await
        .unwrap();
    assert!(
        create.contains("COMMENT='utf8mb4_uca1400_ai_ci'"),
        "{create}"
    );
    run_all(from.as_mut(), std::slice::from_ref(&drop)).await;
    run_all(to.as_mut(), &[drop]).await;
}

/// The script of a comparison makes the second table hold what the first
/// one does, whatever the types of the columns and the time zone.
async fn rows_are_compared(engine: &str) {
    use sondasql_core::data_compare::{self, CompareJob, DataComparison};
    use sondasql_core::sql::split::split_with;
    use sondasql_core::sql::SqlSyntax;

    let target = target(engine);
    let params = params(&target, TlsMode::Disabled);
    let mut from = MySqlDriver.connect(&params).await.expect("connect");
    let mut to = MySqlDriver.connect(&params).await.expect("connect");
    let columns = "id INT, code VARCHAR(20), price DECIMAL(12,4), part DOUBLE, small FLOAT, born DATE, \
                   at DATETIME(3), seen TIMESTAMP NULL, took TIME, bits BIT(4), kind ENUM('a','b'), \
                   flags SET('x','y'), doc JSON, data BLOB, note TEXT, \
                   twice INT GENERATED ALWAYS AS (id * 2) VIRTUAL, PRIMARY KEY (code, id)";
    let drop = "DROP TABLE IF EXISTS rows_a, rows_b".to_owned();
    let row = |id: i32, code: &str, price: &str, note: &str| {
        format!(
            "({id}, '{code}', {price}, 0.1e0 + 0.2e0, 0.3, '2024-02-29', '2024-02-29 13:05:09.250', \
             '2024-07-01 10:00:00', '26:05:09', b'101', 'b', 'x,y', '{{\"a\": [1, 2]}}', X'00FF27', {note})"
        )
    };
    let names =
        "id, code, price, part, small, born, at, seen, took, bits, kind, flags, doc, data, note";
    let table = |name: &str, collation: &str| {
        format!("CREATE TABLE {name} ({columns}) DEFAULT CHARSET = utf8mb4 COLLATE = {collation}")
    };
    let insert = |table: &str, rows: &[String]| {
        format!("INSERT INTO {table} ({names}) VALUES {}", rows.join(", "))
    };
    run_all(
        from.as_mut(),
        &[
            drop.clone(),
            table("rows_a", "utf8mb4_general_ci"),
            table("rows_b", "utf8mb4_general_ci"),
            insert(
                "rows_a",
                &[
                    row(1, "same", "1.5", "NULL"),
                    row(2, "it''s", "2", "'back\\\\slash; \\n''line'''"),
                    row(3, "Case", "3", "'x'"),
                    row(4, "new", "-0.0001", "''"),
                ],
            ),
            insert(
                "rows_b",
                &[
                    row(1, "same", "1.50", "NULL"),
                    row(2, "it''s", "2.5", "'old'"),
                    row(3, "case", "3", "'x'"),
                    row(5, "extra", "5", "'x'"),
                ],
            ),
        ],
    )
    .await;
    async fn compared(
        from: &mut dyn sondasql_core::Connection,
        to: &mut dyn sondasql_core::Connection,
        database: &str,
    ) -> DataComparison {
        let job = CompareJob {
            database: database.into(),
            table: "rows_a".into(),
            to_database: database.into(),
            to_table: "rows_b".into(),
            key: Vec::new(),
            ignore: Vec::new(),
            delete_extra: true,
        };
        let none = std::sync::atomic::AtomicBool::new(false);
        let dialect = MySqlDriver.dialect();
        data_compare::run(from, to, dialect, &job, None, &mut |_| {}, &none)
            .await
            .unwrap()
    }
    let run = |script: String| -> Vec<String> {
        let statements = split_with(&script, SqlSyntax::MySql);
        statements.into_iter().map(|s| s.text).collect()
    };
    let result = compared(from.as_mut(), to.as_mut(), &target.database).await;
    assert_eq!(
        (result.added, result.changed, result.removed, result.same),
        (1, 2, 1, 1),
        "{engine}: {:?}\n{}",
        result.rows,
        result.script
    );
    assert_eq!(result.key, ["code", "id"]);
    assert_eq!(result.columns.len(), 13);
    // Whoever runs the script may be anywhere.
    let mut away = MySqlDriver.connect(&params).await.expect("connect");
    run_all(away.as_mut(), &["SET time_zone = '+05:00'".into()]).await;
    run_all(away.as_mut(), &run(result.script)).await;
    let zone = rows_of(away.as_mut(), "SELECT @@time_zone").await;
    assert_eq!(text_of(&zone[0][0]), "+05:00");
    let result = compared(from.as_mut(), to.as_mut(), &target.database).await;
    assert_eq!((result.same, result.statements), (4, 0), "{engine}");
    let all = |table: &str| format!("SELECT * FROM {table} ORDER BY id");
    assert_eq!(
        rows_of(from.as_mut(), &all("rows_a")).await,
        rows_of(from.as_mut(), &all("rows_b")).await
    );

    // The first table tells capitals apart, the second one does not.
    run_all(
        from.as_mut(),
        &[
            drop.clone(),
            table("rows_a", "utf8mb4_bin"),
            table("rows_b", "utf8mb4_general_ci"),
            insert("rows_a", &[row(1, "Same", "1", "NULL")]),
            insert("rows_b", &[row(1, "same", "1", "NULL")]),
        ],
    )
    .await;
    let result = compared(from.as_mut(), to.as_mut(), &target.database).await;
    run_all(away.as_mut(), &run(result.script)).await;
    assert_eq!(
        rows_of(from.as_mut(), &all("rows_a")).await,
        rows_of(from.as_mut(), &all("rows_b")).await
    );

    // The numbers of the rows are others there: a unique index tells them
    // apart, or a column that the user names.
    let people = |name: &str, index: &str| {
        format!(
            "CREATE TABLE {name} (id INT AUTO_INCREMENT PRIMARY KEY, email VARCHAR(50) NOT NULL, \
             name VARCHAR(20){index}) DEFAULT CHARSET = utf8mb4"
        )
    };
    let fill = |name: &str, rows: &str| format!("INSERT INTO {name} (email, name) VALUES {rows}");
    run_all(
        from.as_mut(),
        &[
            drop.clone(),
            people("rows_a", ", UNIQUE (email)"),
            people("rows_b", ""),
            fill("rows_a", "('a@x', 'Ada'), ('b@x', 'Bob'), ('c@x', 'Cyd')"),
            fill("rows_b", "('z@x', 'Zoe'), ('B@x', 'Rob'), ('a@x', 'Ada')"),
        ],
    )
    .await;
    let dialect = MySqlDriver.dialect();
    let none = std::sync::atomic::AtomicBool::new(false);
    let job = CompareJob {
        database: target.database.clone(),
        table: "rows_a".into(),
        to_database: target.database.clone(),
        to_table: "rows_b".into(),
        key: vec!["email".into()],
        ignore: Vec::new(),
        delete_extra: true,
    };
    let (a, b) = (from.as_mut(), to.as_mut());
    let result = data_compare::run(a, b, dialect, &job, None, &mut |_| {}, &none)
        .await
        .unwrap();
    assert_eq!(
        (result.added, result.changed, result.removed, result.same),
        (1, 1, 1, 1)
    );
    assert_eq!(
        (result.primary, result.numbered),
        (false, vec!["id".into()])
    );
    run_all(away.as_mut(), &run(result.script)).await;
    let (a, b) = (from.as_mut(), to.as_mut());
    let result = data_compare::run(a, b, dialect, &job, None, &mut |_| {}, &none)
        .await
        .unwrap();
    assert_eq!((result.same, result.statements), (3, 0), "{engine}");
    run_all(from.as_mut(), &[drop]).await;
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_rows_are_compared() {
    rows_are_compared("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_rows_are_compared() {
    rows_are_compared("mysql").await;
}

/// The types found in a file take all its rows.
async fn a_file_becomes_a_table(engine: &str) {
    use sondasql_core::csv_import::{self, CsvFormat, CsvImport, InsertMode};
    use sondasql_core::design::{ColumnDesign, IndexColumn, IndexDesign, IndexKind, TableDesign};
    use sondasql_core::table_guess::{self, GuessOptions};

    let target = target(engine);
    let mut c = MySqlDriver
        .connect(&params(&target, TlsMode::Disabled))
        .await
        .expect("connect");
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("people.csv");
    let text = format!(
        "nr,big,price,part,born,at,took,name,long,nothing\n\
         1,3000000000,1.25,1e10,2024-02-29,2024-02-29 10:00:00.250,10:30,Żółć 😀,{},\n\
         1,-1,12345,0.5,1999-12-31,1999-12-31,23:59:59.5,x,y,\n",
        "ż".repeat(5000)
    );
    std::fs::write(&path, text).unwrap();
    let options = GuessOptions {
        format: CsvFormat::default(),
        columns: 10,
        empty_as_null: true,
        null_text: String::new(),
    };
    let dialect = MySqlDriver.dialect();
    let guessed = table_guess::guess(&path, dialect, &options).unwrap();
    assert_eq!(guessed.key, None);
    let id = ColumnDesign {
        name: "id".into(),
        data_type: "integer".into(),
        auto_increment: true,
        ..ColumnDesign::default()
    };
    let design = TableDesign {
        name: "from_file".into(),
        columns: std::iter::once(id).chain(guessed.columns.clone()).collect(),
        indexes: vec![IndexDesign {
            kind: IndexKind::Primary,
            columns: vec![IndexColumn {
                name: "id".into(),
                ..IndexColumn::default()
            }],
            ..IndexDesign::default()
        }],
        ..TableDesign::default()
    };
    let mut plan = CsvImport {
        format: CsvFormat::default(),
        database: target.database.clone(),
        table: "from_file".into(),
        columns: guessed
            .columns
            .iter()
            .map(|c| Some(c.name.clone()))
            .collect(),
        empty_as_null: true,
        null_text: String::new(),
        mode: InsertMode::Insert,
        stop_on_error: true,
        create: dialect.table_statements(&target.database, None, &design),
    };
    let drop = "DROP TABLE IF EXISTS from_file".to_owned();
    run_all(c.as_mut(), std::slice::from_ref(&drop)).await;
    let source = || sondasql_core::import::Source::open(&path).unwrap();
    let none = std::sync::atomic::AtomicBool::new(false);
    let load = csv_import::run_file(
        c.as_mut(),
        dialect,
        &path,
        source(),
        &plan,
        &mut |_| {},
        &none,
    )
    .await;
    let summary = load.unwrap_or_else(|e| panic!("{engine}: {e:?}"));
    assert_eq!((summary.rows, summary.errors), (2, 0));
    let shown = "SELECT id, big, price, part, born, at, took, name, char_length(`long`), nothing \
                 FROM from_file ORDER BY id";
    let rows: Vec<Vec<String>> = rows_of(c.as_mut(), shown)
        .await
        .iter()
        .map(|row| row.iter().map(text_of).collect())
        .collect();
    assert_eq!(rows[0][..3], ["1", "3000000000", "1.25"]);
    assert!(rows[0][4].contains("2024-02-29"), "{rows:?}");
    assert!(rows[0][5].contains("2024-02-29 10:00:00.250"), "{rows:?}");
    assert_eq!(rows[0][7..9], ["Żółć 😀", "5000"]);
    assert_eq!(rows[1][1..3], ["-1", "12345.00"]);

    // A type that does not fit: the table does not stay.
    run_all(c.as_mut(), std::slice::from_ref(&drop)).await;
    let mut design = design;
    design.columns[2].data_type = "tinyint".into();
    plan.create = dialect.table_statements(&target.database, None, &design);
    let load = csv_import::run_file(
        c.as_mut(),
        dialect,
        &path,
        source(),
        &plan,
        &mut |_| {},
        &none,
    )
    .await;
    assert!(load.is_err(), "{engine}");
    let left = "SELECT count(*) FROM information_schema.tables \
                WHERE table_schema = database() AND table_name = 'from_file'";
    assert_eq!(text_of(&rows_of(c.as_mut(), left).await[0][0]), "0");
}

#[tokio::test]
#[ignore = "needs the DBDock MariaDB database"]
async fn mariadb_a_file_becomes_a_table() {
    a_file_becomes_a_table("mariadb").await;
}

#[tokio::test]
#[ignore = "needs the DBDock MySQL database"]
async fn mysql_a_file_becomes_a_table() {
    a_file_becomes_a_table("mysql").await;
}
