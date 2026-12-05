//! SQL the core writes for the web view: formatting, ready queries,
//! operations from the tree and the statements of the process list.

use serde::Serialize;
use sondasql_core::design::{self, DesignProblem, TableDesign};
use sondasql_core::edit::Dialect;
use sondasql_core::sql::format;
use sondasql_core::sql::templates::{self, Operation, QueryKind};
use sondasql_core::ColumnInfo;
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

/// `text` formatted for reading.
#[tauri::command]
pub fn format_sql(text: String) -> String {
    format::format(&text)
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
    statement: String,
    confirmation: Option<String>,
}

#[tauri::command]
pub fn operation_statement(
    state: State<'_, AppState>,
    driver: String,
    operation: Operation,
) -> Result<OperationPlan, String> {
    Ok(OperationPlan {
        statement: operation.statement(dialect(&state, &driver)?),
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
    let problems = design::problems(&design);
    let statements = if problems.is_empty() {
        dialect(&state, &driver)?.table_statements(&database, original.as_ref(), &design)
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
}

#[tauri::command]
pub fn design_choices(state: State<'_, AppState>, driver: String) -> Result<DesignChoices, String> {
    let dialect = dialect(&state, &driver)?;
    let lists = dialect.table_option_lists();
    Ok(DesignChoices {
        types: dialect.data_types(),
        engines: lists.map(|l| l.0),
        collations: lists.map(|l| l.1),
    })
}
