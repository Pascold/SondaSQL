//! The driver on real database files.

use std::sync::atomic::AtomicBool;

use sondasql_core::csv_import::{self, CsvFormat, CsvImport, Encoding, InsertMode};
use sondasql_core::data_compare::{self, CompareJob, DataComparison, RowChange};
use sondasql_core::design::{
    ColumnDesign, DefaultValue, IndexColumn, IndexDesign, IndexKind, TableDesign,
};
use sondasql_core::dump::{self, ExportJob};
use sondasql_core::edit::{statement, RowEdit};
use sondasql_core::sql::split::split_with;
use sondasql_core::sql::templates::Operation;
use sondasql_core::sql::SqlSyntax;
use sondasql_core::table_guess::{self, GuessOptions};
use sondasql_core::{
    ConnectParams, Connection, Driver, ObjectKind, PageQuery, QueryOutcome, SortOrder, Value,
};

use super::SqliteDriver;

const SCHEMA: &str = "
CREATE TABLE customers (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE, born TEXT);
CREATE TABLE orders (
  id INTEGER PRIMARY KEY,
  customer INTEGER NOT NULL REFERENCES customers (id) ON DELETE CASCADE,
  total REAL DEFAULT 0,
  note TEXT,
  data BLOB
);
CREATE INDEX orders_customer ON orders (customer);
CREATE VIEW big_orders AS SELECT * FROM orders WHERE total > 100;
CREATE TRIGGER orders_note AFTER INSERT ON orders WHEN new.note IS NULL BEGIN
  UPDATE orders SET note = 'none; yet' WHERE id = new.id;
END;
INSERT INTO customers (name, born) VALUES ('Ala', '1990-01-02'), ('Ola', NULL), ('O''Neil', '1985-05-06');
INSERT INTO orders (customer, total, note, data) VALUES (1, 150.5, 'first', X'00FF'), (1, 20, NULL, NULL), (2, 300, 'big', NULL);
";

async fn open(dir: &tempfile::TempDir) -> Box<dyn Connection> {
    let params = ConnectParams {
        host: dir.path().join("test.db").display().to_string(),
        ..ConnectParams::default()
    };
    SqliteDriver.connect(&params).await.expect("open")
}

