//! The query editor: running scripts, their results, the query history
//! and name completion. Everything is decided by the core; rows stay in
//! the [`ResultStore`].

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use sondasql_core::history::{self, History, HistoryEntry};
use sondasql_core::paths::AppPaths;
use sondasql_core::sql::complete::{self, Names, Suggestion};
use sondasql_core::sql::params;
use sondasql_core::sql::run::{self, RunMode, RunStatement};
use sondasql_core::worker::{Command, ConnId, Event, RequestId};
use sondasql_core::{ObjectKind, QueryOutcome};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::commands::{text_with, AppState};
use crate::results::{ResultInfo, ResultStore};
use crate::worker::WorkerState;

/// Most rows kept of one result of the query editor.
const MAX_QUERY_ROWS: usize = 100_000;

/// Runs in progress and the names for completion.
#[derive(Default)]
pub struct QueryState {
    /// Editor line of every statement of a running request.
    runs: Mutex<HashMap<RequestId, Vec<usize>>>,
    /// Tables and columns, by connection and database.
    names: Mutex<HashMap<(ConnId, String), Names>>,
    /// Database of every structure being loaded.
    structures: Mutex<HashMap<RequestId, String>>,
}

impl QueryState {
    /// The database a structure was asked for; forgotten once read.
    pub fn structure_database(&self, request: RequestId) -> Option<String> {
        lock(&self.structures).remove(&request)
    }

    pub fn release_connection(&self, conn: ConnId) {
        lock(&self.names).retain(|(c, _), _| *c != conn);
    }
}

/// The query history, kept in `history.toml`.
pub struct HistoryState(Mutex<History>);

impl HistoryState {
    pub fn load() -> Self {
        Self(Mutex::new(History::load(
            AppPaths::detect().map(|paths| paths.history_file()),
        )))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a run takes; the results come as worker events.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunPlan {
    statements: Vec<RunStatement>,
    /// A statement may change tables or columns: names are read again
    /// once the run is over.
    changes_names: bool,
    /// The history could not be saved (a translated message).
    history_error: Option<String>,
}

/// Runs statements of `script`: all of them, the selection or the one at
/// the cursor. `from` and `to` are the selection in UTF-16 units.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn run_query(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    queries: State<'_, QueryState>,
    history: State<'_, HistoryState>,
    conn: ConnId,
    request: RequestId,
    database: Option<String>,
    session: String,
    driver: String,
    script: String,
    mode: RunMode,
    from: usize,
    to: usize,
    params: Option<std::collections::HashMap<String, String>>,
) -> Result<RunPlan, String> {
    let start = run::byte_offset(&script, from);
    let end = run::byte_offset(&script, to);
    // `session` is the name the history shows; the database type of the
    // connection says how its statements are split.
    let dialect = crate::drivers::registry()
        .find(&driver)
        .map(|driver| driver.dialect());
    let statements = match dialect {
        Some(dialect) => run::statements_in(
            &script,
            mode,
            start,
            end,
            dialect.syntax(),
            dialect.explain(),
        ),
        None => run::statements(&script, mode, start, end),
    };
    let syntax = dialect.map_or_else(Default::default, |d| d.syntax());
    // Named parameters take the values typed for them.
    let statements = match (&params, dialect) {
        (Some(values), Some(dialect)) => statements
            .into_iter()
            .map(|mut statement| {
                statement.text = params::fill(&statement.text, dialect.syntax(), values, dialect)
                    .map_err(|name| {
                    text_with(state.language(), "params.missing", &[("name", &name)])
                })?;
                Ok(statement)
            })
            .collect::<Result<Vec<_>, String>>()?,
        _ => statements,
    };
    let mut plan = RunPlan {
        changes_names: statements
            .iter()
            .any(|s| run::changes_names(&s.text, syntax)),
        history_error: None,
        statements,
    };
    if plan.statements.is_empty() {
        return Ok(plan);
    }
    let texts: Vec<String> = plan.statements.iter().map(|s| s.text.clone()).collect();
    {
        let mut history = lock(&history.0);
        history.add(history::now(), &session, database.as_deref(), &texts);
        if let Err(error) = history.save() {
            tracing::error!("cannot save the query history: {error}");
            plan.history_error = Some(text_with(
                state.language(),
                "history.save_failed",
                &[("error", &error.to_string())],
            ));
        }
    }
    lock(&queries.runs).insert(request, plan.statements.iter().map(|s| s.line).collect());
    let command = Command::Execute {
        conn,
        request,
        database,
        statements: texts,
        max_rows: MAX_QUERY_ROWS,
        user: true,
    };
    if !worker.send(command) {
        lock(&queries.runs).remove(&request);
        return Err(text_with(state.language(), "status.worker_missing", &[]));
    }
    Ok(plan)
}

/// What to ask before a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryCheck {
    /// The names of the parameters (`:name`), each once.
    parameters: Vec<String>,
    /// Tables that an `UPDATE` or `DELETE` without `WHERE` changes whole.
    every_row: Vec<String>,
}

