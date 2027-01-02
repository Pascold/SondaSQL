//! Integration tests against the PostgreSQL database of DBDock
//! (<https://github.com/Pascold/DBDock>).
//!
//! The port, database and credentials are read from DBDock's
//! `config.toml` (in `DBDOCK_HOME` or DBDock's default data folder). Start
//! PostgreSQL in DBDock, then run:
//!
//! ```sh
//! cargo test -p sondasql-postgres -- --ignored
//! ```

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use sondasql_core::sql::split::split_with;
use sondasql_core::sql::SqlSyntax;
use sondasql_core::{
    ConnectParams, Connection, Driver, ObjectKind, PageQuery, Product, QueryOutcome, TlsMode, Value,
};
use sondasql_postgres::{namespace, PostgresDriver};

struct Target {
    port: u16,
    database: String,
    user: String,
    password: String,
    admin_password: Option<String>,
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
            db.get("engine").and_then(toml::Value::as_str) == Some("postgres")
                && db.get("enabled").and_then(toml::Value::as_bool) != Some(false)
        })
        .expect("no enabled PostgreSQL database in DBDock")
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
        admin_password: db
            .get("admin_password")
            .and_then(toml::Value::as_str)
            .filter(|p| !p.is_empty())
            .map(str::to_owned),
    }
}

fn params(target: &Target) -> ConnectParams {
    ConnectParams {
        host: "127.0.0.1".into(),
        port: target.port,
        user: target.user.clone(),
        password: target.password.clone(),
        database: Some(target.database.clone()),
        tls: TlsMode::Disabled,
        ..ConnectParams::default()
    }
}

async fn connect() -> (Target, Box<dyn Connection>) {
    let target = target();
    let c = PostgresDriver
        .connect(&params(&target))
        .await
        .expect("connect");
    (target, c)
}

async fn run_script(c: &mut dyn Connection, script: &str) {
    for s in split_with(script, SqlSyntax::Postgres) {
        c.execute(&s.text, 100)
            .await
            .unwrap_or_else(|e| panic!("{}\n{e}", s.text));
    }
}

async fn rows(c: &mut dyn Connection, sql: &str) -> Vec<Vec<Value>> {
    match c
        .execute(sql, 10_000)
        .await
        .unwrap_or_else(|e| panic!("{sql}\n{e}"))
        .remove(0)
    {
        QueryOutcome::Rows { rows, .. } => rows.rows,
        other => panic!("{sql}: {other:?}"),
    }
}

fn int(v: &Value) -> i64 {
    match v {
        Value::Int(n) => *n,
        other => panic!("{other:?}"),
    }
}

/// A schema of its own for each test, made fresh.
async fn schema(c: &mut dyn Connection, name: &str, script: &str) {
    run_script(
        c,
        &format!("DROP SCHEMA IF EXISTS {name} CASCADE; CREATE SCHEMA {name}; SET search_path TO {name}, public;"),
    )
    .await;
    run_script(c, script).await;
}

const SCHEMA: &str = "
CREATE TABLE customers (id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name varchar(40) NOT NULL UNIQUE, born date);
CREATE TABLE orders (
  id serial PRIMARY KEY,
  customer integer NOT NULL REFERENCES customers (id) ON DELETE CASCADE,
  total numeric(10,2) DEFAULT 0 CHECK (total >= 0),
  note text DEFAULT 'none',
  data bytea,
  paid boolean DEFAULT false,
  made timestamptz DEFAULT now()
);
CREATE INDEX orders_customer ON orders (customer, total DESC);
COMMENT ON TABLE orders IS 'All orders';
COMMENT ON COLUMN orders.note IS 'Free text';
CREATE VIEW big_orders AS SELECT id, total FROM orders WHERE total > 100;
CREATE FUNCTION add_tax(amount numeric, rate numeric DEFAULT 0.23) RETURNS numeric LANGUAGE plpgsql IMMUTABLE AS $$
BEGIN
  RETURN amount * (1 + rate); -- a comment; with a semicolon
END;
$$;
CREATE PROCEDURE touch(IN n integer) LANGUAGE plpgsql AS $$ BEGIN UPDATE orders SET paid = true WHERE id = n; END; $$;
CREATE FUNCTION note_it() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.note := coalesce(NEW.note, 'auto'); RETURN NEW; END; $$;
CREATE TRIGGER orders_note BEFORE INSERT ON orders FOR EACH ROW EXECUTE FUNCTION note_it();
INSERT INTO customers (name, born) VALUES ('Ala', '1990-01-02'), ('Ola', NULL), ('O''Neil', '1985-05-06');
INSERT INTO orders (customer, total, note, data) VALUES (1, 150.5, 'first', '\\x00ff'), (1, 20, NULL, NULL), (2, 300, 'big', NULL);
";

#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn browsing_and_running() {
    let (target, mut c) = connect().await;
    assert_eq!(c.server_info().product, Product::PostgreSql);
    assert!(c
        .server_info()
        .version
        .starts_with(|ch: char| ch.is_ascii_digit()));
    schema(c.as_mut(), "sondasql_browse", SCHEMA).await;
    let ns = namespace(&target.database, "sondasql_browse");

    let databases = c.list_databases().await.unwrap();
    assert!(databases.contains(&target.database));
    let schemas = c.list_schemas(&target.database).await.unwrap();
    assert_eq!(schemas[0].name, "public");
    assert!(schemas.iter().any(|s| s.namespace == ns));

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
            ("big_orders".into(), ObjectKind::View),
            ("customers".into(), ObjectKind::Table),
            ("orders".into(), ObjectKind::Table),
            ("add_tax(numeric, numeric)".into(), ObjectKind::Function),
            ("note_it()".into(), ObjectKind::Function),
            ("touch(integer)".into(), ObjectKind::Procedure),
            ("orders_note".into(), ObjectKind::Trigger),
        ]
    );

    let columns = c.table_columns(&ns, "orders").await.unwrap();
    assert_eq!(columns.len(), 7);
    assert_eq!(columns[0].extra, "serial");
    assert_eq!(columns[2].data_type, "numeric(10,2)");
    assert_eq!(columns[3].comment, "Free text");
    let customers = c.table_columns(&ns, "customers").await.unwrap();
    assert_eq!(customers[0].extra, "GENERATED ALWAYS AS IDENTITY");
    let indexes = c.table_indexes(&ns, "orders").await.unwrap();
    assert!(indexes[0].primary);
    assert_eq!(indexes[1].columns, ["customer", "total DESC"]);
    let keys = c.table_foreign_keys(&ns, "orders").await.unwrap();
    assert_eq!(keys[0].referenced_table, "customers");
    assert_eq!(keys[0].referenced_database, ns);
    assert_eq!(keys[0].on_delete, "CASCADE");
    let references = c.table_references(&ns, "customers").await.unwrap();
    assert_eq!(references.len(), 1, "{references:?}");
    assert_eq!(references[0].referenced_table, "orders");
    assert_eq!(references[0].referenced_database, ns);
    assert_eq!(references[0].columns, ["customer"]);
    assert_eq!(references[0].referenced_columns, ["id"]);

    let page = c
        .select_page(&PageQuery {
            database: ns.clone(),
            table: "orders".into(),
            filter: Some("total > 10".into()),
            order: Some(sondasql_core::SortOrder {
                column: "total".into(),
                descending: true,
            }),
            key: Vec::new(),
            dump: None,
            offset: 0,
            limit: 2,
        })
        .await
        .unwrap();
    assert!(page.has_more);
    assert_eq!(page.rows.rows[0][2], Value::Decimal("300.00".into()));
    assert_eq!(page.rows.rows[1][4], Value::Bytes(vec![0, 255]));
    assert_eq!(page.rows.rows[1][5], Value::Text("false".into()));
    assert!(matches!(page.rows.rows[1][6], Value::DateTime(_)));
    assert_eq!(page.rows.columns[2].type_name, "NUMERIC");
    // The trigger filled the note.
    let notes = rows(
        c.as_mut(),
        "SELECT note FROM sondasql_browse.orders ORDER BY id",
    )
    .await;
    assert_eq!(notes[1][0], Value::Text("auto".into()));

    c.use_database(&ns).await.unwrap();
    assert_eq!(
        rows(c.as_mut(), "SELECT add_tax(100)").await[0][0],
        Value::Decimal("123.00".into())
    );
    let affected = c
        .execute("UPDATE orders SET paid = true WHERE total > 100", 1)
        .await
        .unwrap();
    assert_eq!(
        affected,
        [QueryOutcome::Affected {
            rows: 2,
            last_insert_id: None,
            warnings: 0
        }]
    );
    let truncated = c.execute("SELECT * FROM customers", 2).await.unwrap();
    assert!(matches!(
        &truncated[0],
        QueryOutcome::Rows {
            truncated: true,
            total: 3,
            ..
        }
    ));
    let error = c
        .execute("SELECT\n  1 +\nFROM nowhere", 1)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("at line 3"), "{error}");
    c.execute("CALL touch(2)", 1).await.unwrap();

    // Another database of the same server, and back.
    c.use_database("postgres").await.unwrap();
    let current = rows(c.as_mut(), "SELECT current_database()").await;
    assert_eq!(current[0][0], Value::Text("postgres".into()));
    c.use_database(&ns).await.unwrap();
    assert_eq!(
        rows(c.as_mut(), "SELECT count(*) FROM orders").await[0][0],
        Value::Int(3)
    );
    let completions = c.database_columns(&ns).await.unwrap();
    assert!(completions.contains(&("orders".into(), "total".into())));

    run_script(c.as_mut(), "DROP SCHEMA sondasql_browse CASCADE").await;
}

