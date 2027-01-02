//! Integration tests against the SQL Server database of DBDock
//! (<https://github.com/Pascold/DBDock>).
//!
//! The port, database and credentials are read from DBDock's
//! `config.toml` (in `DBDOCK_HOME` or DBDock's default data folder). Start
//! SQL Server in DBDock, then run:
//!
//! ```sh
//! cargo test -p sondasql-mssql -- --ignored
//! ```

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use sondasql_core::dump::{self, DumpOptions, ExportJob};
use sondasql_core::edit::{primary_key, statement, RowEdit};
use sondasql_core::import::{self, ImportOptions, Source};
use sondasql_core::sql::split::split_with;
use sondasql_core::sql::SqlSyntax;
use sondasql_core::{
    namespace, ConnectParams, Connection, Driver, Error, ObjectKind, Page, PageQuery, Product,
    QueryOutcome, TableStructure, TlsMode, Value,
};
use sondasql_mssql::SqlServerDriver;

struct Target {
    port: u16,
    database: String,
    user: String,
    password: String,
    admin_password: String,
}

/// The tests run one after another: one that drops its tables while another
/// reads the catalogs of the database makes the other fail.
fn wait_for_the_others() {
    use std::cell::RefCell;
    use std::sync::{Mutex, MutexGuard, PoisonError};
    static RUNNING: Mutex<()> = Mutex::new(());
    // Every test has a thread of its own and gives the turn back with it.
    thread_local!(static TURN: RefCell<Option<MutexGuard<'static, ()>>> = const { RefCell::new(None) });
    TURN.with_borrow_mut(|turn| {
        turn.get_or_insert_with(|| RUNNING.lock().unwrap_or_else(PoisonError::into_inner));
    });
}

fn target() -> Target {
    wait_for_the_others();
    // Another server than DBDock's, such as one version of a test matrix:
    // SONDASQL_TEST_PORT and SONDASQL_TEST_ADMIN_PASSWORD (user, password
    // and database are DBDock's defaults unless SONDASQL_TEST_USER,
    // _PASSWORD, _DATABASE).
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
            password: var("SONDASQL_TEST_PASSWORD", "Tester123!"),
            admin_password: var("SONDASQL_TEST_ADMIN_PASSWORD", ""),
        };
    }
    let base = match std::env::var_os("DBDOCK_HOME").filter(|v| !v.is_empty()) {
        Some(home) => PathBuf::from(home),
        None => directories::ProjectDirs::from("", "", "DBDock")
            .expect("no home directory")
            .config_dir()
            .to_path_buf(),
    };
    let path = base.join("config.toml");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read the DBDock config {}: {e}", path.display()));
    let config: toml::Table = toml::from_str(&text).expect("invalid DBDock config");
    let db = config
        .get("databases")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
        .find(|db| {
            db.get("engine").and_then(toml::Value::as_str) == Some("mssql")
                && db.get("enabled").and_then(toml::Value::as_bool) != Some(false)
        })
        .expect("no enabled SQL Server database in DBDock")
        .clone();
    let text = |key: &str| {
        db.get(key)
            .and_then(toml::Value::as_str)
            .unwrap_or_else(|| panic!("missing {key}"))
            .to_owned()
    };
    Target {
        port: db
            .get("port")
            .and_then(toml::Value::as_integer)
            .and_then(|p| u16::try_from(p).ok())
            .expect("missing port"),
        database: text("database"),
        user: text("user"),
        password: text("password"),
        admin_password: text("admin_password"),
    }
}

fn params(target: &Target) -> ConnectParams {
    ConnectParams {
        host: "127.0.0.1".into(),
        port: target.port,
        user: target.user.clone(),
        password: target.password.clone(),
        database: Some(target.database.clone()),
        // The certificate of the container is its own.
        tls: TlsMode::Unverified,
        ..ConnectParams::default()
    }
}

fn admin(target: &Target) -> ConnectParams {
    ConnectParams {
        user: "sa".into(),
        password: target.admin_password.clone(),
        database: None,
        ..params(target)
    }
}

async fn open(params: &ConnectParams) -> Box<dyn Connection> {
    SqlServerDriver.connect(params).await.expect("connect")
}

async fn connect() -> (Target, Box<dyn Connection>) {
    let target = target();
    let c = open(&params(&target)).await;
    (target, c)
}

async fn run_script(c: &mut dyn Connection, script: &str) {
    for s in split_with(script, SqlSyntax::TSql) {
        c.execute(&s.text, 100)
            .await
            .unwrap_or_else(|e| panic!("{}\n{e}", s.text));
    }
}

async fn rows(c: &mut dyn Connection, sql: &str) -> Vec<Vec<Value>> {
    let outcomes = c
        .execute(sql, usize::MAX)
        .await
        .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    outcomes
        .into_iter()
        .find_map(|o| match o {
            QueryOutcome::Rows { rows, .. } => Some(rows.rows),
            _ => None,
        })
        .unwrap_or_default()
}

async fn one(c: &mut dyn Connection, sql: &str) -> String {
    let all = rows(c, sql).await;
    all.first()
        .and_then(|r| r.first())
        .map(Value::to_text)
        .unwrap_or_default()
}

/// A new, empty database, made by the administrator.
async fn fresh(c: &mut dyn Connection, name: &str) {
    drop_database(c, name).await;
    run_script(c, &format!("CREATE DATABASE [{name}]")).await;
}

async fn drop_database(c: &mut dyn Connection, name: &str) {
    run_script(
        c,
        &format!(
            "USE master; IF DB_ID(N'{name}') IS NOT NULL BEGIN \
             IF DATABASEPROPERTYEX(N'{name}', 'Status') <> 'ONLINE' \
             ALTER DATABASE [{name}] SET ONLINE; \
             ALTER DATABASE [{name}] SET SINGLE_USER WITH ROLLBACK IMMEDIATE; \
             DROP DATABASE [{name}] END"
        ),
    )
    .await;
}

fn page_of(namespace: &str, table: &str) -> PageQuery {
    PageQuery {
        database: namespace.into(),
        table: table.into(),
        filter: None,
        order: None,
        key: Vec::new(),
        dump: None,
        offset: 0,
        limit: 1000,
    }
}

async fn page(c: &mut dyn Connection, query: &PageQuery) -> Page {
    c.select_page(query)
        .await
        .unwrap_or_else(|e| panic!("{query:?}\n{e}"))
}