async fn run_script(c: &mut dyn Connection, script: &str) {
    for s in split_with(script, SqlSyntax::Sqlite) {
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

#[tokio::test(flavor = "current_thread")]
async fn browsing_and_running() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    assert_eq!(c.server_info().product, sondasql_core::Product::Sqlite);
    run_script(c.as_mut(), SCHEMA).await;

    assert_eq!(c.list_databases().await.unwrap(), ["main"]);
    let objects: Vec<(String, ObjectKind)> = c
        .list_objects("main")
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
            ("orders_note".into(), ObjectKind::Trigger),
        ]
    );

    // The trigger ran: its body kept its semicolons.
    let notes = rows(c.as_mut(), "SELECT note FROM orders ORDER BY id").await;
    assert_eq!(notes[1][0], Value::Text("none; yet".into()));

    let columns = c.table_columns("main", "orders").await.unwrap();
    assert_eq!(columns.len(), 5);
    assert!(!columns[1].nullable);
    assert_eq!(columns[2].default.as_deref(), Some("0"));
    let indexes = c.table_indexes("main", "orders").await.unwrap();
    assert!(indexes[0].primary);
    assert_eq!(indexes[0].columns, ["id"]);
    assert_eq!(indexes[1].name, "orders_customer");
    let customer_indexes = c.table_indexes("main", "customers").await.unwrap();
    assert!(customer_indexes
        .iter()
        .any(|i| i.unique && i.columns == ["name"]));
    let keys = c.table_foreign_keys("main", "orders").await.unwrap();
    assert_eq!(keys[0].referenced_table, "customers");
    assert_eq!(keys[0].referenced_columns, ["id"]);
    assert_eq!(keys[0].on_delete, "CASCADE");
    let references = c.table_references("main", "customers").await.unwrap();
    assert_eq!(references.len(), 1, "{references:?}");
    assert_eq!(references[0].referenced_table, "orders");
    assert_eq!(references[0].columns, ["customer"]);
    assert_eq!(references[0].referenced_columns, ["id"]);
    assert!(c
        .table_references("main", "orders")
        .await
        .unwrap()
        .is_empty());
    let tables = c.database_tables("main").await.unwrap();
    assert_eq!(tables["orders"].keys, keys);
    assert_eq!(tables["orders"].columns.len(), 5);
    // Only unique indexes: the primary key and the one on the name.
    assert_eq!(tables["orders"].unique.len(), 1);
    assert_eq!(tables["customers"].unique.len(), 2);
    let create = c
        .create_statement("main", "orders", ObjectKind::Table)
        .await
        .unwrap();
    assert!(create.contains("CREATE INDEX orders_customer"), "{create}");

    let page = c
        .select_page(&PageQuery {
            database: "main".into(),
            table: "orders".into(),
            filter: Some("total > 10".into()),
            order: Some(SortOrder {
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
    assert_eq!(page.rows.rows.len(), 2);
    assert_eq!(page.rows.rows[0][2], Value::Float(300.0));
    assert_eq!(page.rows.rows[1][4], Value::Bytes(vec![0, 255]));
    assert_eq!(page.rows.columns[2].type_name, "REAL");

    let outcome = c
        .execute("INSERT INTO customers (name) VALUES ('Ewa')", 10)
        .await
        .unwrap();
    assert_eq!(
        outcome,
        [QueryOutcome::Affected {
            rows: 1,
            last_insert_id: Some(4),
            warnings: 0
        }]
    );
    let outcome = c.execute("SELECT * FROM customers", 2).await.unwrap();
    assert!(matches!(
        &outcome[0],
        QueryOutcome::Rows {
            truncated: true,
            total: 4,
            ..
        }
    ));
    let error = c
        .execute("SELECT * FROM missing_table", 10)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("no such table"), "{error}");
    let error = c
        .execute("INSERT INTO orders (customer) VALUES (99)", 10)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("FOREIGN KEY"), "{error}");

    // Edited rows by their primary key.
    let dialect = SqliteDriver.dialect();
    let update = statement(
        dialect,
        "main",
        "customers",
        &RowEdit::Update {
            key: vec![("id".into(), Value::Int(2))],
            set: vec![("born".into(), Value::Text("2000-12-31".into()))],
        },
    );
    c.execute(&update, 1).await.unwrap();
    let born = rows(c.as_mut(), "SELECT born FROM customers WHERE id = 2").await;
    assert_eq!(born[0][0], Value::Text("2000-12-31".into()));

    // Completion names and attached databases.
    let names = c.database_columns("main").await.unwrap();
    assert!(names.contains(&("orders".into(), "total".into())));
    let other = dir.path().join("other.db").display().to_string();
    c.execute(&format!("ATTACH DATABASE '{other}' AS other"), 1)
        .await
        .unwrap();
    c.execute("CREATE TABLE other.t (x)", 1).await.unwrap();
    assert_eq!(c.list_databases().await.unwrap(), ["main", "other"]);
    assert_eq!(c.list_objects("other").await.unwrap()[0].name, "t");
    c.use_database("other").await.unwrap();
    assert!(c.use_database("nope").await.is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn the_designer_changes_tables() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(c.as_mut(), SCHEMA).await;
    let dialect = SqliteDriver.dialect();

    // In place: a renamed and an added column.
    let create = c
        .create_statement("main", "customers", ObjectKind::Table)
        .await
        .unwrap();
    let original = dialect.parse_table(&create).expect("parsed");
    let mut design = original.clone();
    design.columns[2].name = "birthday".into();
    design.columns.push(ColumnDesign {
        name: "vip".into(),
        data_type: "integer".into(),
        nullable: false,
        default: DefaultValue::Expression("0".into()),
        ..ColumnDesign::default()
    });
    let statements = dialect.table_statements("main", Some(&original), &design);
    assert!(
        statements.iter().all(|s| s.starts_with("ALTER TABLE")),
        "{statements:?}"
    );
    for s in &statements {
        c.execute(s, 1).await.unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    let birthday = rows(
        c.as_mut(),
        "SELECT birthday, vip FROM customers WHERE id = 1",
    )
    .await;
    assert_eq!(
        birthday[0],
        [Value::Text("1990-01-02".into()), Value::Int(0)]
    );

    // Rebuilt: a changed type. The orders of a customer survive, although
    // their key deletes them with the customer.
    let create = c
        .create_statement("main", "customers", ObjectKind::Table)
        .await
        .unwrap();
    let original = dialect.parse_table(&create).expect("parsed again");
    let mut design = original.clone();
    design.columns[1].data_type = "varchar".into();
    design.columns[1].length = "40".into();
    design.columns.remove(3);
    let statements = dialect.table_statements("main", Some(&original), &design);
    assert_eq!(statements.len(), 1, "{statements:?}");
    c.execute(&statements[0], 1)
        .await
        .unwrap_or_else(|e| panic!("{}\n{e}", statements[0]));
    let count = rows(c.as_mut(), "SELECT count(*) FROM orders").await;
    assert_eq!(int(&count[0][0]), 3);
    let columns = c.table_columns("main", "customers").await.unwrap();
    assert_eq!(columns[1].data_type, "VARCHAR(40)");
    assert_eq!(columns.len(), 3);
    let foreign_keys = rows(c.as_mut(), "SELECT * FROM pragma_foreign_keys").await;
    assert_eq!(int(&foreign_keys[0][0]), 1, "keys are checked again");
    let integrity = rows(c.as_mut(), "PRAGMA foreign_key_check").await;
    assert!(integrity.is_empty());

    // A failing rebuild leaves the table as it was.
    let create = c
        .create_statement("main", "orders", ObjectKind::Table)
        .await
        .unwrap();
    let original = dialect.parse_table(&create).unwrap();
    let mut design = original.clone();
    design.columns[3].nullable = false;
    design.columns[3].data_type = "text".into();
    let statements = dialect.table_statements("main", Some(&original), &design);
    run_script(c.as_mut(), "UPDATE orders SET note = NULL WHERE id = 1").await;
    assert!(c.execute(&statements[0], 1).await.is_err());
    let count = rows(c.as_mut(), "SELECT count(*) FROM orders").await;
    assert_eq!(int(&count[0][0]), 3);
    assert_eq!(c.table_columns("main", "orders").await.unwrap().len(), 5);
    let foreign_keys = rows(c.as_mut(), "SELECT * FROM pragma_foreign_keys").await;
    assert_eq!(int(&foreign_keys[0][0]), 1);

    // A new table with its indexes.
    let mut fresh = original.clone();
    fresh.name = "orders2".into();
    for index in &mut fresh.indexes {
        if !index.name.is_empty() {
            index.name = "orders2_customer".into();
        }
    }
    for s in dialect.table_statements("main", None, &fresh) {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    assert_eq!(c.table_indexes("main", "orders2").await.unwrap().len(), 2);
}

#[tokio::test(flavor = "current_thread")]
async fn a_rebuilt_table_keeps_its_triggers() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(c.as_mut(), SCHEMA).await;
    let dialect = SqliteDriver.dialect();
    let triggers = c.table_triggers("main", "orders").await.unwrap();
    assert_eq!(triggers.len(), 1, "{triggers:?}");
    assert!(triggers[0].starts_with("CREATE TRIGGER orders_note"));

    // A changed type rebuilds the table, and a new name follows it.
    let create = c
        .create_statement("main", "orders", ObjectKind::Table)
        .await
        .unwrap();
    let mut original = dialect.parse_table(&create).unwrap();
    original.triggers = triggers;
    for (name, data_type) in [("orders", "numeric"), ("sales", "real")] {
        let mut design = original.clone();
        design.name = name.into();
        design.columns[2].data_type = data_type.into();
        let statements = dialect.table_statements("main", Some(&original), &design);
        assert_eq!(statements.len(), 1, "{statements:?}");
        assert!(statements[0].contains("CREATE TRIGGER orders_note"));
        c.execute(&statements[0], 1)
            .await
            .unwrap_or_else(|e| panic!("{}\n{e}", statements[0]));
        let kept = rows(
            c.as_mut(),
            "SELECT name, tbl_name FROM sqlite_schema WHERE type = 'trigger'",
        )
        .await;
        assert_eq!(
            kept,
            [[Value::Text("orders_note".into()), Value::Text(name.into())]]
        );
        let columns = c.table_columns("main", name).await.unwrap();
        assert_eq!(columns[2].data_type, data_type.to_uppercase());
        // The trigger still works.
        run_script(
            c.as_mut(),
            &format!("INSERT INTO {name} (customer, total) VALUES (3, 5)"),
        )
        .await;
        let note = rows(
            c.as_mut(),
            &format!("SELECT note FROM {name} ORDER BY id DESC LIMIT 1"),
        )
        .await;
        assert_eq!(note[0][0], Value::Text("none; yet".into()));
        if name == "orders" {
            original = dialect
                .parse_table(
                    &c.create_statement("main", "orders", ObjectKind::Table)
                        .await
                        .unwrap(),
                )
                .unwrap();
            original.triggers = c.table_triggers("main", "orders").await.unwrap();
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn views_triggers_and_operations() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(c.as_mut(), SCHEMA).await;
    let dialect = SqliteDriver.dialect();

    let create = c
        .create_statement("main", "big_orders", ObjectKind::View)
        .await
        .unwrap();
    let view = dialect.parse_object(ObjectKind::View, &create).unwrap();
    let mut changed = view.clone();
    changed.body = "SELECT id, total FROM orders WHERE total > 200".into();
    for s in dialect
        .object_statements("main", Some(&view), &changed)
        .statements
    {
        c.execute(&s, 1).await.unwrap();
    }
    assert_eq!(rows(c.as_mut(), "SELECT * FROM big_orders").await.len(), 1);

    let create = c
        .create_statement("main", "orders_note", ObjectKind::Trigger)
        .await
        .unwrap();
    let trigger = dialect.parse_object(ObjectKind::Trigger, &create).unwrap();
    let mut renamed = trigger.clone();
    renamed.name = "orders_note2".into();
    for s in dialect
        .object_statements("main", Some(&trigger), &renamed)
        .statements
    {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    let kinds: Vec<_> = c
        .list_objects("main")
        .await
        .unwrap()
        .into_iter()
        .map(|o| o.name)
        .collect();
    assert!(
        kinds.contains(&"orders_note2".to_owned()) && !kinds.contains(&"orders_note".to_owned())
    );
    let new = dialect.new_object(ObjectKind::Trigger, "customers");
    let mut new = new;
    new.name = "t_new".into();
    for s in dialect.object_statements("main", None, &new).statements {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }

    let copy = Operation::CopyTable {
        database: "main".into(),
        table: "orders".into(),
        name: "orders_copy".into(),
        data: true,
        columns: Vec::new(),
        create: c
            .create_statement("main", "orders", ObjectKind::Table)
            .await
            .unwrap(),
    };
    for s in copy.statements(dialect) {
        c.execute(&s, 1)
            .await
            .unwrap_or_else(|e| panic!("{s}\n{e}"));
    }
    assert_eq!(
        rows(c.as_mut(), "SELECT count(*) FROM orders_copy").await[0][0],
        Value::Int(3)
    );
    assert!(c.table_indexes("main", "orders_copy").await.unwrap()[0].primary);
    for operation in [
        Operation::RenameTable {
            database: "main".into(),
            table: "orders_copy".into(),
            name: "orders_old".into(),
        },
        Operation::EmptyTable {
            database: "main".into(),
            table: "orders_old".into(),
        },
        Operation::DropTable {
            database: "main".into(),
            table: "orders_old".into(),
        },
        Operation::DropView {
            database: "main".into(),
            view: "big_orders".into(),
        },
        Operation::DropTrigger {
            database: "main".into(),
            name: "t_new".into(),
        },
    ] {
        for s in operation.statements(dialect) {
            c.execute(&s, 1)
                .await
                .unwrap_or_else(|e| panic!("{s}\n{e}"));
        }
    }
    let names: Vec<_> = c
        .list_objects("main")
        .await
        .unwrap()
        .into_iter()
        .map(|o| o.name)
        .collect();
    assert_eq!(names, ["customers", "orders", "orders_note2"]);

    // Maintenance and searching.
    use sondasql_core::maintenance::{Maintenance, MaintenanceKind};
    for kind in MaintenanceKind::ALL {
        let task = Maintenance { kind, option: None };
        for s in dialect.maintenance("main", &["orders".into(), "customers".into()], &task) {
            c.execute(&s, 100)
                .await
                .unwrap_or_else(|e| panic!("{s}\n{e}"));
        }
    }
    use sondasql_core::search::{plan, SearchColumn, SearchColumns, SearchMatch, SearchOptions};
    let listed = rows(c.as_mut(), &dialect.search_columns("main").unwrap()).await;
    let columns: Vec<SearchColumn> = listed
        .into_iter()
        .map(|r| SearchColumn {
            table: r[0].to_text(),
            column: r[1].to_text(),
            data_type: r[2].to_text(),
        })
        .collect();
    for (matching, text, found) in [
        (SearchMatch::Contains, "neil", 1),
        (SearchMatch::Regex, "^O", 2),
        (SearchMatch::Exact, "Ala", 1),
    ] {
        let searches = plan(
            dialect,
            "main",
            &columns,
            &SearchOptions {
                text: text.into(),
                matching,
                columns: SearchColumns::All,
            },
        );
        let mut total = 0;
        for search in searches.iter().filter(|s| s.table == "customers") {
            total += int(&rows(c.as_mut(), &search.statement).await[0][0]);
        }
        assert_eq!(total, found, "{matching:?} {text}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn dumps_come_back_and_csv_files_go_in() {
    use sondasql_core::dump::{self, DumpOptions, ExportJob};
    use sondasql_core::import::{self, ImportOptions};

    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(c.as_mut(), SCHEMA).await;
    let dialect = SqliteDriver.dialect();
    let mut out = Vec::new();
    dump::run(
        c.as_mut(),
        dialect,
        &ExportJob::Sql {
            database: "main".into(),
            options: DumpOptions::default(),
        },
        &mut out,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .expect("export");
    let script = String::from_utf8(out).unwrap();

    let other = tempfile::tempdir().unwrap();
    let mut copy = open(&other).await;
    let summary = import::run(
        copy.as_mut(),
        import::Source::new(
            std::io::Cursor::new(script.clone().into_bytes()),
            script.len() as u64,
        ),
        &ImportOptions {
            database: None,
            stop_on_error: true,
            syntax: SqlSyntax::Sqlite,
            ..ImportOptions::default()
        },
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap_or_else(|e| panic!("import: {e:?}\n{script}"));
    assert_eq!(summary.errors, 0);
    for sql in [
        "SELECT * FROM customers ORDER BY id",
        "SELECT * FROM orders ORDER BY id",
        "SELECT name FROM sqlite_schema ORDER BY name",
    ] {
        assert_eq!(
            rows(c.as_mut(), sql).await,
            rows(copy.as_mut(), sql).await,
            "{sql}"
        );
    }

    let csv = b"name;born\r\n\"Kowalski; Jan\";1970-01-01\r\nAla;\r\nEwa\r\n".to_vec();
    let total = csv.len() as u64;
    let plan = CsvImport {
        format: CsvFormat {
            delimiter: ';',
            quote: Some('"'),
            header: true,
            encoding: Encoding::Utf8,
            sheet: None,
            decimal_comma: None,
        },
        database: "main".into(),
        table: "customers".into(),
        columns: vec![Some("name".into()), Some("born".into())],
        empty_as_null: true,
        null_text: String::new(),
        mode: InsertMode::Ignore,
        stop_on_error: true,
        create: Vec::new(),
    };
    let summary = csv_import::run(
        c.as_mut(),
        dialect,
        import::Source::new(std::io::Cursor::new(csv), total),
        &plan,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap();
    assert_eq!(summary.rows, 3);
    // The row of `Ewa` has one field.
    assert_eq!((summary.uneven.expected, summary.uneven.rows), (2, 1));
    assert_eq!(summary.uneven.lines, [4]);
    // `Ala` was there: skipped.
    assert_eq!(
        rows(c.as_mut(), "SELECT count(*) FROM customers").await[0][0],
        Value::Int(5)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn running_statements_can_be_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    let id = c.connection_id();
    let params = ConnectParams::default();
    let stop = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        SqliteDriver.cancel(&params, id).await.unwrap();
    });
    let started = std::time::Instant::now();
    let error = c
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n",
            1,
        )
        .await
        .unwrap_err();
    stop.await.unwrap();
    assert!(error.to_string().contains("interrupt"), "{error}");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    // The connection works after it.
    assert_eq!(rows(c.as_mut(), "SELECT 1").await[0][0], Value::Int(1));
}

#[tokio::test(flavor = "current_thread")]
async fn read_only_sessions_do_not_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(c.as_mut(), SCHEMA).await;
    c.close().await.unwrap();
    let params = ConnectParams {
        host: dir.path().join("test.db").display().to_string(),
        read_only: true,
        ..ConnectParams::default()
    };
    let mut reader = SqliteDriver.connect(&params).await.unwrap();
    assert_eq!(
        rows(reader.as_mut(), "SELECT count(*) FROM orders").await[0][0],
        Value::Int(3)
    );
    assert!(reader.execute("DELETE FROM orders", 1).await.is_err());
}

#[tokio::test]
async fn columns_of_triggers_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(c.as_mut(), SCHEMA).await;
    let dialect = SqliteDriver.dialect();
    let create = c
        .create_statement("main", "orders", ObjectKind::Table)
        .await
        .unwrap();
    let mut original = dialect.parse_table(&create).unwrap();
    original.triggers = c.table_triggers("main", "orders").await.unwrap();
    let column = |design: &sondasql_core::design::TableDesign, name: &str| {
        design.columns.iter().position(|c| c.name == name).unwrap()
    };
    let problems = |original: &sondasql_core::design::TableDesign,
                    design: &sondasql_core::design::TableDesign|
     -> Vec<String> {
        dialect
            .table_problems(original, design)
            .iter()
            .map(|p| format!("{} {:?}", p.key, p.args))
            .collect()
    };

    // The trigger uses `note`: it cannot be dropped, in place or with a
    // rebuild.
    for rebuild in [false, true] {
        let mut design = original.clone();
        design.columns.retain(|c| c.name != "note");
        if rebuild {
            let total = column(&design, "total");
            design.columns[total].data_type = "numeric".into();
        }
        assert_eq!(
            problems(&original, &design),
            [r#"design.problem_trigger_dropped {"column": "note", "trigger": "orders_note"}"#],
            "rebuild {rebuild}"
        );
    }
    // A rename in place changes the trigger too; one with a rebuild would
    // keep the old name in it.
    let mut design = original.clone();
    let note = column(&design, "note");
    design.columns[note].name = "remark".into();
    let mut rebuilt = design.clone();
    let total = column(&rebuilt, "total");
    rebuilt.columns[total].data_type = "numeric".into();
    assert_eq!(
        problems(&original, &rebuilt),
        [r#"design.problem_trigger_renamed {"column": "note", "trigger": "orders_note"}"#]
    );
    assert!(problems(&original, &design).is_empty());
    for statement in dialect.table_statements("main", Some(&original), &design) {
        c.execute(&statement, 1)
            .await
            .unwrap_or_else(|e| panic!("{statement}\n{e}"));
    }
    run_script(
        c.as_mut(),
        "INSERT INTO orders (customer, total) VALUES (3, 5)",
    )
    .await;
    let remark = rows(
        c.as_mut(),
        "SELECT remark FROM orders ORDER BY id DESC LIMIT 1",
    )
    .await;
    assert_eq!(remark[0][0], Value::Text("none; yet".into()));

    // A column the trigger does not use goes, also with a rebuild.
    original = dialect
        .parse_table(
            &c.create_statement("main", "orders", ObjectKind::Table)
                .await
                .unwrap(),
        )
        .unwrap();
    original.triggers = c.table_triggers("main", "orders").await.unwrap();
    let mut design = original.clone();
    design.columns.retain(|c| c.name != "data");
    let total = column(&design, "total");
    design.columns[total].data_type = "numeric".into();
    assert!(problems(&original, &design).is_empty());
    for statement in dialect.table_statements("main", Some(&original), &design) {
        c.execute(&statement, 1)
            .await
            .unwrap_or_else(|e| panic!("{statement}\n{e}"));
    }
    run_script(
        c.as_mut(),
        "INSERT INTO orders (customer, total) VALUES (3, 6)",
    )
    .await;
}

#[tokio::test]
async fn results_know_their_table() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(c.as_mut(), SCHEMA).await;
    let mut table_of = async |sql: &str| match c.execute(sql, 10).await.unwrap().remove(0) {
        QueryOutcome::Rows { rows, .. } => {
            sondasql_core::source_table(&rows.columns).map(|(d, t)| (d.to_owned(), t.to_owned()))
        }
        other => panic!("{sql}: {other:?}"),
    };
    let own = Some(("main".to_owned(), "orders".to_owned()));
    assert_eq!(table_of("SELECT * FROM orders").await, own);
    assert_eq!(
        table_of("SELECT note, id FROM main.orders o WHERE id > 1").await,
        own
    );
    assert_eq!(table_of("SELECT id AS number FROM orders").await, None);
    assert_eq!(
        table_of("SELECT id, upper(note) AS note FROM orders").await,
        None
    );
    assert_eq!(
        table_of("SELECT o.id, c.name FROM orders o JOIN customers c ON c.id = o.customer").await,
        None
    );
    assert_eq!(table_of("SELECT 1 AS id").await, None);
}

/// Comparing structures: a table is altered (rebuilt) to look like another
/// one, and then they compare the same.
#[tokio::test]
async fn structures_compare_and_align() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(
        c.as_mut(),
        "CREATE TABLE source (id INTEGER PRIMARY KEY, name TEXT NOT NULL, added TEXT);
         CREATE TABLE target (id INTEGER PRIMARY KEY, name TEXT, legacy INTEGER);
         INSERT INTO target (name, legacy) VALUES ('a', 1);",
    )
    .await;
    let dialect = SqliteDriver.dialect();
    let parse = |create: String| dialect.parse_table(&create).expect("parsed");
    let source = parse(
        c.create_statement("main", "source", ObjectKind::Table)
            .await
            .unwrap(),
    );
    let original = parse(
        c.create_statement("main", "target", ObjectKind::Table)
            .await
            .unwrap(),
    );
    let design = sondasql_core::design::aligned(&source, &original);
    let statements = dialect.table_statements("main", Some(&original), &design);
    assert!(!statements.is_empty());
    for sql in &statements {
        c.execute(sql, 1)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }
    let changed = parse(
        c.create_statement("main", "target", ObjectKind::Table)
            .await
            .unwrap(),
    );
    let again = sondasql_core::design::aligned(&source, &changed);
    assert_eq!(
        dialect.table_statements("main", Some(&changed), &again),
        Vec::<String>::new(),
        "{statements:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn transactions_are_followed() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(c.as_mut(), SCHEMA).await;
    assert_eq!(c.transaction(), None);
    c.execute("BEGIN", 0).await.unwrap();
    let first = c.transaction().expect("open");
    c.execute("INSERT INTO customers (name) VALUES ('Ewa')", 0)
        .await
        .unwrap();
    // A statement that fails keeps the transaction and what it did.
    assert!(c
        .execute("INSERT INTO customers (name) VALUES ('Ewa')", 0)
        .await
        .is_err());
    assert_eq!(c.transaction(), Some(first));
    // So does a script that fails: its rollback is not the user's.
    assert!(c
        .execute(
            "INSERT INTO customers (name) VALUES ('Iza'); INSERT INTO nowhere VALUES (1)",
            0
        )
        .await
        .is_err());
    assert_eq!(c.transaction(), Some(first));
    assert_eq!(
        rows(
            c.as_mut(),
            "SELECT count(*) FROM customers WHERE name = 'Ewa'"
        )
        .await[0][0],
        Value::Int(1)
    );
    c.execute("ROLLBACK", 0).await.unwrap();
    assert_eq!(c.transaction(), None);
    assert_eq!(
        rows(
            c.as_mut(),
            "SELECT count(*) FROM customers WHERE name = 'Ewa'"
        )
        .await[0][0],
        Value::Int(0)
    );
    // The next one has another number; DDL stays in it.
    c.execute("BEGIN", 0).await.unwrap();
    let second = c.transaction().expect("open");
    assert_ne!(second, first);
    c.execute("CREATE TABLE later (id INTEGER)", 0)
        .await
        .unwrap();
    assert_eq!(c.transaction(), Some(second));
    c.execute("COMMIT", 0).await.unwrap();
    assert_eq!(c.transaction(), None);
}

#[tokio::test(flavor = "current_thread")]
async fn long_results_stop_after_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    // Without an end: reading it all would never return.
    let endless =
        "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n";
    match c.execute(endless, 5).await.unwrap().remove(0) {
        QueryOutcome::Rows {
            rows,
            truncated,
            stopped,
            ..
        } => {
            assert_eq!(rows.rows.len(), 5);
            assert!(truncated && stopped);
        }
        other => panic!("{other:?}"),
    }
    // A little over the limit is still counted.
    let more = format!("{endless} LIMIT 100");
    match c.execute(&more, 5).await.unwrap().remove(0) {
        QueryOutcome::Rows { total, stopped, .. } => assert!(total == 100 && !stopped),
        other => panic!("{other:?}"),
    }
}

/// Runs `script` as an import that goes on after errors.
async fn import(
    c: &mut dyn Connection,
    script: &str,
    stop_on_error: bool,
) -> Result<sondasql_core::import::ImportSummary, sondasql_core::import::ImportError> {
    sondasql_core::import::run(
        c,
        sondasql_core::import::Source::new(
            std::io::Cursor::new(script.to_owned().into_bytes()),
            script.len() as u64,
        ),
        &sondasql_core::import::ImportOptions {
            database: None,
            stop_on_error,
            syntax: SqlSyntax::Sqlite,
            ..Default::default()
        },
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn imports_in_groups_behave_like_single_statements() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    let inserts = |from: i32, to: i32| -> String {
        (from..to)
            .map(|n| format!("INSERT INTO t VALUES ({n});\n"))
            .collect()
    };
    // An error costs only its statement, also past the size of a group.
    let script = format!(
        "CREATE TABLE t (id INTEGER PRIMARY KEY);\n{}INSERT INTO t VALUES (3);\n{}",
        inserts(0, 700),
        inserts(700, 1200)
    );
    let started = std::time::Instant::now();
    let summary = import(c.as_mut(), &script, false).await.unwrap();
    println!("1201 inserts: {:?}", started.elapsed());
    assert_eq!((summary.statements, summary.errors), (1202, 1));
    assert_eq!(summary.issues[0].line, Some(702));
    assert_eq!(c.transaction(), None);
    let count = "SELECT count(*) FROM t";
    assert_eq!(int(&rows(c.as_mut(), count).await[0][0]), 1200);
    // Stopping at an error keeps what ran before it.
    let script =
        "INSERT INTO t VALUES (5000);\nINSERT INTO t VALUES (3);\nINSERT INTO t VALUES (5001);";
    assert!(import(c.as_mut(), script, true).await.is_err());
    assert_eq!(c.transaction(), None);
    assert_eq!(int(&rows(c.as_mut(), count).await[0][0]), 1201);
    // A transaction of the script is its own.
    let script = "INSERT INTO t VALUES (6000);\nBEGIN;\nINSERT INTO t VALUES (6001);\nROLLBACK;\n\
                  INSERT INTO t VALUES (6002);";
    assert_eq!(import(c.as_mut(), script, true).await.unwrap().errors, 0);
    let kept = "SELECT group_concat(id) FROM t WHERE id >= 6000";
    assert_eq!(
        rows(c.as_mut(), kept).await[0][0],
        Value::Text("6000,6002".into())
    );
    // A key that is checked at the commit: only the statement at fault
    // fails, and the others of its group stay.
    let script = "PRAGMA foreign_keys = ON;\n\
                  CREATE TABLE child (p INTEGER REFERENCES t (id) DEFERRABLE INITIALLY DEFERRED);\n\
                  INSERT INTO child VALUES (1);\nINSERT INTO child VALUES (99999);\n\
                  INSERT INTO child VALUES (2);";
    let summary = import(c.as_mut(), script, false).await.unwrap();
    assert_eq!((summary.statements, summary.errors), (5, 1), "{summary:?}");
    assert_eq!(summary.issues[0].line, Some(4));
    assert_eq!(c.transaction(), None);
    assert_eq!(
        int(&rows(c.as_mut(), "SELECT count(*) FROM child").await[0][0]),
        2
    );
}

#[tokio::test]
async fn a_table_is_read_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(
        c.as_mut(),
        "CREATE TABLE sondasql_at_once (n INT, r REAL, s TEXT, b BLOB);
         WITH RECURSIVE g (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM g WHERE i < 2500)
         INSERT INTO sondasql_at_once SELECT i, i / 7.0, 'Żółć ' || i, x'00ff' FROM g;",
    )
    .await;
    let page = c
        .select_page(&PageQuery {
            database: "main".into(),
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
        .read_table("main", "sondasql_at_once", None, 1000, &mut take)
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
        .read_table("main", "sondasql_at_once", None, 1000, &mut take)
        .await
        .unwrap());
    assert_eq!(left, 0);
    assert_eq!(int(&rows(c.as_mut(), "SELECT 5").await[0][0]), 5);
}

/// A dump of a database with everything that is easy to lose comes back
/// whole.
#[tokio::test(flavor = "current_thread")]
async fn hard_databases_come_back() {
    use sondasql_core::dump::{self, DumpOptions, ExportJob};
    use sondasql_core::import::{self, ImportOptions};

    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(
        c.as_mut(),
        r#"
        CREATE TABLE plain (a, b TEXT, c REAL, d BLOB, e INTEGER, n NUMERIC);
        INSERT INTO plain VALUES (1, 'Zażółć 😀 ''"\ ;', 9e999, x'00ff', 9223372036854775807, 1.0),
            (1.5, '', -9e999, x'', -9223372036854775808, '12.50'), ('text', NULL, 0.1, 'text in blob', 'not int', 1e300),
            (x'01', 'nul' || char(0) || 'after', 5e-324, NULL, NULL, 12345678901234567890), (2.0, char(10,13,9), 1e15, 7, 0, NULL);
        CREATE TABLE gen (id INTEGER PRIMARY KEY AUTOINCREMENT, a INT, s INT AS (a + 1) STORED, v INT GENERATED ALWAYS AS (a * 2) VIRTUAL);
        INSERT INTO gen (id, a) VALUES (0, 1), (-5, 2), (100, 3);
        DELETE FROM gen WHERE id = 100;
        CREATE TABLE "we""ird 'n [x]" ("select" INT, "a b" TEXT DEFAULT 'it''s;', CHECK ("select" > 0)) STRICT;
        INSERT INTO "we""ird 'n [x]" VALUES (1, 'x');
        CREATE INDEX "i ""1" ON "we""ird 'n [x]" ("a b" DESC) WHERE "select" > 5;
        CREATE TABLE norow (k TEXT PRIMARY KEY, v INT) WITHOUT ROWID;
        INSERT INTO norow VALUES ('b', 1), ('a', 2);
        CREATE TABLE child (id INT, pid INT REFERENCES gen (id));
        INSERT INTO child VALUES (1, 0);
        CREATE VIEW b_base AS SELECT id, a FROM gen;
        CREATE VIEW a_view AS SELECT id FROM b_base;
        CREATE TRIGGER trg AFTER INSERT ON gen BEGIN UPDATE gen SET a = a + 1 WHERE id = NEW.id; END;
        CREATE VIRTUAL TABLE fts USING fts5(body);
        INSERT INTO fts VALUES ('hello world');
        "#,
    )
    .await;
    let mut out = Vec::new();
    dump::run(
        c.as_mut(),
        SqliteDriver.dialect(),
        &ExportJob::Sql {
            database: "main".into(),
            options: DumpOptions::default(),
        },
        &mut out,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .expect("export");
    let script = String::from_utf8(out).unwrap();
    let other = tempfile::tempdir().unwrap();
    let mut copy = open(&other).await;
    let result = import::run(
        copy.as_mut(),
        import::Source::new(
            std::io::Cursor::new(script.clone().into_bytes()),
            script.len() as u64,
        ),
        &ImportOptions {
            database: None,
            stop_on_error: false,
            syntax: SqlSyntax::Sqlite,
            ..ImportOptions::default()
        },
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .expect("import");
    let mut wrong: Vec<String> = result
        .issues
        .iter()
        .map(|i| format!("{} in {:?}", i.message, i.statement))
        .collect();
    for sql in [
        "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name",
        "SELECT typeof(a), quote(a), typeof(b), hex(b), typeof(c), quote(c), typeof(d), quote(d), typeof(e), quote(e), typeof(n), quote(n) FROM plain ORDER BY rowid",
        "SELECT * FROM gen ORDER BY id",
        "SELECT * FROM \"we\"\"ird 'n [x]\"",
        "SELECT * FROM norow",
        "SELECT * FROM child",
        "SELECT * FROM a_view ORDER BY id",
        "SELECT rowid, * FROM fts WHERE fts MATCH 'hello'",
        "SELECT * FROM sqlite_sequence",
    ] {
        let there = rows(c.as_mut(), sql).await;
        let here = match copy.execute(sql, 1000).await {
            Ok(outcomes) => match outcomes.into_iter().next() {
                Some(QueryOutcome::Rows { rows, .. }) => rows.rows,
                _ => Vec::new(),
            },
            Err(e) => vec![vec![Value::Text(e.to_string())]],
        };
        if there != here {
            wrong.push(format!("{sql}: {there:?}\n  became {here:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}\n{script}", wrong.join("\n"));
}

/// A new row whose cells are all left to the database.
#[tokio::test(flavor = "current_thread")]
async fn rows_of_nothing_but_defaults() {
    use sondasql_core::edit::{statement, RowEdit};
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(
        c.as_mut(),
        "CREATE TABLE t (id INTEGER PRIMARY KEY, a INT DEFAULT 7)",
    )
    .await;
    let row = RowEdit::Insert { values: Vec::new() };
    c.execute(&statement(SqliteDriver.dialect(), "main", "t", &row), 0)
        .await
        .unwrap();
    let all = rows(c.as_mut(), "SELECT id, a FROM t").await;
    assert_eq!(all, [[Value::Int(1), Value::Int(7)]]);
}

/// Tables go from one file to another; nothing is replaced unasked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tables_are_copied_to_another_file() {
    use sondasql_core::copy::{self, CopyError, CopyJob};
    use sondasql_core::dump::DumpContent;

    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut source = open(&from).await;
    run_script(source.as_mut(), SCHEMA).await;
    let job = |content, objects: &[&str], replace| CopyJob {
        database: "main".into(),
        to_database: "main".into(),
        content,
        objects: objects.iter().map(|o| (*o).to_owned()).collect(),
        routines: true,
        replace,
        collations: Default::default(),
    };
    let copy = |job: CopyJob| async {
        let (source, target) = (open(&from).await, open(&to).await);
        copy::run(
            source,
            target,
            SqliteDriver.dialect(),
            job,
            |_| {},
            Default::default(),
        )
        .await
    };
    let both = DumpContent::StructureAndData;
    let done = copy(job(both, &[], false)).await.unwrap();
    assert_eq!(done.rows, 6);
    assert!(done.issues.is_empty());
    let mut target = open(&to).await;
    let all = "SELECT * FROM orders ORDER BY id";
    assert_eq!(
        rows(target.as_mut(), all).await,
        rows(source.as_mut(), all).await
    );
    assert_eq!(
        source.list_objects("main").await.unwrap(),
        target.list_objects("main").await.unwrap()
    );

    let failed = |result: Result<_, CopyError>| match result {
        Err(CopyError::Failed(issue)) => issue,
        other => panic!("{other:?}"),
    };
    let there = failed(copy(job(both, &["orders"], false)).await);
    assert_eq!(there.message, "the target already has orders");
    run_script(
        target.as_mut(),
        "DELETE FROM orders; DROP VIEW big_orders; ALTER TABLE customers RENAME TO clients",
    )
    .await;
    let missing = failed(copy(job(DumpContent::Data, &["customers"], false)).await);
    assert_eq!(missing.message, "the target does not have customers");
    // The rows alone go into the table that is there.
    let done = copy(job(DumpContent::Data, &["orders"], false))
        .await
        .unwrap();
    assert_eq!((done.objects, done.rows), (1, 3));
    // The same rows again break the key: the copy stops and says where.
    let twice = failed(copy(job(DumpContent::Data, &["orders"], false)).await);
    assert!(twice.message.contains("UNIQUE"), "{twice:?}");
    assert!(twice.statement.unwrap().starts_with("INSERT INTO"));
    assert_eq!(rows(target.as_mut(), all).await.len(), 3);
    copy(job(both, &["orders"], true)).await.unwrap();
    assert_eq!(rows(target.as_mut(), all).await.len(), 3);

    let cancelled = copy::run(
        open(&from).await,
        open(&to).await,
        SqliteDriver.dialect(),
        job(both, &["orders"], true),
        |_| {},
        std::sync::Arc::new(AtomicBool::new(true)),
    )
    .await;
    assert_eq!(cancelled.unwrap_err(), CopyError::Cancelled);
    assert_eq!(rows(target.as_mut(), all).await.len(), 3);
}

/// Compares `table` of `from` with that of `to`; the script of the file
/// must be the one handed over.
async fn compared(
    from: &mut dyn Connection,
    to: &mut dyn Connection,
    job: &CompareJob,
) -> Result<DataComparison, String> {
    let mut file = Vec::new();
    let result = data_compare::run(
        from,
        to,
        SqliteDriver.dialect(),
        job,
        Some(&mut file),
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await?;
    if result.complete {
        assert_eq!(result.script, String::from_utf8(file).unwrap());
    }
    Ok(result)
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_of_two_tables_are_compared() {
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (mut a, mut b) = (open(&one).await, open(&two).await);
    let table = "CREATE TABLE stock (shop TEXT, item INTEGER, amount NUMERIC, note TEXT, seen TEXT, {} TEXT, PRIMARY KEY (shop, item));
        WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2500)
        INSERT INTO stock (shop, item, amount, note, seen) SELECT 'it''s', i, i * 0.5, 'n' || i, 'now' FROM n;";
    run_script(a.as_mut(), &table.replace("{}", "extra_here")).await;
    run_script(b.as_mut(), &table.replace("{}", "extra_there")).await;
    run_script(
        a.as_mut(),
        "UPDATE stock SET amount = 7, note = NULL WHERE item = 1200;
         UPDATE stock SET seen = 'later' WHERE item <= 1200;
         INSERT INTO stock (shop, item, note) VALUES ('new', 1, 'a;b'), ('a', -5, NULL);",
    )
    .await;
    run_script(
        b.as_mut(),
        "INSERT INTO stock (shop, item, note) VALUES ('old', 1, 'x');
         DELETE FROM stock WHERE item = 2400;",
    )
    .await;
    let mut job = CompareJob {
        database: "main".into(),
        table: "stock".into(),
        to_database: "main".into(),
        to_table: "stock".into(),
        key: Vec::new(),
        ignore: vec!["seen".into()],
        delete_extra: false,
    };
    let result = compared(a.as_mut(), b.as_mut(), &job).await.unwrap();
    assert_eq!(
        (result.added, result.changed, result.removed, result.same),
        (3, 1, 1, 2498)
    );
    assert_eq!(result.key, ["shop", "item"]);
    assert_eq!(
        (result.only_here, result.only_there),
        (
            vec!["extra_here".to_owned()],
            vec!["extra_there".to_owned()]
        )
    );
    let counts: Vec<(&str, u64)> = result
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.rows))
        .collect();
    assert_eq!(counts, [("amount", 1), ("note", 1), ("seen", 1200)]);
    assert_eq!(result.statements, 4);
    assert!(
        result.complete && !result.script.contains("DELETE"),
        "{}",
        result.script
    );
    let kinds: Vec<RowChange> = result.rows.iter().map(|r| r.change).collect();
    assert_eq!(kinds.iter().filter(|k| **k == RowChange::Added).count(), 3);
    let changed = result
        .rows
        .iter()
        .find(|r| r.change == RowChange::Changed)
        .unwrap();
    assert_eq!(changed.key, ["it's", "1200"]);
    assert_eq!(changed.cells.len(), 2);
    assert_eq!(
        (changed.cells[1].from.as_deref(), &changed.cells[1].to),
        (Some("n1200"), &None)
    );

    // With everything, the script makes the tables equal.
    job.ignore.clear();
    job.delete_extra = true;
    let result = compared(a.as_mut(), b.as_mut(), &job).await.unwrap();
    assert_eq!((result.changed, result.statements), (1200, 1204));
    run_script(b.as_mut(), &result.script).await;
    let result = compared(a.as_mut(), b.as_mut(), &job).await.unwrap();
    assert_eq!((result.same, result.statements), (2502, 0));
    assert_eq!((result.script.as_str(), result.complete), ("", true));

    run_script(
        a.as_mut(),
        "CREATE TABLE plain (n); CREATE TABLE odd (item INTEGER PRIMARY KEY);",
    )
    .await;
    job.table = "plain".into();
    let error = compared(a.as_mut(), b.as_mut(), &job).await.unwrap_err();
    assert!(
        error.starts_with("the tables have no primary key"),
        "{error}"
    );
    job.table = "odd".into();
    let error = compared(a.as_mut(), b.as_mut(), &job).await.unwrap_err();
    assert!(
        error.starts_with("the tables have no primary key"),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_are_matched_by_other_columns() {
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (mut a, mut b) = (open(&one).await, open(&two).await);
    let table =
        "CREATE TABLE people (id INTEGER PRIMARY KEY, email TEXT NOT NULL, name TEXT, code TEXT);
        CREATE TABLE plain (email TEXT, name TEXT);";
    for c in [a.as_mut(), b.as_mut()] {
        run_script(c, table).await;
    }
    run_script(
        a.as_mut(),
        "INSERT INTO people (email, name) VALUES ('a@x', 'Ada'), ('b@x', 'Bob'), ('c@x', 'Cyd');
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1500)
         INSERT INTO plain SELECT 'm' || i, 'n' || i FROM n;",
    )
    .await;
    run_script(
        b.as_mut(),
        "INSERT INTO people (email, name) VALUES ('z@x', 'Zoe'), ('b@x', 'Rob'), ('a@x', 'Ada');
         INSERT INTO plain VALUES ('m7', 'other'), ('gone', 'x');",
    )
    .await;
    let mut job = CompareJob {
        database: "main".into(),
        table: "people".into(),
        to_database: "main".into(),
        to_table: "people".into(),
        key: vec!["email".into()],
        ignore: Vec::new(),
        delete_extra: true,
    };
    let result = compared(a.as_mut(), b.as_mut(), &job).await.unwrap();
    assert_eq!(
        (result.added, result.changed, result.removed, result.same),
        (1, 1, 1, 1)
    );
    // The numbers of the rows are not the same ones there.
    assert_eq!(
        (result.primary, result.numbered),
        (false, vec!["id".into()])
    );
    assert!(!result.script.contains("\"id\""), "{}", result.script);
    run_script(b.as_mut(), &result.script).await;
    let result = compared(a.as_mut(), b.as_mut(), &job).await.unwrap();
    assert_eq!((result.same, result.statements), (3, 0));

    job.key = vec!["id".into()];
    assert!(
        compared(a.as_mut(), b.as_mut(), &job)
            .await
            .unwrap()
            .primary
    );

    // Without any key, over more than one piece.
    (job.table, job.to_table) = ("plain".into(), "plain".into());
    job.key = vec!["email".into()];
    let result = compared(a.as_mut(), b.as_mut(), &job).await.unwrap();
    assert_eq!((result.added, result.changed, result.removed), (1499, 1, 1));
    // A unique index is found, unless it is only for some of the rows.
    job.key.clear();
    for c in [a.as_mut(), b.as_mut()] {
        run_script(
            c,
            "CREATE TABLE some (v TEXT NOT NULL, k TEXT NOT NULL);
             INSERT INTO some VALUES ('x', 'one'), ('x', 'two');
             CREATE UNIQUE INDEX a_part ON some (v) WHERE k = 'one';",
        )
        .await;
    }
    (job.table, job.to_table) = ("some".into(), "some".into());
    assert!(compared(a.as_mut(), b.as_mut(), &job).await.is_err());
    for c in [a.as_mut(), b.as_mut()] {
        run_script(c, "CREATE UNIQUE INDEX whole ON some (k);").await;
    }
    let result = compared(a.as_mut(), b.as_mut(), &job).await.unwrap();
    assert_eq!((result.key, result.same), (vec!["k".to_owned()], 2));

    job.key = vec!["v".into()];
    let error = compared(a.as_mut(), b.as_mut(), &job).await.unwrap_err();
    assert_eq!(error, "several rows of the table some have the same v");
    job.key = vec!["nothing".into()];
    let error = compared(a.as_mut(), b.as_mut(), &job).await.unwrap_err();
    assert_eq!(
        error,
        "the table some has no column nothing to match rows by"
    );
    run_script(a.as_mut(), "INSERT INTO plain VALUES (NULL, 'n');").await;
    (job.table, job.to_table) = ("plain".into(), "plain".into());
    job.key = vec!["email".into()];
    let error = compared(a.as_mut(), b.as_mut(), &job).await.unwrap_err();
    assert!(error.starts_with("a row has NULL"), "{error}");
}

/// Amounts as programs write them where the comma separates the places.
#[tokio::test]
async fn decimal_commas_become_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    let dialect = SqliteDriver.dialect();
    let path = dir.path().join("prices.csv");
    let text = "id;price;note\n1;1,5;1,5\n2;-3;x\n3;1\u{a0}234,25;\n";
    std::fs::write(&path, text).unwrap();
    let shown = csv_import::preview(&path, None, Encoding::Windows1250).unwrap();
    assert_eq!(shown.format.decimal_comma, Some(true));
    let options = GuessOptions {
        format: shown.format.clone(),
        columns: 3,
        empty_as_null: true,
        null_text: String::new(),
    };
    let guessed = table_guess::guess(&path, dialect, &options).unwrap();
    let design = TableDesign {
        name: "prices".into(),
        columns: guessed.columns,
        ..TableDesign::default()
    };
    let plan = CsvImport {
        format: shown.format,
        database: "main".into(),
        table: "prices".into(),
        columns: ["id", "price", "note"].map(|n| Some(n.into())).to_vec(),
        empty_as_null: true,
        null_text: String::new(),
        mode: InsertMode::Insert,
        stop_on_error: true,
        create: dialect.table_statements("main", None, &design),
    };
    csv_import::run_file(
        c.as_mut(),
        dialect,
        &path,
        sondasql_core::import::Source::open(&path).unwrap(),
        &plan,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap();
    let found = rows(c.as_mut(), "SELECT sum(price), min(note) FROM prices").await;
    assert_eq!(found[0][0].to_text(), "1232.75");
    assert_eq!(found[0][1].to_text(), "1,5");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_becomes_a_new_table() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    let dialect = SqliteDriver.dialect();
    let path = dir.path().join("people.csv");
    std::fs::write(&path, "id,name,born\n1,Ewa,2024-01-31\n2,Jan,\n").unwrap();
    let options = GuessOptions {
        format: CsvFormat::default(),
        columns: 3,
        empty_as_null: true,
        null_text: String::new(),
    };
    let guessed = table_guess::guess(&path, dialect, &options).unwrap();
    assert_eq!(guessed.key, Some(0));
    let mut design = TableDesign {
        name: "people".into(),
        columns: guessed.columns,
        ..TableDesign::default()
    };
    design.columns[0].nullable = false;
    design.indexes.push(IndexDesign {
        kind: IndexKind::Primary,
        columns: vec![IndexColumn {
            name: "id".into(),
            ..IndexColumn::default()
        }],
        ..IndexDesign::default()
    });
    let mut plan = CsvImport {
        format: CsvFormat::default(),
        database: "main".into(),
        table: "people".into(),
        columns: ["id", "name", "born"].map(|n| Some(n.into())).to_vec(),
        empty_as_null: true,
        null_text: String::new(),
        mode: InsertMode::Insert,
        stop_on_error: true,
        create: dialect.table_statements("main", None, &design),
    };
    async fn load(c: &mut dyn Connection, path: &std::path::Path, plan: &CsvImport) -> bool {
        csv_import::run_file(
            c,
            SqliteDriver.dialect(),
            path,
            sondasql_core::import::Source::open(path).unwrap(),
            plan,
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .await
        .is_ok()
    }
    assert!(load(c.as_mut(), &path, &plan).await);
    let found = rows(c.as_mut(), "SELECT * FROM people ORDER BY id").await;
    assert_eq!(
        found[0],
        [
            Value::Int(1),
            Value::Text("Ewa".into()),
            Value::Text("2024-01-31".into())
        ]
    );
    assert_eq!(found[1][2], Value::Null);
    // A table that was there is left alone.
    assert!(!load(c.as_mut(), &path, &plan).await);
    assert_eq!(rows(c.as_mut(), "SELECT * FROM people").await.len(), 2);
    // One made for a file that does not go in is not.
    std::fs::write(&path, "id,name,born\n1,Ewa,\n1,Jan,\n").unwrap();
    run_script(c.as_mut(), "DROP TABLE people").await;
    assert!(!load(c.as_mut(), &path, &plan).await);
    let left = "SELECT name FROM sqlite_schema WHERE name = 'people'";
    assert!(rows(c.as_mut(), left).await.is_empty());
    // Rows that fail may also be left out.
    plan.stop_on_error = false;
    assert!(load(c.as_mut(), &path, &plan).await);
    assert_eq!(rows(c.as_mut(), left).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn tables_go_into_one_workbook() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = open(&dir).await;
    run_script(c.as_mut(), SCHEMA).await;
    run_script(
        c.as_mut(),
        "CREATE TABLE empty (id INTEGER PRIMARY KEY, n TEXT)",
    )
    .await;
    let path = dir.path().join("all.xlsx");
    let mut file = std::fs::File::create(&path).unwrap();
    let summary = dump::run(
        c.as_mut(),
        SqliteDriver.dialect(),
        &ExportJob::Xlsx {
            database: "main".into(),
            tables: ["customers", "empty", "big_orders"]
                .map(String::from)
                .to_vec(),
        },
        &mut file,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .await
    .unwrap();
    assert_eq!((summary.objects, summary.rows), (3, 5));
    for (sheet, header) in [("customers", 3), ("empty", 2), ("big_orders", 5)] {
        let format = CsvFormat {
            sheet: Some(sheet.into()),
            ..CsvFormat::default()
        };
        let seen = csv_import::preview(&path, Some(format), Encoding::Utf8).unwrap();
        assert_eq!(seen.header.unwrap().len(), header, "{sheet}");
    }
}