#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn the_designer_and_the_editors() {
    let (target, mut c) = connect().await;
    schema(c.as_mut(), "sondasql_design", SCHEMA).await;
    let ns = namespace(&target.database, "sondasql_design");
    let dialect = PostgresDriver.dialect();

    let create = c
        .create_statement(&ns, "orders", ObjectKind::Table)
        .await
        .unwrap();
    let original = dialect.parse_table(&create).expect("parsed");
    assert_eq!(original.options.comment, "All orders");
    // The table comes back the same in another schema.
    run_script(
        c.as_mut(),
        "DROP SCHEMA IF EXISTS sondasql_copy CASCADE; CREATE SCHEMA sondasql_copy",
    )
    .await;
    let copy_ns = namespace(&target.database, "sondasql_copy");
    let mut customers = dialect
        .parse_table(
            &c.create_statement(&ns, "customers", ObjectKind::Table)
                .await
                .unwrap(),
        )
        .unwrap();
    for s in dialect.table_statements(&copy_ns, None, &customers) {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    let mut copied = original.clone();
    for key in &mut copied.foreign_keys {
        key.ref_database.clear();
    }
    for s in dialect.table_statements(&copy_ns, None, &copied) {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    let again = dialect
        .parse_table(
            &c.create_statement(&copy_ns, "orders", ObjectKind::Table)
                .await
                .unwrap(),
        )
        .unwrap();
    assert_eq!(again.columns, copied.columns);
    assert_eq!(again.indexes.len(), copied.indexes.len());
    assert_eq!(again.other_definitions, copied.other_definitions);

    // Changes in place, all at once.
    let mut design = original.clone();
    design.columns[3].name = "remark".into();
    design.columns[6].data_type = "timestamp without time zone".into();
    design.columns[1].nullable = true;
    design.columns.remove(5);
    design.columns.push(sondasql_core::design::ColumnDesign {
        name: "code".into(),
        data_type: "character varying".into(),
        length: "10".into(),
        nullable: false,
        default: sondasql_core::design::DefaultValue::Text("x".into()),
        comment: "A code".into(),
        ..Default::default()
    });
    design.indexes.retain(|i| i.name != "orders_customer");
    design.foreign_keys[0].on_delete = "RESTRICT".into();
    let statements = dialect.table_statements(&ns, Some(&original), &design);
    assert_eq!(statements.len(), 1);
    c.execute(&statements[0], 1)
        .await
        .unwrap_or_else(|e| panic!("{}\n{e}", statements[0]));
    let after = dialect
        .parse_table(
            &c.create_statement(&ns, "orders", ObjectKind::Table)
                .await
                .unwrap(),
        )
        .unwrap();
    let names: Vec<_> = after.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        ["id", "customer", "total", "remark", "data", "made", "code"]
    );
    assert_eq!(after.columns[5].data_type, "timestamp without time zone");
    assert!(after.columns[1].nullable);
    assert_eq!(after.columns[6].comment, "A code");
    assert_eq!(after.foreign_keys[0].on_delete, "RESTRICT");
    assert_eq!(after.indexes.len(), 1);
    // A failing change changes nothing.
    let mut broken = after.clone();
    broken.columns[3].data_type = "integer".into();
    broken.columns[4].name = "bin".into();
    let statements = dialect.table_statements(&ns, Some(&after), &broken);
    assert!(c.execute(&statements[0], 1).await.is_err());
    let still = c.table_columns(&ns, "orders").await.unwrap();
    assert_eq!(still[4].name, "data");

    // Views, routines and triggers.
    let view = dialect
        .parse_object(
            ObjectKind::View,
            &c.create_statement(&ns, "big_orders", ObjectKind::View)
                .await
                .unwrap(),
        )
        .unwrap();
    let mut changed = view.clone();
    changed.body = "SELECT id, total FROM sondasql_design.orders WHERE total > 200".into();
    for s in dialect
        .object_statements(&ns, Some(&view), &changed)
        .statements
    {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    assert_eq!(
        rows(
            c.as_mut(),
            "SELECT count(*) FROM sondasql_design.big_orders"
        )
        .await[0][0],
        Value::Int(1)
    );
    let function = dialect
        .parse_object(
            ObjectKind::Function,
            &c.create_statement(&ns, "add_tax", ObjectKind::Function)
                .await
                .unwrap(),
        )
        .unwrap();
    assert_eq!(function.parameters.len(), 2);
    let mut changed = function.clone();
    changed.returns = "double precision".into();
    changed.body = "BEGIN\n  RETURN (amount * (1 + rate))::double precision;\nEND;".into();
    let out = dialect.object_statements(&ns, Some(&function), &changed);
    assert!(out.drops_first);
    for s in out.statements {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    assert_eq!(
        rows(c.as_mut(), "SELECT sondasql_design.add_tax(100)").await[0][0],
        Value::Float(123.0)
    );
    let procedure = dialect
        .parse_object(
            ObjectKind::Procedure,
            &c.create_statement(&ns, "touch", ObjectKind::Procedure)
                .await
                .unwrap(),
        )
        .unwrap();
    for s in dialect
        .object_statements(&ns, Some(&procedure), &procedure)
        .statements
    {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    let trigger = dialect
        .parse_object(
            ObjectKind::Trigger,
            &c.create_statement(&ns, "orders_note", ObjectKind::Trigger)
                .await
                .unwrap(),
        )
        .unwrap();
    assert_eq!(trigger.table, "orders");
    let mut renamed = trigger.clone();
    renamed.name = "orders_note2".into();
    for s in dialect
        .object_statements(&ns, Some(&trigger), &renamed)
        .statements
    {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    let mut fresh = dialect.new_object(ObjectKind::Function, "");
    fresh.name = "answer".into();
    for s in dialect.object_statements(&ns, None, &fresh).statements {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }

    use sondasql_core::sql::templates::Operation;
    for operation in [
        Operation::CopyTable {
            database: ns.clone(),
            table: "orders".into(),
            name: "orders_copy".into(),
            data: true,
            columns: Vec::new(),
            create: String::new(),
        },
        Operation::RenameTable {
            database: ns.clone(),
            table: "orders_copy".into(),
            name: "orders_old".into(),
        },
        Operation::EmptyTable {
            database: ns.clone(),
            table: "orders_old".into(),
        },
        Operation::DropTrigger {
            database: ns.clone(),
            name: "orders_note2".into(),
        },
        Operation::DropView {
            database: ns.clone(),
            view: "big_orders".into(),
        },
        Operation::DropRoutine {
            database: ns.clone(),
            name: "answer".into(),
            function: true,
        },
        Operation::DropTable {
            database: ns.clone(),
            table: "orders_old".into(),
        },
    ] {
        for s in operation.statements(dialect) {
            c.execute(&s, 1)
                .await
                .unwrap_or_else(|e| panic!("{s}\n{e}"));
        }
    }
    let names: Vec<_> = c
        .list_objects(&ns)
        .await
        .unwrap()
        .into_iter()
        .map(|o| o.name)
        .collect();
    assert_eq!(
        names,
        [
            "customers",
            "orders",
            "add_tax(numeric, numeric)",
            "note_it()",
            "touch(integer)"
        ]
    );
    customers.name.clear();
    run_script(
        c.as_mut(),
        "DROP SCHEMA sondasql_design CASCADE; DROP SCHEMA sondasql_copy CASCADE",
    )
    .await;
}

#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn tools_dumps_and_imports() {
    let (target, mut c) = connect().await;
    schema(c.as_mut(), "sondasql_tools", SCHEMA).await;
    let ns = namespace(&target.database, "sondasql_tools");
    let dialect = PostgresDriver.dialect();

    use sondasql_core::maintenance::{Maintenance, MaintenanceKind};
    for kind in dialect.maintenance_kinds() {
        for option in [None]
            .into_iter()
            .chain(dialect.maintenance_options(*kind).iter().map(|o| Some(*o)))
        {
            let task = Maintenance {
                kind: *kind,
                option: option.map(str::to_owned),
            };
            for s in dialect.maintenance(&ns, &["orders".into(), "customers".into()], &task) {
                c.execute(&s, 100)
                    .await
                    .unwrap_or_else(|e| panic!("{s}\n{e}"));
            }
        }
    }
    assert!(!dialect
        .maintenance_kinds()
        .contains(&MaintenanceKind::Check));

    use sondasql_core::search::{plan, SearchColumn, SearchColumns, SearchMatch, SearchOptions};
    let listed = rows(c.as_mut(), &dialect.search_columns(&ns).unwrap()).await;
    let columns: Vec<SearchColumn> = listed
        .into_iter()
        .map(|r| SearchColumn {
            table: r[0].to_text(),
            column: r[1].to_text(),
            data_type: r[2].to_text(),
        })
        .collect();
    for (matching, text, found) in [
        (SearchMatch::Contains, "NEIL", 1),
        (SearchMatch::Regex, "^o", 2),
        (SearchMatch::Exact, "Ala", 1),
    ] {
        let mut total = 0;
        for search in plan(
            dialect,
            &ns,
            &columns,
            &SearchOptions {
                text: text.into(),
                matching,
                columns: SearchColumns::All,
            },
        )
        .iter()
        .filter(|s| s.table == "customers")
        {
            total += int(&rows(c.as_mut(), &search.statement).await[0][0]);
        }
        assert_eq!(total, found, "{matching:?}");
    }

    // A dump of the schema comes back after the schema is gone.
    use sondasql_core::dump::{self, DumpOptions, ExportJob};
    use sondasql_core::import::{self, ImportOptions};
    let checksum =
        "SELECT count(*), sum(total), string_agg(note, ',' ORDER BY id) FROM sondasql_tools.orders";
    let before = rows(c.as_mut(), checksum).await;
    let mut out = Vec::new();
    dump::run(
        c.as_mut(),
        dialect,
        &ExportJob::Sql {
            database: ns.clone(),
            options: DumpOptions::default(),
        },
        &mut out,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .expect("export");
    let script = String::from_utf8(out).unwrap();
    run_script(
        c.as_mut(),
        "DROP SCHEMA sondasql_tools CASCADE; CREATE SCHEMA sondasql_tools",
    )
    .await;
    let summary = import::run(
        c.as_mut(),
        import::Source::new(
            std::io::Cursor::new(script.clone().into_bytes()),
            script.len() as u64,
        ),
        &ImportOptions {
            database: Some(ns.clone()),
            stop_on_error: true,
            syntax: SqlSyntax::Postgres,
            ..ImportOptions::default()
        },
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap_or_else(|e| panic!("import: {e:?}\n{script}"));
    assert_eq!(summary.errors, 0);
    assert_eq!(rows(c.as_mut(), checksum).await, before);
    // The counters go on after the imported rows.
    c.execute("INSERT INTO sondasql_tools.orders (customer) VALUES (3)", 1)
        .await
        .unwrap();
    c.execute(
        "INSERT INTO sondasql_tools.customers (name) VALUES ('New')",
        1,
    )
    .await
    .unwrap();

    use sondasql_core::csv_import::{self, CsvFormat, CsvImport, Encoding, InsertMode};
    let csv = b"name;born\r\n\"Kowalski; Jan\";1970-01-01\r\nAla;\r\n".to_vec();
    let total = csv.len() as u64;
    let summary = csv_import::run(
        c.as_mut(),
        dialect,
        import::Source::new(std::io::Cursor::new(csv), total),
        &CsvImport {
            format: CsvFormat {
                delimiter: ';',
                quote: Some('"'),
                header: true,
                encoding: Encoding::Utf8,
                sheet: None,
                decimal_comma: None,
            },
            database: ns.clone(),
            table: "customers".into(),
            columns: vec![Some("name".into()), Some("born".into())],
            empty_as_null: true,
            null_text: String::new(),
            mode: InsertMode::Ignore,
            stop_on_error: true,
            create: Vec::new(),
        },
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap();
    assert_eq!(summary.rows, 2);
    assert_eq!(
        rows(c.as_mut(), "SELECT count(*) FROM sondasql_tools.customers").await[0][0],
        Value::Int(5)
    );

    let processes = rows(c.as_mut(), dialect.process_list().unwrap()).await;
    assert!(!processes.is_empty());
    let (variables, status) = dialect.server_variables().unwrap();
    assert!(rows(c.as_mut(), variables).await.len() > 100);
    assert!(rows(c.as_mut(), status).await.len() > 5);
    run_script(c.as_mut(), "DROP SCHEMA sondasql_tools CASCADE").await;
}

#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn statements_can_be_cancelled_and_sessions_read_only() {
    let target = target();
    let mut c = PostgresDriver.connect(&params(&target)).await.unwrap();
    let id = c.connection_id();
    let p = params(&target);
    let stop = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        PostgresDriver.cancel(&p, id).await.unwrap();
    });
    let started = std::time::Instant::now();
    let error = c.execute("SELECT pg_sleep(30)", 1).await.unwrap_err();
    stop.await.unwrap();
    assert!(error.to_string().contains("cancel"), "{error}");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert_eq!(rows(c.as_mut(), "SELECT 1").await[0][0], Value::Int(1));

    let mut reader = PostgresDriver
        .connect(&ConnectParams {
            read_only: true,
            ..params(&target)
        })
        .await
        .unwrap();
    let error = reader
        .execute("CREATE TABLE sondasql_nope (x int)", 1)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("read-only"), "{error}");
    // Nor does it get writable by a variable.
    reader
        .execute(
            "SELECT set_config('default_transaction_read_only', 'off', false)",
            1,
        )
        .await
        .unwrap();
    let error = reader
        .execute("CREATE TABLE sondasql_nope (x int)", 1)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("read-only"), "{error}");

    // A filter is a condition and nothing more.
    let page = PageQuery {
        database: target.database.clone(),
        table: "customers".into(),
        filter: Some("true); CREATE TABLE sondasql_nope (x int); -- ".into()),
        key: Vec::new(),
        order: None,
        dump: None,
        offset: 0,
        limit: 10,
    };
    let error = c.select_page(&page).await.unwrap_err();
    assert!(error.to_string().contains("one statement"), "{error}");

    let mut wrong = params(&target);
    wrong.password.push_str("-wrong");
    let error = PostgresDriver.connect(&wrong).await.err().expect("refused");
    assert!(error.to_string().contains("password"), "{error}");
}

#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn roles_and_their_privileges() {
    use sondasql_core::users::{statements, GrantScope};

    let target = target();
    let Some(password) = target.admin_password.clone() else {
        eprintln!("no admin password in DBDock, skipped");
        return;
    };
    let admin = ConnectParams {
        user: std::env::var("SONDASQL_TEST_ADMIN_USER").unwrap_or_else(|_| "postgres".into()),
        password,
        ..params(&target)
    };
    let mut c = PostgresDriver
        .connect(&admin)
        .await
        .expect("connect as postgres");
    let users = PostgresDriver.dialect().users().unwrap();
    run_script(c.as_mut(), "DROP SCHEMA IF EXISTS sondasql_roles CASCADE; \
         DO $$ DECLARE r text; BEGIN FOREACH r IN ARRAY ARRAY['sondasql_role', 'sondasql_role2'] LOOP \
         IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = r) THEN EXECUTE format('DROP OWNED BY %I; DROP ROLE %I', r, r); END IF; \
         END LOOP; END $$; \
         CREATE SCHEMA sondasql_roles; CREATE TABLE sondasql_roles.t (x int)").await;
    let ns = namespace(&target.database, "sondasql_roles");
    let account = sondasql_core::users::Account {
        user: "sondasql_role".into(),
        host: String::new(),
    };
    let mut design = sondasql_core::users::UserDesign {
        user: account.user.clone(),
        password: Some("it's Pa55!".into()),
        grants: vec![
            sondasql_core::users::Grant {
                scope: GrantScope::Global,
                privileges: vec!["LOGIN".into(), "CREATEDB".into()],
                grant_option: false,
                kept: Vec::new(),
            },
            sondasql_core::users::Grant {
                scope: GrantScope::Database {
                    database: target.database.clone(),
                },
                privileges: vec!["CONNECT".into()],
                grant_option: false,
                kept: Vec::new(),
            },
            sondasql_core::users::Grant {
                scope: GrantScope::Database {
                    database: ns.clone(),
                },
                privileges: vec!["USAGE".into()],
                grant_option: true,
                kept: Vec::new(),
            },
            sondasql_core::users::Grant {
                scope: GrantScope::Table {
                    database: ns.clone(),
                    table: "t".into(),
                },
                privileges: vec!["SELECT".into(), "INSERT".into()],
                grant_option: false,
                kept: Vec::new(),
            },
        ],
        ..Default::default()
    };
    for s in statements(users, None, &design) {
        c.execute(&s.run, 1)
            .await
            .unwrap_or_else(|e| panic!("{}\n{e}", s.shown));
    }
    let lines: Vec<String> = rows(c.as_mut(), &users.show_grants(&account))
        .await
        .into_iter()
        .map(|r| r[0].to_text())
        .collect();
    let read = users.parse_grants(&account, &lines);
    let find = |scope: &GrantScope| {
        read.grants
            .iter()
            .find(|g| &g.scope == scope)
            .cloned()
            .unwrap()
    };
    assert_eq!(
        find(&GrantScope::Global).privileges,
        ["LOGIN", "CREATEDB", "INHERIT"]
    );
    assert!(
        find(&GrantScope::Database {
            database: ns.clone()
        })
        .grant_option
    );
    assert_eq!(
        find(&GrantScope::Table {
            database: ns.clone(),
            table: "t".into()
        })
        .privileges,
        ["INSERT", "SELECT"]
    );
    // The role logs in with its password.
    PostgresDriver
        .connect(&ConnectParams {
            user: account.user.clone(),
            password: "it's Pa55!".into(),
            ..params(&target)
        })
        .await
        .expect("the new role logs in")
        .close()
        .await
        .unwrap();

    design = read.clone();
    design.user = "sondasql_role2".into();
    design
        .grants
        .retain(|g| !matches!(g.scope, GrantScope::Table { .. }));
    for grant in &mut design.grants {
        if grant.scope == GrantScope::Global {
            grant.privileges.retain(|p| p != "CREATEDB");
        } else if let GrantScope::Database { database } = &grant.scope {
            if database == &ns {
                grant.grant_option = false;
            }
        }
    }
    for s in statements(users, Some(&read), &design) {
        c.execute(&s.run, 1)
            .await
            .unwrap_or_else(|e| panic!("{}\n{e}", s.shown));
    }
    let renamed = sondasql_core::users::Account {
        user: "sondasql_role2".into(),
        host: String::new(),
    };
    let lines: Vec<String> = rows(c.as_mut(), &users.show_grants(&renamed))
        .await
        .into_iter()
        .map(|r| r[0].to_text())
        .collect();
    let read = users.parse_grants(&renamed, &lines);
    assert!(!read
        .grants
        .iter()
        .any(|g| matches!(g.scope, GrantScope::Table { .. })));
    assert!(!read.grants.iter().any(|g| g.grant_option));
    assert!(!read.grants[0].privileges.contains(&"CREATEDB".to_owned()));
    run_script(c.as_mut(), "DROP SCHEMA sondasql_roles CASCADE").await;
    c.execute(&users.drop_user(&renamed), 1).await.unwrap();
}

