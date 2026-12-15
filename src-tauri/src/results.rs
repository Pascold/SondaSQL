//! Rows of results stay on the Rust side: a page can hold up to 100 000
//! rows, too many to send to the web view at once. The web view gets a
//! description of each result and asks for the rows it shows.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sondasql_core::edit::{primary_key, statement, Edits, Shown};
use sondasql_core::export::{self, ExportOptions};
use sondasql_core::worker::{ConnId, Event, RequestId};
use sondasql_core::{clipboard, Column, ResultSet, TableStructure, Value};
use tauri::{AppHandle, Emitter, Manager, State};

/// Identifies a kept result.
pub type ResultId = u64;

/// Longest text of a cell in the grid; the full value is copied.
const CELL_CHARS: usize = 200;

struct Kept {
    conn: ConnId,
    rows: ResultSet,
    /// Changes typed in the Data tab that are not saved yet.
    edits: Edits,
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
        store.results.insert(
            id,
            Kept {
                conn,
                rows,
                edits: Edits::default(),
            },
        );
        id
    }

    /// Keeps `rows` and describes them for the web view.
    pub fn keep(&self, conn: ConnId, rows: ResultSet) -> ResultInfo {
        let info_of = |id| ResultInfo::of(id, &rows);
        let mut store = self.lock();
        store.next += 1;
        let id = store.next;
        let info = info_of(id);
        store.results.insert(
            id,
            Kept {
                conn,
                rows,
                edits: Edits::default(),
            },
        );
        info
    }

    fn with<R>(&self, id: ResultId, f: impl FnOnce(&ResultSet) -> R) -> Result<R, String> {
        self.with_kept(id, |kept| f(&kept.rows))
    }

    fn with_kept<R>(&self, id: ResultId, f: impl FnOnce(&mut Kept) -> R) -> Result<R, String> {
        self.lock()
            .results
            .get_mut(&id)
            .map(f)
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
    /// The table whose rows the result shows, if they can be edited by
    /// it (see [`sondasql_core::source_table`]).
    source: Option<ResultSource>,
}

/// The table of a result.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultSource {
    database: String,
    table: String,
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
            source: sondasql_core::source_table(&rows.columns).map(|(database, table)| {
                ResultSource {
                    database: database.to_owned(),
                    table: table.to_owned(),
                }
            }),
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
    Structure {
        conn: ConnId,
        request: RequestId,
        result: Result<Box<StructureInfo>, String>,
    },
}

/// The structure of an object, and the key that finds its rows.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StructureInfo {
    structure: TableStructure,
    /// `None` when rows cannot be told apart safely (no primary key, or
    /// one over a column prefix).
    primary_key: Option<Vec<String>>,
    /// Columns, indexes and foreign keys as kept results; the web view
    /// releases them when it does not show them.
    lists: [ResultInfo; 3],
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
        Event::Structure {
            conn,
            request,
            result,
        } => app.emit(
            crate::worker::EVENT,
            ViewEvent::Structure {
                conn,
                request,
                result: result.map(|structure| {
                    let store = app.state::<ResultStore>();
                    let language = app.state::<crate::commands::AppState>().language();
                    let database = app
                        .state::<crate::queries::QueryState>()
                        .structure_database(request)
                        .unwrap_or_default();
                    let lists = sondasql_core::structure::lists(&structure, &database, language)
                        .map(|rows| store.keep(conn, rows));
                    Box::new(StructureInfo {
                        primary_key: primary_key(&structure),
                        structure,
                        lists,
                    })
                }),
            },
        ),
        other => crate::queries::forward(app, other),
    };
    if let Err(error) = sent {
        tracing::error!("cannot hand an event to the web view: {error}");
    }
}

/// A row as the grid shows it, with the unsaved changes.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowView {
    /// `None` for NULL, long texts cut.
    cells: Vec<Option<String>>,
    /// Columns with a changed value.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    changed: Vec<usize>,
    /// Columns of a new row left to their default.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    defaults: Vec<usize>,
    state: RowState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RowState {
    Loaded,
    New,
    Deleted,
}

