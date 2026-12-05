//! Import of SQL files such as dumps. The core runs them in the background;
//! progress and the end come as worker events.

use std::path::PathBuf;

use serde::Serialize;
use sondasql_core::import::ImportOptions;
use sondasql_core::sql_file;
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
    let size = std::fs::metadata(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .len();
    Ok(Some(ImportFile {
        name: sql_file::file_name(&path),
        path: path.display().to_string(),
        size,
    }))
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
