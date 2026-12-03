//! Size and position of the main window, kept in `window.toml` in the data
//! folder (next to the settings, so `SONDASQL_HOME` keeps everything in one
//! place).

use sondasql_core::config::WindowState;
use sondasql_core::paths::AppPaths;
use tauri::{LogicalPosition, LogicalSize, Runtime, WebviewWindow, Window};

/// Puts the window where it was closed, before it is shown. A position on
/// a screen that is gone is not used.
pub fn restore<R: Runtime>(window: &WebviewWindow<R>) {
    let Some(state) = AppPaths::detect().and_then(|paths| WindowState::load(&paths.window_file()))
    else {
        return;
    };
    let on_screen = window
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .any(|monitor| {
            let scale = monitor.scale_factor();
            let at = monitor.position().to_logical::<f64>(scale);
            let size = monitor.size().to_logical::<f64>(scale);
            // The title bar must be on the screen to move the window.
            state.x + 100.0 > at.x
                && state.x < at.x + size.width - 100.0
                && state.y >= at.y - 8.0
                && state.y < at.y + size.height - 40.0
        });
    let _ = window.set_size(LogicalSize::new(state.width, state.height));
    if on_screen {
        let _ = window.set_position(LogicalPosition::new(state.x, state.y));
    } else {
        let _ = window.center();
    }
    if state.maximized {
        let _ = window.maximize();
    }
}

/// Saves where the window is. A maximized window keeps the size it had
/// before, so it opens maximized and restores to that size.
pub fn save<R: Runtime>(window: &Window<R>) {
    let Some(paths) = AppPaths::detect() else {
        return;
    };
    let path = paths.window_file();
    if window.is_minimized().unwrap_or(false) {
        return;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let state = match (maximized, WindowState::load(&path)) {
        (true, Some(before)) => WindowState {
            maximized: true,
            ..before
        },
        _ => {
            let scale = window.scale_factor().unwrap_or(1.0);
            let (Ok(position), Ok(size)) = (window.outer_position(), window.inner_size()) else {
                return;
            };
            let position = position.to_logical::<f64>(scale);
            let size = size.to_logical::<f64>(scale);
            WindowState {
                x: position.x,
                y: position.y,
                width: size.width,
                height: size.height,
                maximized,
            }
        }
    };
    if let Err(error) = state.save(&path) {
        tracing::warn!("cannot save the window position: {error}");
    }
}
