//! Exports of whole tables and databases to a file. The core writes them
//! in the background; progress and the end come as worker events.

use sondasql_core::data_compare::CompareJob;
use sondasql_core::dump::ExportJob;
use sondasql_core::export;
use sondasql_core::worker::{Command, ConnId, RequestId};
use tauri::{AppHandle, Manager};

use crate::commands::{text_with, AppState};
use crate::worker::WorkerState;

/// Asks where to save the export and starts it. Returns the path, or
/// `None` when the user cancelled the dialog; the export then runs in the
/// background (events `exportProgress` and `exported`).
#[tauri::command]
pub async fn export_objects(
    app: AppHandle,
    conn: ConnId,
    request: RequestId,
    job: ExportJob,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (name, filter, extension) = match &job {
        ExportJob::Sql { database, options } => {
            // One table is named after the table, more after the database.
            let base = match options.objects.as_slice() {
                [single] => single.as_str(),
                _ => database.as_str(),
            };
            (export::file_name(base, export::Format::Sql), "SQL", "sql")
        }
        ExportJob::Csv { table, .. } => {
            (export::file_name(table, export::Format::Csv), "CSV", "csv")
        }
        ExportJob::Xlsx { database, tables } => {
            let base = match tables.as_slice() {
                [single] => single,
                _ => database,
            };
            (
                export::file_name(base, export::Format::Xlsx),
                "Excel",
                "xlsx",
            )
        }
    };
    let Some(path) = app
        .dialog()
        .file()
        .set_file_name(name)
        .add_filter(filter, &[extension])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    let shown = path.display().to_string();
    let command = Command::Export {
        conn,
        request,
        job,
        path,
    };
    if app.state::<WorkerState>().send(command) {
        Ok(Some(shown))
    } else {
        let language = app.state::<AppState>().language();
        Err(text_with(language, "status.worker_missing", &[]))
    }
}

/// Copies tables of `conn` to a database of `to`; the end comes as the
/// event `copied`.
#[tauri::command]
pub fn copy_tables(
    app: AppHandle,
    conn: ConnId,
    request: RequestId,
    to: ConnId,
    job: sondasql_core::copy::CopyJob,
) -> Result<(), String> {
    let command = Command::Copy {
        conn,
        request,
        to,
        job,
    };
    if app.state::<WorkerState>().send(command) {
        Ok(())
    } else {
        let language = app.state::<AppState>().language();
        Err(text_with(language, "status.worker_missing", &[]))
    }
}

/// Compares the rows of a table of `conn` with one of `to`; the end comes as
/// the event `dataCompared`.
#[tauri::command]
pub fn compare_data(
    app: AppHandle,
    conn: ConnId,
    request: RequestId,
    to: ConnId,
    job: CompareJob,
) -> Result<(), String> {
    let command = Command::CompareData {
        conn,
        request,
        to,
        job,
        path: None,
    };
    if app.state::<WorkerState>().send(command) {
        Ok(())
    } else {
        let language = app.state::<AppState>().language();
        Err(text_with(language, "status.worker_missing", &[]))
    }
}

/// Like [`compare_data`], with every statement in a file. Asks where to save
/// it and returns the path, or `None` when the user cancelled the dialog.
#[tauri::command]
pub async fn save_comparison(
    app: AppHandle,
    conn: ConnId,
    request: RequestId,
    to: ConnId,
    job: CompareJob,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let Some(path) = app
        .dialog()
        .file()
        .set_file_name(export::file_name(&job.to_table, export::Format::Sql))
        .add_filter("SQL", &["sql"])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    let shown = path.display().to_string();
    let command = Command::CompareData {
        conn,
        request,
        to,
        job,
        path: Some(path),
    };
    if app.state::<WorkerState>().send(command) {
        Ok(Some(shown))
    } else {
        let language = app.state::<AppState>().language();
        Err(text_with(language, "status.worker_missing", &[]))
    }
}

/// Stops a running export, copy or comparison; the file an export began is removed.
#[tauri::command]
pub fn cancel_export(app: AppHandle, request: RequestId) {
    app.state::<WorkerState>()
        .send(Command::CancelExport { request });
}