/// Rows `from..from + count` of a result: the loaded rows, then the new
/// ones.
#[tauri::command]
pub fn result_rows(
    store: State<'_, ResultStore>,
    id: ResultId,
    from: usize,
    count: usize,
) -> Result<Vec<RowView>, String> {
    store.with_kept(id, |kept| rows_of(kept, from, count))
}

fn rows_of(kept: &Kept, from: usize, count: usize) -> Vec<RowView> {
    let loaded = kept.rows.rows.len();
    let shown = loaded + kept.edits.inserted.len();
    let end = from.saturating_add(count).min(shown);
    (from.min(end)..end)
        .map(|row| {
            let mut view = RowView {
                cells: Vec::with_capacity(kept.rows.columns.len()),
                changed: Vec::new(),
                defaults: Vec::new(),
                state: if row >= loaded {
                    RowState::New
                } else if kept.edits.deleted.contains(&row) {
                    RowState::Deleted
                } else {
                    RowState::Loaded
                },
            };
            for column in 0..kept.rows.columns.len() {
                let cell = match kept.edits.shown(&kept.rows, row, column) {
                    Some(Shown::Value(value)) => {
                        (!value.is_null()).then(|| value.to_cell_text(CELL_CHARS))
                    }
                    Some(Shown::Default) => {
                        view.defaults.push(column);
                        None
                    }
                    None => None,
                };
                if kept.edits.changed.contains_key(&(row, column)) {
                    view.changed.push(column);
                }
                view.cells.push(cell);
            }
            view
        })
        .collect()
}

/// The unsaved changes of a result, after each edit.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditsSummary {
    /// Rows shown: the loaded ones and the new ones.
    row_count: usize,
    /// Rows that will be updated, inserted or deleted.
    changes: usize,
}

impl EditsSummary {
    fn of(kept: &Kept) -> Self {
        Self {
            row_count: kept.rows.rows.len() + kept.edits.inserted.len(),
            changes: kept.edits.row_count(),
        }
    }
}

/// The full text of a cell to type in, or `None` if it cannot be edited.
#[tauri::command]
pub fn edit_start(
    store: State<'_, ResultStore>,
    id: ResultId,
    row: usize,
    column: usize,
) -> Result<Option<String>, String> {
    store.with_kept(id, |kept| {
        if !kept.edits.editable(&kept.rows, row, column) {
            return None;
        }
        Some(match kept.edits.shown(&kept.rows, row, column) {
            Some(Shown::Value(value)) if !value.is_null() => value.to_text(),
            _ => String::new(),
        })
    })
}

/// A change of one cell.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CellEdit {
    /// Typed text; the server converts it to the column's type. In a
    /// binary column `0x…` hex is the bytes it spells.
    Text {
        text: String,
    },
    Null,
    /// The column's default; for a loaded row the loaded value.
    Default,
}

#[tauri::command]
pub fn edit_cell(
    store: State<'_, ResultStore>,
    id: ResultId,
    row: usize,
    column: usize,
    edit: CellEdit,
) -> Result<EditsSummary, String> {
    store.with_kept(id, |kept| {
        if kept.edits.editable(&kept.rows, row, column) || matches!(edit, CellEdit::Default) {
            let value = match edit {
                CellEdit::Text { text } => Some(kept.edits.typed(&kept.rows, row, column, text)),
                CellEdit::Null => Some(Value::Null),
                CellEdit::Default => None,
            };
            kept.edits.set(&kept.rows, row, column, value);
        }
        EditsSummary::of(kept)
    })
}

/// Bytes of a cell shown in hex in the cell window.
const HEX_PREVIEW_BYTES: usize = 64 * 1024;

/// The whole value of one cell, for the cell window.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CellValue {
    Null,
    /// A new row's column left to its default.
    Default,
    Text {
        text: String,
    },
    Bytes {
        size: usize,
        /// The first bytes in hex, without `0x`.
        hex: String,
        /// The bytes as text, when they are UTF-8.
        text: Option<String>,
    },
}

