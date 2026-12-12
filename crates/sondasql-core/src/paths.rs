//! Locations of everything SondaSQL writes to disk.

use std::path::{Path, PathBuf};

/// Environment variable that overrides the data directory (useful for tests,
/// development and portable setups).
pub const HOME_ENV: &str = "SONDASQL_HOME";

/// All files live in one directory: `config.toml`, `history.toml`,
/// `editors.toml`, `window.toml` and `sondasql.log`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    base: PathBuf,
}

impl AppPaths {
    pub fn new(base: impl Into<PathBuf>) -> Self {
        Self { base: base.into() }
    }

    /// `SONDASQL_HOME` if set, otherwise the platform config directory
    /// (`%APPDATA%\SondaSQL\config`, `~/.config/sondasql`,
    /// `~/Library/Application Support/SondaSQL`).
    pub fn detect() -> Option<Self> {
        if let Some(home) = std::env::var_os(HOME_ENV).filter(|v| !v.is_empty()) {
            return Some(Self::new(home));
        }
        directories::ProjectDirs::from("", "", crate::APP_NAME).map(|d| Self::new(d.config_dir()))
    }

    pub fn base(&self) -> &Path {
        &self.base
    }

    pub fn config_file(&self) -> PathBuf {
        self.base.join("config.toml")
    }

    /// The query logs of sessions, by default.
    pub fn query_logs(&self) -> PathBuf {
        self.base.join("logs")
    }

    /// Query editors of every session, opened again on connecting.
    pub fn editors_file(&self) -> PathBuf {
        self.base.join("editors.toml")
    }

    /// Saved queries with a name.
    pub fn favorites_file(&self) -> PathBuf {
        self.base.join("favorites.toml")
    }

    /// Statements run in the Query tab.
    pub fn history_file(&self) -> PathBuf {
        self.base.join("history.toml")
    }

    /// Warnings of the last run, for bug reports; written anew at every
    /// start.
    pub fn log_file(&self) -> PathBuf {
        self.base.join("sondasql.log")
    }

    /// Window size and position, see [`crate::config::WindowState`].
    pub fn window_file(&self) -> PathBuf {
        self.base.join("window.toml")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_live_in_the_base_directory() {
        let paths = AppPaths::new("/data");
        assert_eq!(paths.base(), Path::new("/data"));
        assert_eq!(paths.config_file(), Path::new("/data/config.toml"));
        assert_eq!(paths.window_file(), Path::new("/data/window.toml"));
    }
}