/// Columns, indexes and tables of PostGIS, pgvector and TimescaleDB, on a
/// server that has them: SONDASQL_TEST_EXTENSION names the extension.
#[tokio::test]
#[ignore = "needs a PostgreSQL server with PostGIS, pgvector or TimescaleDB"]
async fn extensions() {
    let Ok(extension) = std::env::var("SONDASQL_TEST_EXTENSION") else {
        eprintln!("SONDASQL_TEST_EXTENSION is not set, skipped");
        return;
    };
    let (target, mut c) = connect().await;
    let ns = namespace(&target.database, "sondasql_ext");
    let dialect = PostgresDriver.dialect();
    let (setup, column_type, value) = match extension.as_str() {
        "postgis" => (
            "CREATE EXTENSION IF NOT EXISTS postgis SCHEMA public;
             CREATE TABLE places (id serial PRIMARY KEY, name text, at geometry(Point,4326));
             CREATE INDEX places_at ON places USING gist (at);
             INSERT INTO places (name, at) VALUES ('Warszawa', ST_SetSRID(ST_MakePoint(21.01, 52.23), 4326));",
            "geometry(Point,4326)",
            "0101000020E6100000",
        ),
        "vector" => (
            "CREATE EXTENSION IF NOT EXISTS vector SCHEMA public;
             CREATE TABLE places (id serial PRIMARY KEY, name text, at vector(3));
             CREATE INDEX places_at ON places USING hnsw (at vector_l2_ops);
             INSERT INTO places (name, at) VALUES ('Warszawa', '[1,2,3]');",
            "vector(3)",
            "[1,2,3]",
        ),
        "timescaledb" => (
            "CREATE EXTENSION IF NOT EXISTS timescaledb;
             CREATE TABLE places (id serial, name text, at timestamptz NOT NULL, PRIMARY KEY (id, at));
             SELECT create_hypertable('places', 'at');
             INSERT INTO places (name, at) VALUES ('Warszawa', '2026-01-01 10:00+00');",
            "timestamp with time zone",
            "2026-01-01",
        ),
        other => panic!("unknown extension {other}"),
    };
    schema(c.as_mut(), "sondasql_ext", setup).await;

    let columns = c.table_columns(&ns, "places").await.unwrap();
    assert_eq!(columns[2].data_type, column_type);
    let page = c
        .select_page(&PageQuery {
            database: ns.clone(),
            table: "places".into(),
            filter: None,
            order: None,
            key: Vec::new(),
            dump: None,
            offset: 0,
            limit: 10,
        })
        .await
        .unwrap();
    let shown = page.rows.rows[0][2].to_text();
    assert!(shown.starts_with(value), "{shown}");
    // Schemas of the extension stay out of the tree.
    let schemas: Vec<String> = c
        .list_schemas(&target.database)
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert!(
        !schemas
            .iter()
            .any(|s| s.starts_with("_timescaledb") || s.starts_with("timescaledb_")),
        "{schemas:?}"
    );
    // Functions of the extension stay out of the tree.
    let routines = c
        .list_objects(&namespace(&target.database, "public"))
        .await
        .unwrap()
        .into_iter()
        .filter(|o| o.kind == ObjectKind::Function)
        .count();
    assert!(routines < 5, "{routines} functions of the extension shown");

    // The designer reads the table and makes it again in another schema.
    let create = c
        .create_statement(&ns, "places", ObjectKind::Table)
        .await
        .unwrap();
    let design = dialect.parse_table(&create).expect("parsed");
    run_script(
        c.as_mut(),
        "DROP SCHEMA IF EXISTS sondasql_ext2 CASCADE; CREATE SCHEMA sondasql_ext2",
    )
    .await;
    for s in dialect.table_statements(&namespace(&target.database, "sondasql_ext2"), None, &design)
    {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    let copied = c
        .table_columns(&namespace(&target.database, "sondasql_ext2"), "places")
        .await
        .unwrap();
    assert_eq!(copied[2].data_type, column_type);
    // A change in place.
    let mut changed = design.clone();
    changed.columns[1].nullable = false;
    for s in dialect.table_statements(&ns, Some(&design), &changed) {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }

    // A dump comes back.
    use sondasql_core::dump::{self, DumpOptions, ExportJob};
    use sondasql_core::import::{self, ImportOptions};
    let mut out = Vec::new();
    dump::run(
        c.as_mut(),
        dialect,
        &ExportJob::Sql {
            database: ns.clone(),
            options: DumpOptions::default(),
        },
        &mut out,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .expect("export");
    let script = String::from_utf8(out).unwrap();
    // It brings the extension, and a hypertable stays one.
    assert!(
        script.contains(&format!("CREATE EXTENSION IF NOT EXISTS \"{extension}\";")),
        "{script}"
    );
    if extension == "timescaledb" {
        assert!(script.contains("SELECT create_hypertable("), "{script}");
    }
    let before = rows(
        c.as_mut(),
        "SELECT count(*), max(name) FROM sondasql_ext.places",
    )
    .await;
    run_script(
        c.as_mut(),
        "DROP SCHEMA sondasql_ext CASCADE; CREATE SCHEMA sondasql_ext",
    )
    .await;
    import::run(
        c.as_mut(),
        import::Source::new(
            std::io::Cursor::new(script.clone().into_bytes()),
            script.len() as u64,
        ),
        &ImportOptions {
            database: Some(ns.clone()),
            stop_on_error: true,
            syntax: SqlSyntax::Postgres,
            ..ImportOptions::default()
        },
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap_or_else(|e| panic!("import: {e:?}\n{script}"));
    assert_eq!(
        rows(
            c.as_mut(),
            "SELECT count(*), max(name) FROM sondasql_ext.places"
        )
        .await,
        before
    );
    if extension == "timescaledb" {
        let hypertables = rows(
            c.as_mut(),
            "SELECT count(*) FROM timescaledb_information.hypertables WHERE hypertable_schema = 'sondasql_ext'",
        )
        .await;
        assert_eq!(int(&hypertables[0][0]), 1);
    }
    run_script(
        c.as_mut(),
        "DROP SCHEMA sondasql_ext CASCADE; DROP SCHEMA sondasql_ext2 CASCADE",
    )
    .await;
}

/// Sequences, types and extensions in the tree, dropping overloaded
/// functions, refreshing materialized views, and a dump that brings the
/// extension its tables use.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn sequences_types_and_extensions() {
    use sondasql_core::sql::templates::Operation;

    let (target, mut c) = connect().await;
    let ns = namespace(&target.database, "sondasql_kinds");
    let dialect = PostgresDriver.dialect();
    schema(
        c.as_mut(),
        "sondasql_kinds",
        "CREATE EXTENSION IF NOT EXISTS citext SCHEMA sondasql_kinds;
         CREATE TYPE mood AS ENUM ('sad', 'ok', 'it''s fine');
         CREATE DOMAIN positive AS integer DEFAULT 1 NOT NULL CONSTRAINT above_zero CHECK (VALUE > 0);
         CREATE TYPE address AS (street text, number positive);
         CREATE TYPE score AS RANGE (SUBTYPE = float8);
         CREATE SEQUENCE counter INCREMENT BY 5 START WITH 100;
         SELECT nextval('counter'), nextval('counter');
         CREATE TABLE people (id serial PRIMARY KEY, name citext NOT NULL, feeling mood DEFAULT 'ok',
           home address, points positive, best score, ticket bigint DEFAULT nextval('counter'));
         INSERT INTO people (name, feeling, home, points, best) VALUES
           ('Ala', 'sad', ROW('Long', 3), 7, '[1.5,2)'), ('ola', 'it''s fine', NULL, 2, NULL);
         CREATE MATERIALIZED VIEW people_count AS SELECT count(*) AS n FROM people;
         CREATE FUNCTION twice(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x * 2';
         CREATE FUNCTION twice(x text) RETURNS text LANGUAGE sql AS 'SELECT x || x';",
    )
    .await;

    let objects = c.list_objects(&ns).await.unwrap();
    let find = |name: &str| {
        objects
            .iter()
            .find(|o| o.name == name)
            .unwrap_or_else(|| panic!("no {name} in {objects:?}"))
    };
    assert_eq!(find("counter").kind, ObjectKind::Sequence);
    assert!(
        !objects.iter().any(|o| o.name == "people_id_seq"),
        "a serial column's sequence is part of its table"
    );
    for (name, detail) in [
        ("mood", "enum"),
        ("positive", "domain"),
        ("address", "composite"),
        ("score", "range"),
    ] {
        assert_eq!(find(name).kind, ObjectKind::Type);
        assert_eq!(find(name).detail, detail);
    }
    assert_eq!(find("citext").kind, ObjectKind::Extension);
    assert_eq!(find("people_count").detail, "materialized");
    assert_eq!(find("people").detail, "");
    assert!(
        !objects.iter().any(|o| o.name == "citext_eq"),
        "{objects:?}"
    );

    // Each CREATE statement makes the object again in another schema.
    run_script(
        c.as_mut(),
        "DROP SCHEMA IF EXISTS sondasql_kinds2 CASCADE; CREATE SCHEMA sondasql_kinds2",
    )
    .await;
    for name in ["mood", "positive", "score", "address", "counter"] {
        let create = c
            .create_statement(&ns, name, find(name).kind)
            .await
            .unwrap();
        let moved = create.replace("sondasql_kinds.", "sondasql_kinds2.");
        run_script(c.as_mut(), &moved).await;
    }
    let mood = c
        .create_statement(&ns, "mood", ObjectKind::Type)
        .await
        .unwrap();
    assert_eq!(
        mood,
        "CREATE TYPE sondasql_kinds.mood AS ENUM ('sad', 'ok', 'it''s fine')"
    );
    let counter = rows(c.as_mut(), "SELECT nextval('sondasql_kinds2.counter')").await;
    assert_eq!(int(&counter[0][0]), 120, "the copy goes on where it stood");
    let extension = c
        .create_statement(&ns, "citext", ObjectKind::Extension)
        .await
        .unwrap();
    assert!(extension.starts_with("CREATE EXTENSION IF NOT EXISTS citext"));

    // Operations from the tree.
    let run = |operation: Operation| operation.statements(dialect);
    for s in run(Operation::RefreshView {
        database: ns.clone(),
        view: "people_count".into(),
    }) {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    for s in run(Operation::DropRoutine {
        database: ns.clone(),
        name: "twice".into(),
        function: true,
    }) {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    assert!(!c
        .list_objects(&ns)
        .await
        .unwrap()
        .iter()
        .any(|o| o.name.starts_with("twice(")));
    let ns2 = namespace(&target.database, "sondasql_kinds2");
    for (name, object) in [
        ("address", ObjectKind::Type),
        ("positive", ObjectKind::Type),
        ("counter", ObjectKind::Sequence),
    ] {
        for s in run(Operation::DropObject {
            database: ns2.clone(),
            name: name.into(),
            object,
        }) {
            c.execute(&s, 1)
                .await
                .unwrap_or_else(|e| panic!("{s}\n{e}"));
        }
    }
    let left: Vec<String> = c
        .list_objects(&ns2)
        .await
        .unwrap()
        .into_iter()
        .map(|o| o.name)
        .collect();
    assert_eq!(left, ["mood", "score"]);
    // A materialized view is dropped as one.
    for s in run(Operation::DropView {
        database: ns.clone(),
        view: "people_count".into(),
    }) {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }

    // A dump brings the extension, the types and the sequence, and comes
    // back in a schema without them.
    use sondasql_core::dump::{self, DumpOptions, ExportJob};
    use sondasql_core::import::{self, ImportOptions};
    let checksum = "SELECT string_agg(name || ':' || feeling || ':' || coalesce(home::text, '-') || ':' \
        || points || ':' || coalesce(best::text, '-') || ':' || ticket, ',' ORDER BY id) FROM sondasql_kinds.people";
    let before = rows(c.as_mut(), checksum).await;
    for drop_objects in [false, true] {
        let mut out = Vec::new();
        dump::run(
            c.as_mut(),
            dialect,
            &ExportJob::Sql {
                database: ns.clone(),
                options: DumpOptions {
                    drop_objects,
                    ..DumpOptions::default()
                },
            },
            &mut out,
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .await
        .expect("export");
        let script = String::from_utf8(out).unwrap();
        assert!(
            script.contains("CREATE EXTENSION IF NOT EXISTS \"citext\";"),
            "{script}"
        );
        if !drop_objects {
            run_script(
                c.as_mut(),
                "DROP SCHEMA sondasql_kinds CASCADE; CREATE SCHEMA sondasql_kinds",
            )
            .await;
        }
        import::run(
            c.as_mut(),
            import::Source::new(
                std::io::Cursor::new(script.clone().into_bytes()),
                script.len() as u64,
            ),
            &ImportOptions {
                database: Some(ns.clone()),
                stop_on_error: true,
                syntax: SqlSyntax::Postgres,
                ..ImportOptions::default()
            },
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .await
        .unwrap_or_else(|e| panic!("import: {e:?}\n{script}"));
        assert_eq!(rows(c.as_mut(), checksum).await, before, "{script}");
        let next = rows(c.as_mut(), "SELECT nextval('sondasql_kinds.counter')").await;
        assert_eq!(int(&next[0][0]), 120, "{script}");
        run_script(
            c.as_mut(),
            "SELECT setval('sondasql_kinds.counter', 115, true)",
        )
        .await;
    }
    run_script(
        c.as_mut(),
        "DROP SCHEMA sondasql_kinds CASCADE; DROP SCHEMA sondasql_kinds2 CASCADE",
    )
    .await;
}

/// Overloaded routines are one object each, named with the types of their
/// arguments: their CREATE statement, the editor, the dump and Drop take
/// the one overload, and a bare name still finds the first.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn overloaded_routines() {
    use sondasql_core::dump::{self, DumpOptions, ExportJob};
    use sondasql_core::import::{self, ImportOptions};
    use sondasql_core::sql::templates::Operation;

    let (target, mut c) = connect().await;
    let ns = namespace(&target.database, "sondasql_overloads");
    let dialect = PostgresDriver.dialect();
    schema(
        c.as_mut(),
        "sondasql_overloads",
        "CREATE FUNCTION twice(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x * 2';
         CREATE FUNCTION twice(x text) RETURNS text LANGUAGE sql AS 'SELECT x || x';
         CREATE FUNCTION \"Odd name\"(a varchar, b timestamp with time zone) RETURNS int LANGUAGE sql AS 'SELECT 1';
         CREATE PROCEDURE note(n integer) LANGUAGE sql AS 'SELECT n';
         CREATE PROCEDURE note(n integer, label text) LANGUAGE sql AS 'SELECT n';",
    )
    .await;
    let names = |objects: Vec<sondasql_core::DbObject>| -> Vec<String> {
        objects.into_iter().map(|o| o.name).collect()
    };
    assert_eq!(
        names(c.list_objects(&ns).await.unwrap()),
        [
            "note(integer)",
            "note(integer, text)",
            "Odd name(character varying, timestamp with time zone)",
            "twice(integer)",
            "twice(text)",
        ]
    );

    // Each overload has its own CREATE statement.
    let text = c
        .create_statement(&ns, "twice(text)", ObjectKind::Function)
        .await
        .unwrap();
    assert!(
        text.contains("twice(x text)") && text.contains("x || x"),
        "{text}"
    );
    let number = c
        .create_statement(&ns, "twice(integer)", ObjectKind::Function)
        .await
        .unwrap();
    assert!(number.contains("twice(x integer)"), "{number}");
    let odd = c
        .create_statement(
            &ns,
            "Odd name(character varying, timestamp with time zone)",
            ObjectKind::Function,
        )
        .await
        .unwrap();
    assert!(odd.contains("\"Odd name\""), "{odd}");
    let two = c
        .create_statement(&ns, "note(integer, text)", ObjectKind::Procedure)
        .await
        .unwrap();
    assert!(two.contains("label text"), "{two}");
    // A bare name, as before, finds the first one.
    let bare = c
        .create_statement(&ns, "twice", ObjectKind::Function)
        .await
        .unwrap();
    assert_eq!(bare, number);

    // The editor changes one overload and leaves the other.
    let design = dialect.parse_object(ObjectKind::Function, &text).unwrap();
    let mut changed = design.clone();
    changed.body = "SELECT x || '-' || x".into();
    for s in dialect
        .object_statements(&ns, Some(&design), &changed)
        .statements
    {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    assert_eq!(
        rows(
            c.as_mut(),
            "SELECT sondasql_overloads.twice('a'), sondasql_overloads.twice(4)"
        )
        .await[0],
        [Value::Text("a-a".into()), Value::Int(8)]
    );

    // A dump has every overload and comes back with them.
    for drop_objects in [false, true] {
        let mut out = Vec::new();
        dump::run(
            c.as_mut(),
            dialect,
            &ExportJob::Sql {
                database: ns.clone(),
                options: DumpOptions {
                    drop_objects,
                    ..DumpOptions::default()
                },
            },
            &mut out,
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .await
        .expect("export");
        let script = String::from_utf8(out).unwrap();
        assert_eq!(
            script.matches("CREATE OR REPLACE FUNCTION").count(),
            3,
            "{script}"
        );
        assert_eq!(
            script.matches("CREATE OR REPLACE PROCEDURE").count(),
            2,
            "{script}"
        );
        assert!(script.contains("-- function \"twice\"(text)\n"), "{script}");
        if !drop_objects {
            run_script(
                c.as_mut(),
                "DROP SCHEMA sondasql_overloads CASCADE; CREATE SCHEMA sondasql_overloads",
            )
            .await;
        }
        import::run(
            c.as_mut(),
            import::Source::new(
                std::io::Cursor::new(script.clone().into_bytes()),
                script.len() as u64,
            ),
            &ImportOptions {
                database: Some(ns.clone()),
                stop_on_error: true,
                syntax: SqlSyntax::Postgres,
                ..ImportOptions::default()
            },
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .await
        .unwrap_or_else(|e| panic!("import: {e:?}\n{script}"));
        assert_eq!(
            names(c.list_objects(&ns).await.unwrap()).len(),
            5,
            "{script}"
        );
    }

    // Drop takes one overload by its signature, or all of a bare name.
    let drop = |name: &str, function: bool| Operation::DropRoutine {
        database: ns.clone(),
        name: name.into(),
        function,
    };
    for operation in [drop("twice(text)", true), drop("note", false)] {
        for s in operation.statements(dialect) {
            c.execute(&s, 1)
                .await
                .unwrap_or_else(|e| panic!("{s}\n{e}"));
        }
    }
    assert_eq!(
        names(c.list_objects(&ns).await.unwrap()),
        [
            "Odd name(character varying, timestamp with time zone)",
            "twice(integer)",
        ]
    );
    run_script(c.as_mut(), "DROP SCHEMA sondasql_overloads CASCADE").await;
}

/// What a session sets on each server connection: its time zone and a
/// limit on statements, also in a database opened later.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn session_options_apply() {
    let target = target();
    let mut options = params(&target);
    options.setup.client_time_zone = true;
    options.setup.query_timeout = 2;
    let mut c = PostgresDriver.connect(&options).await.expect("connect");
    let shown = rows(
        c.as_mut(),
        "SELECT current_setting('TimeZone'), current_setting('statement_timeout')",
    )
    .await;
    let zone = shown[0][0].to_text();
    match sondasql_core::SessionSetup::time_zone_name() {
        Some(name) => assert_eq!(zone, name),
        None => assert!(!zone.is_empty()),
    }
    assert_eq!(shown[0][1].to_text(), "2s");
    let error = c.execute("SELECT pg_sleep(5)", 1).await.unwrap_err();
    assert!(error.to_string().contains("statement timeout"), "{error}");
    // Another database of the server gets the same.
    c.use_database("postgres").await.unwrap();
    let shown = rows(c.as_mut(), "SELECT current_setting('statement_timeout')").await;
    assert_eq!(shown[0][0].to_text(), "2s");
}

/// The same with PostgreSQL: SONDASQL_TEST_TLS_DIR and
/// SONDASQL_TEST_TLS_PORT (password of `postgres`: `rootpw`; `certuser`
/// logs in by its certificate only).
#[tokio::test]
#[ignore = "needs a PostgreSQL server with certificates of its own"]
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
        user: "postgres".into(),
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
    assert!(PostgresDriver
        .connect(&with(TlsMode::Verified, false))
        .await
        .is_err());
    let error = PostgresDriver
        .connect(&with(TlsMode::Verified, true))
        .await
        .err()
        .expect("the name does not fit");
    assert!(error.to_string().contains("Name"), "{error}");
    let c = PostgresDriver
        .connect(&with(TlsMode::VerifiedCa, true))
        .await
        .expect("the authority is trusted");
    c.close().await.unwrap();

    let user = ConnectParams {
        user: "certuser".into(),
        password: String::new(),
        ..with(TlsMode::VerifiedCa, true)
    };
    assert!(
        PostgresDriver.connect(&user).await.is_err(),
        "no certificate"
    );
    let mut user = user;
    user.tls_files.cert = file("client.pem");
    user.tls_files.key = file("client.key");
    let mut c = PostgresDriver
        .connect(&user)
        .await
        .expect("with the certificate");
    assert_eq!(
        rows(c.as_mut(), "SELECT current_user::text").await[0][0].to_text(),
        "certuser"
    );
    // Cancelling uses the same certificates.
    let id = c.connection_id();
    let p = user.clone();
    let stop = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        PostgresDriver.cancel(&p, id).await.unwrap();
    });
    assert!(c.execute("SELECT pg_sleep(10)", 1).await.is_err());
    stop.await.unwrap();
}

async fn table_of(c: &mut dyn Connection, sql: &str) -> Option<(String, String)> {
    match c
        .execute(sql, 10)
        .await
        .unwrap_or_else(|e| panic!("{sql}\n{e}"))
        .remove(0)
    {
        QueryOutcome::Rows { rows, .. } => {
            sondasql_core::source_table(&rows.columns).map(|(d, t)| (d.to_owned(), t.to_owned()))
        }
        other => panic!("{sql}: {other:?}"),
    }
}

/// Results know the table of their columns, with its schema, also where
/// the search path found it.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn results_know_their_table() {
    let (target, mut c) = connect().await;
    schema(
        c.as_mut(),
        "sondasql_src",
        "CREATE TABLE items (id integer PRIMARY KEY, name text, gone text);
         ALTER TABLE items DROP COLUMN gone;
         ALTER TABLE items ADD COLUMN note text;",
    )
    .await;
    let own = Some((
        format!("{}.sondasql_src", target.database),
        "items".to_owned(),
    ));
    let c = c.as_mut();
    assert_eq!(table_of(c, "SELECT * FROM items").await, own);
    assert_eq!(
        table_of(c, "SELECT note, id FROM sondasql_src.items i WHERE id > 0").await,
        own
    );
    assert_eq!(table_of(c, "SELECT id AS number FROM items").await, None);
    assert_eq!(
        table_of(c, "SELECT id, upper(name) AS name FROM items").await,
        None
    );
    assert_eq!(
        table_of(c, "SELECT i.id, c.relname FROM items i, pg_class c LIMIT 0").await,
        None
    );
    assert_eq!(table_of(c, "SELECT 1 AS id").await, None);
    run_script(c, "DROP SCHEMA sondasql_src CASCADE").await;
}

/// Comparing structures: a table is altered to look like another one, and
/// then they compare the same.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn structures_compare_and_align() {
    let (target, mut c) = connect().await;
    schema(
        c.as_mut(),
        "sondasql_compare",
        "CREATE TABLE source (id integer PRIMARY KEY, name varchar(60) NOT NULL, added date);
         CREATE TABLE target (id integer PRIMARY KEY, name varchar(20), legacy integer);",
    )
    .await;
    let ns = namespace(&target.database, "sondasql_compare");
    let dialect = PostgresDriver.dialect();
    let parse = |create: String| dialect.parse_table(&create).expect("parsed");
    let source = parse(
        c.create_statement(&ns, "source", ObjectKind::Table)
            .await
            .unwrap(),
    );
    let original = parse(
        c.create_statement(&ns, "target", ObjectKind::Table)
            .await
            .unwrap(),
    );
    let design = sondasql_core::design::aligned(&source, &original);
    let statements = dialect.table_statements(&ns, Some(&original), &design);
    assert!(!statements.is_empty());
    for sql in &statements {
        c.execute(sql, 1)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }
    let changed = parse(
        c.create_statement(&ns, "target", ObjectKind::Table)
            .await
            .unwrap(),
    );
    let again = sondasql_core::design::aligned(&source, &changed);
    assert_eq!(
        dialect.table_statements(&ns, Some(&changed), &again),
        Vec::<String>::new(),
        "{statements:?}"
    );
    run_script(c.as_mut(), "DROP SCHEMA sondasql_compare CASCADE").await;
}

#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn transactions_survive_errors_and_stay_in_their_database() {
    let (target, mut c) = connect().await;
    let mut other = PostgresDriver
        .connect(&params(&target))
        .await
        .expect("connect");
    let db = target.database.clone();
    run_script(
        c.as_mut(),
        "DROP TABLE IF EXISTS sondasql_tx; DROP TABLE IF EXISTS sondasql_tx_ddl;
         CREATE TABLE sondasql_tx (id int PRIMARY KEY);",
    )
    .await;
    let count = "SELECT count(*) FROM sondasql_tx";
    assert_eq!(c.transaction(), None);
    c.execute("BEGIN", 0).await.unwrap();
    let open = c.transaction().expect("open");
    c.execute("INSERT INTO sondasql_tx VALUES (1)", 0)
        .await
        .unwrap();
    // Errors cost only their statement: a duplicate, a syntax error and a
    // failed read of the structure.
    assert!(c
        .execute("INSERT INTO sondasql_tx VALUES (1)", 0)
        .await
        .is_err());
    assert!(c.execute("SELEC 1", 0).await.is_err());
    assert!(c
        .create_statement(&db, "no_such_view", ObjectKind::View)
        .await
        .is_err());
    c.execute("INSERT INTO sondasql_tx VALUES (2)", 0)
        .await
        .expect("the transaction goes on after errors");
    assert_eq!(c.transaction(), Some(open));
    assert_eq!(int(&rows(c.as_mut(), count).await[0][0]), 2);
    assert_eq!(int(&rows(other.as_mut(), count).await[0][0]), 0);
    // Savepoints of the user work as they should.
    c.execute("SAVEPOINT mine", 0).await.unwrap();
    c.execute("INSERT INTO sondasql_tx VALUES (3)", 0)
        .await
        .unwrap();
    c.execute("ROLLBACK TO SAVEPOINT mine", 0).await.unwrap();
    c.execute("RELEASE SAVEPOINT mine", 0).await.unwrap();
    assert_eq!(int(&rows(c.as_mut(), count).await[0][0]), 2);
    // Edits as the worker runs them in a transaction.
    for sql in [
        "SAVEPOINT sondasql_edits",
        "UPDATE sondasql_tx SET id = 20 WHERE id = 2",
        "ROLLBACK TO SAVEPOINT sondasql_edits",
        "RELEASE SAVEPOINT sondasql_edits",
    ] {
        c.execute(sql, 0)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    assert_eq!(c.transaction(), Some(open));
    // Another database is out of reach, another schema is not.
    let error = c.use_database("postgres").await.unwrap_err().to_string();
    assert!(error.contains("transaction is open"), "{error}");
    c.use_database(&format!("{db}.public")).await.unwrap();
    c.execute("COMMIT", 0).await.unwrap();
    assert_eq!(c.transaction(), None);
    assert_eq!(int(&rows(other.as_mut(), count).await[0][0]), 2);
    // DDL is part of a transaction in PostgreSQL.
    c.execute("BEGIN", 0).await.unwrap();
    assert_ne!(c.transaction(), Some(open));
    c.execute("CREATE TABLE sondasql_tx_ddl (id int)", 0)
        .await
        .unwrap();
    c.execute("ROLLBACK", 0).await.unwrap();
    assert!(c.execute("SELECT * FROM sondasql_tx_ddl", 0).await.is_err());
    // Outside of a transaction nothing is guarded.
    c.execute("DROP TABLE sondasql_tx", 0).await.unwrap();
    c.close().await.unwrap();
    other.close().await.unwrap();
}

#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn long_results_stop_after_the_limit() {
    let (_, mut c) = connect().await;
    // Four hundred million rows, made while they are read.
    let long = "SELECT a, b FROM generate_series(1, 20000) a, generate_series(1, 20000) b";
    run_script(
        c.as_mut(),
        "DROP TABLE IF EXISTS sondasql_long; CREATE TABLE sondasql_long (id int);",
    )
    .await;
    for round in 0..6 {
        // Half of them in a transaction, which has to survive.
        let open = round % 2 == 1;
        if open {
            c.execute("BEGIN", 0).await.unwrap();
            c.execute("INSERT INTO sondasql_long VALUES (1)", 0)
                .await
                .unwrap();
        }
        let started = std::time::Instant::now();
        match c.execute(long, 5).await.expect("stopped").remove(0) {
            QueryOutcome::Rows {
                rows,
                truncated,
                stopped,
                ..
            } => {
                assert_eq!((rows.rows.len(), rows.columns.len()), (5, 2));
                assert!(truncated && stopped, "{round}");
            }
            other => panic!("{other:?}"),
        }
        assert!(started.elapsed().as_secs() < 10, "{round}");
        // The cancel stops nothing after it.
        for _ in 0..3 {
            c.execute("SELECT pg_sleep(0.02)", 1).await.unwrap();
        }
        if open {
            c.execute("COMMIT", 0).await.unwrap();
        }
    }
    assert_eq!(
        int(&rows(c.as_mut(), "SELECT count(*) FROM sondasql_long").await[0][0]),
        3
    );
    // A function that writes runs for every row: nothing is cut off.
    run_script(
        c.as_mut(),
        "CREATE OR REPLACE FUNCTION sondasql_touch(n int) RETURNS int LANGUAGE sql AS \
         'INSERT INTO sondasql_long VALUES (n) RETURNING id';",
    )
    .await;
    let outcome = c
        .execute(
            "SELECT sondasql_touch(n) FROM generate_series(1, 12000) n",
            5,
        )
        .await
        .unwrap()
        .remove(0);
    assert!(matches!(
        outcome,
        QueryOutcome::Rows {
            total: 12000,
            stopped: false,
            ..
        }
    ));
    assert_eq!(
        int(&rows(c.as_mut(), "SELECT count(*) FROM sondasql_long").await[0][0]),
        12003
    );
    run_script(
        c.as_mut(),
        "DROP FUNCTION sondasql_touch(int); DROP TABLE sondasql_long;",
    )
    .await;
    c.close().await.unwrap();
}

#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn an_edited_row_keeps_its_place() {
    let (target, mut c) = connect().await;
    run_script(
        c.as_mut(),
        "DROP TABLE IF EXISTS sondasql_order;
         CREATE TABLE sondasql_order (a int, b int, n int, PRIMARY KEY (a, b));
         INSERT INTO sondasql_order SELECT 1, g, 0 FROM generate_series(1, 5) g;
         UPDATE sondasql_order SET n = 1 WHERE b = 2;",
    )
    .await;
    let query = PageQuery {
        database: format!("{}.public", target.database),
        table: "sondasql_order".into(),
        filter: None,
        order: None,
        key: vec!["a".into(), "b".into()],
        dump: None,
        offset: 0,
        limit: 10,
    };
    let page = c.select_page(&query).await.unwrap();
    let order: Vec<i64> = page.rows.rows.iter().map(|row| int(&row[1])).collect();
    assert_eq!(order, [1, 2, 3, 4, 5]);
    run_script(c.as_mut(), "DROP TABLE sondasql_order;").await;
    c.close().await.unwrap();
}

#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn exports_read_every_row_once_from_one_moment() {
    let (target, mut c) = connect().await;
    let (_, mut other) = connect().await;
    let namespace = format!("{}.public", target.database);
    for (columns, values) in [
        ("id int PRIMARY KEY", "n"),
        (
            "k text, m int, PRIMARY KEY (k, m)",
            "chr(97 + n % 5) || ' é', n",
        ),
        ("u uuid PRIMARY KEY", "md5(n::text)::uuid"),
        ("b char(6) PRIMARY KEY", "n::text"),
        (
            "t timestamptz PRIMARY KEY",
            "now() + n * interval '1 minute'",
        ),
        ("n int", "n"),
    ] {
        run_script(
            other.as_mut(),
            &format!(
                "DROP TABLE IF EXISTS sondasql_chunks; CREATE TABLE sondasql_chunks ({columns}); \
                 INSERT INTO sondasql_chunks SELECT {values} FROM generate_series(1, 3500) n;"
            ),
        )
        .await;
        let mut out = Vec::new();
        sondasql_core::dump::run(
            c.as_mut(),
            PostgresDriver.dialect(),
            &sondasql_core::dump::ExportJob::Csv {
                database: namespace.clone(),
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
        assert_eq!((lines.len(), unique.len()), (3500, 3500), "{columns}");
    }
    let seen = "SELECT count(*) FROM sondasql_chunks";
    c.begin_snapshot(&namespace).await.unwrap();
    assert_eq!(int(&rows(c.as_mut(), seen).await[0][0]), 3500);
    run_script(other.as_mut(), "DELETE FROM sondasql_chunks;").await;
    assert_eq!(int(&rows(c.as_mut(), seen).await[0][0]), 3500);
    c.end_snapshot(&namespace).await.unwrap();
    assert_eq!(int(&rows(c.as_mut(), seen).await[0][0]), 0);
    run_script(other.as_mut(), "DROP TABLE sondasql_chunks;").await;
}

/// The cells of a row read the same twice, whatever their type, so saving
/// finds a change only where there is one.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn checks_of_edits_read_what_the_page_showed() {
    use std::collections::BTreeSet;

    use sondasql_core::edit::{same, Edits};
    let (target, mut c) = connect().await;
    run_script(
        c.as_mut(),
        "DROP TABLE IF EXISTS sondasql_care;
         CREATE TABLE sondasql_care (id int PRIMARY KEY, c char(5), f real, d double precision,
           j json, jb jsonb, x xml, p point, t timestamptz, b bytea, o boolean, a int[], m money, i interval);
         INSERT INTO sondasql_care VALUES (1, 'ab', 0.1, 'NaN', '{\"a\":  1}', '{\"a\": 1}', '<a/>',
           '(1,2)', now(), '\\x00ff', true, '{1,2}', 3, '1 day');",
    )
    .await;
    let namespace = format!("{}.public", target.database);
    let page = c
        .select_page(&PageQuery {
            database: namespace.clone(),
            table: "sondasql_care".into(),
            filter: None,
            order: None,
            key: vec!["id".into()],
            dump: None,
            offset: 0,
            limit: 10,
        })
        .await
        .unwrap()
        .rows;
    let mut edits = Edits::default();
    for column in 1..page.columns.len() {
        edits.set(&page, 0, column, Some(Value::Null));
    }
    let checks = edits.checks(
        &page,
        &["id".into()],
        &BTreeSet::new(),
        PostgresDriver.dialect(),
        &namespace,
        "sondasql_care",
    );
    assert_eq!(checks.len(), 1);
    c.execute("BEGIN", 0).await.unwrap();
    let now = rows(c.as_mut(), &checks[0].sql).await;
    assert_eq!(now[0].len(), 13);
    for (k, (now, was)) in now[0].iter().zip(&checks[0].values).enumerate() {
        assert!(
            same(now, was),
            "{}: {now:?} {was:?}",
            page.columns[k + 1].name
        );
    }
    c.execute("ROLLBACK", 0).await.unwrap();
    run_script(c.as_mut(), "DROP TABLE sondasql_care;").await;
}

/// One statement reads the same rows as pages do, and can stop.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn a_table_is_read_at_once() {
    let (target, mut c) = connect().await;
    run_script(
        c.as_mut(),
        "DROP TABLE IF EXISTS sondasql_at_once;
         CREATE TABLE sondasql_at_once (n int, f double precision, d numeric(6,2), s text, b bytea,
           t timestamptz, j jsonb, o boolean, a int[]);
         INSERT INTO sondasql_at_once SELECT g, g / 7.0, g % 100, 'Żółć ' || g, '\\x00ff', now(), '[1]',
           g % 2 = 0, NULL FROM generate_series(1, 2500) g;",
    )
    .await;
    let namespace = format!("{}.public", target.database);
    let ns = namespace.as_str();
    // Without a snapshot there is no cursor.
    assert!(!c
        .read_table(ns, "sondasql_at_once", None, 10, &mut |_| true)
        .await
        .unwrap());
    c.begin_snapshot(ns).await.unwrap();
    let page = c
        .select_page(&PageQuery {
            database: ns.into(),
            table: "sondasql_at_once".into(),
            filter: None,
            order: None,
            key: Vec::new(),
            dump: None,
            offset: 0,
            limit: 10_000,
        })
        .await
        .unwrap()
        .rows;
    let mut parts: Vec<sondasql_core::ResultSet> = Vec::new();
    let mut take = |part| {
        parts.push(part);
        true
    };
    assert!(c
        .read_table(ns, "sondasql_at_once", None, 1000, &mut take)
        .await
        .unwrap());
    assert_eq!(parts[0].columns, page.columns);
    let read: Vec<_> = parts.into_iter().flat_map(|p| p.rows).collect();
    assert_eq!(read.len(), 2500);
    assert_eq!(read, page.rows);
    let mut left = 2;
    let mut take = |_| {
        left -= 1;
        left > 0
    };
    assert!(c
        .read_table(ns, "sondasql_at_once", None, 1000, &mut take)
        .await
        .unwrap());
    assert_eq!(left, 0);
    c.end_snapshot(ns).await.unwrap();
    run_script(c.as_mut(), "DROP TABLE sondasql_at_once;").await;
}

