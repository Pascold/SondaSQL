//! SQL the core writes for the web view: formatting, ready queries,
//! operations from the tree and the statements of the process list.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sondasql_core::design::{self, DesignProblem, ForeignKeyDesign, TableDesign};
use sondasql_core::edit::Dialect;
use sondasql_core::favorites::{Favorite, Favorites};
use sondasql_core::maintenance::{Maintenance, MaintenanceKind};
use sondasql_core::objects::{self, ObjectDesign, ObjectStatements};
use sondasql_core::paths::AppPaths;
use sondasql_core::search::{self, SearchColumn, SearchOptions, TableSearch};
use sondasql_core::sql::format;
use sondasql_core::sql::templates::{self, Operation, QueryKind};
use sondasql_core::sql::{in_comment, SqlSyntax};
use sondasql_core::users::{self, Account, GrantScope, UserDesign, UserDialect, UserStatement};
use sondasql_core::{ColumnInfo, ObjectKind};
use tauri::State;

use crate::commands::{text_with, AppState};

fn dialect(state: &AppState, driver: &str) -> Result<&'static dyn Dialect, String> {
    crate::drivers::registry()
        .find(driver)
        .map(|driver| driver.dialect())
        .ok_or_else(|| {
            text_with(
                state.language(),
                "tools.unknown_driver",
                &[("driver", driver)],
            )
        })
}

/// `text` formatted for reading, in the SQL of `driver`.
#[tauri::command]
pub fn format_sql(state: State<'_, AppState>, text: String, driver: Option<String>) -> String {
    let syntax = driver
        .and_then(|driver| dialect(&state, &driver).ok())
        .map_or_else(Default::default, |dialect| dialect.syntax());
    format::format_with(&text, syntax)
}

/// A ready `SELECT`, `INSERT`, `UPDATE` or `DELETE` on a table.
#[tauri::command]
pub fn query_template(
    state: State<'_, AppState>,
    driver: String,
    database: Option<String>,
    table: String,
    columns: Vec<ColumnInfo>,
    primary_key: Option<Vec<String>>,
    kind: QueryKind,
) -> Result<String, String> {
    Ok(templates::query(
        dialect(&state, &driver)?,
        database.as_deref(),
        &table,
        &columns,
        primary_key.as_deref(),
        kind,
    ))
}

/// The statement of an operation, and the name to type before it runs.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationPlan {
    statements: Vec<String>,
    confirmation: Option<String>,
}

#[tauri::command]
pub fn operation_statement(
    state: State<'_, AppState>,
    driver: String,
    operation: Operation,
) -> Result<OperationPlan, String> {
    Ok(OperationPlan {
        statements: operation.statements(dialect(&state, &driver)?),
        confirmation: operation.confirmation().map(str::to_owned),
    })
}

/// The statements of the process list; `None` where the database has none.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessStatements {
    list: String,
}

/// The statements of the variables and status of the server.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VariableStatements {
    variables: String,
    status: String,
}

#[tauri::command]
pub fn variable_statements(
    state: State<'_, AppState>,
    driver: String,
) -> Result<Option<VariableStatements>, String> {
    Ok(dialect(&state, &driver)?
        .server_variables()
        .map(|(variables, status)| VariableStatements {
            variables: variables.into(),
            status: status.into(),
        }))
}

#[tauri::command]
pub fn process_statements(
    state: State<'_, AppState>,
    driver: String,
) -> Result<Option<ProcessStatements>, String> {
    Ok(dialect(&state, &driver)?
        .process_list()
        .map(|list| ProcessStatements { list: list.into() }))
}

/// The statement that stops a statement (`query_only`) or a connection.
#[tauri::command]
pub fn kill_statement(
    state: State<'_, AppState>,
    driver: String,
    id: u64,
    query_only: bool,
) -> Result<Option<String>, String> {
    Ok(dialect(&state, &driver)?.kill(id, query_only))
}