/// A cell as the cell window shows it.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CellView {
    value: CellValue,
    column: String,
    type_name: String,
    /// Bytes are expected (a binary column, or a cell holding bytes).
    binary: bool,
    /// Text can be typed in (see `Edits::editable`).
    editable: bool,
    /// A file can be loaded into the cell (no size limit).
    loadable: bool,
}

fn cell_view(kept: &Kept, row: usize, column: usize) -> Option<CellView> {
    let meta = kept.rows.columns.get(column)?;
    let shown = kept.edits.shown(&kept.rows, row, column)?;
    let value = match shown {
        Shown::Default => CellValue::Default,
        Shown::Value(Value::Null) => CellValue::Null,
        Shown::Value(Value::Bytes(bytes)) => {
            let preview = &bytes[..bytes.len().min(HEX_PREVIEW_BYTES)];
            let mut hex = String::with_capacity(preview.len() * 2);
            for byte in preview {
                hex.push_str(&format!("{byte:02X}"));
            }
            CellValue::Bytes {
                size: bytes.len(),
                hex,
                text: std::str::from_utf8(bytes).ok().map(str::to_owned),
            }
        }
        Shown::Value(other) => CellValue::Text {
            text: other.to_text(),
        },
    };
    let binary = sondasql_core::edit::is_binary_type(&meta.type_name)
        || meta.type_name.to_ascii_uppercase().contains("BLOB")
        || matches!(value, CellValue::Bytes { .. });
    Some(CellView {
        value,
        column: meta.name.clone(),
        type_name: meta.type_name.clone(),
        binary,
        editable: kept.edits.editable(&kept.rows, row, column),
        loadable: !kept.edits.deleted.contains(&row)
            && !meta.type_name.eq_ignore_ascii_case("GEOMETRY"),
    })
}

/// The whole value of a cell, with what can be done with it.
#[tauri::command]
pub fn cell_value(
    store: State<'_, ResultStore>,
    id: ResultId,
    row: usize,
    column: usize,
) -> Result<Option<CellView>, String> {
    store.with_kept(id, |kept| cell_view(kept, row, column))
}

/// The bytes of a cell as a file is written: bytes as they are, anything
/// else as UTF-8 text.
fn cell_bytes(kept: &Kept, row: usize, column: usize) -> Option<Vec<u8>> {
    match kept.edits.shown(&kept.rows, row, column)? {
        Shown::Value(Value::Bytes(bytes)) => Some(bytes.clone()),
        Shown::Value(Value::Null) | Shown::Default => None,
        Shown::Value(other) => Some(other.to_text().into_bytes()),
    }
}

/// Asks where to save the value of a cell and writes it. Returns the path,
/// or `None` when the user cancelled.
#[tauri::command]
pub async fn cell_save_file(
    app: AppHandle,
    id: ResultId,
    row: usize,
    column: usize,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let store = app.state::<ResultStore>();
    let (bytes, name) = store.with_kept(id, |kept| {
        let name = kept
            .rows
            .columns
            .get(column)
            .map_or_else(|| "value".to_owned(), |c| c.name.clone());
        (cell_bytes(kept, row, column), name)
    })?;
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    let Some(path) = app
        .dialog()
        .file()
        .set_file_name(export::safe_file_name(&name, "bin"))
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(path.display().to_string()))
}