/// What the statements of the objects do not show: sequences and their
/// counters, row level security, triggers that are off, and privileges.
async fn hidden_state(c: &mut dyn Connection, schema: &str) -> Vec<String> {
    let sql = r#"
        SELECT 'sequence ' || concat_ws(' ', s.relname, format_type(q.seqtypid, NULL), q.seqstart, q.seqincrement,
            q.seqmin, q.seqmax, q.seqcache, q.seqcycle, p.last_value, d.deptype, d.refobjid::regclass::text, d.refobjsubid) AS s
        FROM pg_sequence q JOIN pg_class s ON s.oid = q.seqrelid JOIN pg_sequences p ON p.sequencename = s.relname AND p.schemaname = '{s}'
        LEFT JOIN pg_depend d ON d.classid = 'pg_class'::regclass AND d.objid = s.oid AND d.deptype IN ('a', 'i') AND d.refclassid = 'pg_class'::regclass
        WHERE s.relnamespace = '{s}'::regnamespace
        UNION ALL SELECT 'policy ' || concat_ws(' ', tablename, policyname, permissive, roles, cmd, qual, '/', with_check) FROM pg_policies WHERE schemaname = '{s}'
        UNION ALL SELECT 'rows ' || concat_ws(' ', relname, relrowsecurity, relforcerowsecurity) FROM pg_class
        WHERE relnamespace = '{s}'::regnamespace AND relkind IN ('r', 'p')
        UNION ALL SELECT 'trigger ' || concat_ws(' ', c.relname, t.tgname, t.tgenabled) FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid
        WHERE c.relnamespace = '{s}'::regnamespace AND NOT t.tgisinternal
        UNION ALL SELECT 'may ' || concat_ws(' ', x.name, g.grantee::regrole, g.privilege_type, g.is_grantable) FROM (
            SELECT 'schema' AS name, nspowner AS own, nspacl AS acl FROM pg_namespace WHERE nspname = '{s}'
            UNION ALL SELECT relname, relowner, coalesce(relacl, acldefault((CASE relkind WHEN 'S' THEN 's' ELSE 'r' END)::"char", relowner)) FROM pg_class
            WHERE relnamespace = '{s}'::regnamespace AND relkind IN ('r', 'p', 'v', 'm', 'S')
            UNION ALL SELECT c.relname || '.' || a.attname, c.relowner, a.attacl FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid
            WHERE c.relnamespace = '{s}'::regnamespace AND a.attacl IS NOT NULL
            UNION ALL SELECT proname || '()', proowner, coalesce(proacl, acldefault('f', proowner)) FROM pg_proc WHERE pronamespace = '{s}'::regnamespace
            UNION ALL SELECT typname, typowner, coalesce(typacl, acldefault('T', typowner)) FROM pg_type WHERE typnamespace = '{s}'::regnamespace AND typtype IN ('e', 'd')
        ) x CROSS JOIN LATERAL aclexplode(x.acl) g WHERE g.grantee <> x.own
        ORDER BY 1"#
        .replace("{s}", schema);
    rows(c, &sql)
        .await
        .iter()
        .map(|r| r[0].to_text().replace(schema, "{s}"))
        .collect()
}

