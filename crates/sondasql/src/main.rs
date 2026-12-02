// Hide the console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

use sondasql::app::SondaApp;
use sondasql::APP_NAME;
use sondasql_core::paths::AppPaths;

const ICON: &[u8] = include_bytes!("../../../assets/icon/sondasql-256.png");

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn,sondasql=info".into()),
        )
        .init();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id("sondasql")
        .with_inner_size([1100.0, 720.0])
        .with_min_inner_size([480.0, 360.0]);
    // The icon is embedded and valid; should decoding ever fail the window
    // simply keeps the default icon.
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON) {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    // Remember the window size and position next to config.toml.
    let persistence_path = AppPaths::detect().map(|paths| paths.window_file());
    let options = eframe::NativeOptions {
        persistence_path,
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(|cc| Ok(Box::new(SondaApp::new(cc)))),
    )
    .map_err(|e| anyhow::anyhow!("cannot open the window: {e}"))
}