/// A table as the designer edits it, from its `CREATE` statement; `None`
/// where the database has no designer.
#[tauri::command]
pub fn table_design(
    state: State<'_, AppState>,
    driver: String,
    create: String,
) -> Result<Option<TableDesign>, String> {
    Ok(dialect(&state, &driver)?.parse_table(&create))
}

/// What saving a design runs, or why it cannot be saved yet.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignPlan {
    statements: Vec<String>,
    problems: Vec<DesignProblem>,
}

#[tauri::command]
pub fn design_statements(
    state: State<'_, AppState>,
    driver: String,
    database: String,
    original: Option<TableDesign>,
    design: TableDesign,
) -> Result<DesignPlan, String> {
    let dialect = dialect(&state, &driver)?;
    let mut problems = design::problems(&design);
    if let Some(original) = &original {
        problems.extend(dialect.table_problems(original, &design));
    }
    let statements = if problems.is_empty() {
        dialect.table_statements(&database, original.as_ref(), &design)
    } else {
        Vec::new()
    };
    Ok(DesignPlan {
        statements,
        problems,
    })
}

/// One table of a structure comparison: its `CREATE` statement in the
/// source and in the target, `None` where it is missing.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparedTable {
    name: String,
    source: Option<String>,
    target: Option<String>,
}

/// What makes the target like the source.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    /// Statements, each table's with a comment line before them.
    statements: Vec<String>,
    /// Tables that are the same.
    same: Vec<String>,
    /// Tables the designer cannot read, or whose change it refuses.
    skipped: Vec<(String, String)>,
}

/// The statements that make the tables of `target_database` like those of
/// the source: changed tables are altered, missing ones made and, with
/// `drop_extra`, tables only in the target dropped.
#[tauri::command]
pub fn compare_structures(
    state: State<'_, AppState>,
    driver: String,
    target_database: String,
    tables: Vec<ComparedTable>,
    drop_extra: bool,
) -> Result<Comparison, String> {
    let dialect = dialect(&state, &driver)?;
    let language = state.language();
    Ok(compare(
        dialect,
        &target_database,
        &tables,
        drop_extra,
        |key, args| text_with(language, key, args),
    ))
}

fn compare(
    dialect: &dyn Dialect,
    database: &str,
    tables: &[ComparedTable],
    drop_extra: bool,
    text: impl Fn(&str, &[(&str, &str)]) -> String,
) -> Comparison {
    let mut result = Comparison {
        statements: Vec::new(),
        same: Vec::new(),
        skipped: Vec::new(),
    };
    let unreadable = || text("compare.unreadable", &[]);
    // Foreign keys that go or change are dropped before anything else and
    // made at the end, as the tables they point to have to be ready.
    // SQLite needs neither and would copy the table each time.
    let split = dialect.syntax() != SqlSyntax::Sqlite;
    let (mut first, mut last) = (Vec::new(), Vec::new());
    for table in tables {
        let parse = |create: &str| dialect.parse_table(create);
        let (mut before, mut after) = (Vec::new(), Vec::new());
        let statements = match (&table.source, &table.target) {
            (None, None) => continue,
            (None, Some(target)) => {
                if drop_extra {
                    if let Some(old) = parse(target).filter(|_| split) {
                        let mut bare = design::aligned(&old, &old);
                        bare.foreign_keys.clear();
                        before = dialect.table_statements(database, Some(&old), &bare);
                    }
                    vec![format!(
                        "DROP TABLE {}",
                        dialect.qualify(database, &table.name)
                    )]
                } else {
                    continue;
                }
            }
            (Some(source), target) => {
                let Some(mut design) = parse(source) else {
                    result.skipped.push((table.name.clone(), unreadable()));
                    continue;
                };
                let original = match target {
                    Some(target) => match parse(target) {
                        Some(original) => Some(original),
                        None => {
                            result.skipped.push((table.name.clone(), unreadable()));
                            continue;
                        }
                    },
                    None => None,
                };
                match &original {
                    Some(original) => {
                        design = design::aligned(&design, original);
                        let problems = dialect.table_problems(original, &design);
                        if let Some(problem) = problems.first() {
                            let args: Vec<(&str, &str)> =
                                problem.args.iter().map(|(k, v)| (*k, v.as_str())).collect();
                            result
                                .skipped
                                .push((table.name.clone(), text(problem.key, &args)));
                            continue;
                        }
                    }
                    None => design.name = table.name.clone(),
                }
                if split {
                    let kept = unchanged_keys(dialect, database, original.as_ref(), &design);
                    let mut bare = design.clone();
                    bare.foreign_keys.retain(|k| kept.contains(&k.name));
                    let full = design::aligned(&design, &bare);
                    after = dialect.table_statements(database, Some(&bare), &full);
                    let old = original.map(|original| {
                        let mut old = design::aligned(&original, &original);
                        old.foreign_keys.retain(|k| kept.contains(&k.name));
                        before = dialect.table_statements(database, Some(&original), &old);
                        old
                    });
                    dialect.table_statements(database, old.as_ref(), &bare)
                } else {
                    dialect.table_statements(database, original.as_ref(), &design)
                }
            }
        };
        if statements.is_empty() && before.is_empty() && after.is_empty() {
            result.same.push(table.name.clone());
        }
        let title = format!("-- {}", in_comment(&table.name));
        for (list, statements) in [
            (&mut first, before),
            (&mut result.statements, statements),
            (&mut last, after),
        ] {
            if !statements.is_empty() {
                list.push(title.clone());
                list.extend(statements);
            }
        }
    }
    first.append(&mut result.statements);
    first.append(&mut last);
    result.statements = first;
    result
}

