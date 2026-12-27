//! The query editors of every session, kept in `editors.toml` in the data
//! folder, so they open again with their text when the session connects
//! the next time; with the setting for it, also the other tabs, their
//! order and the active one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{config, ObjectKind};

/// One query editor as it was left.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedEditor {
    /// The database its statements run in; `None` is the session's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    /// The SQL file it shows, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The text differs from the file. Without changes the file is read
    /// again, as it may have been edited elsewhere.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub modified: bool,
    #[serde(default)]
    pub text: String,
}

/// What an object tab shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TabView {
    #[default]
    Data,
    Structure,
    Info,
}

/// One tab of a session as it was left. Tabs that hold unsaved work of
/// their own, such as a new table, are not kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SavedTab {
    /// The next of the session's [`SavedEditor`]s.
    Query,
    Server,
    Database {
        database: String,
    },
    Object {
        database: String,
        name: String,
        object_kind: ObjectKind,
        #[serde(default)]
        view: TabView,
    },
    Processes,
    Variables,
    Search {
        database: String,
    },
    Diagram {
        database: String,
    },
    Users,
}

/// The tabs of a session in their order, and the active one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedLayout {
    pub tabs: Vec<SavedTab>,
    /// Index in `tabs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<usize>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct EditorsFile {
    /// By session id, in the order of their tabs.
    #[serde(default)]
    sessions: BTreeMap<String, Vec<SavedEditor>>,
    /// By session id; only with the setting to open the tabs again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    layouts: BTreeMap<String, SavedLayout>,
}

/// The editors of all sessions.
#[derive(Debug, Default)]
pub struct Editors {
    sessions: BTreeMap<String, Vec<SavedEditor>>,
    layouts: BTreeMap<String, SavedLayout>,
    path: Option<PathBuf>,
}

impl Editors {
    /// Reads the editors; a missing or broken file gives none.
    pub fn load(path: Option<PathBuf>) -> Self {
        let file = path
            .as_deref()
            .and_then(|path| match std::fs::read_to_string(path) {
                Ok(text) => toml::from_str::<EditorsFile>(&text)
                    .map_err(|e| tracing::warn!("ignoring the saved query editors: {e}"))
                    .ok(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    tracing::warn!("cannot read the saved query editors: {e}");
                    None
                }
            })
            .unwrap_or_default();
        Self {
            sessions: file.sessions,
            layouts: file.layouts,
            path,
        }
    }

    /// The tabs a session had open, if they were kept.
    pub fn layout(&self, session: &str) -> Option<&SavedLayout> {
        self.layouts.get(session)
    }

    /// Keeps the tabs of `session`, or forgets them with `None` or none
    /// worth keeping. Returns whether anything changed.
    pub fn set_layout(&mut self, session: &str, layout: Option<SavedLayout>) -> bool {
        let layout = layout.filter(|l| !l.tabs.is_empty());
        if self.layouts.get(session) == layout.as_ref() {
            return false;
        }
        match layout {
            Some(layout) => self.layouts.insert(session.to_owned(), layout),
            None => self.layouts.remove(session),
        };
        true
    }

    /// The editors of a session, in order.
    pub fn of(&self, session: &str) -> &[SavedEditor] {
        self.sessions.get(session).map_or(&[], Vec::as_slice)
    }

    /// Keeps `editors` for `session`; editors without text or file are left
    /// out. Returns whether anything changed.
    pub fn set(&mut self, session: &str, editors: Vec<SavedEditor>) -> bool {
        let editors: Vec<SavedEditor> = editors
            .into_iter()
            .filter(|e| e.file.is_some() || !e.text.trim().is_empty())
            .collect();
        if self.of(session) == editors.as_slice() {
            return false;
        }
        if editors.is_empty() {
            self.sessions.remove(session);
        } else {
            self.sessions.insert(session.to_owned(), editors);
        }
        true
    }

