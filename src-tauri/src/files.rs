//! SQL files of the query editor and the editors kept between runs.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use sondasql_core::editors::{Editors, SavedEditor, SavedLayout};
use sondasql_core::paths::AppPaths;
use sondasql_core::sql_file::{self, Format, SqlFileError};
use tauri::{AppHandle, Manager, State};

use crate::commands::{text_with, AppState};

/// The query editors of every session, kept in `editors.toml`.
pub struct EditorsState(Mutex<Editors>);

impl EditorsState {
    pub fn load() -> Self {
        Self(Mutex::new(Editors::load(
            AppPaths::detect().map(|paths| paths.editors_file()),
        )))
    }

    /// Forgets the editors of a deleted session.
    pub fn remove(&self, session: &str) {
        let mut editors = lock(&self.0);
        if editors.remove(session) {
            if let Err(error) = editors.save() {
                tracing::error!("cannot save the query editors: {error}");
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// A file opened in an editor.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenedFile {
    path: String,
    name: String,
    text: String,
    format: Format,
}

/// Where an editor's text was saved.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedFile {
    path: String,
    name: String,
    format: Format,
}

/// The translated message of a file error.
fn message(state: &AppState, path: &Path, error: &SqlFileError, saving: bool) -> String {
    let size = format!("{}", sql_file::MAX_BYTES / (1024 * 1024));
    text_with(
        state.language(),
        error.text_key(saving),
        &[
            ("file", &path.display().to_string()),
            ("size", &size),
            ("error", &error.to_string()),
        ],
    )
}

fn opened(state: &AppState, path: PathBuf) -> Result<OpenedFile, String> {
    let (text, format) = sql_file::read(&path).map_err(|e| message(state, &path, &e, false))?;
    Ok(OpenedFile {
        name: sql_file::file_name(&path),
        path: path.display().to_string(),
        text,
        format,
    })
}

/// Asks for an SQL file and reads it; `None` when the user cancelled.
#[tauri::command]
pub async fn open_sql_file(app: AppHandle) -> Result<Option<OpenedFile>, String> {
    use tauri_plugin_dialog::DialogExt;
    let Some(path) = app
        .dialog()
        .file()
        .add_filter("SQL", &["sql"])
        .add_filter("*", &["*"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    let state = app.state::<AppState>();
    let file = opened(&state, path)?;
    recent(&state, &file.path, true);
    Ok(Some(file))
}

/// Reads a file: one of the recent files (`remember`, which moves it to
/// the top, or off the list if it cannot be read), or again for an editor
/// opened from `editors.toml`.
#[tauri::command]
pub fn read_sql_file(
    state: State<'_, AppState>,
    path: String,
    remember: bool,
) -> Result<OpenedFile, String> {
    let result = opened(&state, PathBuf::from(&path));
    if remember {
        recent(&state, &path, result.is_ok());
    }
    result
}

/// File > Recent SQL files, newest first.
#[tauri::command]
pub fn recent_files(state: State<'_, AppState>) -> Vec<String> {
    state.config().recent_files.clone()
}

#[tauri::command]
pub fn clear_recent_files(state: State<'_, AppState>) -> Result<(), String> {
    let mut config = state.config();
    config.recent_files.clear();
    state.save_config(&config)
}

/// Puts `path` first in File > Recent SQL files, or takes it off.
fn recent(state: &AppState, path: &str, keep: bool) {
    let mut config = state.config();
    let changed = if keep {
        config.add_recent_file(path)
    } else {
        config.remove_recent_file(path)
    };
    if changed {
        if let Err(error) = state.save_config(&config) {
            tracing::warn!("cannot keep the recent files: {error}");
        }
    }
}

/// Saves an editor's text to `path`, or asks where first (for a new file
/// or "Save as"). `None` when the user cancelled.
#[tauri::command]
pub async fn save_sql_file(
    app: AppHandle,
    path: Option<String>,
    name: String,
    text: String,
    format: Option<Format>,
) -> Result<Option<SavedFile>, String> {
    use tauri_plugin_dialog::DialogExt;
    let path = match path {
        Some(path) => PathBuf::from(path),
        None => {
            let Some(chosen) = app
                .dialog()
                .file()
                .set_file_name(name)
                .add_filter("SQL", &["sql"])
                .blocking_save_file()
            else {
                return Ok(None);
            };
            chosen.into_path().map_err(|e| e.to_string())?
        }
    };
    let format = format.unwrap_or_else(Format::native);
    let state = app.state::<AppState>();
    sql_file::write(&path, &text, format).map_err(|e| message(&state, &path, &e, true))?;
    let saved = SavedFile {
        name: sql_file::file_name(&path),
        path: path.display().to_string(),
        format,
    };
    recent(&state, &saved.path, true);
    Ok(Some(saved))
}

/// The editors a session had open the last time.
#[tauri::command]
pub fn query_editors(editors: State<'_, EditorsState>, session: String) -> Vec<SavedEditor> {
    lock(&editors.0).of(&session).to_vec()
}

/// Keeps the editors of a session for the next time it connects.
#[tauri::command]
pub fn save_query_editors(
    state: State<'_, AppState>,
    editors: State<'_, EditorsState>,
    session: String,
    list: Vec<SavedEditor>,
) -> Result<(), String> {
    let mut editors = lock(&editors.0);
    if !editors.set(&session, list) {
        return Ok(());
    }
    editors.save().map_err(|error| {
        tracing::error!("cannot save the query editors: {error}");
        text_with(
            state.language(),
            "file.editors_failed",
            &[("error", &error.to_string())],
        )
    })
}

/// The tabs a session had open the last time, if they were kept.
#[tauri::command]
pub fn tab_layout(editors: State<'_, EditorsState>, session: String) -> Option<SavedLayout> {
    lock(&editors.0).layout(&session).cloned()
}

/// Keeps the tabs of a session for the next time it connects; `None`
/// forgets them.
#[tauri::command]
pub fn save_tab_layout(
    state: State<'_, AppState>,
    editors: State<'_, EditorsState>,
    session: String,
    layout: Option<SavedLayout>,
) -> Result<(), String> {
    let mut editors = lock(&editors.0);
    if !editors.set_layout(&session, layout) {
        return Ok(());
    }
    editors.save().map_err(|error| {
        tracing::error!("cannot save the tabs: {error}");
        text_with(
            state.language(),
            "file.editors_failed",
            &[("error", &error.to_string())],
        )
    })
}
