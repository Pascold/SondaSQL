//! Import of SQL files such as dumps, and of CSV and Excel files into a table. The
//! core runs them in the background; progress and the end come as worker
//! events.

use std::path::{Path, PathBuf};

use serde::Serialize;
use sondasql_core::config::Language;
use sondasql_core::csv_import::{self, CsvFormat, CsvImport, CsvPreview, Encoding, InsertMode};
use sondasql_core::import::ImportOptions;
use sondasql_core::sql_file;
use sondasql_core::table_guess::{self, GuessOptions, GuessedTable};
use sondasql_core::worker::{Command, ConnId, RequestId};
use tauri::{AppHandle, Manager, State};

use crate::commands::{text_with, AppState};
use crate::worker::WorkerState;

/// A file chosen for an import.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportFile {
    path: String,
    name: String,
    /// Bytes.
    size: u64,
}

impl ImportFile {
    fn at(path: &Path) -> Result<Self, String> {
        let size = std::fs::metadata(path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .len();
        Ok(Self {
            name: sql_file::file_name(path),
            path: path.display().to_string(),
            size,
        })
    }
}

/// A file that was dropped on the window.
#[tauri::command]
pub fn dropped_file(path: PathBuf) -> Result<ImportFile, String> {
    ImportFile::at(&path)
}

/// Asks for the SQL file to import; `None` when the user cancelled.
#[tauri::command]
pub async fn pick_import_file(app: AppHandle) -> Result<Option<ImportFile>, String> {
    use tauri_plugin_dialog::DialogExt;
    let Some(path) = app
        .dialog()
        .file()
        // `dump.sql.gz` is decompressed while it is read.
        .add_filter("SQL", &["sql", "gz"])
        .add_filter("*", &["*"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    ImportFile::at(&path).map(Some)
}

/// Starts importing `path`; events `importProgress` and `imported` follow.
#[tauri::command]
pub fn import_file(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    conn: ConnId,
    request: RequestId,
    path: String,
    options: ImportOptions,
) -> Result<(), String> {
    let command = Command::Import {
        conn,
        request,
        path: PathBuf::from(path),
        options,
    };
    if worker.send(command) {
        Ok(())
    } else {
        Err(text_with(state.language(), "status.worker_missing", &[]))
    }
}

/// Stops a running import at the statement it runs.
#[tauri::command]
pub fn cancel_import(app: AppHandle, request: RequestId) {
    app.state::<WorkerState>()
        .send(Command::CancelImport { request });
}

/// Asks for the CSV or Excel file to import; `None` when the user cancelled.
#[tauri::command]
pub async fn pick_csv_file(app: AppHandle) -> Result<Option<ImportFile>, String> {
    use tauri_plugin_dialog::DialogExt;
    let Some(path) = app
        .dialog()
        .file()
        .add_filter("CSV, Excel", &["csv", "tsv", "txt", "gz", "xlsx", "xlsm"])
        .add_filter("*", &["*"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    ImportFile::at(&path).map(Some)
}

/// An encoding the CSV import reads.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EncodingInfo {
    id: Encoding,
    label: &'static str,
}

/// What the CSV import of a database type offers.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvOptions {
    encodings: Vec<EncodingInfo>,
    /// What the database does with rows whose key is taken.
    modes: Vec<InsertMode>,
}

#[tauri::command]
pub fn csv_options(driver: String) -> CsvOptions {
    let modes = crate::drivers::registry()
        .find(&driver)
        .map(|driver| {
            InsertMode::ALL
                .into_iter()
                .filter(|mode| driver.dialect().insert_prefix(*mode).is_some())
                .collect()
        })
        .unwrap_or_else(|| vec![InsertMode::Insert]);
    CsvOptions {
        encodings: Encoding::ALL
            .into_iter()
            .map(|id| EncodingInfo {
                id,
                label: id.label(),
            })
            .collect(),
        modes,
    }
}

/// The start of a CSV or Excel file read as `format`, or with the format found in
/// the file. A file that is not UTF-8 is taken for the usual Windows
/// encoding of the language.
#[tauri::command]
pub async fn csv_preview(
    state: State<'_, AppState>,
    path: String,
    format: Option<CsvFormat>,
) -> Result<CsvPreview, String> {
    let language = state.language();
    let fallback = match language {
        Language::Pl => Encoding::Windows1250,
        Language::En => Encoding::Windows1252,
    };
    let path = PathBuf::from(path);
    tauri::async_runtime::spawn_blocking(move || {
        csv_import::preview(&path, format, fallback).map_err(|e| {
            let error = sondasql_core::i18n::message(language, &e.to_string());
            format!("{}: {error}", path.display())
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Starts adding the rows of the CSV or Excel file `path` to a table; events
/// `importProgress` and `imported` follow, as for SQL files.
#[tauri::command]
pub fn import_csv(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    conn: ConnId,
    request: RequestId,
    path: String,
    import: CsvImport,
) -> Result<(), String> {
    let command = Command::ImportCsv {
        conn,
        request,
        path: PathBuf::from(path),
        import,
    };
    if worker.send(command) {
        Ok(())
    } else {
        Err(text_with(state.language(), "status.worker_missing", &[]))
    }
}

/// Reads the file at `path` and proposes the columns of a new table for it.
#[tauri::command]
pub async fn guess_table(
    state: State<'_, AppState>,
    path: PathBuf,
    driver: String,
    options: GuessOptions,
) -> Result<GuessedTable, String> {
    let language = state.language();
    let found = tauri::async_runtime::spawn_blocking(move || {
        let driver = crate::drivers::registry()
            .find(&driver)
            .ok_or_else(|| format!("unknown database type {driver}"))?;
        table_guess::guess(&path, driver.dialect(), &options)
    });
    let found = found.await.map_err(|e| e.to_string())?;
    found.map_err(|e| sondasql_core::i18n::message(language, &e))
}
