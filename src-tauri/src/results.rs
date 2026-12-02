//! Rows of results stay on the Rust side: a page can hold up to 100 000
//! rows, too many to send to the web view at once. The web view gets a
//! description of each result and asks for the rows it shows.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sondasql_core::export::{self, ExportOptions};
use sondasql_core::worker::{ConnId, Event, RequestId};
use sondasql_core::{clipboard, Column, ResultSet};
use tauri::{AppHandle, Emitter, Manager, State};

/// Identifies a kept result.
pub type ResultId = u64;

/// Longest text of a cell in the grid; the full value is copied.
const CELL_CHARS: usize = 200;

struct Kept {
    conn: ConnId,
    rows: ResultSet,
}

/// The results the web view shows. It releases them when it no longer
/// does; closing a connection releases its results.
#[derive(Default)]
pub struct ResultStore(Mutex<Store>);

#[derive(Default)]
struct Store {
    next: ResultId,
    results: HashMap<ResultId, Kept>,
}

impl ResultStore {
    pub fn insert(&self, conn: ConnId, rows: ResultSet) -> ResultId {
        let mut store = self.lock();
        store.next += 1;
        let id = store.next;
        store.results.insert(id, Kept { conn, rows });
        id
    }

    fn with<R>(&self, id: ResultId, f: impl FnOnce(&ResultSet) -> R) -> Result<R, String> {
        self.lock()
            .results
            .get(&id)
            .map(|kept| f(&kept.rows))
            .ok_or_else(|| format!("result {id} is no longer kept"))
    }

    pub fn release(&self, id: ResultId) {
        self.lock().results.remove(&id);
    }

    pub fn release_connection(&self, conn: ConnId) {
        self.lock().results.retain(|_, kept| kept.conn != conn);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// What the web view needs to draw a result before it has any rows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultInfo {
    id: ResultId,
    columns: Vec<Column>,
    row_count: usize,
    /// Columns whose values are all numbers (or NULL): shown right-aligned.
    numeric: Vec<bool>,
    /// A good starting width of each column, in characters.
    widths: Vec<usize>,
}

impl ResultInfo {
    fn of(id: ResultId, rows: &ResultSet) -> Self {
        let sample = &rows.rows[..rows.rows.len().min(200)];
        let numeric = (0..rows.columns.len())
            .map(|c| {
                let mut values = sample
                    .iter()
                    .filter_map(|row| row.get(c))
                    .filter(|v| !v.is_null());
                let mut any = false;
                let all = values.all(|v| {
                    any = true;
                    v.is_number()
                });
                any && all
            })
            .collect();
        let widths = rows
            .columns
            .iter()
            .enumerate()
            .map(|(c, column)| {
                sample
                    .iter()
                    .filter_map(|row| row.get(c))
                    .map(|v| v.to_cell_text(40).chars().count())
                    .chain([column.name.chars().count() + 2])
                    .max()
                    .unwrap_or(4)
            })
            .collect();
        Self {
            id,
            columns: rows.columns.clone(),
            row_count: rows.rows.len(),
            numeric,
            widths,
        }
    }
}

/// A page of a table, as the web view gets it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageInfo {
    result: ResultInfo,
    has_more: bool,
    /// How long the server took.
    seconds: f64,
}

/// Events that differ from the core's because their rows stay here.
#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum ViewEvent {
    Page {
        conn: ConnId,
        request: RequestId,
        result: Result<PageInfo, String>,
    },
}

/// Hands a worker event to the web view, keeping the rows of results.
pub fn forward(app: &AppHandle, event: Event) {
    let sent = match event {
        Event::Page {
            conn,
            request,
            result,
        } => {
            let store = app.state::<ResultStore>();
            let result = result.map(|(page, elapsed)| {
                let id = store.insert(conn, page.rows);
                let result = store
                    .with(id, |rows| ResultInfo::of(id, rows))
                    .expect("just inserted");
                PageInfo {
                    result,
                    has_more: page.has_more,
                    seconds: elapsed.as_secs_f64(),
                }
            });
            app.emit(
                crate::worker::EVENT,
                ViewEvent::Page {
                    conn,
                    request,
                    result,
                },
            )
        }
        other => app.emit(crate::worker::EVENT, &other),
    };
    if let Err(error) = sent {
        tracing::error!("cannot hand an event to the web view: {error}");
    }
}

/// Rows `from..from + count` of a result, as the grid shows them: `None`
/// for NULL, long texts cut.
#[tauri::command]
pub fn result_rows(
    store: State<'_, ResultStore>,
    id: ResultId,
    from: usize,
    count: usize,
) -> Result<Vec<Vec<Option<String>>>, String> {
    store.with(id, |rows| cells(rows, from, count))
}

fn cells(rows: &ResultSet, from: usize, count: usize) -> Vec<Vec<Option<String>>> {
    let end = from.saturating_add(count).min(rows.rows.len());
    rows.rows[from.min(end)..end]
        .iter()
        .map(|row| {
            row.iter()
                .map(|value| (!value.is_null()).then(|| value.to_cell_text(CELL_CHARS)))
                .collect()
        })
        .collect()
}

/// What to copy from a result.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CopyWhat {
    Cell {
        row: usize,
        column: usize,
    },
    /// Rows in the given order, without column names.
    Rows {
        rows: Vec<usize>,
    },
    /// Every row, with the column names first.
    All,
}

