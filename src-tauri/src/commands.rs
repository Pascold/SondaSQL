//! Commands the web view calls. Each one only calls the core.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sondasql_core::config::{self, AppConfig, Language, Theme};
use sondasql_core::i18n::{self, Texts};
use sondasql_core::paths::AppPaths;

/// What the application keeps between commands.
pub struct AppState {
    paths: Option<AppPaths>,
    config: Mutex<AppConfig>,
    /// A problem found at start, shown once in the status bar.
    notice: Mutex<Option<Notice>>,
}

impl AppState {
    /// Reads the settings from the data folder.
    pub fn load() -> Self {
        let paths = AppPaths::detect();
        let (config, notice) = match &paths {
            Some(paths) => {
                let (config, problem) = config::load_or_default(&paths.config_file());
                (config, problem.map(Notice::from))
            }
            None => {
                tracing::warn!("no data folder found; settings are not saved");
                (AppConfig::default(), None)
            }
        };
        Self::new(paths, config, notice)
    }

    fn new(paths: Option<AppPaths>, config: AppConfig, notice: Option<Notice>) -> Self {
        Self {
            paths,
            config: Mutex::new(config),
            notice: Mutex::new(notice),
        }
    }

    /// Default settings that are never written to disk.
    #[cfg(test)]
    pub(crate) fn for_tests() -> Self {
        Self::new(None, AppConfig::default(), None)
    }

    pub(crate) fn config(&self) -> std::sync::MutexGuard<'_, AppConfig> {
        self.config.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Saves `config` (the locked settings) to `config.toml`, if there is a
    /// data folder. The error is a translated message.
    pub(crate) fn save_config(&self, config: &AppConfig) -> Result<(), String> {
        let Some(paths) = &self.paths else {
            return Ok(());
        };
        config.save(&paths.config_file()).map_err(|error| {
            let language = config.language.unwrap_or_else(i18n::system_language);
            text_with(
                language,
                "status.config_save_failed",
                &[("error", &error.to_string())],
            )
        })
    }

    /// The language the user chose, or the system language.
    /// The data folder, if there is one.
    pub(crate) fn paths(&self) -> Option<&AppPaths> {
        self.paths.as_ref()
    }

    pub(crate) fn language(&self) -> Language {
        self.config().language.unwrap_or_else(i18n::system_language)
    }

    /// Shows `notice` in the status bar when the web view starts, unless
    /// another one is waiting already.
    pub(crate) fn set_notice(&self, notice: Notice) {
        let mut slot = self.notice.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(notice);
        }
    }
}

/// The text of `key` in `language` with `{name}` placeholders filled in.
pub(crate) fn text_with(language: Language, key: &str, args: &[(&str, &str)]) -> String {
    i18n::fill(i18n::text(language, key).unwrap_or(key), args)
}

/// A message for the status bar: a text key with its placeholders, so the
/// web view shows it in the current language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub(crate) key: &'static str,
    pub(crate) args: BTreeMap<&'static str, String>,
}

impl From<config::LoadProblem> for Notice {
    fn from(problem: config::LoadProblem) -> Self {
        let mut args = BTreeMap::from([("error", problem.error.to_string())]);
        let key = match problem.backup {
            Some(backup) => {
                args.insert("backup", backup.display().to_string());
                "status.config_backup"
            }
            None => "status.config_unreadable",
        };
        Self { key, args }
    }
}

/// The settings the web view shows and changes. Sessions are not part of
/// them; they have commands of their own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// `None` follows the system language.
    pub language: Option<Language>,
    pub theme: Theme,
    pub page_size: u32,
    /// Ask GitHub on start whether a newer release exists.
    pub check_updates: bool,
    /// A session opens the tabs it had the last time.
    #[serde(default)]
    pub restore_tabs: bool,
    /// Ask before an `UPDATE` or `DELETE` without `WHERE` runs.
    #[serde(default = "yes")]
    pub confirm_every_row: bool,
    /// Keyboard shortcuts changed from their defaults (see
    /// [`AppConfig::shortcuts`]).
    #[serde(default)]
    pub shortcuts: BTreeMap<String, String>,
    /// Smallest and largest page size, for the settings window.
    #[serde(default, skip_deserializing)]
    pub page_sizes: (u32, u32),
}

fn yes() -> bool {
    true
}

