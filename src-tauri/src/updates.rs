//! The check for a newer release: on start and once a day while SondaSQL
//! stays open, if the settings allow it. The web view hears of a newer
//! release by the `update` event, or asks with [`latest_release`].

use std::sync::Mutex;

use sondasql_core::update::{self, Release};
use tauri::{AppHandle, Emitter, Manager};

use crate::commands::AppState;

/// The newer release found last, if any.
#[derive(Default)]
pub struct UpdateState {
    release: Mutex<Option<Release>>,
}

/// Starts the daily check on its own thread.
pub fn start(app: AppHandle) {
    let spawned = std::thread::Builder::new()
        .name("update-check".into())
        .spawn(move || loop {
            if app.state::<AppState>().config().check_updates {
                check_now(&app);
            }
            std::thread::sleep(update::CHECK_INTERVAL);
        });
    if let Err(error) = spawned {
        tracing::warn!("cannot start the update check: {error}");
    }
}

/// Checks once on its own thread, for example when the check is switched on.
pub fn check_soon(app: AppHandle) {
    let spawned = std::thread::Builder::new()
        .name("update-check-once".into())
        .spawn(move || check_now(&app));
    if let Err(error) = spawned {
        tracing::warn!("cannot start the update check: {error}");
    }
}

fn check_now(app: &AppHandle) {
    let Some(release) = update::check() else {
        return;
    };
    tracing::info!("a newer release is available: {}", release.tag);
    *lock(&app.state::<UpdateState>().release) = Some(release.clone());
    if let Err(error) = app.emit("update", &release) {
        tracing::warn!("cannot send the update event: {error}");
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The newer release found so far, for a web view that starts after the
/// check ended.
#[tauri::command]
pub fn latest_release(state: tauri::State<'_, UpdateState>) -> Option<Release> {
    lock(&state.release).clone()
}
