//! Locations of everything SondaSQL writes to disk.

use std::path::{Path, PathBuf};

/// Environment variable that overrides the data directory (useful for tests,
/// development and portable setups).
pub const HOME_ENV: &str = "SONDASQL_HOME";

/// All files live in one directory: `config.toml`, `history.toml` and
/// `window.toml`.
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

    /// Statements run in the Query tab.
    pub fn history_file(&self) -> PathBuf {
        self.base.join("history.toml")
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