/// A dump of a database with everything that is easy to lose comes back
/// whole, in another schema too.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn hard_databases_round_trip() {
    use sondasql_core::dump::{self, DumpOptions, ExportJob};
    use sondasql_core::import::{self, ImportOptions};

    let (target, mut c) = connect().await;
    let dialect = PostgresDriver.dialect();
    let modern = rows(c.as_mut(), "SHOW server_version_num").await[0][0]
        .to_text()
        .parse::<i64>()
        .unwrap()
        >= 180_000;
    schema(c.as_mut(), "sondasql_hard_b", "").await;
    // Roles are of the whole server; without the right to make one, there
    // are only the privileges of everyone.
    let has_role = "SELECT 1 FROM pg_roles WHERE rolname = 'sondasql_hard_role'";
    if rows(c.as_mut(), has_role).await.is_empty() {
        let _ = c.execute("CREATE ROLE sondasql_hard_role", 1).await;
    }
    let role = if rows(c.as_mut(), has_role).await.is_empty() {
        "PUBLIC"
    } else {
        "sondasql_hard_role"
    };
    schema(
        c.as_mut(),
        "sondasql_hard_a",
        r#"
        SET search_path TO sondasql_hard_a;
        CREATE FUNCTION next_code(a int) RETURNS text LANGUAGE sql IMMUTABLE AS $$ SELECT 'c' || a::text $$;
        CREATE TABLE types (id int PRIMARY KEY, si smallint, bi bigint, n numeric, n2 numeric(40,20), r real, d double precision,
            m money, t text, vc varchar(20), ch char(5), b bytea, ts timestamp, tz timestamptz, da date, ti time, tt timetz,
            iv interval, bo boolean, u uuid, i inet, ci cidr, ma macaddr, bt bit(3), vb varbit, j json, jb jsonb, ia int[], ta text[],
            p point, r4 int4range, x xml, tv tsvector, o oid, "select" int, "Up ""q" text);
        INSERT INTO types VALUES
            (1, -32768, -9223372036854775808, 'NaN', 12345678901234567890.12345678901234567890, 'Infinity', '-Infinity', 12.34,
             E'Zażółć 😀 ''"\\ \t\r\n;', 'x\y', 'ab', '\x00ff5c27', 'infinity', '-infinity', 'infinity', '24:00:00', '12:00:00+02',
             '1 year -2 months 3 days 04:05:06.789', true, '00000000-0000-0000-0000-000000000001', '::1/64', '10.0.0.0/8', '08:00:2b:01:02:03',
             B'101', B'', '{"a":  "\\\"ż"}', '{"b": [1, null]}', '{1,NULL,3}', '{"a,b","c\"d",NULL,"NULL",""}', '(1,2)', '[1,5)', '<a>ż</a>', 'a b', 42, 1, 'up'),
            (2, 32767, 9223372036854775807, 1e-100, NULL, 3.4028235e38, 1.7976931348623157e308, -1, '', '', '', '', '0044-03-15 12:00:00 BC',
             '2024-10-27 02:30:00+01', '4713-01-01 BC', '00:00:00', NULL, '-1 days', false, NULL, NULL, NULL, NULL, NULL, B'1', 'null', 'null', '{}', '{}',
             NULL, 'empty', NULL, '', NULL, NULL, NULL),
            (3, NULL, NULL, 0, NULL, 0.1, 5e-324, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL,
             NULL, NULL, NULL, NULL, NULL, NULL, NULL, '{{1,2},{3,4}}', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);
        CREATE TABLE gen (a int, twice int GENERATED ALWAYS AS (a * 2) STORED, id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, code text DEFAULT next_code(5));
        INSERT INTO gen (a) VALUES (1), (2);
        CREATE TABLE "We""ird 'n" ("a b" int, "x""y" text DEFAULT 'it''s', CHECK ("a b" > 0));
        INSERT INTO "We""ird 'n" VALUES (1, 'x'), (NULL, NULL);
        CREATE INDEX "i ""1" ON "We""ird 'n" (("a b" + 1)) WHERE "a b" > 5;
        COMMENT ON TABLE "We""ird 'n" IS 'co''mment \ ;';
        COMMENT ON COLUMN gen.a IS 'col''umn';
        CREATE TABLE child (id int, pid int CONSTRAINT "fk 1" REFERENCES gen (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED);
        INSERT INTO child VALUES (1, 1), (2, NULL);
        CREATE TABLE parted (id int, y int) PARTITION BY RANGE (y);
        CREATE TABLE parted_low PARTITION OF parted FOR VALUES FROM (0) TO (10);
        CREATE TABLE parted_high PARTITION OF parted FOR VALUES FROM (10) TO (100);
        INSERT INTO parted VALUES (1, 5), (2, 50);
        CREATE TABLE keyed (id int GENERATED BY DEFAULT AS IDENTITY, y int, note text DEFAULT 'n', PRIMARY KEY (id, y)) PARTITION BY LIST (y);
        CREATE INDEX keyed_note ON keyed (note);
        CREATE TABLE a_keyed_one PARTITION OF keyed FOR VALUES IN (1);
        CREATE TABLE keyed_rest PARTITION OF keyed DEFAULT PARTITION BY HASH (id);
        CREATE TABLE keyed_rest_0 PARTITION OF keyed_rest FOR VALUES WITH (MODULUS 1, REMAINDER 0);
        INSERT INTO keyed (y) VALUES (1), (2), (3);
        CREATE TABLE to_keyed (id int, y int, FOREIGN KEY (id, y) REFERENCES keyed (id, y));
        INSERT INTO to_keyed VALUES (1, 1);
        CREATE TABLE "x
DROP TABLE base;
-- " (a int);
        CREATE FUNCTION "y
DROP TABLE base;
-- "() RETURNS int LANGUAGE sql AS 'SELECT 1';
        CREATE TABLE base (a int, b text);
        CREATE TABLE a_heir (c int) INHERITS (base);
        INSERT INTO base VALUES (1, 'base');
        INSERT INTO a_heir VALUES (2, 'heir', 3);
        CREATE UNLOGGED TABLE quick (a int) WITH (fillfactor = 70);
        CREATE VIEW b_base AS SELECT id, a FROM gen;
        CREATE VIEW a_view WITH (security_barrier=true) AS SELECT id, next_code(a) AS code FROM b_base;
        COMMENT ON VIEW a_view IS 'a view';
        CREATE MATERIALIZED VIEW mat AS SELECT id FROM a_view;
        CREATE UNIQUE INDEX mat_id ON mat (id);
        CREATE FUNCTION rows_of() RETURNS SETOF b_base LANGUAGE sql AS $$ SELECT * FROM b_base; $$;
        CREATE FUNCTION trg() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.a := NEW.a + 1; RETURN NEW; END $$;
        CREATE TRIGGER t1 BEFORE INSERT ON gen FOR EACH ROW EXECUTE FUNCTION trg();
        CREATE TRIGGER t1 BEFORE INSERT ON quick FOR EACH ROW EXECUTE FUNCTION trg();
        CREATE FUNCTION keep() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$;
        CREATE TRIGGER t2 AFTER INSERT ON keyed FOR EACH ROW EXECUTE FUNCTION keep();
        CREATE PROCEDURE p(INOUT a int) LANGUAGE plpgsql AS $$ BEGIN a := a + 1; END $$;
        RESET search_path
        "#,
    )
    .await;
    let hidden = r#"
        SET search_path TO sondasql_hard_a;
        CREATE SEQUENCE "Odd ""numbers" AS smallint INCREMENT BY 5 START WITH 10 MAXVALUE 1000 CACHE 3 CYCLE;
        CREATE TABLE counted (id serial PRIMARY KEY, odd int DEFAULT nextval('"Odd ""numbers"'), loose bigserial,
            down int GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME going_down INCREMENT BY -2 START WITH -10), n numeric DEFAULT 1);
        ALTER SEQUENCE "Odd ""numbers" OWNED BY counted.odd;
        ALTER TABLE counted ALTER loose DROP NOT NULL;
        CREATE SEQUENCE for_text OWNED BY counted.n;
        ALTER TABLE counted ALTER n SET DEFAULT nextval('for_text');
        INSERT INTO counted DEFAULT VALUES; INSERT INTO counted DEFAULT VALUES; INSERT INTO counted DEFAULT VALUES;
        DELETE FROM counted WHERE id > 1;
        CREATE TABLE never (id int GENERATED BY DEFAULT AS IDENTITY (START WITH 1000));
        CREATE TYPE mood AS ENUM ('a', 'b');
        CREATE TABLE guarded (a int, b text);
        INSERT INTO guarded VALUES (1, 'it''s'), (2, 'x');
        CREATE POLICY "see it" ON guarded FOR SELECT TO ROLE USING (b <> 'it''s' AND next_code(a) <> '');
        CREATE POLICY everyone ON guarded AS RESTRICTIVE USING (a > 0) WITH CHECK (a > 1);
        ALTER TABLE guarded ENABLE ROW LEVEL SECURITY;
        ALTER TABLE guarded FORCE ROW LEVEL SECURITY;
        ALTER TABLE gen DISABLE TRIGGER t1;
        ALTER TABLE keyed ENABLE ALWAYS TRIGGER t2;
        GRANT USAGE ON SCHEMA sondasql_hard_a TO ROLE;
        GRANT SELECT, INSERT ON guarded, a_view, mat TO ROLE;
        GRANT UPDATE (b), SELECT (a) ON guarded TO ROLE;
        GRANT ALL ON "We""ird 'n" TO ROLE;
        GRANT SELECT ON parted TO PUBLIC;
        GRANT USAGE ON SEQUENCE "Odd ""numbers", counted_id_seq TO ROLE;
        REVOKE ALL ON FUNCTION next_code(int) FROM PUBLIC;
        GRANT EXECUTE ON FUNCTION next_code(int) TO ROLE;
        REVOKE ALL ON PROCEDURE p(int) FROM PUBLIC;
        REVOKE ALL ON TYPE mood FROM PUBLIC;
        "#
    .replace("ROLE;", &format!("{role};"))
    .replace("TO ROLE ", &format!("TO {role} "));
    run_script(c.as_mut(), &hidden).await;
    if role != "PUBLIC" {
        run_script(
            c.as_mut(),
            "GRANT DELETE ON guarded TO sondasql_hard_role WITH GRANT OPTION",
        )
        .await;
    }
    c.execute("RESET search_path", 1).await.unwrap();
    if modern {
        run_script(
            c.as_mut(),
            "CREATE TABLE sondasql_hard_a.virt (a int, v int GENERATED ALWAYS AS (a + 1) VIRTUAL);
             INSERT INTO sondasql_hard_a.virt (a) VALUES (1)",
        )
        .await;
    }

    // The same names in `public`, which every search path has.
    let clear_public = r#"
        DROP TABLE IF EXISTS public.quick CASCADE; DROP VIEW IF EXISTS public.b_base;
        DROP SEQUENCE IF EXISTS public."Odd ""numbers"; DROP TYPE IF EXISTS public.mood CASCADE
        "#;
    run_script(
        c.as_mut(),
        &format!(
            r#"{clear_public};
            CREATE TABLE public.quick (a int); CREATE VIEW public.b_base AS SELECT 1 AS a;
            CREATE SEQUENCE public."Odd ""numbers"; CREATE TYPE public.mood AS ENUM ('b');
            CREATE FUNCTION public.mood_text(public.mood) RETURNS text LANGUAGE sql AS 'SELECT $1::text'"#
        ),
    )
    .await;
    let mut wrong = Vec::new();
    for to in ["sondasql_hard_b", "sondasql_hard_a"] {
        let ns = namespace(&target.database, "sondasql_hard_a");
        let there = namespace(&target.database, to);
        let mut exporter = PostgresDriver.connect(&params(&target)).await.unwrap();
        let mut out = Vec::new();
        dump::run(
            exporter.as_mut(),
            dialect,
            &ExportJob::Sql {
                database: ns.clone(),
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
            std::fs::write(format!("{path}-postgres.sql"), &script).unwrap();
        }
        let objects = c.list_objects(&ns).await.unwrap();
        let hidden = hidden_state(c.as_mut(), "sondasql_hard_a").await;
        let mut before = Vec::new();
        for object in &objects {
            let create = c
                .create_statement(&ns, &object.name, object.kind)
                .await
                .unwrap();
            let data = if matches!(object.kind, ObjectKind::Table | ObjectKind::View) {
                let name = format!("sondasql_hard_a.\"{}\"", object.name.replace('"', "\"\""));
                format!(
                    "{:?}",
                    rows(
                        c.as_mut(),
                        &format!("SELECT x::text FROM {name} x ORDER BY 1")
                    )
                    .await
                )
            } else {
                String::new()
            };
            before.push((create, data));
        }
        let mut importer = PostgresDriver.connect(&params(&target)).await.unwrap();
        let result = import::run(
            importer.as_mut(),
            import::Source::new(
                std::io::Cursor::new(script.clone().into_bytes()),
                script.len() as u64,
            ),
            &ImportOptions {
                database: Some(there.clone()),
                stop_on_error: false,
                syntax: SqlSyntax::Postgres,
                ..ImportOptions::default()
            },
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .await
        .expect("import");
        importer.close().await.unwrap();
        wrong.extend(
            result
                .issues
                .iter()
                .map(|i| format!("{to}: {} in {:?}", i.message, i.statement)),
        );
        let public =
            "SELECT (SELECT count(*) FROM public.quick) + (SELECT count(*) FROM public.b_base) \
             + nextval('public.\"Odd \"\"numbers\"') * 0 + length(public.mood_text('b'))";
        if let Err(error) = c.execute(public, 1).await {
            wrong.push(format!("{to}: the schema public lost something: {error}"));
        }
        let copied = c.list_objects(&there).await.unwrap();
        if copied != objects {
            wrong.push(format!("{to}: {objects:?}\n  became {copied:?}"));
        }
        let now = hidden_state(c.as_mut(), to).await;
        for (list, other, word) in [(&hidden, &now, "lost"), (&now, &hidden, "new")] {
            wrong.extend(
                list.iter()
                    .filter(|line| !other.contains(line))
                    .map(|line| format!("{to}: {word}: {line}")),
            );
        }
        // Not among the objects: every trigger, with its table.
        let mut triggers = Vec::new();
        for schema in ["sondasql_hard_a", to] {
            let sql = format!(
                "SELECT c.relname::text, t.tgname::text FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
                 WHERE NOT t.tgisinternal AND c.relnamespace = '{schema}'::regnamespace ORDER BY 1, 2"
            );
            triggers.push(rows(c.as_mut(), &sql).await);
        }
        if triggers[0] != triggers[1] || triggers[0].len() < 3 {
            wrong.push(format!("{to}: triggers {triggers:?}"));
        }
        for (object, (create, data)) in objects.iter().zip(before) {
            let now = c
                .create_statement(&there, &object.name, object.kind)
                .await
                .unwrap_or_else(|e| e.to_string());
            if now.replace(to, "sondasql_hard_a") != create {
                wrong.push(format!("{to}: {create}\n  became {now}"));
            }
            if !data.is_empty() {
                let name = format!("{to}.\"{}\"", object.name.replace('"', "\"\""));
                let sql = format!("SELECT x::text FROM {name} x ORDER BY 1");
                let now = match c.execute(&sql, 1000).await {
                    Ok(outcomes) => match outcomes.into_iter().next() {
                        Some(QueryOutcome::Rows { rows, .. }) => format!("{:?}", rows.rows),
                        other => format!("{other:?}"),
                    },
                    Err(e) => e.to_string(),
                };
                if now != data {
                    wrong.push(format!("{to}.{}: {data}\n  became {now}", object.name));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    run_script(c.as_mut(), clear_public).await;
    run_script(
        c.as_mut(),
        "DROP SCHEMA sondasql_hard_a CASCADE; DROP SCHEMA sondasql_hard_b CASCADE",
    )
    .await;
    if role != "PUBLIC" {
        run_script(c.as_mut(), "DROP ROLE sondasql_hard_role").await;
    }
}

/// `COPY` needs a second stream of data, which statements do not have: it
/// ends with an error, and the connection goes on.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn copy_with_a_stream_is_an_error() {
    let (_, mut c) = connect().await;
    run_script(
        c.as_mut(),
        "DROP TABLE IF EXISTS sondasql_copy; CREATE TABLE sondasql_copy (a int); INSERT INTO sondasql_copy VALUES (1)",
    )
    .await;
    for sql in [
        "COPY sondasql_copy FROM STDIN",
        "COPY sondasql_copy TO STDOUT",
    ] {
        let answer = tokio::time::timeout(std::time::Duration::from_secs(5), c.execute(sql, 10))
            .await
            .unwrap_or_else(|_| panic!("{sql} never ends"));
        let after = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            c.execute("SELECT count(*)::int FROM sondasql_copy", 10),
        )
        .await
        .unwrap_or_else(|_| panic!("the connection hangs after {sql}"));
        let error = answer.unwrap_err().to_string();
        assert!(error.contains("pg_dump --inserts"), "{error}");
        after.unwrap();
    }
    run_script(c.as_mut(), "DROP TABLE sondasql_copy").await;
}

/// A new row whose cells are all left to the server.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn rows_of_nothing_but_defaults() {
    use sondasql_core::edit::{statement, RowEdit};
    let (target, mut c) = connect().await;
    run_script(
        c.as_mut(),
        "DROP TABLE IF EXISTS sondasql_defaults; CREATE TABLE sondasql_defaults (id serial, a int DEFAULT 7)",
    )
    .await;
    let sql = statement(
        PostgresDriver.dialect(),
        &namespace(&target.database, "public"),
        "sondasql_defaults",
        &RowEdit::Insert { values: Vec::new() },
    );
    c.execute(&sql, 0).await.unwrap();
    let all = rows(c.as_mut(), "SELECT a FROM sondasql_defaults").await;
    assert_eq!(all, [[Value::Int(7)]]);
    run_script(c.as_mut(), "DROP TABLE sondasql_defaults").await;
}

/// Servers before 19 may read a backslash in a string as an escape. Values
/// stay values then, and a read-only session stays read-only.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn backslashes_do_not_end_strings_early() {
    let (target, mut c) = connect().await;
    if c.execute("SET standard_conforming_strings = off", 0)
        .await
        .is_err()
    {
        return;
    }
    let dialect = PostgresDriver.dialect();
    for text in ["\\", "a\\'; SELECT 2; --", "\\x41", "C:\\new"] {
        let sql = format!(
            "SELECT {}::text",
            dialect.literal(&Value::Text(text.into()))
        );
        let all = rows(c.as_mut(), &sql).await;
        assert_eq!(all, [[Value::Text(text.into())]], "{sql}");
    }
    let bytes = Value::Bytes(vec![0, 0x27, 0x5C, 255]);
    let all = rows(c.as_mut(), &format!("SELECT {}", dialect.literal(&bytes))).await;
    assert_eq!(all, [[bytes]]);

    run_script(
        c.as_mut(),
        "DROP TABLE IF EXISTS sondasql_strings; CREATE TABLE sondasql_strings AS SELECT 1 AS a",
    )
    .await;
    let mut reader = PostgresDriver
        .connect(&ConnectParams {
            read_only: true,
            ..params(&target)
        })
        .await
        .unwrap();
    let _ = reader
        .execute("SET standard_conforming_strings = off", 0)
        .await;
    // One string for the splitter, but more statements if `\'` is a quote.
    let sql = r"SELECT '\''; COMMIT; BEGIN READ WRITE; DELETE FROM sondasql_strings; COMMIT; --'";
    let _ = reader.execute(sql, 10).await;
    let left = rows(c.as_mut(), "SELECT a FROM sondasql_strings").await;
    assert_eq!(left.len(), 1);
    run_script(c.as_mut(), "DROP TABLE sondasql_strings").await;
}

/// The key of a table goes into `ORDER BY` and the changes of the data
/// card, which quote it: an index must name its columns as they are.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn index_columns_are_names_not_sql() {
    let (_, mut c) = connect().await;
    let name = "sondasql_test_keys";
    schema(
        c.as_mut(),
        name,
        r#"CREATE TABLE people ("Id" int, "or ""der" int, v text, PRIMARY KEY ("Id", "or ""der"));
           CREATE INDEX people_v ON people ("Id" DESC, lower(v))"#,
    )
    .await;
    let ns = namespace("testdb", name);
    let mut indexes = c.table_indexes(&ns, "people").await.unwrap();
    indexes.sort_by_key(|i| !i.primary);
    assert_eq!(indexes[0].columns, ["Id", "or \"der"]);
    assert_eq!(indexes[1].columns, ["Id DESC", "lower(v)"]);
    run_script(c.as_mut(), &format!("DROP SCHEMA {name} CASCADE")).await;
}