async fn dumped(c: &mut dyn Connection, namespace: &str, options: DumpOptions) -> String {
    let mut out = Vec::new();
    dump::run(
        c,
        SqlServerDriver.dialect(),
        &ExportJob::Sql {
            database: namespace.into(),
            options,
        },
        &mut out,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap_or_else(|e| panic!("{e}"));
    String::from_utf8(out).unwrap()
}

/// Loads `script` into `database`; every problem is an error.
async fn load(c: &mut dyn Connection, database: &str, script: &str) {
    let source = Source::new(
        std::io::Cursor::new(script.as_bytes().to_vec()),
        script.len() as u64,
    );
    let done = import::run(
        c,
        source,
        &ImportOptions {
            database: Some(database.into()),
            stop_on_error: false,
            keys_may_fail: false,
            syntax: SqlSyntax::TSql,
        },
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert!(done.issues.is_empty(), "{:#?}\n{script}", done.issues);
}

/// What a dump says without its first lines, which name the database.
fn body(script: &str) -> Vec<&str> {
    script.lines().skip(3).collect()
}

fn same_script(a: &str, b: &str) {
    let (a, b) = (body(a), body(b));
    for (k, (x, y)) in a.iter().zip(&b).enumerate() {
        assert_eq!(x, y, "line {k}\n{}", a[k.saturating_sub(8)..=k].join("\n"));
    }
    assert_eq!(a.len(), b.len());
}

#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn browsing_and_running() {
    let (target, mut c) = connect().await;
    let c = c.as_mut();
    assert_eq!(c.server_info().product, Product::SqlServer);
    assert!(c.list_databases().await.unwrap().contains(&target.database));
    run_script(
        c,
        "DROP TABLE IF EXISTS browse_it.[or]]ders], browse_it.people;\nGO\n\
         DROP VIEW IF EXISTS browse_it.names\nGO\nDROP SCHEMA IF EXISTS browse_it\nGO\n\
         CREATE SCHEMA browse_it\nGO\n\
         CREATE TABLE browse_it.people (id int IDENTITY(5, 5) PRIMARY KEY, name nvarchar(40) NOT NULL DEFAULT N'x', \
         twice AS id * 2, stamp rowversion, CONSTRAINT ck CHECK (id > 0));\n\
         CREATE TABLE browse_it.[or]]ders] (a int, b varchar(10), person int CONSTRAINT fk_p \
         REFERENCES browse_it.people ON DELETE CASCADE);\n\
         CREATE INDEX ix ON browse_it.[or]]ders] (a DESC) INCLUDE (b) WHERE a > 0;\nGO\n\
         CREATE VIEW browse_it.names AS SELECT name FROM browse_it.people\nGO\n\
         INSERT browse_it.people DEFAULT VALUES\nGO 3\n\
         INSERT browse_it.[or]]ders] SELECT TOP 2500 ROW_NUMBER() OVER (ORDER BY (SELECT 1)) % 7, 'b', 5 FROM sys.all_columns",
    )
    .await;
    let schemas = c.list_schemas(&target.database).await.unwrap();
    assert!(schemas.iter().any(|s| s.name == "dbo"));
    let ns = schemas
        .iter()
        .find(|s| s.name == "browse_it")
        .unwrap()
        .namespace
        .clone();
    let objects: Vec<(String, ObjectKind)> = c
        .list_objects(&ns)
        .await
        .unwrap()
        .into_iter()
        .map(|o| (o.name, o.kind))
        .collect();
    assert_eq!(
        objects,
        [
            ("names".to_owned(), ObjectKind::View),
            ("or]ders".to_owned(), ObjectKind::Table),
            ("people".to_owned(), ObjectKind::Table),
        ]
    );
    let columns = c.table_columns(&ns, "people").await.unwrap();
    assert!(columns[0].extra.starts_with("identity(5,5)"), "{columns:?}");
    assert!(!columns[0].is_generated());
    assert!(
        columns[2].is_generated() && columns[3].is_generated(),
        "{columns:?}"
    );
    let keys = c.table_foreign_keys(&ns, "or]ders").await.unwrap();
    assert_eq!(
        (keys[0].name.as_str(), keys[0].on_delete.as_str()),
        ("fk_p", "CASCADE")
    );
    assert_eq!(keys[0].referenced_database, ns);
    assert_eq!(c.table_references(&ns, "people").await.unwrap().len(), 1);
    assert!(c
        .database_tables(&ns)
        .await
        .unwrap()
        .contains_key("or]ders"));
    assert!(!c.database_columns(&ns).await.unwrap().is_empty());

    // Pages of a table without a key hold every row once.
    let mut seen = 0;
    let mut places = std::collections::BTreeSet::new();
    loop {
        let query = PageQuery {
            offset: seen,
            ..page_of(&ns, "or]ders")
        };
        let page = page(c, &query).await;
        seen += page.rows.rows.len() as u64;
        places.insert(page.rows.rows.len());
        if !page.has_more {
            break;
        }
    }
    assert_eq!(seen, 2500);
    let filtered = PageQuery {
        filter: Some("a = 3 -- yes".into()),
        ..page_of(&ns, "or]ders")
    };
    assert!(page(c, &filtered)
        .await
        .rows
        .rows
        .iter()
        .all(|r| r[0] == Value::Int(3)));
    let sneaky = PageQuery {
        filter: Some("1 = 1); DROP TABLE browse_it.people; --".into()),
        ..page_of(&ns, "or]ders")
    };
    assert!(c.select_page(&sneaky).await.is_err());
    assert_eq!(page(c, &page_of(&ns, "names")).await.rows.rows.len(), 3);

    // Results, messages and counts come in their order.
    let outcomes = c
        .execute(
            "PRINT N'zażółć'\nSELECT 1 AS a; SELECT 2 AS b, 'x' AS c\nUPDATE browse_it.people SET name = N'y'\nRAISERROR('note', 0, 1)",
            10,
        )
        .await
        .unwrap();
    let kinds: Vec<String> = outcomes
        .iter()
        .map(|o| match o {
            QueryOutcome::Rows { rows, .. } => format!("rows {}", rows.columns.len()),
            QueryOutcome::Affected { rows, .. } => format!("affected {rows}"),
            QueryOutcome::Messages { lines } => lines.join("|"),
        })
        .collect();
    assert_eq!(kinds, ["zażółć", "rows 1", "rows 2", "affected 3", "note"]);

    // The line of an error is that of the batch; what came before it stays.
    let error = c
        .execute("SELECT 1 AS a\n\nSELECT * FROM nothing_here", 10)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("nothing_here"), "{error}");
    assert!(error.to_string().contains("line 3"), "{error}");
    let error = c
        .execute("SELECT 1 AS a\n\nSELECT 1 / 0", 10)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("line 3"), "{error}");
    assert!(matches!(
        c.take_partial().first(),
        Some(QueryOutcome::Rows { .. })
    ));

    // The session goes on: temporary tables, the database, transactions.
    c.execute("CREATE TABLE #t (a int); INSERT #t VALUES (7)", 0)
        .await
        .unwrap();
    assert_eq!(one(c, "SELECT a FROM #t").await, "7");
    c.execute("DECLARE @x int = 1", 0).await.unwrap();
    c.execute("BEGIN TRAN; DELETE browse_it.people", 0)
        .await
        .unwrap();
    assert!(c.transaction().is_some());
    c.execute("ROLLBACK", 0).await.unwrap();
    assert!(c.transaction().is_none());
    assert_eq!(one(c, "SELECT COUNT(*) FROM browse_it.people").await, "3");
    c.execute("USE tempdb", 0).await.unwrap();
    assert_eq!(one(c, "SELECT DB_NAME()").await, "tempdb");
    c.use_database(&ns).await.unwrap();
    assert_eq!(one(c, "SELECT DB_NAME()").await, target.database);

    // A result knows its table.
    let outcomes = c
        .execute("SELECT id, name AS n FROM browse_it.people", 10)
        .await
        .unwrap();
    let Some(QueryOutcome::Rows { rows, .. }) = outcomes.first() else {
        panic!("{outcomes:?}")
    };
    let source = rows.columns[1].source.as_ref().expect("a source");
    assert_eq!(
        (
            source.database.as_str(),
            source.table.as_str(),
            source.column.as_str()
        ),
        (ns.as_str(), "people", "name")
    );
    run_script(
        c,
        "DROP VIEW browse_it.names; DROP TABLE browse_it.[or]]ders], browse_it.people; DROP SCHEMA browse_it",
    )
    .await;
}

/// A user without the right to `KILL` stops a statement, and the connection
/// goes on with what it had.
#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn statements_can_be_cancelled_and_sessions_read_only() {
    let (target, mut c) = connect().await;
    let mut other = open(&admin(&target)).await;
    c.execute("CREATE TABLE #kept (a int)", 0).await.unwrap();
    let id = c.connection_id();
    let session = one(c.as_mut(), "SELECT @@SPID").await;
    for slow in [
        "WAITFOR DELAY '00:01:00'",
        "SELECT COUNT_BIG(*) FROM sys.all_columns a CROSS JOIN sys.all_columns b CROSS JOIN sys.all_columns d",
        "SELECT a.name FROM sys.all_columns a CROSS JOIN sys.all_columns b",
    ] {
        let started = Instant::now();
        let params = params(&target);
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(700)).await;
            SqlServerDriver.cancel(&params, id).await.unwrap();
        };
        let (result, ()) = tokio::join!(c.execute(slow, usize::MAX), cancel);
        assert!(result.is_err(), "{slow}");
        assert!(started.elapsed() < Duration::from_secs(15), "{slow}");
        // The server has stopped it, not only the client.
        let running = one(
            other.as_mut(),
            &format!("SELECT COUNT(*) FROM sys.dm_exec_requests WHERE session_id = {session}"),
        )
        .await;
        assert_eq!(running, "0", "{slow}");
        assert_eq!(one(c.as_mut(), "SELECT COUNT(*) FROM #kept").await, "0");
    }
    // A late cancel stops nothing.
    SqlServerDriver.cancel(&params(&target), id).await.unwrap();
    assert_eq!(one(c.as_mut(), "SELECT 1").await, "1");

    let mut reader = open(&ConnectParams {
        read_only: true,
        ..params(&target)
    })
    .await;
    assert_eq!(one(reader.as_mut(), "SELECT 1").await, "1");
    for sql in [
        "CREATE TABLE nope (a int)",
        "SELECT 1; DELETE FROM x",
        "SELECT 1 a INTO nope",
        "EXEC ('DROP TABLE x')",
    ] {
        assert!(reader.execute(sql, 1).await.is_err(), "{sql}");
    }
}

const TYPES: &str = "CREATE TABLE every_type (\n\
    id int NOT NULL PRIMARY KEY,\n\
    c_bit bit, c_tiny tinyint, c_small smallint, c_big bigint,\n\
    c_dec decimal(38, 10), c_num numeric(5, 0), c_money money, c_smoney smallmoney,\n\
    c_real real, c_float float,\n\
    c_date date, c_time time(7), c_dt datetime, c_dt2 datetime2(7), c_sdt smalldatetime, c_dto datetimeoffset(3),\n\
    c_char char(4), c_varchar varchar(20) COLLATE Polish_CI_AS, c_vmax varchar(max), c_nchar nchar(3), c_nv nvarchar(20), c_nmax nvarchar(max),\n\
    c_text text, c_ntext ntext, c_image image,\n\
    c_bin binary(4), c_vbin varbinary(8), c_bmax varbinary(max),\n\
    c_guid uniqueidentifier, c_xml xml, c_variant sql_variant,\n\
    c_hier hierarchyid, c_geog geography, c_geom geometry)";

const VALUES: &str = "INSERT every_type VALUES (1, 1, 255, -32768, -9223372036854775808,\n\
    -1234567890123456789012345678.0123456789, 12345, -922337203685477.5808, 214748.3647,\n\
    0.1, 1.7976931348623157E308,\n\
    '0001-01-01', '23:59:59.9999999', '2026-12-31T23:59:59.997', '9999-12-31T23:59:59.9999999', '2026-12-31T10:20:00', '2026-12-31T10:20:30.123+05:30',\n\
    'ab', N'zażółć', REPLICATE(CAST('v' AS varchar(max)), 20000), N'Ł', N'日本 😀', REPLICATE(CAST(N'Ż' AS nvarchar(max)), 9000),\n\
    'old', N'stary ł', 0x00FF,\n\
    0x01, 0x0102, CAST(REPLICATE(CAST('b' AS varchar(max)), 10000) AS varbinary(max)),\n\
    '6F9619FF-8B86-D011-B42D-00C04FC964FF', N'<a b=\"1\">ą</a>', CAST(1.50 AS decimal(10, 2)),\n\
    '/1/2.5/', geography::Point(52.2297, 21.0122, 4326), geometry::STGeomFromText('POLYGON ((0 0, 3 0, 3 3, 0 0))', 7));\n\
    INSERT every_type (id) VALUES (2);\n\
    INSERT every_type (id, c_variant) VALUES (3, N'tekst');\
    INSERT every_type (id, c_variant) VALUES (4, CAST('2026-12-31T01:02:03' AS datetime));\
    INSERT every_type (id, c_variant) VALUES (5, 0xFF);\
    INSERT every_type (id, c_variant) VALUES (6, CAST(1.5 AS float));\
    INSERT every_type (id, c_variant) VALUES (7, CAST(1.25 AS money));\
    INSERT every_type (id, c_variant) VALUES (8, NEWID());\
    INSERT every_type (id, c_variant) VALUES (9, CAST('a' AS char(3)));\
    INSERT every_type (id, c_variant) VALUES (10, CAST('2026-01-02T03:04:05.123+01:00' AS datetimeoffset(3)));";

