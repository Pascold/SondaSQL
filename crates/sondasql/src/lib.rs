//! SondaSQL: a lightweight, fast database client.
//!
//! The binary in `main.rs` is a thin wrapper around this library.

pub mod app;
pub mod drivers;
pub mod i18n;
pub mod ui;

pub use sondasql_core::{APP_NAME, AUTHOR, REPOSITORY_URL};

/// Version of the application, as in `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
