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
        read_only: false,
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
        } => {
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
            });
            if slow {
                std::thread::sleep(Duration::from_millis(100));
                worker.send(Command::Cancel { conn });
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
        let sql = query(dialect, "sondasql_tools_test", &columns, Some(&key), kind);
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
            .execute(&operation.statement(dialect), 1)
            .await
            .unwrap_or_else(|e| panic!("{operation:?}: {e}"));
    }

    // The test user may not create databases; that is the server's answer.
    let create = Operation::CreateDatabase {
        database: "sondasql_tools_db".into(),
    };
    if connection
        .execute(&create.statement(dialect), 1)
        .await
        .is_ok()
    {
        let drop = Operation::DropDatabase {
            database: "sondasql_tools_db".into(),
        };
        connection
            .execute(&drop.statement(dialect), 1)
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