/// Asks for a file and puts its contents in a cell: bytes in a binary
/// column, else its text (which must be UTF-8). Returns the changes,
/// unchanged when the user cancelled.
#[tauri::command]
pub async fn cell_load_file(
    app: AppHandle,
    id: ResultId,
    row: usize,
    column: usize,
) -> Result<EditsSummary, String> {
    use tauri_plugin_dialog::DialogExt;
    let store = app.state::<ResultStore>();
    let summary = |store: &ResultStore| store.with_kept(id, |kept| EditsSummary::of(kept));
    let Some(path) = app.dialog().file().blocking_pick_file() else {
        return summary(&store);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    store.with_kept(id, |kept| {
        let view = cell_view(kept, row, column).ok_or("no such cell")?;
        if !view.loadable {
            return Err(format!("{} cannot take a file", view.column));
        }
        let value = if view.binary {
            Value::Bytes(bytes)
        } else {
            Value::Text(
                String::from_utf8(bytes)
                    .map_err(|_| format!("{} is not UTF-8 text", path.display()))?,
            )
        };
        kept.edits.set(&kept.rows, row, column, Some(value));
        Ok(EditsSummary::of(kept))
    })?
}

#[tauri::command]
pub fn edit_add_row(store: State<'_, ResultStore>, id: ResultId) -> Result<EditsSummary, String> {
    store.with_kept(id, |kept| {
        kept.edits.add_row(kept.rows.columns.len());
        EditsSummary::of(kept)
    })
}

/// Deletes loaded rows (or keeps them again) and drops new ones.
#[tauri::command]
pub fn edit_toggle_delete(
    store: State<'_, ResultStore>,
    id: ResultId,
    rows: Vec<usize>,
) -> Result<EditsSummary, String> {
    store.with_kept(id, |kept| {
        kept.edits.toggle_delete(kept.rows.rows.len(), &rows);
        EditsSummary::of(kept)
    })
}

/// The changes were saved: they go into the rows of the result, which
/// cannot be loaded again like a page of a table.
#[tauri::command]
pub fn edit_commit(store: State<'_, ResultStore>, id: ResultId) -> Result<ResultInfo, String> {
    store.with_kept(id, |kept| {
        kept.edits.apply(&mut kept.rows);
        ResultInfo::of(id, &kept.rows)
    })
}

#[tauri::command]
pub fn edit_discard(store: State<'_, ResultStore>, id: ResultId) -> Result<EditsSummary, String> {
    store.with_kept(id, |kept| {
        kept.edits = Edits::default();
        EditsSummary::of(kept)
    })
}

/// Why the statements could not be built.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PreviewError {
    /// A key column is not among the loaded columns.
    KeyMissing {
        column: String,
    },
    Failed {
        message: String,
    },
}

/// The statements that save the changes, for the preview before they run.
#[tauri::command]
pub fn edit_preview(
    store: State<'_, ResultStore>,
    id: ResultId,
    database: String,
    table: String,
    driver: String,
    key: Vec<String>,
) -> Result<Vec<String>, PreviewError> {
    let driver = crate::drivers::registry()
        .find(&driver)
        .ok_or_else(|| PreviewError::Failed {
            message: format!("unknown database type {driver}"),
        })?;
    store
        .with_kept(id, |kept| kept.edits.row_edits(&kept.rows, &key))
        .map_err(|message| PreviewError::Failed { message })?
        .map_err(|column| PreviewError::KeyMissing { column })
        .map(|edits| {
            edits
                .iter()
                .map(|edit| statement(driver.dialect(), &database, &table, edit))
                .collect()
        })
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

/// The filter of a Data tab with a condition on the value of a cell added:
/// rows with the same value, or with another one.
#[tauri::command]
pub fn filter_by_cell(
    store: State<'_, ResultStore>,
    id: ResultId,
    row: usize,
    column: usize,
    kind: sondasql_core::edit::FilterKind,
    driver: String,
    filter: String,
) -> Result<String, String> {
    let dialect = crate::drivers::registry()
        .find(&driver)
        .ok_or_else(|| format!("unknown database type {driver}"))?
        .dialect();
    store.with(id, |rows| {
        let name = &rows.columns.get(column).ok_or("no such column")?.name;
        let value = rows
            .rows
            .get(row)
            .and_then(|r| r.get(column))
            .ok_or("no such row")?;
        let condition = sondasql_core::edit::filter_condition(dialect, name, value, kind);
        Ok(sondasql_core::edit::add_condition(&filter, &condition))
    })?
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

/// The cell of a search, as `row` and the column's place among the shown
/// columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GridCell {
    row: usize,
    column: usize,
}

/// What a search in a result found.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FindResult {
    /// Cells that hold the text.
    count: usize,
    /// The next of them after the cell searched from (the first one
    /// without it, the last one going back), around the end.
    found: Option<GridCell>,
    /// Its number among the matches, from 1.
    number: usize,
}