    /// Forgets the editors of a deleted session.
    pub fn remove(&mut self, session: &str) -> bool {
        let layout = self.layouts.remove(session).is_some();
        self.sessions.remove(session).is_some() || layout
    }

    /// Writes the editors; without a data folder nothing is written.
    pub fn save(&self) -> Result<(), config::ConfigError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        save_to(path, &self.sessions, &self.layouts)
    }
}

fn save_to(
    path: &Path,
    sessions: &BTreeMap<String, Vec<SavedEditor>>,
    layouts: &BTreeMap<String, SavedLayout>,
) -> Result<(), config::ConfigError> {
    let file = EditorsFile {
        sessions: sessions.clone(),
        layouts: layouts.clone(),
    };
    let text = format!(
        "# SondaSQL query editors of every session, opened again on connecting.\n\n{}",
        toml::to_string_pretty(&file)?
    );
    config::write_private(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(text: &str) -> SavedEditor {
        SavedEditor {
            text: text.into(),
            ..SavedEditor::default()
        }
    }

    #[test]
    fn editors_are_kept_by_session() {
        let dir = std::env::temp_dir().join(format!("sondasql-editors-{}", std::process::id()));
        let path = dir.join("editors.toml");
        let mut editors = Editors::load(Some(path.clone()));
        assert!(editors.of("a").is_empty());

        let file = SavedEditor {
            database: Some("shop".into()),
            file: Some("C:\\sql\\report.sql".into()),
            modified: true,
            text: "SELECT 1;\n\"quoted\"\n".into(),
        };
        assert!(editors.set("a", vec![editor("  \n"), editor("SELECT 2;"), file.clone()]));
        assert!(!editors.set("a", vec![editor("SELECT 2;"), file.clone()]));
        assert!(editors.set("b", vec![editor("SELECT 3;")]));
        editors.save().unwrap();

        let mut back = Editors::load(Some(path.clone()));
        assert_eq!(back.of("a"), &[editor("SELECT 2;"), file]);
        assert_eq!(back.of("b"), &[editor("SELECT 3;")]);
        assert!(back.set("b", vec![editor("")]));
        assert!(back.of("b").is_empty());
        assert!(back.remove("a"));
        assert!(!back.remove("a"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn layouts_are_kept_by_session() {
        let dir = std::env::temp_dir().join(format!("sondasql-layouts-{}", std::process::id()));
        let path = dir.join("editors.toml");
        let mut editors = Editors::load(Some(path.clone()));
        let layout = SavedLayout {
            tabs: vec![
                SavedTab::Server,
                SavedTab::Object {
                    database: "shop".into(),
                    name: "orders".into(),
                    object_kind: ObjectKind::Table,
                    view: TabView::Structure,
                },
                SavedTab::Query,
                SavedTab::Search {
                    database: "shop".into(),
                },
                SavedTab::Diagram {
                    database: "shop".into(),
                },
            ],
            active: Some(1),
        };
        assert!(editors.set_layout("a", Some(layout.clone())));
        assert!(!editors.set_layout("a", Some(layout.clone())));
        assert!(editors.set("a", vec![editor("SELECT 1;")]));
        editors.save().unwrap();

        let mut back = Editors::load(Some(path.clone()));
        assert_eq!(back.layout("a"), Some(&layout));
        assert_eq!(back.of("a"), &[editor("SELECT 1;")]);
        // No tabs: nothing to keep.
        assert!(back.set_layout("a", Some(SavedLayout::default())));
        assert_eq!(back.layout("a"), None);
        assert!(back.set_layout("a", Some(layout)));
        assert!(back.remove("a"));
        assert_eq!(back.layout("a"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_broken_file_gives_no_editors() {
        let dir = std::env::temp_dir().join(format!("sondasql-editors-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("editors.toml");
        std::fs::write(&path, "sessions = 5").unwrap();
        assert!(Editors::load(Some(path)).of("a").is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