/// Rows written as CSV and read into an empty table are the same rows.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn csv_goes_out_and_in() {
    use sondasql_core::csv_import::{self, CsvFormat, CsvImport, Encoding, InsertMode};
    use sondasql_core::export::{csv, CsvOptions};
    let (_, mut c) = connect().await;
    let name = "sondasql_test_csv";
    schema(
        c.as_mut(),
        name,
        r#"CREATE TABLE "From" (id int PRIMARY KEY, b bytea, bits bit(4), t text, f float8, ts timestamptz,
             a text[], j jsonb, i interval, ok boolean, n numeric);
           CREATE TABLE "To" (LIKE "From" INCLUDING ALL);
           INSERT INTO "From" VALUES
             (1, '\x00ff27', '0101', E'a\r\n"b", c\\d', 0.1, '2024-02-29 01:02:03.000004+02', '{a,"b,c",NULL}', '{"a": "ż"}', '1 mon -3 days 04:05:06', true, 1.50),
             (2, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL),
             (3, '', '1111', '', 'NaN', 'infinity', '{}', '[]', '0', false, -0.0001)"#,
    )
    .await;
    let outcomes = c.execute(r#"SELECT * FROM "From" ORDER BY id"#, 100).await;
    let Some(QueryOutcome::Rows { rows: all, .. }) = outcomes.unwrap().pop() else {
        panic!("no rows");
    };
    let text = csv(
        &all,
        &CsvOptions {
            null: r"\N".into(),
            ..CsvOptions::default()
        },
    );
    let total = text.len() as u64;
    let summary = csv_import::run(
        c.as_mut(),
        PostgresDriver.dialect(),
        sondasql_core::import::Source::new(std::io::Cursor::new(text.into_bytes()), total),
        &CsvImport {
            format: CsvFormat {
                delimiter: ',',
                quote: Some('"'),
                header: true,
                encoding: Encoding::Utf8,
                sheet: None,
                decimal_comma: None,
            },
            database: namespace("testdb", name),
            table: "To".into(),
            columns: all.columns.iter().map(|c| Some(c.name.clone())).collect(),
            empty_as_null: false,
            null_text: r"\N".into(),
            mode: InsertMode::Insert,
            stop_on_error: true,
            create: Vec::new(),
        },
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap();
    assert_eq!(summary.rows, 3);
    let back = rows(c.as_mut(), r#"SELECT * FROM "To" ORDER BY id"#).await;
    assert_eq!(back, all.rows);
    run_script(c.as_mut(), &format!("DROP SCHEMA {name} CASCADE")).await;
}

/// `serial` is no type of a column that exists: the designer and the
/// comparison make its sequence and go on counting after the last row.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn columns_become_serial() {
    let (target, mut c) = connect().await;
    let name = "sondasql_test_serial";
    schema(
        c.as_mut(),
        name,
        r#"CREATE TABLE "My t" ("Id" int PRIMARY KEY, v text); INSERT INTO "My t" VALUES (41, 'a')"#,
    )
    .await;
    let ns = namespace(&target.database, name);
    let dialect = PostgresDriver.dialect();
    // Each step starts from what the server shows of the one before.
    for (to, next) in [
        ("serial", "42"),
        ("bigserial", "43"),
        ("integer", ""),
        ("serial", "44"),
    ] {
        let create = c
            .create_statement(&ns, "My t", ObjectKind::Table)
            .await
            .unwrap();
        let original = dialect.parse_table(&create).unwrap();
        let mut design = original.clone();
        design.columns[0].data_type = to.into();
        for statement in dialect.table_statements(&ns, Some(&original), &design) {
            c.execute(&statement, 1)
                .await
                .unwrap_or_else(|e| panic!("{to}: {e}\n{statement}"));
        }
        let insert = r#"INSERT INTO "My t" (v) VALUES ('b') RETURNING "Id""#;
        if next.is_empty() {
            assert!(c.execute(insert, 1).await.is_err(), "no counter is left");
        } else {
            assert_eq!(rows(c.as_mut(), insert).await[0][0].to_text(), next, "{to}");
        }
    }
    // An identity goes on after the last row too.
    let create = c
        .create_statement(&ns, "My t", ObjectKind::Table)
        .await
        .unwrap();
    let original = dialect.parse_table(&create).unwrap();
    let mut design = original.clone();
    design.columns[0].data_type = "integer".into();
    design.columns[0].auto_increment = true;
    for statement in dialect.table_statements(&ns, Some(&original), &design) {
        c.execute(&statement, 1)
            .await
            .unwrap_or_else(|e| panic!("identity: {e}\n{statement}"));
    }
    let insert = r#"INSERT INTO "My t" (v) VALUES ('b') RETURNING "Id""#;
    assert_eq!(rows(c.as_mut(), insert).await[0][0].to_text(), "45");
    run_script(c.as_mut(), &format!("DROP SCHEMA {name} CASCADE")).await;
}

/// The server lists the arguments of `f(integer, varchar)` as types only;
/// the editor saves the function without making names of them.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn functions_with_unnamed_arguments_are_saved() {
    let (target, mut c) = connect().await;
    let name = "sondasql_test_unnamed";
    schema(
        c.as_mut(),
        name,
        "CREATE FUNCTION f(integer, character varying, b double precision DEFAULT 1) RETURNS integer \
         LANGUAGE sql AS 'SELECT $1'",
    )
    .await;
    let ns = namespace(&target.database, name);
    let dialect = PostgresDriver.dialect();
    let object = c.list_objects(&ns).await.unwrap().remove(0);
    let create = c
        .create_statement(&ns, &object.name, ObjectKind::Function)
        .await
        .unwrap();
    let original = dialect.parse_object(ObjectKind::Function, &create).unwrap();
    let mut design = original.clone();
    design.body = "SELECT $1 + 1".into();
    assert_eq!(sondasql_core::objects::problems(&design), []);
    for s in dialect
        .object_statements(&ns, Some(&original), &design)
        .statements
    {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{e}\n{s}"));
    }
    let found = rows(
        c.as_mut(),
        &format!("SELECT {name}.f(1, 'x'), count(*) FROM pg_proc WHERE pronamespace = '{name}'::regnamespace"),
    )
    .await;
    assert_eq!(found[0], [Value::Int(2), Value::Int(1)]);
    run_script(c.as_mut(), &format!("DROP SCHEMA {name} CASCADE")).await;
}

