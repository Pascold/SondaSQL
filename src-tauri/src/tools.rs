//! SQL the core writes for the web view: formatting, ready queries,
//! operations from the tree and the statements of the process list.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::Serialize;
use sondasql_core::design::{self, DesignProblem, TableDesign};
use sondasql_core::edit::Dialect;
use sondasql_core::favorites::{Favorite, Favorites};
use sondasql_core::maintenance::{Maintenance, MaintenanceKind};
use sondasql_core::objects::{self, ObjectDesign, ObjectStatements};
use sondasql_core::paths::AppPaths;
use sondasql_core::search::{self, SearchColumn, SearchOptions, TableSearch};
use sondasql_core::sql::format;
use sondasql_core::sql::templates::{self, Operation, QueryKind};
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
    table: String,
    columns: Vec<ColumnInfo>,
    primary_key: Option<Vec<String>>,
    kind: QueryKind,
) -> Result<String, String> {
    Ok(templates::query(
        dialect(&state, &driver)?,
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
}

#[tauri::command]
pub fn design_choices(state: State<'_, AppState>, driver: String) -> Result<DesignChoices, String> {
    let dialect = dialect(&state, &driver)?;
    let lists = dialect.table_option_lists();
    Ok(DesignChoices {
        table_options: lists.is_some(),
        comments: dialect.comments(),
        types: dialect.data_types(),
        engines: lists.map(|l| l.0),
        collations: lists.map(|l| l.1),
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
    statements: Vec<String>,
    drops_first: bool,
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
    Ok(ObjectPlan {
        statements: planned.statements,
        drops_first: planned.drops_first,
        problems,
    })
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