/// The full text to put on the clipboard: tab-separated rows that paste
/// into spreadsheets, or a single value.
#[tauri::command]
pub fn result_copy(
    store: State<'_, ResultStore>,
    id: ResultId,
    what: CopyWhat,
) -> Result<String, String> {
    store.with(id, |rows| copy_text(rows, &what))?
}

fn copy_text(result: &ResultSet, what: &CopyWhat) -> Result<String, String> {
    let rows = &result.rows;
    let missing = || "no such row".to_owned();
    Ok(match what {
        CopyWhat::Cell { row, column } => clipboard::cell(
            rows.get(*row)
                .and_then(|r| r.get(*column))
                .ok_or_else(missing)?,
        ),
        CopyWhat::Rows { rows: wanted } => {
            let selected: Vec<&[sondasql_core::Value]> = wanted
                .iter()
                .map(|&i| rows.get(i).map(Vec::as_slice).ok_or_else(missing))
                .collect::<Result<_, _>>()?;
            clipboard::rows(None, selected)
        }
        CopyWhat::All => {
            let header: Vec<String> = result.columns.iter().map(|c| c.name.clone()).collect();
            clipboard::rows(Some(&header), rows.iter().map(Vec::as_slice))
        }
    })
}

/// The web view no longer shows the result.
#[tauri::command]
pub fn release_result(store: State<'_, ResultStore>, id: ResultId) {
    store.release(id);
}

/// Where exported rows go and how they are written.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    id: ResultId,
    options: ExportOptions,
    /// Database and table named in `INSERT` statements.
    database: Option<String>,
    table: String,
    /// Driver id, for the SQL dialect.
    driver: String,
}

fn render(store: &ResultStore, request: &ExportRequest) -> Result<String, String> {
    let driver = crate::drivers::registry()
        .find(&request.driver)
        .ok_or_else(|| format!("unknown database type {}", request.driver))?;
    store.with(request.id, |rows| {
        export::render(
            rows,
            &request.options,
            driver.dialect(),
            request.database.as_deref(),
            &request.table,
        )
    })
}

/// The export as text, for the clipboard.
#[tauri::command]
pub fn export_text(
    store: State<'_, ResultStore>,
    request: ExportRequest,
) -> Result<String, String> {
    render(&store, &request)
}

/// Asks where to save the export and writes it. Returns the path, or
/// `None` when the user cancelled.
#[tauri::command]
pub async fn export_file(app: AppHandle, request: ExportRequest) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let text = render(&app.state::<ResultStore>(), &request)?;
    let format = request.options.format;
    let filter = match format {
        export::Format::Csv => "CSV",
        export::Format::Sql => "SQL",
    };
    let Some(path) = app
        .dialog()
        .file()
        .set_file_name(export::file_name(&request.table, format))
        .add_filter(filter, &[format.extension()])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    export::write_file(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(path.display().to_string()))
}

#[cfg(test)]
mod tests {
    use sondasql_core::Value;

    use super::*;

    fn result() -> ResultSet {
        ResultSet {
            columns: vec![
                Column {
                    name: "id".into(),
                    type_name: "INT".into(),
                },
                Column {
                    name: "name".into(),
                    type_name: "VARCHAR".into(),
                },
            ],
            rows: vec![
                vec![Value::Int(1), Value::Text("Zoë\nB".into())],
                vec![Value::Null, Value::Null],
                vec![Value::Int(3), Value::Text("x".repeat(300))],
            ],
        }
    }

    #[test]
    fn descriptions() {
        let info = ResultInfo::of(7, &result());
        assert_eq!(info.row_count, 3);
        assert_eq!(info.numeric, vec![true, false]);
        assert_eq!(info.widths, vec![4, 41]);
        let empty = ResultInfo::of(1, &ResultSet::default());
        assert_eq!(empty.row_count, 0);
    }

    #[test]
    fn cells_are_cut_and_null_is_none() {
        let rows = cells(&result(), 1, 5);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], vec![None, None]);
        assert_eq!(rows[1][1].as_ref().unwrap().chars().count(), CELL_CHARS + 1);
        assert_eq!(cells(&result(), 0, 1)[0][1].as_deref(), Some("Zoë B"));
        assert!(cells(&result(), 10, 5).is_empty());
    }

    #[test]
    fn copying() {
        let result = result();
        let copy = |what| copy_text(&result, &what).unwrap();
        assert_eq!(copy(CopyWhat::Cell { row: 1, column: 0 }), "NULL");
        assert_eq!(
            copy(CopyWhat::Rows { rows: vec![1, 0] }),
            "\t\n1\t\"Zoë\nB\"\n"
        );
        assert!(copy(CopyWhat::All).starts_with("id\tname\n1\t"));
        assert!(copy_text(&result, &CopyWhat::Cell { row: 9, column: 0 }).is_err());
    }

    #[test]
    fn the_store_releases_results() {
        let store = ResultStore::default();
        let a = store.insert(1, result());
        let b = store.insert(2, result());
        assert_ne!(a, b);
        store.release_connection(1);
        assert!(store.with(a, |_| ()).is_err());
        assert!(store.with(b, |_| ()).is_ok());
        store.release(b);
        assert!(store.with(b, |_| ()).is_err());
    }
}