/// The names of the foreign keys of `design` that `original` has too.
fn unchanged_keys(
    dialect: &dyn Dialect,
    database: &str,
    original: Option<&TableDesign>,
    design: &TableDesign,
) -> Vec<String> {
    let Some(original) = original else {
        return Vec::new();
    };
    let unchanged = |key: &&ForeignKeyDesign| {
        let mut with = design::aligned(original, original);
        let Some(old) = (with.foreign_keys.iter_mut())
            .find(|k| k.original.is_some() && k.original == key.original)
        else {
            return false;
        };
        *old = (*key).clone();
        dialect
            .table_statements(database, Some(original), &with)
            .is_empty()
    };
    design
        .foreign_keys
        .iter()
        .filter(unchanged)
        .map(|key| key.name.clone())
        .collect()
}

/// The choices of the designer: data types, and the statements that list
/// engines and collations.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignChoices {
    types: &'static [&'static str],
    engines: Option<&'static str>,
    collations: Option<&'static str>,
    /// Engines, character sets and unsigned numbers (MariaDB, MySQL).
    table_options: bool,
    /// Columns and tables keep a comment.
    comments: bool,
    /// What a column that counts by itself is called.
    counter: &'static str,
    index_kinds: &'static [design::IndexKind],
    foreign_key_actions: &'static [&'static str],
    /// The columns of a table that is there can change places.
    moves_columns: bool,
}

#[tauri::command]
pub fn design_choices(state: State<'_, AppState>, driver: String) -> Result<DesignChoices, String> {
    let dialect = dialect(&state, &driver)?;
    let lists = dialect.table_option_lists();
    Ok(DesignChoices {
        table_options: lists.is_some(),
        comments: dialect.comments(),
        counter: dialect.counter_name(),
        index_kinds: dialect.index_kinds(),
        foreign_key_actions: dialect.foreign_key_actions(),
        moves_columns: dialect.moves_columns(),
        types: dialect.data_types(),
        engines: lists.map(|l| l.0),
        collations: dialect.collation_list(),
    })
}

/// The statements of a maintenance task on `tables`; empty where the
/// database has none.
#[tauri::command]
pub fn maintenance_statement(
    state: State<'_, AppState>,
    driver: String,
    database: String,
    tables: Vec<String>,
    task: Maintenance,
) -> Result<Vec<String>, String> {
    Ok(dialect(&state, &driver)?.maintenance(&database, &tables, &task))
}

