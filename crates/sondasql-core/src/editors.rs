//! The query editors of every session, kept in `editors.toml` in the data
//! folder, so they open again with their text when the session connects
//! the next time.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config;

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

#[derive(Debug, Default, Serialize, Deserialize)]
struct EditorsFile {
    /// By session id, in the order of their tabs.
    #[serde(default)]
    sessions: BTreeMap<String, Vec<SavedEditor>>,
}

/// The editors of all sessions.
#[derive(Debug, Default)]
pub struct Editors {
    sessions: BTreeMap<String, Vec<SavedEditor>>,
    path: Option<PathBuf>,
}

impl Editors {
    /// Reads the editors; a missing or broken file gives none.
    pub fn load(path: Option<PathBuf>) -> Self {
        let sessions = path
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
            .map(|file| file.sessions)
            .unwrap_or_default();
        Self { sessions, path }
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
        self.sessions.remove(session).is_some()
    }

    /// Writes the editors; without a data folder nothing is written.
    pub fn save(&self) -> Result<(), config::ConfigError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        save_to(path, &self.sessions)
    }
}

fn save_to(
    path: &Path,
    sessions: &BTreeMap<String, Vec<SavedEditor>>,
) -> Result<(), config::ConfigError> {
    let file = EditorsFile {
        sessions: sessions.clone(),
    };
    let text = format!(
        "# SondaSQL query editors of every session, opened again on connecting.\n\n{}",
        toml::to_string_pretty(&file)?
    );
    config::write_atomic(path, text.as_bytes())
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
    fn a_broken_file_gives_no_editors() {
        let dir = std::env::temp_dir().join(format!("sondasql-editors-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("editors.toml");
        std::fs::write(&path, "sessions = 5").unwrap();
        assert!(Editors::load(Some(path)).of("a").is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