impl Settings {
    fn of(config: &AppConfig) -> Self {
        Self {
            language: config.language,
            theme: config.theme,
            page_size: config.page_size,
            check_updates: config.check_updates,
            restore_tabs: config.restore_tabs,
            confirm_every_row: config.confirm_every_row,
            shortcuts: config.shortcuts.clone(),
            page_sizes: config::PAGE_SIZES,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    name: &'static str,
    version: &'static str,
    author: &'static str,
    repository_url: &'static str,
}

/// The texts of one language.
#[derive(Debug, Serialize)]
pub struct TextsReply {
    language: Language,
    texts: &'static Texts,
}

impl TextsReply {
    fn of(language: Option<Language>) -> Self {
        let language = language.unwrap_or_else(i18n::system_language);
        Self {
            language,
            texts: i18n::texts(language),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Startup {
    app: AppInfo,
    settings: Settings,
    texts: TextsReply,
    /// The data folder, `None` when settings cannot be saved.
    data_folder: Option<String>,
    notice: Option<Notice>,
}

/// Everything the web view needs to draw its first frame.
#[tauri::command]
pub fn startup(state: tauri::State<'_, AppState>) -> Startup {
    let settings = Settings::of(&state.config());
    let notice = state
        .notice
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    Startup {
        app: AppInfo {
            name: sondasql_core::APP_NAME,
            version: env!("CARGO_PKG_VERSION"),
            author: sondasql_core::AUTHOR,
            repository_url: sondasql_core::REPOSITORY_URL,
        },
        texts: TextsReply::of(settings.language),
        settings,
        data_folder: state
            .paths
            .as_ref()
            .map(|paths| paths.base().display().to_string()),
        notice,
    }
}

/// The texts of `language`, or of the system language for `None`.
#[tauri::command]
pub fn texts(language: Option<Language>) -> TextsReply {
    TextsReply::of(language)
}

/// Stores the settings in `config.toml`. Returns the settings as kept (the
/// page size is limited) or why they could not be saved.
#[tauri::command]
pub fn save_settings(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    settings: Settings,
) -> Result<Settings, String> {
    let was_on = state.config().check_updates;
    let saved = save(&state, settings)?;
    // Switched on: check now rather than at the next start.
    if saved.check_updates && !was_on {
        crate::updates::check_soon(app);
    }
    Ok(saved)
}

fn save(state: &AppState, settings: Settings) -> Result<Settings, String> {
    let mut config = state.config();
    config.language = settings.language;
    config.theme = settings.theme;
    config.check_updates = settings.check_updates;
    config.restore_tabs = settings.restore_tabs;
    config.confirm_every_row = settings.confirm_every_row;
    config.shortcuts = settings
        .shortcuts
        .into_iter()
        .filter(|(id, keys)| config::valid_shortcut(id, keys))
        .collect();
    config.page_size = settings
        .page_size
        .clamp(config::PAGE_SIZES.0, config::PAGE_SIZES.1);
    state.save_config(&config)?;
    Ok(Settings::of(&config))
}

/// Asks where to write the settings and the sessions (never passwords) and
/// writes them. Returns the path, or `None` when the user cancelled.
#[tauri::command]
pub async fn export_settings(app: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri::Manager;
    use tauri_plugin_dialog::DialogExt;
    let state = app.state::<AppState>();
    let text = state
        .config()
        .exported()
        .to_toml()
        .map_err(|e| e.to_string())?;
    let Some(path) = app
        .dialog()
        .file()
        .set_file_name("sondasql-settings.toml")
        .add_filter("TOML", &["toml"])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    sondasql_core::config::write_atomic(&path, text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

/// What an import changed, and the settings as they are now.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReply {
    imported: config::Imported,
    settings: Settings,
}

/// Asks for a file written by [`export_settings`] and takes its settings
/// and its sessions, as chosen. `None` when the user cancelled.
#[tauri::command]
pub async fn import_settings(
    app: tauri::AppHandle,
    settings: bool,
    sessions: bool,
) -> Result<Option<ImportReply>, String> {
    use tauri::Manager;
    use tauri_plugin_dialog::DialogExt;
    let Some(path) = app
        .dialog()
        .file()
        .add_filter("TOML", &["toml"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    let state = app.state::<AppState>();
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let other = AppConfig::from_toml(&text).map_err(|e| {
        text_with(
            state.language(),
            "settings.import_unreadable",
            &[
                ("path", &path.display().to_string()),
                ("error", &e.to_string()),
            ],
        )
    })?;
    let mut config = state.config();
    let imported = config.import(other, settings, sessions);
    state.save_config(&config)?;
    Ok(Some(ImportReply {
        imported,
        settings: Settings::of(&config),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_saved_without_touching_sessions() {
        let dir = std::env::temp_dir().join(format!("sondasql-tauri-{}", std::process::id()));
        let paths = AppPaths::new(&dir);
        let mut config = AppConfig::default();
        config.sessions.push(config::Session {
            id: "abc".into(),
            ..config::Session::default()
        });
        let state = AppState::new(Some(paths.clone()), config, None);
        let saved = save(
            &state,
            Settings {
                language: Some(Language::Pl),
                theme: Theme::Light,
                page_size: 5,
                check_updates: false,
                restore_tabs: true,
                confirm_every_row: false,
                shortcuts: BTreeMap::from([
                    ("query.new".to_string(), "mod+shift+n".to_string()),
                    ("Bad Id".to_string(), "f5".to_string()),
                ]),
                page_sizes: (0, 0),
            },
        )
        .unwrap();
        assert_eq!(saved.page_size, config::PAGE_SIZES.0);
        assert_eq!(saved.page_sizes, config::PAGE_SIZES);
        let stored = AppConfig::load(&paths.config_file()).unwrap();
        assert_eq!(stored.language, Some(Language::Pl));
        assert_eq!(stored.theme, Theme::Light);
        assert!(!stored.check_updates);
        assert!(stored.restore_tabs);
        assert!(!stored.confirm_every_row);
        assert_eq!(
            stored.shortcuts,
            BTreeMap::from([("query.new".to_string(), "mod+shift+n".to_string())]),
            "odd ids are not kept"
        );
        assert_eq!(stored.sessions.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn settings_as_json() {
        let settings = Settings::of(&AppConfig::default());
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["language"], serde_json::Value::Null);
        assert_eq!(json["theme"], "system");
        assert_eq!(json["pageSize"], 1000);
        assert_eq!(json["checkUpdates"], true);
        assert_eq!(json["restoreTabs"], false, "off unless switched on");
        let back: Settings = serde_json::from_str(
            r#"{"language":"pl","theme":"dark","pageSize":50,"checkUpdates":false}"#,
        )
        .unwrap();
        assert_eq!(back.language, Some(Language::Pl));
        assert_eq!(back.page_size, 50);
        assert!(back.confirm_every_row, "on unless switched off");
        assert!(!back.check_updates);
    }

    #[test]
    fn load_problems_become_notices() {
        let notice = Notice::from(config::LoadProblem {
            error: config::ConfigError::TooNew(9),
            backup: Some("/data/config.toml.bak".into()),
        });
        assert_eq!(notice.key, "status.config_backup");
        assert_eq!(notice.args["backup"], "/data/config.toml.bak");
        assert!(notice.args["error"].contains("version 9"));
    }

    /// Every command of the keymap of the web view has its name in both
    /// languages, as `shortcuts.<id with "_" for ".">`.
    #[test]
    fn commands_of_the_keymap_have_names() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/src/lib/keymap.ts");
        let source = std::fs::read_to_string(path).unwrap();
        let ids: Vec<&str> = source
            .split("{ id: \"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect();
        assert!(ids.len() > 20, "{ids:?}");
        for language in [Language::En, Language::Pl] {
            let texts = i18n::texts(language);
            for id in &ids {
                let key = format!("shortcuts.{}", id.replace('.', "_"));
                assert!(texts.contains_key(key.as_str()), "{key} in {language:?}");
            }
        }
    }

    /// Every `t("…")` / `tf("…")` key used by the web view exists.
    #[test]
    fn all_keys_used_by_the_web_view_exist() {
        let texts = i18n::texts(Language::En);
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/src");
        let mut missing = Vec::new();
        let mut stack = vec![root];
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                for entry in std::fs::read_dir(&path).unwrap() {
                    stack.push(entry.unwrap().path());
                }
                continue;
            }
            if !path.extension().is_some_and(|e| e == "ts" || e == "tsx") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            for marker in ["t(\"", "tf(\""] {
                for (pos, _) in source.match_indices(marker) {
                    let preceded_by_ident = source[..pos]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_');
                    if preceded_by_ident {
                        continue;
                    }
                    let start = pos + marker.len();
                    let Some(len) = source[start..].find('"') else {
                        continue;
                    };
                    let key = &source[start..start + len];
                    if key.contains('.') && !texts.contains_key(key) {
                        missing.push(format!("{}: {key}", path.display()));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "missing texts:\n{}", missing.join("\n"));
    }
}
