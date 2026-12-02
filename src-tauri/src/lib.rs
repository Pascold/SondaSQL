//! SondaSQL with the Tauri user interface. This crate is a thin layer: its
//! commands call `sondasql_core` and hand the answers to the web view.

mod commands;

use tauri_plugin_window_state::StateFlags;

/// Starts the application and blocks until it quits.
pub fn run() {
    let state = commands::AppState::load();
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(
            // The frontend shows the window once its theme is applied, so
            // the visibility is not restored.
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(StateFlags::all() - StateFlags::VISIBLE)
                .build(),
        )
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            commands::startup,
            commands::texts,
            commands::save_settings,
        ])
        .run(tauri::generate_context!())
        .unwrap_or_else(|error| {
            tracing::error!("SondaSQL stopped: {error}");
            std::process::exit(1);
        });
}
