//! SondaSQL: the desktop application. Its user interface is a web view
//! (`ui/`); this crate is a thin layer whose commands call `sondasql_core`
//! and hand the answers to the web view.

mod commands;
mod diagram;
mod drivers;
mod exports;
mod files;
mod heidisql;
mod imports;
mod queries;
mod results;
mod sessions;
mod tools;
mod updates;
mod window;
mod worker;

use std::collections::BTreeMap;

use tauri::Manager;

/// Starts the application and blocks until it quits.
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(commands::AppState::load())
        .manage(worker::WorkerState::default())
        .manage(results::ResultStore::default())
        .manage(queries::QueryState::default())
        .manage(queries::HistoryState::load())
        .manage(files::EditorsState::load())
        .manage(tools::FavoritesState::load())
        .manage(updates::UpdateState::default())
        .setup(|app| {
            // The web view shows the window once its theme is applied.
            if let Some(main) = app.get_webview_window("main") {
                window::restore(&main);
            }
            let handle = app.handle().clone();
            if let Err(error) = app.state::<worker::WorkerState>().start(handle) {
                tracing::error!("cannot start the background runtime: {error}");
                app.state::<commands::AppState>()
                    .set_notice(commands::Notice {
                        key: "status.worker_failed",
                        args: BTreeMap::from([("error", error)]),
                    });
            }
            updates::start(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::startup,
            commands::texts,
            commands::save_settings,
            commands::export_settings,
            commands::import_settings,
            updates::latest_release,
            sessions::drivers,
            sessions::sessions,
            sessions::new_session,
            sessions::new_session_id,
            sessions::check_session,
            sessions::save_session,
            sessions::delete_session,
            sessions::remember_product,
            sessions::order_sessions,
            sessions::record_connection,
            sessions::session_stats,
            sessions::default_log_path,
            sessions::pick_session_file,
            sessions::load_password,
            sessions::ssh_host_key,
            sessions::trust_ssh_key,
            sessions::pick_ssh_key,
            sessions::pick_database_file,
            heidisql::heidisql_sessions,
            heidisql::pick_heidisql_file,
            heidisql::import_heidisql,
            sessions::test_session,
            sessions::connect_session,
            sessions::worker_send,
            results::result_rows,
            results::result_copy,
            results::result_find,
            results::result_summary,
            results::result_copy_as,
            results::edit_paste,
            results::edit_duplicate,
            results::filter_by_cell,
            results::column_filters,
            results::key_filter,
            results::explain_plan,
            results::release_result,
            results::export_text,
            results::export_file,
            results::edit_start,
            results::edit_cell,
            results::edit_add_row,
            results::cell_value,
            results::cell_save_file,
            results::cell_load_file,
            results::edit_toggle_delete,
            results::edit_discard,
            results::edit_commit,
            results::edit_preview,
            results::edit_save,
            queries::run_query,
            exports::export_objects,
            exports::cancel_export,
            exports::copy_tables,
            exports::compare_data,
            exports::save_comparison,
            imports::pick_import_file,
            imports::import_file,
            imports::cancel_import,
            imports::pick_csv_file,
            imports::dropped_file,
            imports::csv_options,
            imports::csv_preview,
            imports::guess_table,
            imports::import_csv,
            tools::format_sql,
            tools::query_template,
            tools::operation_statement,
            tools::process_statements,
            tools::variable_statements,
            tools::table_design,
            tools::design_statements,
            tools::compare_structures,
            diagram::diagram_layout,
            diagram::save_diagram,
            tools::design_choices,
            tools::kill_statement,
            tools::maintenance_statement,
            tools::maintenance_options,
            tools::search_columns_statement,
            tools::search_plan,
            tools::object_design,
            tools::new_object,
            tools::object_statements,
            tools::user_tools,
            tools::user_grants_statement,
            tools::user_design,
            tools::user_statements,
            tools::drop_user_statement,
            tools::favorites,
            tools::save_favorites,
            queries::load_structure,
            queries::complete,
            queries::spaces_used,
            queries::append_statement,
            queries::selects_one_table,
            queries::check_query,
            queries::history_entries,
            queries::history_clear,
            files::open_sql_file,
            files::read_sql_file,
            files::recent_files,
            files::clear_recent_files,
            files::save_sql_file,
            files::query_editors,
            files::save_query_editors,
            files::tab_layout,
            files::save_tab_layout,
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                window::save(window);
            }
        })
        .build(tauri::generate_context!());

    let app = match app {
        Ok(app) => app,
        Err(error) => {
            tracing::error!("SondaSQL cannot start: {error}");
            std::process::exit(1);
        }
    };
    app.run(|app, event| {
        // Connections are closed properly, so the server does not log
        // them as aborted.
        if let tauri::RunEvent::Exit = event {
            app.state::<worker::WorkerState>().stop();
        }
    });
}