#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn every_type_is_shown_and_written_again() {
    let target = target();
    let mut c = open(&admin(&target)).await;
    let c = c.as_mut();
    fresh(c, "sondasql_types_a").await;
    fresh(c, "sondasql_types_b").await;
    c.use_database("sondasql_types_a").await.unwrap();
    run_script(c, &format!("{TYPES}\nGO\n{VALUES}")).await;
    let newest = one(
        c,
        "SELECT CAST(SERVERPROPERTY('ProductMajorVersion') AS int)",
    )
    .await
    .parse::<u32>()
    .unwrap()
        >= 17;
    if newest {
        run_script(
            c,
            "ALTER TABLE every_type ADD c_json json, c_vector vector(3)\nGO\n\
             UPDATE every_type SET c_json = N'{\"a\": [1, null, \"ż\"]}', c_vector = '[1.5, -2, 0.25]' WHERE id = 1",
        )
        .await;
    }
    let ns = "sondasql_types_a.dbo";
    let query = PageQuery {
        key: vec!["id".into()],
        ..page_of(ns, "every_type")
    };
    let shown = page(c, &query).await.rows;
    let cell = |name: &str| {
        let k = shown.columns.iter().position(|c| c.name == name).unwrap();
        shown.rows[0][k].to_text()
    };
    for (name, expected) in [
        ("c_bit", "1"),
        ("c_tiny", "255"),
        ("c_big", "-9223372036854775808"),
        ("c_dec", "-1234567890123456789012345678.0123456789"),
        ("c_num", "12345"),
        ("c_money", "-922337203685477.5808"),
        ("c_smoney", "214748.3647"),
        ("c_real", "0.1"),
        ("c_date", "0001-01-01"),
        ("c_time", "23:59:59.9999999"),
        ("c_dt", "2026-12-31 23:59:59.997"),
        ("c_dt2", "9999-12-31 23:59:59.9999999"),
        ("c_dto", "2026-12-31 10:20:30.123 +05:30"),
        ("c_char", "ab  "),
        ("c_varchar", "zażółć"),
        ("c_nv", "日本 😀"),
        ("c_ntext", "stary ł"),
        ("c_image", "0x00FF"),
        ("c_bin", "0x01000000"),
        ("c_guid", "6F9619FF-8B86-D011-B42D-00C04FC964FF"),
        ("c_xml", "<a b=\"1\">ą</a>"),
        ("c_variant", "1.50"),
        ("c_hier", "/1/2.5/"),
        ("c_geog", "POINT (21.0122 52.2297)"),
        ("c_geom", "POLYGON ((0 0, 3 0, 3 3, 0 0))"),
    ] {
        assert_eq!(cell(name), expected, "{name}");
    }
    assert_eq!(cell("c_vmax").len(), 20000);
    assert_eq!(cell("c_nmax").chars().count(), 9000);
    if newest {
        assert!(cell("c_json").contains('ż'), "{}", cell("c_json"));
        assert_eq!(
            cell("c_vector").replace(' ', ""),
            "[1.5000000e+000,-2.0000000e+000,2.5000000e-001]"
        );
    }
    assert!(shown.rows[1][1..].iter().all(Value::is_null));

    let script = dumped(c, ns, DumpOptions::default()).await;
    load(c, "sondasql_types_b", &script).await;
    let again = dumped(c, "sondasql_types_b.dbo", DumpOptions::default()).await;
    same_script(&script, &again);
    // The values of a variant have their types, and shapes their system.
    let facts = "SELECT id, CAST(SQL_VARIANT_PROPERTY(c_variant, 'BaseType') AS nvarchar(50)), \
                 CAST(SQL_VARIANT_PROPERTY(c_variant, 'Scale') AS int), c_geog.STSrid, c_geom.STSrid, \
                 CHECKSUM(c_real, c_float, c_dec) FROM every_type ORDER BY id";
    c.use_database("sondasql_types_b").await.unwrap();
    let there = rows(c, facts).await;
    c.use_database("sondasql_types_a").await.unwrap();
    assert_eq!(rows(c, facts).await, there);
    drop_database(c, "sondasql_types_a").await;
    drop_database(c, "sondasql_types_b").await;
}

const HARD: &str = include_str!("hard.sql");

/// The structure is written, run in an empty database, and read again.
#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn hard_databases_round_trip() {
    let target = target();
    let mut c = open(&admin(&target)).await;
    let c = c.as_mut();
    fresh(c, "sondasql_hard_a").await;
    fresh(c, "sondasql_hard_b").await;
    c.use_database("sondasql_hard_a").await.unwrap();
    run_script(c, HARD).await;
    let mut scripts = Vec::new();
    for schema in ["dbo", "sal]es"] {
        let ns = namespace::join("sondasql_hard_a", schema);
        scripts.push(dumped(c, &ns, DumpOptions::default()).await);
    }
    // Twice: the second time everything is there already.
    for round in 0..2 {
        for script in &scripts {
            load(c, "sondasql_hard_b", script).await;
        }
        for (schema, script) in ["dbo", "sal]es"].iter().zip(&scripts) {
            let ns = namespace::join("sondasql_hard_b", schema);
            let again = dumped(c, &ns, DumpOptions::default()).await;
            println!("round {round}, schema {schema}");
            same_script(script, &again);
        }
    }
    // What the catalogs say, without going through the texts of the driver.
    for facts in [
        "SELECT OBJECT_SCHEMA_NAME(object_id) s, OBJECT_NAME(object_id) o, name, TYPE_NAME(user_type_id) t, max_length, precision, scale, is_nullable, is_identity, is_computed, is_sparse, collation_name FROM sys.columns WHERE OBJECTPROPERTY(object_id, 'IsMSShipped') = 0 ORDER BY 1, 2, column_id",
        "SELECT OBJECT_NAME(i.object_id) o, i.name, i.type, i.is_unique, i.is_primary_key, i.is_unique_constraint, i.filter_definition, i.fill_factor, c.key_ordinal, c.is_descending_key, c.is_included_column, COL_NAME(c.object_id, c.column_id) FROM sys.indexes i JOIN sys.index_columns c ON c.object_id = i.object_id AND c.index_id = i.index_id WHERE OBJECTPROPERTY(i.object_id, 'IsMSShipped') = 0 AND i.name NOT LIKE '%[_][_]%' ORDER BY 1, 2, c.index_column_id",
        "SELECT OBJECT_NAME(parent_object_id) t, name, is_disabled, is_not_trusted, delete_referential_action, update_referential_action FROM sys.foreign_keys ORDER BY 1, 2",
        "SELECT OBJECT_NAME(parent_object_id) t, CASE is_system_named WHEN 1 THEN '' ELSE name END n, definition, is_disabled FROM sys.check_constraints ORDER BY 1, 3",
        "SELECT OBJECT_NAME(parent_object_id) t, parent_column_id, CASE is_system_named WHEN 1 THEN '' ELSE name END n, definition FROM sys.default_constraints ORDER BY 1, 2",
        "SELECT name, type, OBJECT_NAME(parent_object_id) p FROM sys.objects WHERE is_ms_shipped = 0 AND type IN ('U', 'V', 'P', 'FN', 'IF', 'TF', 'TR', 'SO', 'TT') AND type <> 'TT' ORDER BY 1",
        "SELECT name, is_disabled, is_instead_of_trigger FROM sys.triggers ORDER BY 1",
        "SELECT OBJECT_NAME(object_id) o, IDENT_CURRENT(QUOTENAME(OBJECT_SCHEMA_NAME(object_id)) + '.' + QUOTENAME(OBJECT_NAME(object_id))) i FROM sys.identity_columns WHERE OBJECTPROPERTY(object_id, 'IsMSShipped') = 0 ORDER BY 1",
        "SELECT OBJECT_NAME(major_id) o, minor_id, name, CAST(value AS nvarchar(200)) v FROM sys.extended_properties WHERE class = 1 ORDER BY 1, 2",
        "SELECT name, CAST(current_value AS bigint) v, CAST(increment AS bigint) i FROM sys.sequences ORDER BY 1",
    ] {
        c.use_database("sondasql_hard_a").await.unwrap();
        let here = rows(c, facts).await;
        assert!(!here.is_empty(), "{facts}");
        c.use_database("sondasql_hard_b").await.unwrap();
        let there = rows(c, facts).await;
        for (x, y) in here.iter().zip(&there) {
            assert_eq!(x, y, "{facts}");
        }
        assert_eq!(here.len(), there.len(), "{facts}");
    }
    drop_database(c, "sondasql_hard_a").await;
    drop_database(c, "sondasql_hard_b").await;
}

