//! SondaSQL: a lightweight, fast database client.
//!
//! The binary in `main.rs` is a thin wrapper around this library.

pub mod app;
pub mod clipboard;
pub mod config;
pub mod drivers;
pub mod history;
pub mod i18n;
pub mod paths;
pub mod secrets;
pub mod sql;
pub mod ui;
pub mod worker;

/// Name of the application shown in the window title, menus and dialogs.
pub const APP_NAME: &str = "SondaSQL";

/// Version of the application, as in `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Home page of the project.
pub const REPOSITORY_URL: &str = "https://github.com/Pascold/SondaSQL";