/// Finds `text` in the cells of the shown rows, without regard to case:
/// `columns` are the indexes of the shown columns in their order, and the
/// rows are searched by these columns.
#[tauri::command]
pub fn result_find(
    store: State<'_, ResultStore>,
    id: ResultId,
    text: String,
    columns: Vec<usize>,
    from: Option<GridCell>,
    backwards: bool,
) -> Result<FindResult, String> {
    store.with_kept(id, |kept| find(kept, &text, &columns, from, backwards))
}

fn find(
    kept: &Kept,
    text: &str,
    columns: &[usize],
    from: Option<GridCell>,
    backwards: bool,
) -> FindResult {
    let needle = text.to_lowercase();
    let mut matches = Vec::new();
    if !needle.is_empty() {
        let shown = kept.rows.rows.len() + kept.edits.inserted.len();
        for row in 0..shown {
            for (place, &column) in columns.iter().enumerate() {
                let Some(Shown::Value(value)) = kept.edits.shown(&kept.rows, row, column) else {
                    continue;
                };
                if value.is_null() {
                    continue;
                }
                let haystack = match value {
                    Value::Bytes(_) => value.to_cell_text(CELL_CHARS),
                    other => other.to_text(),
                };
                if haystack.to_lowercase().contains(&needle) {
                    matches.push(GridCell { row, column: place });
                }
            }
        }
    }
    let key = |c: &GridCell| (c.row, c.column);
    let at = match (from, backwards) {
        (None, false) => Some(0),
        (None, true) => matches.len().checked_sub(1),
        (Some(from), false) => {
            let after = matches.partition_point(|c| key(c) <= key(&from));
            Some(if after < matches.len() { after } else { 0 })
        }
        (Some(from), true) => {
            let before = matches.partition_point(|c| key(c) < key(&from));
            before.checked_sub(1).or(matches.len().checked_sub(1))
        }
    };
    let found = at.and_then(|k| matches.get(k).copied());
    FindResult {
        count: matches.len(),
        found,
        number: found.map_or(0, |_| at.unwrap_or(0) + 1),
    }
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
        export::Format::Json => "JSON",
        export::Format::Markdown => "Markdown",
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
                    source: None,
                },
                Column {
                    name: "name".into(),
                    type_name: "VARCHAR".into(),
                    source: None,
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

    fn kept() -> Kept {
        Kept {
            conn: 1,
            rows: result(),
            edits: Edits::default(),
        }
    }

    #[test]
    fn cells_are_shown_whole() {
        let mut kept = kept();
        let long = cell_view(&kept, 2, 1).unwrap();
        assert_eq!(
            long.value,
            CellValue::Text {
                text: "x".repeat(300)
            }
        );
        assert!(long.editable && !long.binary);
        assert_eq!(cell_view(&kept, 1, 1).unwrap().value, CellValue::Null);
        assert!(cell_view(&kept, 9, 0).is_none());

        // Pending bytes are shown in hex, and as text when they are UTF-8.
        kept.edits
            .set(&kept.rows, 0, 1, Some(Value::Bytes(b"Zo\xC3\xAB".to_vec())));
        let bytes = cell_view(&kept, 0, 1).unwrap();
        assert_eq!(
            bytes.value,
            CellValue::Bytes {
                size: 4,
                hex: "5A6FC3AB".into(),
                text: Some("Zoë".into()),
            }
        );
        assert!(bytes.binary);
        assert_eq!(cell_bytes(&kept, 0, 1).unwrap(), b"Zo\xC3\xAB");
        assert_eq!(cell_bytes(&kept, 0, 0).unwrap(), b"1");
        assert!(cell_bytes(&kept, 1, 0).is_none());

        kept.edits.add_row(2);
        assert_eq!(cell_view(&kept, 3, 0).unwrap().value, CellValue::Default);
    }

    #[test]
    fn cells_are_cut_and_null_is_none() {
        let rows = rows_of(&kept(), 1, 5);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].cells, vec![None, None]);
        assert_eq!(rows[0].state, RowState::Loaded);
        let long = rows[1].cells[1].as_ref().unwrap();
        assert_eq!(long.chars().count(), CELL_CHARS + 1);
        assert_eq!(rows_of(&kept(), 0, 1)[0].cells[1].as_deref(), Some("Zoë B"));
        assert!(rows_of(&kept(), 10, 5).is_empty());
    }

    #[test]
    fn rows_show_the_changes() {
        let mut kept = kept();
        kept.edits
            .set(&kept.rows, 0, 1, Some(Value::Text("new".into())));
        kept.edits.toggle_delete(3, &[1]);
        kept.edits.add_row(2);
        kept.edits.set(&kept.rows, 3, 0, Some(Value::Null));
        let rows = rows_of(&kept, 0, 10);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].cells[1].as_deref(), Some("new"));
        assert_eq!(rows[0].changed, vec![1]);
        assert_eq!(rows[1].state, RowState::Deleted);
        assert_eq!(rows[3].state, RowState::New);
        assert_eq!(rows[3].cells, vec![None, None]);
        assert_eq!(rows[3].defaults, vec![1]);
        let summary = EditsSummary::of(&kept);
        assert_eq!(summary.row_count, 4);
        assert_eq!(summary.changes, 3);
        let json = serde_json::to_value(&rows[0]).unwrap();
        assert_eq!(json["state"], "loaded");
        assert!(json.get("defaults").is_none());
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

    #[test]
    fn finding_text() {
        let mut kept = kept();
        let cell = |row, column| Some(GridCell { row, column });
        let find = |kept: &Kept, text: &str, columns: &[usize], from, backwards| {
            let r = find(kept, text, columns, from, backwards);
            (r.count, r.found.map(|c| (c.row, c.column)), r.number)
        };
        // Case does not matter, NULL is not text, and the whole value
        // counts, beyond what the grid shows.
        assert_eq!(
            find(&kept, "zoË", &[0, 1], None, false),
            (1, Some((0, 1)), 1)
        );
        assert_eq!(find(&kept, "null", &[0, 1], None, false), (0, None, 0));
        assert_eq!(
            find(&kept, &"x".repeat(250), &[0, 1], None, false),
            (1, Some((2, 1)), 1)
        );
        // Next and back, around the end.
        assert_eq!(find(&kept, "3", &[0, 1], None, false), (1, Some((2, 0)), 1));
        kept.rows.rows[1][1] = Value::Text("b3".into());
        assert_eq!(find(&kept, "b", &[0, 1], None, false), (2, Some((0, 1)), 1));
        assert_eq!(
            find(&kept, "b", &[0, 1], cell(0, 1), false),
            (2, Some((1, 1)), 2)
        );
        assert_eq!(
            find(&kept, "b", &[0, 1], cell(1, 1), false),
            (2, Some((0, 1)), 1)
        );
        assert_eq!(
            find(&kept, "b", &[0, 1], cell(0, 1), true),
            (2, Some((1, 1)), 2)
        );
        assert_eq!(find(&kept, "b", &[0, 1], None, true), (2, Some((1, 1)), 2));
        assert_eq!(
            find(&kept, "3", &[0, 1], cell(1, 0), false),
            (2, Some((1, 1)), 1)
        );
        // Only the shown columns, by their place.
        assert_eq!(find(&kept, "b", &[1], None, false), (2, Some((0, 0)), 1));
        assert_eq!(find(&kept, "3", &[1, 0], None, false), (2, Some((1, 0)), 1));
        assert_eq!(find(&kept, "b", &[0], None, false), (0, None, 0));
        // Typed changes and new rows count.
        let rows = kept.rows.clone();
        kept.edits
            .set(&rows, 0, 0, Some(Value::Text("found".into())));
        assert_eq!(find(&kept, "found", &[0, 1], None, false).0, 1);
        assert_eq!(find(&kept, "", &[0, 1], None, false), (0, None, 0));
    }
}