/// Rows are changed as the Data tab does it: a table with a trigger, an
/// identity, a computed column, a row version and a key of two columns.
#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn rows_are_edited() {
    let (target, mut c) = connect().await;
    let c = c.as_mut();
    run_script(
        c,
        "DROP TABLE IF EXISTS edit_it, edit_log\nGO\n\
         CREATE TABLE edit_log (n int)\nGO\n\
         CREATE TABLE edit_it (part int NOT NULL, line nvarchar(10) NOT NULL, no int IDENTITY, \
         amount decimal(18, 4) NOT NULL DEFAULT 1.5, twice AS amount * 2, stamp rowversion, \
         at datetime NULL, note nvarchar(max), PRIMARY KEY (part, line))\nGO\n\
         CREATE TRIGGER edit_it_tr ON edit_it AFTER INSERT, UPDATE, DELETE AS INSERT edit_log SELECT 1\nGO\n\
         INSERT edit_it (part, line) VALUES (1, N'a''ż'), (1, N'b'), (2, N'b')",
    )
    .await;
    let ns = namespace::join(&target.database, "dbo");
    let structure = TableStructure {
        indexes: c.table_indexes(&ns, "edit_it").await.unwrap(),
        ..TableStructure::default()
    };
    assert_eq!(primary_key(&structure).unwrap(), ["part", "line"]);
    let dialect = SqlServerDriver.dialect();
    let key = || {
        vec![
            ("part".to_owned(), Value::Int(1)),
            ("line".to_owned(), Value::Text("a'ż".into())),
        ]
    };
    let edits = [
        RowEdit::Update {
            key: key(),
            set: vec![
                ("amount".into(), Value::Text("12345678901234.5678".into())),
                (
                    "at".into(),
                    dialect.typed_value("DATETIME", "2026-12-31 10:20".into()),
                ),
                ("note".into(), Value::Text("back\\\nslash".into())),
            ],
        },
        RowEdit::Insert {
            values: vec![
                ("part".into(), Value::Int(9)),
                ("line".into(), Value::Text("n".into())),
            ],
        },
        RowEdit::Delete {
            key: vec![
                ("part".into(), Value::Int(2)),
                ("line".into(), Value::Text("b".into())),
            ],
        },
    ];
    // Dates are read the same whatever the language is.
    c.execute("SET LANGUAGE polski", 0).await.unwrap();
    c.execute("SET DATEFORMAT dmy", 0).await.unwrap();
    for edit in &edits {
        let sql = statement(dialect, &ns, "edit_it", edit);
        c.execute("BEGIN", 0).await.unwrap();
        let outcomes = c
            .execute(&sql, 0)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
        let counts: Vec<u64> = outcomes
            .iter()
            .filter_map(|o| match o {
                QueryOutcome::Affected { rows, .. } => Some(*rows),
                _ => None,
            })
            .collect();
        assert!(counts.contains(&1), "{sql}: {outcomes:?}");
        c.execute("COMMIT", 0).await.unwrap();
        assert!(c.transaction().is_none());
    }
    let after = rows(
        c,
        "SELECT part, line, amount, CONVERT(varchar(30), at, 126), note FROM edit_it ORDER BY part, line",
    )
    .await;
    let after: Vec<Vec<String>> = after
        .iter()
        .map(|r| r.iter().map(Value::to_text).collect())
        .collect();
    assert_eq!(
        after[0],
        [
            "1",
            "a'ż",
            "12345678901234.5678",
            "2026-12-31T10:20:00",
            "back\\\nslash"
        ]
    );
    assert_eq!(after.len(), 3);
    assert_eq!(after[2][0], "9");
    let check = dialect.locking_select("[amount]", "[dbo].[edit_it]", "[part] = 9");
    assert_eq!(one(c, &check).await, "1.5000");
    run_script(c, "DROP TABLE edit_it, edit_log").await;
}

/// Databases that cannot be opened are listed, and say why.
#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn closed_databases_do_not_break_the_tree() {
    let target = target();
    let mut a = open(&admin(&target)).await;
    fresh(a.as_mut(), "sondasql_offline").await;
    fresh(a.as_mut(), "sondasql_private").await;
    run_script(
        a.as_mut(),
        "USE master\nGO\nALTER DATABASE sondasql_offline SET OFFLINE WITH ROLLBACK IMMEDIATE",
    )
    .await;
    let mut c = open(&params(&target)).await;
    let all = c.list_databases().await.unwrap();
    for (name, why) in [
        ("sondasql_offline", "OFFLINE"),
        ("sondasql_private", "no access"),
    ] {
        assert!(all.iter().any(|d| d == name), "{all:?}");
        let error = c.list_schemas(name).await.unwrap_err();
        assert!(matches!(error, Error::Other(_)), "{error:?}");
        assert!(error.to_string().contains(why), "{error}");
    }
    assert!(!c.list_schemas(&target.database).await.unwrap().is_empty());
    drop_database(a.as_mut(), "sondasql_offline").await;
    drop_database(a.as_mut(), "sondasql_private").await;
}

#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn encryption() {
    let target = target();
    // Off encrypts the login only.
    for (mode, encrypted) in [(TlsMode::Disabled, "FALSE"), (TlsMode::Unverified, "TRUE")] {
        let mut c = open(&ConnectParams {
            tls: mode,
            ..admin(&target)
        })
        .await;
        let option = one(
            c.as_mut(),
            "SELECT encrypt_option FROM sys.dm_exec_connections WHERE session_id = @@SPID",
        )
        .await;
        assert_eq!(option, encrypted);
    }
    // The certificate is not one anybody signed.
    for mode in [TlsMode::Verified, TlsMode::Strict] {
        let error = SqlServerDriver
            .connect(&ConnectParams {
                tls: mode,
                ..params(&target)
            })
            .await
            .err()
            .expect("the certificate is not trusted");
        println!("{mode:?}: {error}");
        assert!(!error.to_string().contains("timed out"), "{error}");
    }
    let error = SqlServerDriver
        .connect(&ConnectParams {
            password: "wrong".into(),
            ..params(&target)
        })
        .await
        .err()
        .expect("the password is wrong");
    assert!(error.to_string().contains(&target.user), "{error}");
}

/// Statements of many packets arrive whole.
#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn long_statements() {
    let (target, _) = connect().await;
    for tls in [TlsMode::Disabled, TlsMode::Unverified] {
        for size in [10, 4_000, 4_084, 5_000, 30_000, 120_000, 1_200_000] {
            let mut c = open(&ConnectParams {
                tls,
                ..params(&target)
            })
            .await;
            let text = "ż".repeat(size);
            let length = c
                .execute(&format!("SELECT DATALENGTH(N'{text}') / 2"), 1)
                .await
                .unwrap_or_else(|e| panic!("{tls:?} {size}: {e}"));
            let QueryOutcome::Rows { rows, .. } = &length[0] else {
                panic!("{length:?}")
            };
            assert_eq!(rows.rows[0][0].to_text(), size.to_string());
        }
    }
}

/// An empty schema in the database of the user, with what `script` makes.
async fn schema(c: &mut dyn Connection, name: &str, script: &str) {
    drop_schema(c, name).await;
    run_script(c, &format!("CREATE SCHEMA [{name}]\nGO\n{script}")).await;
}

async fn drop_schema(c: &mut dyn Connection, name: &str) {
    run_script(
        c,
        &format!(
            "DECLARE @sql nvarchar(max) = N'';\n\
             SELECT @sql += N'ALTER TABLE ' + QUOTENAME(OBJECT_SCHEMA_NAME(parent_object_id)) + N'.' + QUOTENAME(OBJECT_NAME(parent_object_id)) \
             + N' DROP CONSTRAINT ' + QUOTENAME(name) + N';' FROM sys.foreign_keys WHERE schema_id = SCHEMA_ID(N'{name}');\n\
             SELECT @sql += N'DROP ' + CASE type WHEN 'U' THEN N'TABLE ' WHEN 'V' THEN N'VIEW ' WHEN 'P' THEN N'PROCEDURE ' WHEN 'SO' THEN N'SEQUENCE ' ELSE N'FUNCTION ' END \
             + QUOTENAME(SCHEMA_NAME(schema_id)) + N'.' + QUOTENAME(name) + N';' FROM sys.objects \
             WHERE schema_id = SCHEMA_ID(N'{name}') AND type IN ('U', 'V', 'P', 'FN', 'IF', 'TF', 'SO') ORDER BY CASE type WHEN 'U' THEN 1 ELSE 0 END;\n\
             EXEC (@sql);\nDROP SCHEMA IF EXISTS [{name}]"
        ),
    )
    .await;
}