/// The options of every maintenance task.
#[tauri::command]
pub fn maintenance_options(
    state: State<'_, AppState>,
    driver: String,
) -> Result<BTreeMap<MaintenanceKind, &'static [&'static str]>, String> {
    let dialect = dialect(&state, &driver)?;
    Ok(dialect
        .maintenance_kinds()
        .iter()
        .map(|kind| (*kind, dialect.maintenance_options(*kind)))
        .collect())
}

/// The statement that lists the columns to search in `database`.
#[tauri::command]
pub fn search_columns_statement(
    state: State<'_, AppState>,
    driver: String,
    database: String,
) -> Result<Option<String>, String> {
    Ok(dialect(&state, &driver)?.search_columns(&database))
}

/// One count per table with columns to search.
#[tauri::command]
pub fn search_plan(
    state: State<'_, AppState>,
    driver: String,
    database: String,
    columns: Vec<SearchColumn>,
    options: SearchOptions,
) -> Result<Vec<TableSearch>, String> {
    Ok(search::plan(
        dialect(&state, &driver)?,
        &database,
        &columns,
        &options,
    ))
}

/// A view, routine or trigger as its editor shows it; `None` where the
/// database has no editor for it. The `SELECT` of a view is formatted,
/// as servers keep it on one line.
#[tauri::command]
pub fn object_design(
    state: State<'_, AppState>,
    driver: String,
    kind: ObjectKind,
    create: String,
) -> Result<Option<ObjectDesign>, String> {
    let dialect = dialect(&state, &driver)?;
    Ok(dialect.parse_object(kind, &create).map(|mut design| {
        if design.kind == ObjectKind::View {
            design.body = format::format_with(&design.body, dialect.syntax());
        }
        design
    }))
}

/// A new view, routine or trigger (on `table`) to fill in, in the SQL of
/// `driver`.
#[tauri::command]
pub fn new_object(
    state: State<'_, AppState>,
    driver: Option<String>,
    kind: ObjectKind,
    table: String,
) -> Result<ObjectDesign, String> {
    Ok(match driver {
        Some(driver) => dialect(&state, &driver)?.new_object(kind, &table),
        None => objects::new_object(kind, &table),
    })
}

/// What saving an object runs, or why it cannot be saved yet.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectPlan {
    #[serde(flatten)]
    planned: ObjectStatements,
    problems: Vec<DesignProblem>,
}

#[tauri::command]
pub fn object_statements(
    state: State<'_, AppState>,
    driver: String,
    database: String,
    original: Option<ObjectDesign>,
    design: ObjectDesign,
) -> Result<ObjectPlan, String> {
    let problems = objects::problems(&design);
    let planned = if problems.is_empty() {
        dialect(&state, &driver)?.object_statements(&database, original.as_ref(), &design)
    } else {
        ObjectStatements::default()
    };
    Ok(ObjectPlan { planned, problems })
}

fn users(state: &AppState, driver: &str) -> Result<&'static dyn UserDialect, String> {
    dialect(state, driver)?
        .users()
        .ok_or_else(|| text_with(state.language(), "users.unsupported", &[]))
}

/// What the user manager reads: the statement of the accounts and the
/// privileges it offers on each scope.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserTools {
    list_accounts: &'static str,
    global: &'static [&'static str],
    database: &'static [&'static str],
    /// Privileges on a schema (a namespace), where databases have them.
    schema: &'static [&'static str],
    table: &'static [&'static str],
    /// Accounts have a host.
    hosts: bool,
}

