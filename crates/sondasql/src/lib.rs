//! SondaSQL: a lightweight, fast database client.
//!
//! The binary in `main.rs` is a thin wrapper around this library.

pub mod app;
pub mod clipboard;
pub mod drivers;
pub mod history;
pub mod i18n;
pub mod sql;
pub mod ui;
pub mod worker;

pub use sondasql_core::APP_NAME;

/// Version of the application, as in `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Home page of the project.
pub const REPOSITORY_URL: &str = "https://github.com/Pascold/SondaSQL";