async fn run_all(c: &mut dyn Connection, statements: &[String]) {
    for s in statements {
        c.execute(s, 1).await.unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
}

async fn design_of(
    c: &mut dyn Connection,
    ns: &str,
    table: &str,
) -> sondasql_core::design::TableDesign {
    let create = c
        .create_statement(ns, table, ObjectKind::Table)
        .await
        .unwrap();
    SqlServerDriver
        .dialect()
        .parse_table(&create)
        .unwrap_or_else(|| panic!("{create}"))
}

const SHOP: &str = "CREATE TABLE design_it.customers (id int IDENTITY PRIMARY KEY, name nvarchar(60) NOT NULL, born date)\nGO\n\
    CREATE TABLE design_it.orders (id int IDENTITY(1,1) CONSTRAINT pk_orders PRIMARY KEY, customer int NOT NULL, \
    total decimal(10,2) NOT NULL CONSTRAINT df_total DEFAULT 0, note nvarchar(100) NULL DEFAULT N'x', old int NULL, \
    made datetime2(0) NOT NULL DEFAULT SYSDATETIME(), twice AS id * 2, \
    CONSTRAINT fk_orders FOREIGN KEY (customer) REFERENCES design_it.customers (id) ON DELETE CASCADE, \
    CONSTRAINT ck_total CHECK (total >= 0))\nGO\n\
    CREATE INDEX ix_note ON design_it.orders (note, total DESC) INCLUDE (old) WHERE note IS NOT NULL\nGO\n\
    INSERT design_it.customers (name, born) VALUES (N'Ala', '1990-01-01'), (N'Neil', NULL), (N'O_lga%', NULL)\n\
    INSERT design_it.orders (customer, total) VALUES (1, 5), (2, 7.5)\nGO\n\
    EXEC sp_addextendedproperty N'MS_Description', N'All orders', N'SCHEMA', N'design_it', N'TABLE', N'orders'";

#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn the_designer() {
    use sondasql_core::design::{ColumnDesign, DefaultValue, IndexColumn, IndexDesign, IndexKind};
    let (target, mut c) = connect().await;
    let c = c.as_mut();
    schema(c, "design_it", SHOP).await;
    let ns = namespace::join(&target.database, "design_it");
    let dialect = SqlServerDriver.dialect();
    let original = design_of(c, &ns, "orders").await;
    assert_eq!(original.options.comment, "All orders");
    assert!(original.columns[0].auto_increment);
    assert!(dialect
        .table_statements(&ns, Some(&original), &original)
        .is_empty());
    assert!(dialect.table_problems(&original, &original).is_empty());

    let mut design = original.clone();
    design.columns[3].name = "remark".into();
    design.columns[3].length = "max".into();
    design.columns[2].length = "12,4".into();
    design.columns[2].default = DefaultValue::Expression("1".into());
    design.columns[1].comment = "Who it's for".into();
    design.columns.remove(4);
    design.columns.push(ColumnDesign {
        name: "code".into(),
        data_type: "varchar".into(),
        length: "10".into(),
        default: DefaultValue::Text("x".into()),
        ..ColumnDesign::default()
    });
    design.indexes.retain(|i| i.name != "ix_note");
    design.indexes.push(IndexDesign {
        kind: IndexKind::Unique,
        name: "ux_code".into(),
        columns: vec![
            IndexColumn {
                name: "code".into(),
                ..IndexColumn::default()
            },
            IndexColumn {
                name: "id".into(),
                descending: true,
                ..IndexColumn::default()
            },
        ],
        ..IndexDesign::default()
    });
    design.foreign_keys[0].on_delete = "NO ACTION".into();
    design.options.comment = "Changed".into();
    design.name = "orders new".into();
    let problems = dialect.table_problems(&original, &design);
    assert!(problems.is_empty(), "{problems:?}");
    run_all(c, &dialect.table_statements(&ns, Some(&original), &design)).await;
    let after = design_of(c, &ns, "orders new").await;
    let names: Vec<_> = after.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        ["id", "customer", "total", "remark", "made", "twice", "code"]
    );
    assert_eq!(after.columns[2].length, "12,4");
    assert_eq!(after.columns[1].comment, "Who it's for");
    assert_eq!(after.options.comment, "Changed");
    assert!(after
        .indexes
        .iter()
        .any(|i| i.name == "ux_code" && i.kind == IndexKind::Unique));
    assert!(!after.indexes.iter().any(|i| i.name == "ix_note"));
    assert_eq!(
        rows(c, "SELECT * FROM design_it.[orders new]").await.len(),
        2
    );

    // New and renamed columns with what uses them, in a table that keeps its
    // name: the server looks for the columns of that before it runs anything.
    let before = design_of(c, &ns, "customers").await;
    let mut more = before.clone();
    more.columns[1].name = "full name".into();
    more.columns[1].default = DefaultValue::Text("it's".into());
    for (name, data_type, extra) in [
        ("score", "int", ""),
        ("double", "", "AS ([score]*(2))"),
        ("boss", "int", ""),
    ] {
        more.columns.push(ColumnDesign {
            name: name.into(),
            data_type: data_type.into(),
            extra: extra.into(),
            comment: "about it".into(),
            nullable: true,
            ..ColumnDesign::default()
        });
    }
    more.other_definitions =
        vec!["CONSTRAINT [ck_score] CHECK ([score]>(0) AND [full name]<>N'''')".into()];
    for (name, column, extra) in [
        (
            "ix_score",
            "score",
            "INCLUDE ([full name]) WHERE ([score] IS NOT NULL)",
        ),
        ("ix_name", "full name", ""),
    ] {
        more.indexes.push(IndexDesign {
            name: name.into(),
            extra: extra.into(),
            columns: vec![IndexColumn {
                name: column.into(),
                ..IndexColumn::default()
            }],
            ..IndexDesign::default()
        });
    }
    more.foreign_keys
        .push(sondasql_core::design::ForeignKeyDesign {
            name: "fk_boss".into(),
            columns: vec!["boss".into()],
            ref_table: "customers".into(),
            ref_columns: vec!["id".into()],
            ..Default::default()
        });
    run_all(c, &dialect.table_statements(&ns, Some(&before), &more)).await;
    let now = design_of(c, &ns, "customers").await;
    assert_eq!(now.columns.len(), before.columns.len() + 3);
    assert_eq!(now.indexes.len(), before.indexes.len() + 2);
    assert_eq!(now.foreign_keys.len(), 1);
    assert_eq!(now.columns[1].default, DefaultValue::Text("it's".into()));
    // And back again.
    let mut back = sondasql_core::design::aligned(&before, &now);
    back.columns[1].original = Some("full name".into());
    run_all(c, &dialect.table_statements(&ns, Some(&now), &back)).await;
    assert_eq!(design_of(c, &ns, "customers").await.columns.len(), 3);

    // A change that fails half way leaves nothing of itself behind.
    let mut wrong = after.clone();
    wrong.columns[3].name = "again".into();
    wrong.columns[1].data_type = "uniqueidentifier".into();
    let statements = dialect.table_statements(&ns, Some(&after), &wrong);
    assert_eq!(statements.len(), 1, "{statements:#?}");
    assert!(c.execute(&statements[0], 1).await.is_err());
    assert!(c.transaction().is_none());
    assert_eq!(design_of(c, &ns, "orders new").await, after);

    // A new table from the design of an old one; then it is compared.
    schema(c, "design_copy", "").await;
    let other = namespace::join(&target.database, "design_copy");
    let customers = design_of(c, &ns, "customers").await;
    run_all(c, &dialect.table_statements(&other, None, &customers)).await;
    let mut copy = after.clone();
    for key in &mut copy.foreign_keys {
        key.ref_database.clear();
        key.name.clear();
    }
    run_all(c, &dialect.table_statements(&other, None, &copy)).await;
    let copied = design_of(c, &other, "orders new").await;
    assert_eq!(copied.columns.len(), after.columns.len());
    run_script(
        c,
        "ALTER TABLE design_copy.[orders new] DROP COLUMN twice; \
         ALTER TABLE design_copy.[orders new] ADD extra int",
    )
    .await;
    let changed = design_of(c, &other, "orders new").await;
    let aligned = sondasql_core::design::aligned(&after, &changed);
    run_all(
        c,
        &dialect.table_statements(&other, Some(&changed), &aligned),
    )
    .await;
    let done = design_of(c, &other, "orders new").await;
    let again = sondasql_core::design::aligned(&after, &done);
    assert_eq!(
        dialect.table_statements(&other, Some(&done), &again),
        Vec::<String>::new()
    );
    drop_schema(c, "design_it").await;
    drop_schema(c, "design_copy").await;
}

#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn views_routines_and_triggers_are_edited() {
    let (target, mut c) = connect().await;
    let c = c.as_mut();
    schema(c, "design_it", SHOP).await;
    let ns = namespace::join(&target.database, "design_it");
    let dialect = SqlServerDriver.dialect();
    for (kind, name) in [
        (ObjectKind::View, "v]iew"),
        (ObjectKind::Procedure, "proc"),
        (ObjectKind::Function, "func"),
        (ObjectKind::Trigger, "trig"),
    ] {
        let mut design = dialect.new_object(kind, "orders");
        design.name = name.into();
        let made = dialect.object_statements(&ns, None, &design);
        run_all(c, &made.statements).await;
        let create = c.create_statement(&ns, name, kind).await.unwrap();
        let read = dialect
            .parse_object(kind, &create)
            .unwrap_or_else(|| panic!("{create}"));
        assert_eq!(read.name, name);
        assert_eq!(read.body.trim(), design.body.trim(), "{create}");
        let mut next = read.clone();
        next.body = match kind {
            ObjectKind::View => "SELECT 2 AS b".into(),
            _ => next.body.replace("BEGIN", "BEGIN\n  -- changed"),
        };
        next.name = format!("{name} 2");
        let change = dialect.object_statements(&ns, Some(&read), &next);
        if let Some(check) = &change.check {
            run_all(c, check.prepare.as_slice()).await;
            c.execute(&check.make, 1).await.unwrap();
            c.execute(&check.clean, 1).await.unwrap();
        }
        run_all(c, &change.statements).await;
        let create = c.create_statement(&ns, &next.name, kind).await.unwrap();
        let read = dialect.parse_object(kind, &create).unwrap();
        assert_eq!(read.body.trim(), next.body.trim());
        assert!(c.create_statement(&ns, name, kind).await.is_err());
        // What does not compile leaves the old one.
        let mut wrong = read.clone();
        wrong.body = "BEGIN SELECT FROM".into();
        let change = dialect.object_statements(&ns, Some(&read), &wrong);
        let mut failed = false;
        for s in &change.statements {
            if c.execute(s, 1).await.is_err() {
                failed = true;
                break;
            }
        }
        assert!(failed);
        let create = c.create_statement(&ns, &next.name, kind).await.unwrap();
        assert_eq!(dialect.parse_object(kind, &create).unwrap(), read);
    }
    drop_schema(c, "design_it").await;
}

