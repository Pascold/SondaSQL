//! User settings: model, defaults and persistence.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Current schema version of `config.toml`.
pub const CONFIG_VERSION: u32 = 1;

const FILE_HEADER: &str = "\
# SondaSQL configuration.
# Passwords are never stored here; they live in the system password store.

";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot access {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid configuration file: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("cannot serialize configuration: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error(
        "configuration version {0} is newer than this SondaSQL supports ({CONFIG_VERSION}); \
         please update SondaSQL"
    )]
    TooNew(i64),
}

/// UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    En,
    Pl,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::En, Language::Pl];

    /// Language matching a BCP 47 locale such as `pl-PL`, English otherwise.
    pub fn from_locale(locale: &str) -> Language {
        if locale.to_ascii_lowercase().starts_with("pl") {
            Language::Pl
        } else {
            Language::En
        }
    }

    /// Name of the language in the language itself.
    pub fn native_name(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Pl => "Polski",
        }
    }
}

/// UI colour theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    /// Follow the operating system.
    System,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::Dark, Theme::Light, Theme::System];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub config_version: u32,
    /// `None` means "follow the system language".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<Language>,
    pub theme: Theme,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            config_version: CONFIG_VERSION,
            language: None,
            theme: Theme::default(),
        }
    }
}

impl AppConfig {
    /// Parses a configuration file. Missing keys get their defaults and
    /// unknown keys are dropped, so older and newer files keep working.
    pub fn from_toml(text: &str) -> Result<Self, ConfigError> {
        let table: toml::Table = toml::from_str(text)?;
        let version = table
            .get("config_version")
            .and_then(toml::Value::as_integer)
            .unwrap_or(0);
        if version > i64::from(CONFIG_VERSION) {
            return Err(ConfigError::TooNew(version));
        }
        let mut config: AppConfig = table.try_into()?;
        config.config_version = CONFIG_VERSION;
        Ok(config)
    }

    pub fn to_toml(&self) -> Result<String, ConfigError> {
        Ok(format!("{FILE_HEADER}{}", toml::to_string_pretty(self)?))
    }

    /// Loads the configuration, returning defaults if the file does not
    /// exist.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_toml(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(ConfigError::Io {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// Saves the configuration atomically (temporary file + rename).
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        write_atomic(path, self.to_toml()?.as_bytes())
    }
}

/// Copies a configuration file that could not be read next to it
/// (`config.toml.bak`), so saving new settings does not lose it.
pub fn back_up(path: &Path) -> Result<PathBuf, ConfigError> {
    let backup = path.with_extension("toml.bak");
    std::fs::copy(path, &backup).map_err(|source| ConfigError::Io {
        path: backup.clone(),
        source,
    })?;
    Ok(backup)
}

/// Writes `contents` to `path` via a temporary file in the same directory so
/// a crash never leaves a half-written file behind.
pub fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), ConfigError> {
    let io_err = |source| ConfigError::Io {
        path: path.to_owned(),
        source,
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(io_err)?;
    }
    let tmp = path.with_extension("tmp");
    let mut file = std::fs::File::create(&tmp).map_err(io_err)?;
    file.write_all(contents).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    drop(file);
    std::fs::rename(&tmp, path).map_err(io_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip() {
        let config = AppConfig::default();
        let text = config.to_toml().unwrap();
        assert!(text.starts_with("# SondaSQL configuration."));
        assert!(!text.contains("language"));
        assert_eq!(AppConfig::from_toml(&text).unwrap(), config);
    }

    #[test]
    fn missing_keys_get_defaults_and_unknown_keys_are_dropped() {
        let config = AppConfig::from_toml("theme = \"light\"\nfuture_option = 1\n").unwrap();
        assert_eq!(config.theme, Theme::Light);
        assert_eq!(config.language, None);
        assert_eq!(config.config_version, CONFIG_VERSION);
        assert!(!config.to_toml().unwrap().contains("future_option"));
    }

    #[test]
    fn language_is_stored_when_chosen() {
        let config = AppConfig {
            language: Some(Language::Pl),
            ..AppConfig::default()
        };
        let text = config.to_toml().unwrap();
        assert!(text.contains("language = \"pl\""));
        assert_eq!(AppConfig::from_toml(&text).unwrap(), config);
    }

    #[test]
    fn newer_files_are_rejected() {
        let error = AppConfig::from_toml("config_version = 99\n").unwrap_err();
        assert!(matches!(error, ConfigError::TooNew(99)));
    }

    #[test]
    fn invalid_values_are_errors() {
        assert!(AppConfig::from_toml("theme = \"purple\"\n").is_err());
        assert!(AppConfig::from_toml("not toml at all [").is_err());
    }

    #[test]
    fn save_load_and_back_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("config.toml");
        assert_eq!(AppConfig::load(&path).unwrap(), AppConfig::default());

        let config = AppConfig {
            language: Some(Language::En),
            theme: Theme::System,
            ..AppConfig::default()
        };
        config.save(&path).unwrap();
        assert_eq!(AppConfig::load(&path).unwrap(), config);
        assert!(!path.with_extension("tmp").exists());

        let backup = back_up(&path).unwrap();
        assert_eq!(backup, dir.path().join("nested").join("config.toml.bak"));
        assert_eq!(
            std::fs::read_to_string(backup).unwrap(),
            std::fs::read_to_string(&path).unwrap()
        );
    }

    #[test]
    fn language_from_locale() {
        assert_eq!(Language::from_locale("pl-PL"), Language::Pl);
        assert_eq!(Language::from_locale("PL"), Language::Pl);
        assert_eq!(Language::from_locale("en-US"), Language::En);
        assert_eq!(Language::from_locale("de"), Language::En);
    }
}