/// What to ask before a run of `mode`.
#[tauri::command]
pub fn check_query(
    driver: String,
    script: String,
    mode: RunMode,
    from: usize,
    to: usize,
) -> Result<QueryCheck, String> {
    let dialect = crate::drivers::registry()
        .find(&driver)
        .ok_or_else(|| format!("unknown database type {driver}"))?
        .dialect();
    let start = run::byte_offset(&script, from);
    let end = run::byte_offset(&script, to);
    let statements = run::statements_in(
        &script,
        mode,
        start,
        end,
        dialect.syntax(),
        dialect.explain(),
    );
    let texts = || statements.iter().map(|s| s.text.as_str());
    let mut every_row: Vec<String> = Vec::new();
    for table in texts().filter_map(|sql| run::changes_every_row(sql, dialect.syntax())) {
        if !every_row.contains(&table) {
            every_row.push(table);
        }
    }
    Ok(QueryCheck {
        parameters: params::names(texts(), dialect.syntax()),
        every_row,
    })
}

/// One result of a statement, as the web view gets it.
#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OutcomeInfo {
    Rows {
        result: ResultInfo,
        /// The server sent more rows than were kept.
        truncated: bool,
        total: u64,
        /// There are more than `total`: reading stopped.
        stopped: bool,
    },
    Affected {
        rows: u64,
        last_insert_id: Option<u64>,
        warnings: u16,
    },
    /// What the statement printed.
    Messages { lines: Vec<String> },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatementInfo {
    outcomes: Vec<OutcomeInfo>,
    seconds: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatementError {
    message: String,
    /// Editor line of the error, counted from 0.
    line: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum QueryEvent {
    Statement {
        conn: ConnId,
        request: RequestId,
        index: usize,
        result: Result<StatementInfo, StatementError>,
    },
    Completions {
        conn: ConnId,
        request: RequestId,
        database: String,
        /// How many columns are known, or why they could not be read.
        result: Result<usize, String>,
    },
}

/// Hands events of the query editor to the web view; others are passed
/// on as they are.
pub fn forward(app: &AppHandle, event: Event) -> tauri::Result<()> {
    let queries = app.state::<QueryState>();
    match event {
        Event::Statement {
            conn,
            request,
            index,
            result,
        } => {
            let result = match result {
                Ok((outcomes, elapsed)) => {
                    let store = app.state::<ResultStore>();
                    let outcomes = outcomes
                        .into_iter()
                        .map(|outcome| match outcome {
                            QueryOutcome::Rows {
                                rows,
                                truncated,
                                total,
                                stopped,
                            } => OutcomeInfo::Rows {
                                result: store.keep(conn, rows),
                                truncated,
                                total,
                                stopped,
                            },
                            QueryOutcome::Affected {
                                rows,
                                last_insert_id,
                                warnings,
                            } => OutcomeInfo::Affected {
                                rows,
                                last_insert_id,
                                warnings,
                            },
                            QueryOutcome::Messages { lines } => OutcomeInfo::Messages { lines },
                        })
                        .collect();
                    Ok(StatementInfo {
                        outcomes,
                        seconds: elapsed.as_secs_f64(),
                    })
                }
                Err(message) => {
                    let first = lock(&queries.runs)
                        .get(&request)
                        .and_then(|lines| lines.get(index).copied())
                        .unwrap_or(0);
                    let (line, message) = run::place_error(first, &message);
                    Err(StatementError { message, line })
                }
            };
            app.emit(
                crate::worker::EVENT,
                QueryEvent::Statement {
                    conn,
                    request,
                    index,
                    result,
                },
            )
        }
        Event::Completions {
            conn,
            request,
            database,
            result,
        } => {
            let result = result.map(|columns| {
                let count = columns.len();
                lock(&queries.names).insert((conn, database.clone()), Names::from_columns(columns));
                count
            });
            app.emit(
                crate::worker::EVENT,
                QueryEvent::Completions {
                    conn,
                    request,
                    database,
                    result,
                },
            )
        }
        Event::Executed {
            conn,
            request,
            cancelled,
        } => {
            lock(&queries.runs).remove(&request);
            app.emit(
                crate::worker::EVENT,
                Event::Executed {
                    conn,
                    request,
                    cancelled,
                },
            )
        }
        other => app.emit(crate::worker::EVENT, &other),
    }
}

/// Loads the structure of an object; the answer comes as the worker event
/// `structure`, with its lists kept as results.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn load_structure(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    queries: State<'_, QueryState>,
    conn: ConnId,
    request: RequestId,
    database: String,
    name: String,
    kind: ObjectKind,
) -> Result<(), String> {
    lock(&queries.structures).insert(request, database.clone());
    let command = Command::LoadStructure {
        conn,
        request,
        database,
        name,
        kind,
    };
    if worker.send(command) {
        Ok(())
    } else {
        lock(&queries.structures).remove(&request);
        Err(text_with(state.language(), "status.worker_missing", &[]))
    }
}

/// Suggestions for the word before the cursor, in UTF-16 units.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Completions {
    from: usize,
    to: usize,
    items: Vec<Suggestion>,
}