#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn operations_and_tools() {
    use sondasql_core::explain::plan_of;
    use sondasql_core::maintenance::Maintenance;
    use sondasql_core::search::{plan, SearchColumn, SearchColumns, SearchMatch, SearchOptions};
    use sondasql_core::sql::templates::{query, Operation, QueryKind};

    let (target, mut c) = connect().await;
    let c = c.as_mut();
    schema(c, "design_it", SHOP).await;
    let ns = namespace::join(&target.database, "design_it");
    let dialect = SqlServerDriver.dialect();

    for kind in dialect.maintenance_kinds() {
        for option in
            std::iter::once(None).chain(dialect.maintenance_options(*kind).iter().map(Some))
        {
            let task = Maintenance {
                kind: *kind,
                option: option.map(|o| (*o).to_owned()),
            };
            let statements =
                dialect.maintenance(&ns, &["orders".into(), "customers".into()], &task);
            run_all(c, &statements).await;
        }
    }
    assert!(!dialect.maintenance_kinds().is_empty());

    let columns: Vec<SearchColumn> = rows(c, &dialect.search_columns(&ns).unwrap())
        .await
        .into_iter()
        .map(|r| SearchColumn {
            table: r[0].to_text(),
            column: r[1].to_text(),
            data_type: r[2].to_text(),
        })
        .collect();
    for (matching, text, found) in [
        (SearchMatch::Contains, "NEIL", 1),
        (SearchMatch::Contains, "_lga%", 1),
        (SearchMatch::StartsWith, "a", 1),
        (SearchMatch::Exact, "Ala", 1),
        (SearchMatch::Contains, "1990", 1),
        (SearchMatch::Contains, "'", 0),
    ] {
        let options = SearchOptions {
            text: text.into(),
            matching,
            columns: SearchColumns::All,
        };
        let mut total = 0;
        for search in plan(dialect, &ns, &columns, &options) {
            let count: i64 = one(c, &search.statement).await.parse().unwrap();
            if search.table == "customers" {
                total += count;
            }
            let filtered = PageQuery {
                filter: Some(search.condition),
                ..page_of(&ns, &search.table)
            };
            assert_eq!(page(c, &filtered).await.rows.rows.len() as i64, count);
        }
        assert_eq!(total, found, "{matching:?} {text}");
    }

    // The plan of a query, which does not run.
    let explain = format!(
        "{} DELETE design_it.customers WHERE name = N'a'",
        dialect.explain()
    );
    let outcomes = c.execute(&explain, 100).await.unwrap();
    let Some(QueryOutcome::Rows { rows: plan, .. }) = outcomes.first() else {
        panic!("{outcomes:?}")
    };
    let plan = plan_of(plan).expect("a plan");
    println!("{plan:#?}");
    assert!(plan.children[0].cost.is_some());
    assert_eq!(
        one(c, "SELECT COUNT(*) FROM design_it.customers").await,
        "3"
    );

    let list = c.table_columns(&ns, "orders").await.unwrap();
    for kind in [
        QueryKind::Select,
        QueryKind::Insert,
        QueryKind::Update,
        QueryKind::Delete,
    ] {
        let sql = query(
            dialect,
            Some(&ns),
            "orders",
            &list,
            Some(&["id".into()]),
            kind,
        );
        c.execute(&format!("SET NOEXEC ON;\n{sql}"), 1)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
        c.execute("SET NOEXEC OFF", 1).await.unwrap();
    }

    let create = c
        .create_statement(&ns, "orders", ObjectKind::Table)
        .await
        .unwrap();
    for data in [true, false] {
        let copy = Operation::CopyTable {
            database: ns.clone(),
            table: "orders".into(),
            name: format!("copy {data}"),
            data,
            columns: list
                .iter()
                .filter(|c| !c.is_generated())
                .map(|c| c.name.clone())
                .collect(),
            create: create.clone(),
        };
        run_all(c, &copy.statements(dialect)).await;
        let count = one(c, &format!("SELECT COUNT(*) FROM design_it.[copy {data}]")).await;
        assert_eq!(count, if data { "2" } else { "0" });
    }
    let copied = design_of(c, &ns, "copy true").await;
    assert_eq!(copied.columns.len(), 7);
    assert!(copied
        .indexes
        .iter()
        .any(|i| i.kind == sondasql_core::design::IndexKind::Primary));
    for operation in [
        Operation::RenameTable {
            database: ns.clone(),
            table: "copy true".into(),
            name: "re]named".into(),
        },
        Operation::EmptyTable {
            database: ns.clone(),
            table: "re]named".into(),
        },
        // A foreign key points at it, so it cannot be truncated.
        Operation::EmptyTable {
            database: ns.clone(),
            table: "orders".into(),
        },
        Operation::DropTable {
            database: ns.clone(),
            table: "re]named".into(),
        },
    ] {
        run_all(c, &operation.statements(dialect)).await;
    }
    run_script(c, "INSERT design_it.orders (customer) VALUES (1)").await;
    assert_eq!(one(c, "SELECT id FROM design_it.orders").await, "1");

    let mut a = open(&admin(&target)).await;
    let a = a.as_mut();
    drop_database(a, "sondasql_op").await;
    for operation in [
        Operation::CreateDatabase {
            database: "sondasql_op".into(),
        },
        Operation::DropDatabase {
            database: "sondasql_op".into(),
        },
    ] {
        run_all(a, &operation.statements(dialect)).await;
    }
    assert!(!rows(a, dialect.process_list().unwrap()).await.is_empty());
    let victim = open(&params(&target)).await;
    let id: u64 = {
        let list = rows(a, dialect.process_list().unwrap()).await;
        println!("{:?}", list[0]);
        list.iter()
            .filter(|r| r.iter().any(|v| v.to_text() == target.user))
            .filter_map(|r| r[0].to_text().parse().ok())
            .max()
            .unwrap()
    };
    a.execute(&dialect.kill(id, false).unwrap(), 1)
        .await
        .unwrap();
    drop(victim);
    let (variables, status) = dialect.server_variables().unwrap();
    assert!(rows(a, variables).await.len() > 50);
    assert!(rows(a, status).await.len() > 5);
    let mut c = open(&params(&target)).await;
    drop_schema(c.as_mut(), "design_it").await;
}

#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn logins_and_their_permissions() {
    use sondasql_core::users::{statements, Account, Grant, GrantScope, UserDesign};
    let target = target();
    let mut a = open(&admin(&target)).await;
    let a = a.as_mut();
    a.use_database(&target.database).await.unwrap();
    for name in ["sondasql ]login", "sondasql_login2"] {
        let quoted = name.replace(']', "]]");
        run_script(
            a,
            &format!(
                "IF USER_ID(N'{name}') IS NOT NULL DROP USER [{quoted}]; \
                 IF SUSER_ID(N'{name}') IS NOT NULL DROP LOGIN [{quoted}]"
            ),
        )
        .await;
    }
    schema(a, "users_it", "CREATE TABLE users_it.t (x int)").await;
    let ns = namespace::join(&target.database, "users_it");
    let users = SqlServerDriver.dialect().users().unwrap();
    let account = Account {
        user: "sondasql ]login".into(),
        host: String::new(),
    };
    let grant = |scope: GrantScope, privileges: &[&str], grant_option| Grant {
        scope,
        privileges: privileges.iter().map(|p| (*p).to_owned()).collect(),
        grant_option,
        kept: Vec::new(),
    };
    let of_database = GrantScope::Database {
        database: target.database.clone(),
    };
    let of_schema = GrantScope::Database {
        database: ns.clone(),
    };
    let of_table = GrantScope::Table {
        database: ns.clone(),
        table: "t".into(),
    };
    let design = UserDesign {
        user: account.user.clone(),
        password: Some("it's Pa55!".into()),
        grants: vec![
            grant(
                GrantScope::Global,
                &["DBCREATOR", "VIEW SERVER STATE"],
                false,
            ),
            grant(
                of_database.clone(),
                &["DB_DATAREADER", "CREATE TABLE"],
                false,
            ),
            grant(of_schema.clone(), &["INSERT"], true),
            grant(of_table.clone(), &["SELECT", "UPDATE"], false),
        ],
        ..UserDesign::default()
    };
    async fn read(
        a: &mut dyn Connection,
        users: &dyn sondasql_core::users::UserDialect,
        account: &Account,
    ) -> UserDesign {
        let lines: Vec<String> = rows(a, &users.show_grants(account))
            .await
            .into_iter()
            .map(|r| r[0].to_text())
            .collect();
        println!("{lines:#?}");
        users.parse_grants(account, &lines)
    }
    for s in statements(users, None, &design) {
        a.execute(&s.run, 1)
            .await
            .unwrap_or_else(|e| panic!("{}\n{e}", s.shown));
    }
    assert!(rows(a, users.list_accounts())
        .await
        .iter()
        .any(|r| r[0].to_text() == account.user));
    let found = read(a, users, &account).await;
    let find = |design: &UserDesign, scope: &GrantScope| {
        design.grants.iter().find(|g| &g.scope == scope).cloned()
    };
    let global = find(&found, &GrantScope::Global).unwrap();
    assert!(global.privileges.contains(&"DBCREATOR".to_owned()));
    assert!(global.privileges.contains(&"VIEW SERVER STATE".to_owned()));
    assert!(find(&found, &of_schema).unwrap().grant_option);
    assert_eq!(
        find(&found, &of_table).unwrap().privileges,
        ["SELECT", "UPDATE"]
    );
    let of_db = find(&found, &of_database).unwrap().privileges;
    assert!(
        of_db.contains(&"DB_DATAREADER".to_owned()) && of_db.contains(&"CREATE TABLE".to_owned())
    );
    // It logs in and may do what it was given.
    let login = ConnectParams {
        user: account.user.clone(),
        password: "it's Pa55!".into(),
        ..params(&target)
    };
    let mut c = open(&login).await;
    c.execute("INSERT users_it.t VALUES (1)", 1).await.unwrap();
    assert!(c.execute("DELETE users_it.t", 1).await.is_err());
    c.close().await.unwrap();

    let mut next = found.clone();
    next.user = "sondasql_login2".into();
    next.password = Some("An0ther one".into());
    next.grants.retain(|g| g.scope != of_table);
    for g in &mut next.grants {
        if g.scope == GrantScope::Global {
            g.privileges.retain(|p| p != "DBCREATOR");
        }
        if g.scope == of_schema {
            g.grant_option = false;
        }
    }
    for s in statements(users, Some(&found), &next) {
        a.execute(&s.run, 1)
            .await
            .unwrap_or_else(|e| panic!("{}\n{e}", s.shown));
    }
    let renamed = Account {
        user: next.user.clone(),
        host: String::new(),
    };
    let after = read(a, users, &renamed).await;
    assert!(find(&after, &of_table).is_none());
    assert!(!find(&after, &of_schema).unwrap().grant_option);
    assert!(!find(&after, &GrantScope::Global)
        .unwrap()
        .privileges
        .contains(&"DBCREATOR".to_owned()));
    open(&ConnectParams {
        user: renamed.user.clone(),
        password: "An0ther one".into(),
        ..params(&target)
    })
    .await
    .close()
    .await
    .unwrap();
    a.execute(&users.drop_user(&renamed), 1).await.unwrap();
    assert_eq!(
        one(
            a,
            "SELECT COUNT(*) FROM sys.server_principals WHERE name LIKE N'sondasql%'"
        )
        .await,
        "0"
    );
    a.use_database(&target.database).await.unwrap();
    assert_eq!(
        one(
            a,
            "SELECT COUNT(*) FROM sys.database_principals WHERE name LIKE N'sondasql%'"
        )
        .await,
        "0"
    );
    drop_schema(a, "users_it").await;
}