#[tauri::command]
pub fn user_tools(state: State<'_, AppState>, driver: String) -> Result<Option<UserTools>, String> {
    Ok(dialect(&state, &driver)?.users().map(|users| {
        let database = GrantScope::Database {
            database: String::new(),
        };
        let table = GrantScope::Table {
            database: String::new(),
            table: String::new(),
        };
        let schema = GrantScope::Database {
            database: "database.schema".into(),
        };
        UserTools {
            list_accounts: users.list_accounts(),
            global: users.privileges(&GrantScope::Global),
            database: users.privileges(&database),
            schema: users.privileges(&schema),
            table: users.privileges(&table),
            hosts: users.hosts(),
        }
    }))
}

/// The statement that lists the grants of `account`.
#[tauri::command]
pub fn user_grants_statement(
    state: State<'_, AppState>,
    driver: String,
    account: Account,
) -> Result<String, String> {
    Ok(users(&state, &driver)?.show_grants(&account))
}

/// The account as the manager edits it, from its grants.
#[tauri::command]
pub fn user_design(
    state: State<'_, AppState>,
    driver: String,
    account: Account,
    grants: Vec<String>,
) -> Result<UserDesign, String> {
    Ok(users(&state, &driver)?.parse_grants(&account, &grants))
}

/// What saving an account runs, or why it cannot be saved yet.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserPlan {
    statements: Vec<UserStatement>,
    problems: Vec<DesignProblem>,
}

#[tauri::command]
pub fn user_statements(
    state: State<'_, AppState>,
    driver: String,
    original: Option<UserDesign>,
    design: UserDesign,
) -> Result<UserPlan, String> {
    let dialect = users(&state, &driver)?;
    let problems = users::problems_with(&design, dialect.hosts());
    let statements = if problems.is_empty() {
        users::statements(dialect, original.as_ref(), &design)
    } else {
        Vec::new()
    };
    Ok(UserPlan {
        statements,
        problems,
    })
}

#[tauri::command]
pub fn drop_user_statement(
    state: State<'_, AppState>,
    driver: String,
    account: Account,
) -> Result<String, String> {
    Ok(users(&state, &driver)?.drop_user(&account))
}

/// Favorite queries, kept in `favorites.toml`.
pub struct FavoritesState(Mutex<Favorites>);

impl FavoritesState {
    pub fn load() -> Self {
        Self(Mutex::new(Favorites::load(
            AppPaths::detect().map(|paths| paths.favorites_file()),
        )))
    }
}

#[tauri::command]
pub fn favorites(favorites: State<'_, FavoritesState>) -> Vec<Favorite> {
    favorites
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .items()
        .to_vec()
}

