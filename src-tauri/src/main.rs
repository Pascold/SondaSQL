// No console window next to the app in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs::File;
use std::sync::Mutex;

use sondasql_core::paths::AppPaths;
use tracing_subscriber::fmt::writer::MakeWriterExt;
use tracing_subscriber::EnvFilter;

/// Warnings, and what the connections do, unless `RUST_LOG` says otherwise.
const DEFAULT_LOG: &str = "warn,sondasql_core=info,sondasql_mysql=info,sondasql_app=info";

fn main() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG));
    // The release build on Windows has no console, so the log also goes to
    // a file in the data folder, where a bug report can find it.
    let file = AppPaths::detect().and_then(|paths| {
        std::fs::create_dir_all(paths.base()).ok()?;
        File::create(paths.log_file()).ok()
    });
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    match file {
        Some(file) => builder
            .with_ansi(false)
            .with_writer(std::io::stderr.and(Mutex::new(file)))
            .init(),
        None => builder.init(),
    }
    sondasql_app::run();
}