/// Several tables may have a trigger of the same name: each is an object of
/// its own, and dropping or saving one leaves the others alone.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn triggers_of_the_same_name_are_told_apart() {
    let (target, mut c) = connect().await;
    let name = "sondasql_test_triggers";
    schema(
        c.as_mut(),
        name,
        r#"CREATE TABLE a (n int); CREATE TABLE b (n int); CREATE TABLE "C on 'd" (n int);
           CREATE TABLE parted (n int) PARTITION BY LIST (n);
           CREATE TABLE part PARTITION OF parted DEFAULT;
           CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$;
           CREATE TRIGGER t BEFORE INSERT ON a FOR EACH ROW EXECUTE FUNCTION f();
           CREATE TRIGGER t BEFORE INSERT ON b FOR EACH ROW EXECUTE FUNCTION f();
           CREATE TRIGGER t BEFORE INSERT ON "C on 'd" FOR EACH ROW EXECUTE FUNCTION f();
           CREATE TRIGGER single AFTER INSERT ON a FOR EACH ROW EXECUTE FUNCTION f();
           CREATE TRIGGER on_parts AFTER INSERT ON parted FOR EACH ROW EXECUTE FUNCTION f()"#,
    )
    .await;
    let ns = namespace(&target.database, name);
    let dialect = PostgresDriver.dialect();
    async fn triggers(c: &mut dyn Connection, ns: &str) -> Vec<String> {
        let objects = c.list_objects(ns).await.unwrap();
        objects
            .into_iter()
            .filter(|o| o.kind == ObjectKind::Trigger)
            .map(|o| o.name)
            .collect()
    }
    // The trigger of a partition belongs to its table's.
    assert_eq!(
        triggers(c.as_mut(), &ns).await,
        ["on_parts", "single", "t ON a", "t ON b", "t ON C on 'd"]
    );
    for (shown, table) in [
        ("t ON a", "a"),
        ("t ON b", "b"),
        ("t ON C on 'd", "C on 'd"),
    ] {
        let create = c
            .create_statement(&ns, shown, ObjectKind::Trigger)
            .await
            .unwrap();
        let design = dialect.parse_object(ObjectKind::Trigger, &create).unwrap();
        assert_eq!((design.name.as_str(), design.table.as_str()), ("t", table));
    }

    // One saved in the editor.
    let create = c
        .create_statement(&ns, "t ON b", ObjectKind::Trigger)
        .await
        .unwrap();
    let original = dialect.parse_object(ObjectKind::Trigger, &create).unwrap();
    let mut design = original.clone();
    design.timing = "AFTER".into();
    for s in dialect
        .object_statements(&ns, Some(&original), &design)
        .statements
    {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{e}\n{s}"));
    }
    for (shown, timing) in [("t ON a", "BEFORE"), ("t ON b", "AFTER")] {
        let create = c
            .create_statement(&ns, shown, ObjectKind::Trigger)
            .await
            .unwrap();
        assert!(create.contains(timing), "{create}");
    }

    // The name alone does not say which one to drop.
    let drop = |name: &str| dialect.drop_object(ObjectKind::Trigger, &ns, name);
    let error = c.execute(&drop("t"), 1).await.unwrap_err().to_string();
    assert!(error.contains("several tables"), "{error}");
    c.execute(&drop("t ON C on 'd"), 1).await.unwrap();
    c.execute(&drop("t ON a"), 1).await.unwrap();
    // The last one has its name for itself; the longer one still finds it.
    assert_eq!(triggers(c.as_mut(), &ns).await, ["on_parts", "single", "t"]);
    c.execute(&drop("t ON b"), 1).await.unwrap();
    c.execute(&drop("on_parts"), 1).await.unwrap();
    assert_eq!(triggers(c.as_mut(), &ns).await, ["single"]);
    run_script(c.as_mut(), &format!("DROP SCHEMA {name} CASCADE")).await;
}

/// Tables go to another schema, and never onto themselves; a foreign key to
/// a table that is not there is told and stops nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn tables_are_copied() {
    use sondasql_core::copy::{self, CopyError, CopyJob};
    use sondasql_core::dump::DumpContent;

    let (target, mut c) = connect().await;
    schema(c.as_mut(), "sondasql_copy_b", "").await;
    schema(
        c.as_mut(),
        "sondasql_copy_a",
        "CREATE TABLE sondasql_parent (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, big bytea);
         CREATE TABLE child (id serial PRIMARY KEY, p int REFERENCES sondasql_parent (id), note text);
         INSERT INTO sondasql_parent (big) SELECT decode(repeat('00ff275c', 50000), 'hex') FROM generate_series(1, 60);
         INSERT INTO child (p, note) VALUES (1, 'Zażółć ''\\ 😀'), (NULL, NULL);
         ALTER TABLE child ENABLE ROW LEVEL SECURITY; GRANT SELECT ON child TO PUBLIC;
         RESET search_path",
    )
    .await;
    let ns = |name: &str| namespace(&target.database, name);
    let job = |to: &str, content, objects: &[&str], replace| CopyJob {
        database: ns("sondasql_copy_a"),
        to_database: ns(to),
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
            ..params(&target)
        };
        copy::run(
            PostgresDriver.connect(&params(&target)).await.unwrap(),
            PostgresDriver.connect(&elsewhere).await.unwrap(),
            PostgresDriver.dialect(),
            job,
            |_| {},
            Default::default(),
        )
        .await
    };
    let failed = |result: Result<_, CopyError>| match result {
        Err(CopyError::Failed(issue)) => issue.message,
        other => panic!("{other:?}"),
    };
    let both = DumpContent::StructureAndData;
    let itself = failed(copy(job("sondasql_copy_a", both, &["child"], true)).await);
    assert!(itself.contains("onto themselves"), "{itself}");

    // Without its parent.
    let done = copy(job("sondasql_copy_b", both, &["child"], false))
        .await
        .unwrap();
    assert_eq!((done.objects, done.rows, done.issues.len()), (1, 2, 1));
    assert!(done.issues[0].message.contains("sondasql_parent"));
    let there = failed(copy(job("sondasql_copy_b", both, &[], false)).await);
    assert_eq!(there, "the target already has child");
    let done = copy(job("sondasql_copy_b", both, &[], true)).await.unwrap();
    assert_eq!((done.objects, done.rows, done.issues.len()), (2, 62, 0));
    let state = |s: &str| {
        format!(
            "SELECT (SELECT md5(string_agg(x::text, '' ORDER BY id)) FROM {s}.sondasql_parent x), \
             (SELECT string_agg(x::text, '' ORDER BY id) FROM {s}.child x), \
             (SELECT last_value FROM {s}.child_id_seq), (SELECT relrowsecurity::text FROM pg_class WHERE oid = '{s}.child'::regclass)"
        )
    };
    assert_eq!(
        rows(c.as_mut(), &state("sondasql_copy_a")).await,
        rows(c.as_mut(), &state("sondasql_copy_b")).await
    );
    let granted = "SELECT count(*) FROM pg_class WHERE oid = 'sondasql_copy_b.child'::regclass AND relacl IS NOT NULL";
    assert_eq!(int(&rows(c.as_mut(), granted).await[0][0]), 0);

    // Rows alone, into an empty table: the counter goes on after them.
    run_script(
        c.as_mut(),
        "TRUNCATE sondasql_copy_b.child RESTART IDENTITY; ALTER TABLE sondasql_copy_b.child DISABLE ROW LEVEL SECURITY",
    )
    .await;
    copy(job("sondasql_copy_b", DumpContent::Data, &["child"], false))
        .await
        .unwrap();
    run_script(
        c.as_mut(),
        "INSERT INTO sondasql_copy_b.child (note) VALUES ('next')",
    )
    .await;
    let last = rows(
        c.as_mut(),
        "SELECT max(id), count(*) FROM sondasql_copy_b.child",
    )
    .await;
    assert_eq!((int(&last[0][0]), int(&last[0][1])), (3, 3));
    run_script(
        c.as_mut(),
        "DROP SCHEMA sondasql_copy_a CASCADE; DROP SCHEMA sondasql_copy_b CASCADE",
    )
    .await;
}

#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn tables_of_the_relation_diagram() {
    let (target, mut c) = connect().await;
    for s in [
        "DROP SCHEMA IF EXISTS sondasql_erd CASCADE",
        "DROP SCHEMA IF EXISTS sondasql_erd_b CASCADE",
        "CREATE SCHEMA sondasql_erd",
        "CREATE SCHEMA sondasql_erd_b",
        "CREATE TABLE sondasql_erd_b.country (code text PRIMARY KEY)",
        "CREATE TABLE sondasql_erd.users (id int PRIMARY KEY, \"E mail\" text UNIQUE, nick text, \
         country text REFERENCES sondasql_erd_b.country, boss int REFERENCES sondasql_erd.users)",
        "CREATE UNIQUE INDEX ON sondasql_erd.users (nick) WHERE nick <> ''",
        "CREATE UNIQUE INDEX ON sondasql_erd.users (lower(nick))",
        "CREATE TABLE sondasql_erd.profiles (user_id int PRIMARY KEY \
         REFERENCES sondasql_erd.users ON DELETE CASCADE, bio varchar(20) NOT NULL)",
        "CREATE TABLE sondasql_erd.nothing ()",
        "CREATE VIEW sondasql_erd.nicks AS SELECT nick FROM sondasql_erd.users",
        "CREATE TABLE sondasql_erd.logs (day date, no int, PRIMARY KEY (day, no)) \
         PARTITION BY RANGE (day)",
        "CREATE TABLE sondasql_erd.logs_a PARTITION OF sondasql_erd.logs \
         FOR VALUES FROM ('2024-01-01') TO ('2025-01-01')",
        "CREATE TABLE sondasql_erd.lines (day date NOT NULL, no int, \
         FOREIGN KEY (day, no) REFERENCES sondasql_erd.logs (day, no))",
    ] {
        c.execute(s, 1).await.unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    let ns = format!("{}.sondasql_erd", target.database);
    let tables = c.database_tables(&ns).await.unwrap();
    let names: Vec<_> = tables.keys().map(String::as_str).collect();
    assert_eq!(names, ["lines", "logs", "nothing", "profiles", "users"]);
    assert!(tables["nothing"].columns.is_empty());
    let users = &tables["users"];
    assert_eq!(users.columns[1], ("E mail".into(), "text".into(), true));
    assert_eq!(tables["profiles"].columns[1].1, "character varying(20)");
    // Neither the partial index nor the one on an expression.
    assert_eq!(users.unique.len(), 2, "{:?}", users.unique);
    let by_table = c.table_foreign_keys(&ns, "users").await.unwrap();
    assert_eq!(users.keys, by_table);
    // Only the key itself, not those PostgreSQL keeps for the partitions.
    assert_eq!(tables["lines"].keys.len(), 1);
    assert_eq!(tables["lines"].keys[0].columns, ["day", "no"]);
    assert_eq!(tables["lines"].keys[0].referenced_table, "logs");
    let by_table = c.table_foreign_keys(&ns, "lines").await.unwrap();
    assert_eq!(tables["lines"].keys, by_table);

    let diagram = sondasql_core::diagram::Diagram::new(&ns, tables);
    let keys = |k: usize| &diagram.tables[k].keys;
    assert!(keys(3)[0].unique && !keys(3)[0].optional);
    assert!(!keys(0)[0].unique && keys(0)[0].optional);
    assert!(keys(4)
        .iter()
        .any(|k| k.key.referenced_database.ends_with(".sondasql_erd_b")));
    for s in [
        "DROP SCHEMA sondasql_erd CASCADE",
        "DROP SCHEMA sondasql_erd_b CASCADE",
    ] {
        c.execute(s, 1).await.unwrap();
    }
}

/// A table exported to Excel comes back the same from its sheet.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn excel_goes_out_and_in() {
    use sondasql_core::csv_import::{self, CsvImport, InsertMode};

    let (target, mut c) = connect().await;
    let name = "sondasql_excel";
    let columns = "id int PRIMARY KEY, name text, price numeric(12,4), part double precision, \
                   born date, at timestamp(3), took interval, yes boolean";
    schema(
        c.as_mut(),
        name,
        &format!(
            "CREATE TABLE excel_out ({columns}); CREATE TABLE excel_in ({columns});
             INSERT INTO excel_out VALUES
             (1, 'Zażółć 😀', 12345678.1234, 0.1::float8 + 0.2::float8, '2024-02-29', '2024-02-29 13:05:09.250', '26:05:09', true),
             (2, '0012', -0.5, 1e300, '1999-12-31', '2024-02-29 00:00:00', '00:00:00', false),
             (3, NULL, NULL, NULL, NULL, NULL, NULL, NULL)"
        ),
    )
    .await;
    let all = |table: &str| format!("SELECT * FROM {name}.{table} ORDER BY id");
    let outcome = c.execute(&all("excel_out"), 100).await.unwrap();
    let Some(sondasql_core::QueryOutcome::Rows { rows: out, .. }) = outcome.into_iter().next()
    else {
        panic!("no rows");
    };
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("out.xlsx");
    let (bytes, _) = sondasql_core::xlsx::workbook(&out, "excel_out").unwrap();
    std::fs::write(&file, bytes).unwrap();
    let preview = csv_import::preview(&file, None, Default::default()).unwrap();
    let plan = CsvImport {
        columns: preview.header.unwrap().into_iter().map(Some).collect(),
        format: preview.format,
        database: namespace(&target.database, name),
        table: "excel_in".into(),
        empty_as_null: true,
        null_text: String::new(),
        mode: InsertMode::Insert,
        stop_on_error: true,
        create: Vec::new(),
    };
    let summary = csv_import::run_sheet(
        c.as_mut(),
        PostgresDriver.dialect(),
        &file,
        &plan,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(summary.rows, 3);
    assert_eq!(rows(c.as_mut(), &all("excel_in")).await, out.rows);
    run_script(c.as_mut(), &format!("DROP SCHEMA {name} CASCADE")).await;
}