/// The databases or schemas that the tables of the statement around
/// `cursor` (UTF-16 units) are in, as it names them.
#[tauri::command]
pub fn spaces_used(driver: String, text: String, cursor: usize) -> Vec<String> {
    let syntax = crate::drivers::registry()
        .find(&driver)
        .map_or_else(Default::default, |driver| driver.dialect().syntax());
    complete::spaces_used(&text, run::byte_offset(&text, cursor), syntax)
}

/// Tables, columns, functions and keywords for the word before `cursor`
/// (UTF-16 units) in the SQL of `driver`; after `table.` that table's
/// columns, after `other.` the tables of one of `others` (databases or
/// schemas, each with its namespace). Without a word only when `explicit` (Ctrl+Space).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn complete(
    queries: State<'_, QueryState>,
    conn: ConnId,
    database: Option<String>,
    text: String,
    cursor: usize,
    explicit: bool,
    driver: String,
    others: Vec<(String, String)>,
) -> Option<Completions> {
    let all = lock(&queries.names);
    let empty = Names::default();
    // Without its schema SQL Server finds only what is in that of the user.
    let schema = database
        .as_deref()
        .and_then(|database| sondasql_core::namespace::split(database).1);
    let own = database.clone().unwrap_or_default();
    let names = database
        .and_then(|database| all.get(&(conn, database)))
        .unwrap_or(&empty);
    // Databases or schemas the text names before a dot, by their namespace.
    // One whose names are not read yet has none: those of the tab would be
    // of other tables.
    let mut others: Vec<(&str, &Names)> = others
        .iter()
        .map(|(qualifier, namespace)| {
            let names = all.get(&(conn, namespace.clone())).unwrap_or(&empty);
            (qualifier.as_str(), names)
        })
        .collect();
    let syntax = crate::drivers::registry()
        .find(&driver)
        .map_or_else(Default::default, |driver| driver.dialect().syntax());
    let schema = schema
        .as_deref()
        .filter(|_| syntax == sondasql_core::sql::SqlSyntax::TSql);
    // In SQL Server the schema of the tab is written before its tables too.
    if let Some(schema) = schema {
        others.extend([(schema, names), (own.as_str(), names)]);
    }
    let context = complete::Context {
        names,
        syntax,
        schema: schema.filter(|schema| !schema.eq_ignore_ascii_case("dbo")),
        others: &others,
    };
    let cursor = run::byte_offset(&text, cursor);
    let suggestions = complete::suggest_in(&text, cursor, &context, explicit)?;
    Some(Completions {
        from: run::utf16_offset(&text, suggestions.start),
        to: run::utf16_offset(&text, suggestions.end),
        items: suggestions.items,
    })
}