const FILES: &str =
    "id int IDENTITY PRIMARY KEY, name nvarchar(50), price numeric(12,4), part float, \
    born date, at datetime2(3), yes bit, data varbinary(10), uid uniqueidentifier, twice AS id * 2";

#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn files_go_out_and_in() {
    use sondasql_core::csv_import::{self, CsvFormat, CsvImport, InsertMode};
    use sondasql_core::export::{csv, CsvOptions};

    let (target, mut c) = connect().await;
    let c = c.as_mut();
    schema(
        c,
        "files_it",
        &format!(
            "CREATE TABLE files_it.a ({FILES}); CREATE TABLE files_it.b ({FILES}); CREATE TABLE files_it.x ({FILES});\n\
             SET IDENTITY_INSERT files_it.a ON; INSERT files_it.a (id, name, price, part, born, at, yes, data, uid) VALUES \
             (1, N'Zażółć \"😀\", ' + NCHAR(13) + NCHAR(10) + N'x', 12345678.1234, 0.1, '2024-02-29', '2024-02-29T13:05:09.250', 1, 0x00FF27, NEWID()), \
             (2, N'0012', -0.5, 1E300, '1999-12-31', '2024-02-29', 0, 0x, NULL), \
             (7, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL); SET IDENTITY_INSERT files_it.a OFF"
        ),
    )
    .await;
    let ns = namespace::join(&target.database, "files_it");
    let dialect = SqlServerDriver.dialect();
    let all = |t: &str| {
        format!(
            "SELECT id, name, price, part, born, at, yes, data, uid FROM files_it.{t} ORDER BY id"
        )
    };
    let outcomes = c.execute(&all("a"), 100).await.unwrap();
    let Some(QueryOutcome::Rows { rows: out, .. }) = outcomes.into_iter().next() else {
        panic!("no rows")
    };
    let text = csv(
        &out,
        &CsvOptions {
            null: r"\N".into(),
            ..CsvOptions::default()
        },
    );
    let size = text.len() as u64;
    let job = CsvImport {
        format: CsvFormat::default(),
        database: ns.clone(),
        table: "b".into(),
        columns: out.columns.iter().map(|c| Some(c.name.clone())).collect(),
        empty_as_null: false,
        null_text: r"\N".into(),
        mode: InsertMode::Insert,
        stop_on_error: true,
        create: Vec::new(),
    };
    let none = AtomicBool::new(false);
    let source = || Source::new(std::io::Cursor::new(text.clone().into_bytes()), size);
    let done = csv_import::run(c, dialect, source(), &job, &mut |_| {}, &none)
        .await
        .unwrap();
    assert_eq!(done.rows, 3);
    assert_eq!(rows(c, &all("b")).await, out.rows);
    // The counter goes on after the numbers of the file.
    run_script(c, "INSERT files_it.b (name) VALUES (N'next')").await;
    assert_eq!(one(c, "SELECT MAX(id) FROM files_it.b").await, "8");
    println!("modes with rows that are there");
    for mode in [InsertMode::Ignore, InsertMode::Replace] {
        if dialect.insert_prefix(mode).is_none() {
            continue;
        }
        let job = CsvImport {
            mode,
            ..job.clone()
        };
        csv_import::run(c, dialect, source(), &job, &mut |_| {}, &none)
            .await
            .unwrap_or_else(|e| panic!("{mode:?} {e:?}"));
        assert_eq!(one(c, "SELECT COUNT(*) FROM files_it.b").await, "4");
    }

    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("out.xlsx");
    let (bytes, _) = sondasql_core::xlsx::workbook(&out, "a").unwrap();
    std::fs::write(&file, bytes).unwrap();
    let preview = csv_import::preview(&file, None, Default::default()).unwrap();
    let plan = CsvImport {
        columns: preview.header.unwrap().into_iter().map(Some).collect(),
        format: preview.format,
        table: "x".into(),
        empty_as_null: true,
        null_text: String::new(),
        ..job.clone()
    };
    csv_import::run_sheet(c, dialect, &file, &plan, &mut |_| {}, &none)
        .await
        .unwrap_or_else(|e| panic!("{e:?}"));
    let back = rows(c, &all("x")).await;
    assert_eq!(back.len(), 3);
    assert_eq!(back[0], out.rows[0]);
    drop_schema(c, "files_it").await;
}

#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn a_file_becomes_a_table() {
    use sondasql_core::csv_import::{self, CsvFormat, CsvImport, InsertMode};
    use sondasql_core::design::{ColumnDesign, IndexColumn, IndexDesign, IndexKind, TableDesign};
    use sondasql_core::table_guess::{self, GuessOptions};

    let (target, mut c) = connect().await;
    let c = c.as_mut();
    schema(c, "file_it", "").await;
    let database = namespace::join(&target.database, "file_it");
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("people.csv");
    std::fs::write(
        &path,
        "nr,big,price,part,born,at,took,name,nothing\n\
         1,3000000000,1.25,1e10,2024-02-29,2024-02-29 10:00:00.250,10:30,Żółć 😀,\n\
         1,-1,12345,0.5,1999-12-31,1999-12-31,23:59:59.5,x,\n",
    )
    .unwrap();
    let dialect = SqlServerDriver.dialect();
    let guessed = table_guess::guess(
        &path,
        dialect,
        &GuessOptions {
            format: CsvFormat::default(),
            columns: 9,
            empty_as_null: true,
            null_text: String::new(),
        },
    )
    .unwrap();
    let id = ColumnDesign {
        name: "id".into(),
        data_type: "int".into(),
        auto_increment: true,
        ..ColumnDesign::default()
    };
    let mut design = TableDesign {
        name: "From File".into(),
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
    let none = AtomicBool::new(false);
    for fits in [true, false] {
        if !fits {
            run_script(c, "DROP TABLE file_it.[From File]").await;
            design.columns[2].data_type = "smallint".into();
        }
        let plan = CsvImport {
            format: CsvFormat::default(),
            database: database.clone(),
            table: "From File".into(),
            columns: guessed
                .columns
                .iter()
                .map(|c| Some(c.name.clone()))
                .collect(),
            empty_as_null: true,
            null_text: String::new(),
            mode: InsertMode::Insert,
            stop_on_error: true,
            create: dialect.table_statements(&database, None, &design),
        };
        let source = Source::open(&path).unwrap();
        let load = csv_import::run_file(c, dialect, &path, source, &plan, &mut |_| {}, &none).await;
        assert_eq!(load.is_ok(), fits, "{load:?}\n{:?}", plan.create);
        let there = one(
            c,
            "SELECT COUNT(*) FROM sys.tables WHERE schema_id = SCHEMA_ID('file_it')",
        );
        assert_eq!(there.await, if fits { "1" } else { "0" });
        if fits {
            let found = rows(c, "SELECT * FROM file_it.[From File] ORDER BY id").await;
            println!("{:?}\n{found:?}", plan.create);
            assert_eq!(found[0][8], Value::Text("Żółć 😀".into()));
            assert_eq!(found[1][0], Value::Int(2));
        }
    }
    drop_schema(c, "file_it").await;
}