/// The script of a comparison makes the second table hold what the first
/// one does, whatever the types of the columns, and its counters go on.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn rows_are_compared() {
    use sondasql_core::data_compare::{self, CompareJob};

    let (target, mut from) = connect().await;
    let (_, mut to) = connect().await;
    let (one, two) = ("sondasql_rows_a", "sondasql_rows_b");
    let table = "CREATE TYPE mood AS ENUM ('sad', 'happy');
        CREATE TABLE things (id int GENERATED ALWAYS AS IDENTITY, code text, price numeric(12,4), free numeric,
          part double precision, small real, born date, at timestamp, seen timestamptz, took interval, yes boolean,
          uid uuid, doc jsonb, list int[], data bytea, feeling mood, number serial,
          twice int GENERATED ALWAYS AS (length(code)) STORED, PRIMARY KEY (id, code));";
    let row = |id: i32, code: &str, price: &str, seen: &str| {
        format!(
            "INSERT INTO things (id, code, price, free, part, small, born, at, seen, took, yes, uid, doc, list, data, feeling)
             OVERRIDING SYSTEM VALUE VALUES ({id}, '{code}', {price}, {price}, 0.1::float8 + 0.2::float8, 0.3, '2024-02-29',
             '2024-02-29 13:05:09.25', '{seen}', '1 day 26:05:09', true, '00000000-0000-0000-0000-00000000000{id}',
             '{{\"a\": [1, \"it''s\"]}}', '{{1,NULL,3}}', '\\x00ff27', 'happy');"
        )
    };
    let rows_a = [
        row(1, "same", "1.5", "2024-07-01 10:00:00+00"),
        row(2, "it''s", "2", "2024-07-01 10:00:00+00"),
        row(3, "Case", "3", "2024-07-01 10:00:00+00"),
        row(9, "new", "-0.0001", "infinity"),
    ];
    let rows_b = [
        row(1, "same", "1.50", "2024-07-01 12:00:00+02"),
        row(2, "it''s", "2.5", "2024-07-01 10:00:00+00"),
        row(3, "case", "3", "2024-07-01 10:00:00+00"),
    ];
    schema(from.as_mut(), one, &format!("{table}{}", rows_a.concat())).await;
    schema(from.as_mut(), two, &format!("{table}{}", rows_b.concat())).await;
    let job = CompareJob {
        database: namespace(&target.database, one),
        table: "things".into(),
        to_database: namespace(&target.database, two),
        to_table: "things".into(),
        key: Vec::new(),
        ignore: Vec::new(),
        delete_extra: true,
    };
    let dialect = PostgresDriver.dialect();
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
    .await;
    let result = result.unwrap();
    // Keys that differ in capitals are two rows here.
    assert_eq!(
        (result.added, result.changed, result.removed, result.same),
        (2, 1, 1, 1),
        "{:?}\n{}",
        result.rows,
        result.script
    );
    let (_, mut away) = connect().await;
    run_script(away.as_mut(), "SET TimeZone TO 'Asia/Tokyo'").await;
    run_script(away.as_mut(), &result.script).await;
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
    // `1.50` was left as it is: it is the same number.
    let trim = format!("UPDATE {two}.things SET free = trim_scale(free)");
    run_script(from.as_mut(), &trim).await;
    let all = |name: &str| format!("SELECT * FROM {name}.things ORDER BY id");
    let (a, b) = (
        rows(from.as_mut(), &all(one)).await,
        rows(from.as_mut(), &all(two)).await,
    );
    assert_eq!(a, b);
    // The next row gets a number of its own.
    let next = format!("INSERT INTO {two}.things (code) VALUES ('next') RETURNING id, number");
    let found = rows(away.as_mut(), &next).await;
    assert_eq!((int(&found[0][0]), int(&found[0][1])), (10, 5));

    // No primary key, or not the same one: a unique index tells the rows
    // apart. The identity of the second table stays as it is.
    run_script(
        from.as_mut(),
        &format!(
            "CREATE TABLE {one}.people (id int GENERATED ALWAYS AS IDENTITY, email text NOT NULL UNIQUE, name text);
             CREATE TABLE {two}.people (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, email text NOT NULL UNIQUE, name text);
             INSERT INTO {one}.people (email, name) VALUES ('a', 'Ada'), ('b', 'Bob'), ('c', 'Cyd');
             INSERT INTO {two}.people (email, name) VALUES ('z', 'Zoe'), ('b', 'Rob'), ('a', 'Ada')"
        ),
    )
    .await;
    let mut job = CompareJob {
        table: "people".into(),
        to_table: "people".into(),
        ..job
    };
    for (key, counts, statements) in [
        (vec![], (1, 1, 1, 1), 3),
        (vec!["email".into()], (0, 0, 0, 3), 0),
    ] {
        job.key = key;
        let (a, b) = (from.as_mut(), to.as_mut());
        let result = data_compare::run(a, b, dialect, &job, None, &mut |_| {}, &none)
            .await
            .unwrap();
        assert_eq!(
            (result.added, result.changed, result.removed, result.same),
            counts
        );
        assert_eq!((result.key, result.primary), (vec!["email".into()], false));
        assert_eq!(
            (result.numbered, result.statements),
            (vec!["id".into()], statements)
        );
        run_script(away.as_mut(), &result.script).await;
    }
    job.key = vec!["name".into()];
    run_script(
        away.as_mut(),
        &format!("INSERT INTO {two}.people (email) VALUES ('n')"),
    )
    .await;
    let (a, b) = (from.as_mut(), to.as_mut());
    let error = data_compare::run(a, b, dialect, &job, None, &mut |_| {}, &none)
        .await
        .unwrap_err();
    assert!(error.starts_with("a row has NULL"), "{error}");
    run_script(
        from.as_mut(),
        &format!("DROP SCHEMA {one} CASCADE; DROP SCHEMA {two} CASCADE"),
    )
    .await;
}

/// PostgreSQL has no statement for an aggregate: the one written here makes
/// the same one, also in another schema.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn aggregates_are_shown_and_dumped() {
    use sondasql_core::dump::{self, DumpOptions, ExportJob};
    use sondasql_core::import::{self, ImportOptions};
    use sondasql_core::sql::templates::Operation;

    let (target, mut c) = connect().await;
    let (one, two) = ("sondasql_agg", "sondasql agg 2");
    let ns = namespace(&target.database, one);
    let dialect = PostgresDriver.dialect();
    schema(
        c.as_mut(),
        one,
        "CREATE TYPE pair AS (a int, b int);
         CREATE FUNCTION a_step(s numeric, v numeric) RETURNS numeric LANGUAGE sql IMMUTABLE AS 'SELECT s + coalesce(v, 0)';
         CREATE FUNCTION a_back(s numeric, v numeric) RETURNS numeric LANGUAGE sql IMMUTABLE AS 'SELECT s - coalesce(v, 0)';
         CREATE FUNCTION z_end(s numeric) RETURNS text LANGUAGE sql IMMUTABLE AS 'SELECT ''= '' || s';
         CREATE FUNCTION z_end(s numeric, v numeric) RETURNS text LANGUAGE sql IMMUTABLE AS 'SELECT ''= '' || s';
         CREATE FUNCTION pairs(s pair[], v pair) RETURNS pair[] LANGUAGE sql IMMUTABLE AS 'SELECT array_append(s, v)';
         CREATE FUNCTION many(s int, VARIADIC v int[]) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT s + cardinality(v)';
         CREATE FUNCTION many_end(s internal, f float8) RETURNS float8 LANGUAGE internal AS 'percentile_cont_float8_final';
         CREATE AGGREGATE \"My total\"(amount numeric) (SFUNC = a_step, STYPE = numeric, INITCOND = '0', FINALFUNC = z_end,
           FINALFUNC_EXTRA, FINALFUNC_MODIFY = SHAREABLE, COMBINEFUNC = a_step, SSPACE = 64, PARALLEL = SAFE,
           MSFUNC = a_step, MINVFUNC = a_back, MSTYPE = numeric, MINITCOND = '0', MFINALFUNC = z_end);
         CREATE AGGREGATE how_many(*) (SFUNC = int8inc, STYPE = int8, INITCOND = '0');
         CREATE AGGREGATE smallest(int) (SFUNC = int4smaller, STYPE = int, SORTOP = <);
         CREATE AGGREGATE all_pairs(pair) (SFUNC = pairs, STYPE = pair[], INITCOND = '{}');
         CREATE AGGREGATE args(VARIADIC v int[]) (SFUNC = many, STYPE = int, INITCOND = '0');
         CREATE AGGREGATE middle(f float8 ORDER BY v float8) (SFUNC = ordered_set_transition, STYPE = internal, FINALFUNC = many_end);
         CREATE AGGREGATE my_rank(VARIADIC \"any\" ORDER BY VARIADIC \"any\") (SFUNC = ordered_set_transition_multi, STYPE = internal,
           FINALFUNC = rank_final, FINALFUNC_EXTRA, HYPOTHETICAL);
         CREATE TABLE numbers (n int);
         INSERT INTO numbers VALUES (3), (1), (2);
         CREATE VIEW totals AS SELECT \"My total\"(n) AS t, how_many(*) AS m, smallest(n) AS s FROM numbers;
         REVOKE ALL ON FUNCTION middle(float8, float8) FROM PUBLIC",
    )
    .await;
    // What the server knows of each, without the numbers of its objects.
    let known = |schema: &str| {
        format!(
            "SELECT p.proname::text, pg_get_function_arguments(p.oid), pg_get_function_result(p.oid), \
             p.proparallel::text, (p.proacl IS NULL)::text, a.aggkind::text, a.aggnumdirectargs::text, \
             replace(a.aggtransfn::oid::regproc::text, quote_ident(n.nspname) || '.', ''), replace(a.aggfinalfn::oid::regproc::text, quote_ident(n.nspname) || '.', ''), a.aggcombinefn::text, a.aggmtransfn::text, \
             a.aggminvtransfn::text, replace(a.aggmfinalfn::text, quote_ident(n.nspname) || '.', ''), a.aggfinalextra::text, a.aggmfinalextra::text, \
             a.aggfinalmodify::text, a.aggmfinalmodify::text, a.aggsortop::regoper::text, a.aggtranstype::regtype::text, \
             a.aggmtranstype::regtype::text, a.aggtransspace::text, a.agginitval, a.aggminitval \
             FROM pg_proc p JOIN pg_aggregate a ON a.aggfnoid = p.oid JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = '{schema}' ORDER BY p.proname"
        )
    };
    run_script(c.as_mut(), &format!("SET search_path TO {one}")).await;
    let before = rows(c.as_mut(), &known(one)).await;
    assert_eq!(before.len(), 7);

    let objects = c.list_objects(&ns).await.unwrap();
    let aggregates: Vec<&str> = objects
        .iter()
        .filter(|o| o.detail == sondasql_core::DETAIL_AGGREGATE)
        .map(|o| o.name.as_str())
        .collect();
    assert_eq!(
        aggregates,
        [
            "all_pairs(pair)",
            "args(integer[])",
            "how_many()",
            "middle(double precision, double precision)",
            "My total(numeric)",
            "my_rank(\"any\")",
            "smallest(integer)",
        ]
    );
    // The statement that is shown runs as it is.
    for name in &aggregates {
        let create = c
            .create_statement(&ns, name, ObjectKind::Function)
            .await
            .unwrap();
        assert!(create.contains("AGGREGATE sondasql_agg."), "{create}");
        assert!(dialect
            .parse_object(ObjectKind::Function, &create)
            .is_none());
        c.execute(&create, 0)
            .await
            .unwrap_or_else(|e| panic!("{create}\n{e}"));
    }
    assert_eq!(rows(c.as_mut(), &known(one)).await, before);

    for drop_objects in [false, true] {
        let mut out = Vec::new();
        let job = ExportJob::Sql {
            database: ns.clone(),
            options: DumpOptions {
                drop_objects,
                ..DumpOptions::default()
            },
        };
        let none = AtomicBool::new(false);
        dump::run(c.as_mut(), dialect, &job, &mut out, &mut |_| {}, &none)
            .await
            .expect("export");
        let script = String::from_utf8(out).unwrap();
        assert!(!script.contains("sondasql_agg."), "{script}");
        assert!(script.contains("-- aggregate \"how_many\"()\n"), "{script}");
        // Once into an empty schema, and once over what is there.
        run_script(
            c.as_mut(),
            &format!("DROP SCHEMA IF EXISTS \"{two}\" CASCADE; CREATE SCHEMA \"{two}\""),
        )
        .await;
        for _ in 0..if drop_objects { 2 } else { 1 } {
            let source = std::io::Cursor::new(script.clone().into_bytes());
            let options = ImportOptions {
                database: Some(namespace(&target.database, two)),
                stop_on_error: true,
                syntax: SqlSyntax::Postgres,
                ..ImportOptions::default()
            };
            let source = import::Source::new(source, script.len() as u64);
            import::run(c.as_mut(), source, &options, &mut |_| {}, &none)
                .await
                .unwrap_or_else(|e| panic!("import: {e:?}\n{script}"));
        }
        run_script(c.as_mut(), &format!("SET search_path TO \"{two}\"")).await;
        assert_eq!(rows(c.as_mut(), &known(two)).await, before, "{script}");
        assert_eq!(
            rows(c.as_mut(), "SELECT t, m, s FROM totals").await[0],
            [Value::Text("= 6".into()), Value::Int(3), Value::Int(1)]
        );
        run_script(c.as_mut(), &format!("SET search_path TO {one}")).await;
    }

    // Each can be dropped, and a bare name takes an aggregate too.
    run_script(c.as_mut(), "DROP VIEW totals").await;
    for name in aggregates.iter().copied().chain(["pairs"]) {
        let operation = Operation::DropRoutine {
            database: ns.clone(),
            name: name.into(),
            function: true,
        };
        for s in operation.statements(dialect) {
            c.execute(&s, 1)
                .await
                .unwrap_or_else(|e| panic!("{s}\n{e}"));
        }
    }
    assert!(rows(c.as_mut(), &known(one)).await.is_empty());
    run_script(
        c.as_mut(),
        &format!("DROP SCHEMA {one} CASCADE; DROP SCHEMA \"{two}\" CASCADE"),
    )
    .await;
}

/// The types found in a file take all its rows.
#[tokio::test]
#[ignore = "needs the DBDock PostgreSQL database"]
async fn a_file_becomes_a_table() {
    use sondasql_core::csv_import::{self, CsvFormat, CsvImport, InsertMode};
    use sondasql_core::design::{ColumnDesign, IndexColumn, IndexDesign, IndexKind, TableDesign};
    use sondasql_core::table_guess::{self, GuessOptions};

    let (target, mut c) = connect().await;
    let name = "sondasql_file";
    schema(c.as_mut(), name, "SELECT 1").await;
    let database = namespace(&target.database, name);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("people.csv");
    std::fs::write(
        &path,
        "nr,big,price,part,born,at,took,name,nothing\n\
         1,3000000000,1.25,1e10,2024-02-29,2024-02-29 10:00:00.250,10:30,Żółć 😀,\n\
         1,-1,12345,0.5,1999-12-31,1999-12-31,23:59:59.5,x,\n",
    )
    .unwrap();
    let options = GuessOptions {
        format: CsvFormat::default(),
        columns: 9,
        empty_as_null: true,
        null_text: String::new(),
    };
    let dialect = PostgresDriver.dialect();
    let guessed = table_guess::guess(&path, dialect, &options).unwrap();
    let id = ColumnDesign {
        name: "id".into(),
        data_type: "integer".into(),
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
            run_script(c.as_mut(), &format!("DROP TABLE {name}.\"From File\"")).await;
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
        let source = sondasql_core::import::Source::open(&path).unwrap();
        let load = csv_import::run_file(
            c.as_mut(),
            dialect,
            &path,
            source,
            &plan,
            &mut |_| {},
            &none,
        )
        .await;
        assert_eq!(load.is_ok(), fits, "{:?}", plan.create);
        let tables = format!("SELECT count(*) FROM pg_tables WHERE schemaname = '{name}'");
        assert_eq!(int(&rows(c.as_mut(), &tables).await[0][0]), i64::from(fits));
        if fits {
            let shown =
                format!("SELECT id, big, price, at, name FROM {name}.\"From File\" ORDER BY id");
            let found = rows(c.as_mut(), &shown).await;
            assert_eq!(
                found[1],
                [
                    Value::Int(2),
                    Value::Int(-1),
                    Value::Decimal("12345.00".into()),
                    Value::DateTime("1999-12-31 00:00:00".into()),
                    Value::Text("x".into())
                ]
            );
        }
    }
    run_script(c.as_mut(), &format!("DROP SCHEMA {name} CASCADE")).await;
}