/// Replaces the favorites; returns them as kept (sorted, without blanks).
#[tauri::command]
pub fn save_favorites(
    state: State<'_, AppState>,
    favorites: State<'_, FavoritesState>,
    items: Vec<Favorite>,
) -> Result<Vec<Favorite>, String> {
    let mut kept = favorites.0.lock().unwrap_or_else(|e| e.into_inner());
    kept.set(items);
    kept.save().map_err(|error| {
        text_with(
            state.language(),
            "favorites.save_failed",
            &[("error", &error.to_string())],
        )
    })?;
    Ok(kept.items().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structures_are_compared_table_by_table() {
        let dialect = crate::drivers::registry().find("mysql").unwrap().dialect();
        let table = |name: &str, source: Option<&str>, target: Option<&str>| ComparedTable {
            name: name.into(),
            source: source.map(str::to_owned),
            target: target.map(str::to_owned),
        };
        let a = "CREATE TABLE `t` (\n  `id` int(11) NOT NULL,\n  `name` varchar(40) DEFAULT NULL,\n  `added` int(11) DEFAULT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB";
        let b = "CREATE TABLE `t` (\n  `id` int(11) NOT NULL,\n  `name` varchar(20) DEFAULT NULL,\n  `old` int(11) DEFAULT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB";
        let only = "CREATE TABLE `n` (\n  `id` int(11) NOT NULL\n) ENGINE=InnoDB";
        let tables = [
            table("t", Some(a), Some(b)),
            table("same", Some(only), Some(only)),
            table("n", Some(only), None),
            table("extra", None, Some(only)),
            table("bad", Some("not sql"), Some(b)),
        ];
        let text = |key: &str, _: &[(&str, &str)]| key.to_owned();
        let found = compare(dialect, "db", &tables, false, text);
        assert_eq!(found.same, ["same"]);
        assert_eq!(
            found.skipped,
            [("bad".to_string(), "compare.unreadable".to_string())]
        );
        let sql = found.statements.join("\n");
        assert!(sql.contains("-- t\nALTER TABLE `db`.`t`"), "{sql}");
        assert!(sql.contains("varchar(40)"), "{sql}");
        assert!(
            sql.contains("ADD COLUMN `added`") || sql.contains("ADD `added`"),
            "{sql}"
        );
        assert!(sql.contains("DROP COLUMN `old`"), "{sql}");
        assert!(sql.contains("-- n\nCREATE TABLE `db`.`n`"), "{sql}");
        assert!(!sql.contains("DROP TABLE"), "{sql}");
        let dropping = compare(dialect, "db", &tables, true, text);
        assert!(dropping
            .statements
            .iter()
            .any(|s| s == "DROP TABLE `db`.`extra`"));
    }

    /// A foreign key needs its table as the source has it, and keeps the
    /// one it points to from being changed or dropped.
    #[test]
    fn foreign_keys_go_first_and_come_last() {
        for (driver, q) in [("mysql", '`'), ("postgres", '"')] {
            let dialect = crate::drivers::registry().find(driver).unwrap().dialect();
            let make = |name: &str, kind: &str, key: Option<(&str, &str)>| {
                let mut inner = String::new();
                let mut after = String::new();
                if let Some((key, to)) = key {
                    let key = format!(
                        "CONSTRAINT {q}{key}{q} FOREIGN KEY ({q}id{q}) REFERENCES {q}{to}{q} ({q}id{q})"
                    );
                    if driver == "mysql" {
                        inner = format!(",\n  {key}");
                    } else {
                        after = format!(";\nALTER TABLE {q}{name}{q} ADD {key};");
                    }
                }
                Some(format!(
                    "CREATE TABLE {q}{name}{q} (\n  {q}id{q} {kind} NOT NULL,\n  PRIMARY KEY ({q}id{q}){inner}\n){after}"
                ))
            };
            let table =
                |name: &str, source: Option<String>, target: Option<String>| ComparedTable {
                    name: name.into(),
                    source,
                    target,
                };
            let tables = [
                table("a", make("a", "bigint", Some(("ka", "b"))), None),
                table("b", make("b", "bigint", None), None),
                table(
                    "c",
                    make("c", "bigint", Some(("kc", "b"))),
                    make("c", "integer", Some(("kc", "x"))),
                ),
                table(
                    "d",
                    make("d", "bigint", Some(("kd", "c"))),
                    make("d", "bigint", Some(("kd", "c"))),
                ),
                table("x", None, make("x", "integer", None)),
                table("y", None, make("y", "integer", Some(("ky", "x")))),
            ];
            let text = |key: &str, _: &[(&str, &str)]| key.to_owned();
            let found = compare(dialect, "db", &tables, true, text);
            assert_eq!(found.same, ["d"], "{driver}");
            let at = |part: &[&str]| {
                found
                    .statements
                    .iter()
                    .position(|s| part.iter().all(|p| s.contains(p)))
                    .unwrap_or_else(|| panic!("{driver} {part:?}: {:#?}", found.statements))
            };
            let made = at(&["CREATE TABLE", &format!("{q}b{q}")]);
            assert!(at(&["ADD CONSTRAINT", "ka"]) > made, "{driver}");
            assert!(at(&["ADD CONSTRAINT", "kc"]) > made, "{driver}");
            let dropped = at(&["DROP TABLE", &format!("{q}x{q}")]);
            assert!(at(&["DROP", "ALTER", "kc"]) < dropped, "{driver}");
            assert!(at(&["DROP", "ALTER", "ky"]) < dropped, "{driver}");
        }
    }
}