/// True if a result of `sql` can be edited when its columns come from one
/// table (see [`run::selects_one_table`]).
#[tauri::command]
pub fn selects_one_table(driver: String, sql: String) -> bool {
    crate::drivers::registry()
        .find(&driver)
        .is_some_and(|driver| run::selects_one_table(&sql, driver.dialect().syntax()))
}

/// `text` with `sql` added as a statement at its end.
#[tauri::command]
pub fn append_statement(driver: Option<String>, text: String, sql: String) -> String {
    let syntax = driver
        .and_then(|driver| crate::drivers::registry().find(&driver))
        .map_or_else(Default::default, |driver| driver.dialect().syntax());
    run::append_statement(&text, &sql, syntax)
}

/// An entry of the query history as the window shows it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    #[serde(flatten)]
    entry: HistoryEntry,
    /// How long ago, as a text key and its number.
    age: (&'static str, u64),
}

/// Entries whose SQL contains `filter`, newest first, and how many there
/// are in all.
#[tauri::command]
pub fn history_entries(
    history: State<'_, HistoryState>,
    filter: String,
) -> (Vec<HistoryItem>, usize) {
    let history = lock(&history.0);
    let now = history::now();
    let items = history
        .search(&filter)
        .map(|entry| HistoryItem {
            entry: entry.clone(),
            age: history::age(now, entry.time),
        })
        .collect();
    (items, history.len())
}

#[tauri::command]
pub fn history_clear(
    state: State<'_, AppState>,
    history: State<'_, HistoryState>,
) -> Result<(), String> {
    let mut history = lock(&history.0);
    history.clear();
    history.save().map_err(|error| {
        text_with(
            state.language(),
            "history.save_failed",
            &[("error", &error.to_string())],
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes_as_json() {
        let affected = OutcomeInfo::Affected {
            rows: 2,
            last_insert_id: Some(7),
            warnings: 0,
        };
        let json = serde_json::to_value(&affected).unwrap();
        assert_eq!(json["kind"], "affected");
        assert_eq!(json["lastInsertId"], 7);
        let event = QueryEvent::Statement {
            conn: 1,
            request: 2,
            index: 0,
            result: Err(StatementError {
                message: "bad".into(),
                line: 3,
            }),
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "statement");
        assert_eq!(json["result"]["Err"]["line"], 3);
    }

    #[test]
    fn history_items_as_json() {
        let item = HistoryItem {
            entry: HistoryEntry {
                time: 5,
                session: "Local".into(),
                database: None,
                sql: "SELECT 1".into(),
            },
            age: ("history.just_now", 0),
        };
        let json = serde_json::to_value(&item).unwrap();
        assert_eq!(json["sql"], "SELECT 1");
        assert_eq!(json["age"][0], "history.just_now");
        let _: std::collections::BTreeMap<String, serde_json::Value> =
            serde_json::from_value(json).unwrap();
    }
}