#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn rows_are_compared() {
    use sondasql_core::data_compare::{self, CompareJob};

    let (target, mut from) = connect().await;
    let mut to = open(&params(&target)).await;
    let table = "(id int IDENTITY, code nvarchar(20) COLLATE Latin1_General_BIN2, price decimal(12,4), part float, small real, born date, \
        at datetime2, seen datetimeoffset, yes bit, uid uniqueidentifier, doc xml, data varbinary(10), old text, \
        twice AS id * 2, stamp rowversion, PRIMARY KEY (id, code))";
    let row = |id: i32, code: &str, price: &str| {
        format!(
            "({id}, N'{code}', {price}, 0.1, 0.3, '2024-02-29', '2024-02-29T13:05:09.25', '2024-07-01T10:00:00+02:00', 1, \
             '00000000-0000-0000-0000-00000000000{id}', N'<a>it''s</a>', 0x00FF27, 'old')"
        )
    };
    let insert = |s: &str, rows: &[String]| {
        format!(
            "SET IDENTITY_INSERT {s}.things ON; INSERT {s}.things (id, code, price, part, small, born, at, seen, yes, uid, doc, data, old) \
             VALUES {}; SET IDENTITY_INSERT {s}.things OFF",
            rows.join(", ")
        )
    };
    let c = from.as_mut();
    let a = [
        row(1, "same", "1.5"),
        row(2, "it''s", "2"),
        row(3, "Case", "3"),
        row(9, "new", "-0.0001"),
    ];
    let b = [
        row(1, "same", "1.50"),
        row(2, "it''s", "2.5"),
        row(3, "case", "3"),
    ];
    for (s, rows) in [("rows_a", &a[..]), ("rows_b", &b[..])] {
        schema(
            c,
            s,
            &format!("CREATE TABLE {s}.things {table}\nGO\n{}", insert(s, rows)),
        )
        .await;
    }
    let job = CompareJob {
        database: namespace::join(&target.database, "rows_a"),
        table: "things".into(),
        to_database: namespace::join(&target.database, "rows_b"),
        to_table: "things".into(),
        key: Vec::new(),
        ignore: Vec::new(),
        delete_extra: true,
    };
    let dialect = SqlServerDriver.dialect();
    let none = AtomicBool::new(false);
    let result = data_compare::run(
        from.as_mut(),
        to.as_mut(),
        dialect,
        &job,
        None,
        &mut |_| {},
        &none,
    )
    .await
    .unwrap();
    assert_eq!(
        (result.added, result.changed, result.removed, result.same),
        (2, 1, 1, 1),
        "{:?}\n{}",
        result.rows,
        result.script
    );
    println!("{}", result.script);
    run_script(to.as_mut(), &result.script).await;
    let result = data_compare::run(
        from.as_mut(),
        to.as_mut(),
        dialect,
        &job,
        None,
        &mut |_| {},
        &none,
    )
    .await
    .unwrap();
    assert_eq!(
        (result.same, result.statements),
        (4, 0),
        "{:?}",
        result.rows
    );
    run_script(to.as_mut(), "INSERT rows_b.things (code) VALUES ('next')").await;
    assert_eq!(
        one(to.as_mut(), "SELECT MAX(id) FROM rows_b.things").await,
        "10"
    );

    // Rows told apart by another column than the identity.
    let c = from.as_mut();
    run_script(
        c,
        "CREATE TABLE rows_a.people (id int IDENTITY, email varchar(20) NOT NULL UNIQUE, name text); \
         CREATE TABLE rows_b.people (id int IDENTITY PRIMARY KEY, email varchar(20) NOT NULL UNIQUE, name text)\nGO\n\
         INSERT rows_a.people VALUES ('a', 'Ada'), ('b', 'Bob'), ('c', 'Cyd'); \
         INSERT rows_b.people VALUES ('z', 'Zoe'), ('b', 'Rob'), ('a', 'Ada')",
    )
    .await;
    let job = CompareJob {
        table: "people".into(),
        to_table: "people".into(),
        ..job
    };
    for counts in [(1, 1, 1, 1), (0, 0, 0, 3)] {
        let result = data_compare::run(
            from.as_mut(),
            to.as_mut(),
            dialect,
            &job,
            None,
            &mut |_| {},
            &none,
        )
        .await
        .unwrap();
        assert_eq!(
            (result.added, result.changed, result.removed, result.same),
            counts,
            "{}",
            result.script
        );
        assert_eq!(result.key, ["email"]);
        run_script(to.as_mut(), &result.script).await;
    }
    drop_schema(to.as_mut(), "rows_a").await;
    drop_schema(to.as_mut(), "rows_b").await;
}

#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn tables_are_copied() {
    use sondasql_core::copy::{self, CopyJob};
    use sondasql_core::dump::DumpContent;

    let (target, mut c) = connect().await;
    let c = c.as_mut();
    schema(c, "copy_b", "").await;
    schema(
        c,
        "copy_a",
        "CREATE TABLE copy_a.zz_parent (id int IDENTITY PRIMARY KEY, big varbinary(max))\nGO\n\
         CREATE TABLE copy_a.child (id int IDENTITY PRIMARY KEY, p int REFERENCES copy_a.zz_parent (id), note nvarchar(50), at datetime2 DEFAULT SYSDATETIME())\nGO\n\
         CREATE TRIGGER copy_a.tr ON copy_a.child AFTER UPDATE AS SET NOCOUNT ON\nGO\n\
         INSERT copy_a.zz_parent SELECT TOP 60 CAST(REPLICATE(CAST('x' AS varchar(max)), 200000) AS varbinary(max)) FROM sys.all_columns\nGO\n\
         INSERT copy_a.child (p, note) VALUES (1, N'Zażółć '' 😀'), (NULL, NULL)",
    )
    .await;
    let ns = |name: &str| namespace::join(&target.database, name);
    for replace in [false, true] {
        let done = copy::run(
            open(&params(&target)).await,
            open(&ConnectParams {
                host: "localhost".into(),
                ..params(&target)
            })
            .await,
            SqlServerDriver.dialect(),
            CopyJob {
                database: ns("copy_a"),
                to_database: ns("copy_b"),
                content: DumpContent::StructureAndData,
                objects: Vec::new(),
                routines: true,
                replace,
                collations: Default::default(),
            },
            |_| {},
            Default::default(),
        )
        .await
        .unwrap_or_else(|e| panic!("{e:?}"));
        assert!(done.issues.is_empty(), "{:?}", done.issues);
        assert_eq!((done.objects, done.rows), (3, 62));
    }
    let state = |s: &str| {
        format!(
            "SELECT (SELECT CHECKSUM_AGG(CHECKSUM(id, CAST(big AS varbinary(8000)))) FROM {s}.zz_parent), \
             (SELECT CHECKSUM_AGG(CHECKSUM(id, p, note, at)) FROM {s}.child), IDENT_CURRENT('{s}.child'), \
             (SELECT COUNT(*) FROM sys.triggers WHERE parent_id = OBJECT_ID('{s}.child')), \
             (SELECT OBJECT_SCHEMA_NAME(referenced_object_id) FROM sys.foreign_keys WHERE parent_object_id = OBJECT_ID('{s}.child'))"
        )
    };
    let (a, b) = (
        rows(c, &state("copy_a")).await,
        rows(c, &state("copy_b")).await,
    );
    assert_eq!(a[0][..4], b[0][..4]);
    assert_eq!(b[0][4], Value::Text("copy_b".into()));
    drop_schema(c, "copy_a").await;
    drop_schema(c, "copy_b").await;
}

#[tokio::test]
#[ignore = "needs SQL Server of DBDock"]
async fn exports_read_every_row_once_from_one_moment() {
    let target = target();
    let mut a = open(&admin(&target)).await;
    fresh(a.as_mut(), "sondasql_moment").await;
    run_script(
        a.as_mut(),
        "ALTER DATABASE sondasql_moment SET ALLOW_SNAPSHOT_ISOLATION ON",
    )
    .await;
    let there = ConnectParams {
        database: Some("sondasql_moment".into()),
        ..admin(&target)
    };
    let (mut c, mut other) = (open(&there).await, open(&there).await);
    for (columns, values) in [
        ("id int PRIMARY KEY", "n"),
        (
            "k nvarchar(10), m int, PRIMARY KEY (k, m)",
            "NCHAR(97 + n % 5) + N' é', n",
        ),
        ("u uniqueidentifier PRIMARY KEY", "NEWID()"),
        ("b char(6) COLLATE Polish_CI_AS PRIMARY KEY", "n"),
        ("t datetime PRIMARY KEY", "DATEADD(minute, n, '2026-01-01')"),
        (
            "t datetimeoffset PRIMARY KEY",
            "DATEADD(minute, n, '2026-01-01')",
        ),
        ("f float PRIMARY KEY", "n * 0.1"),
        ("n int", "n"),
    ] {
        run_script(
            other.as_mut(),
            &format!(
                "DROP TABLE IF EXISTS chunks; CREATE TABLE chunks ({columns})\nGO\n\
                 INSERT chunks SELECT {values} FROM (SELECT TOP 3500 ROW_NUMBER() OVER (ORDER BY (SELECT 1)) AS n FROM sys.all_columns) x"
            ),
        )
        .await;
        let mut out = Vec::new();
        dump::run(
            c.as_mut(),
            SqlServerDriver.dialect(),
            &ExportJob::Csv {
                database: "sondasql_moment.dbo".into(),
                table: "chunks".into(),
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
        assert_eq!((lines.len(), unique.len()), (3500, 3500), "{columns}");
    }
    let seen = "SELECT COUNT(*) FROM chunks";
    c.begin_snapshot("sondasql_moment.dbo").await.unwrap();
    assert_eq!(one(c.as_mut(), seen).await, "3500");
    run_script(other.as_mut(), "DELETE chunks").await;
    assert_eq!(one(c.as_mut(), seen).await, "3500");
    c.end_snapshot("sondasql_moment.dbo").await.unwrap();
    assert_eq!(one(c.as_mut(), seen).await, "0");
    drop((c, other));
    drop_database(a.as_mut(), "sondasql_moment").await;
}
