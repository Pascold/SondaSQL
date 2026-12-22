//! Query history: the statements run in the Query tab, newest last, kept in
//! `history.toml` in the data folder.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config;

/// Most statements kept; older ones are dropped.
pub const MAX_ENTRIES: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Seconds since 1970 (UTC).
    pub time: u64,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    pub sql: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct HistoryFile {
    #[serde(default)]
    entries: Vec<HistoryEntry>,
}

#[derive(Debug, Default)]
pub struct History {
    entries: Vec<HistoryEntry>,
    path: Option<PathBuf>,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl History {
    /// Reads the history; a missing or broken file gives an empty one.
    pub fn load(path: Option<PathBuf>) -> Self {
        let entries = path
            .as_deref()
            .and_then(|path| match std::fs::read_to_string(path) {
                Ok(text) => toml::from_str::<HistoryFile>(&text)
                    .map_err(|e| tracing::warn!("ignoring the query history: {e}"))
                    .ok(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    tracing::warn!("cannot read the query history: {e}");
                    None
                }
            })
            .map(|file| file.entries)
            .unwrap_or_default();
        Self { entries, path }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Adds statements run now. A statement equal to the newest entry of
    /// the same session and database only moves that entry's time. One that
    /// sets a password is left out, as in the client of MySQL.
    pub fn add(&mut self, time: u64, session: &str, database: Option<&str>, statements: &[String]) {
        for sql in statements {
            let sql = sql.trim();
            if sql.is_empty() || crate::log::without_passwords(sql).is_some() {
                continue;
            }
            let same = self.entries.last_mut().filter(|last| {
                last.sql == sql && last.session == session && last.database.as_deref() == database
            });
            match same {
                Some(last) => last.time = time,
                None => self.entries.push(HistoryEntry {
                    time,
                    session: session.to_owned(),
                    database: database.map(str::to_owned),
                    sql: sql.to_owned(),
                }),
            }
        }
        let excess = self.entries.len().saturating_sub(MAX_ENTRIES);
        self.entries.drain(..excess);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Entries whose SQL contains `filter` (any case), newest first.
    pub fn search<'a>(&'a self, filter: &str) -> impl Iterator<Item = &'a HistoryEntry> + 'a {
        let filter = filter.trim().to_lowercase();
        self.entries
            .iter()
            .rev()
            .filter(move |entry| filter.is_empty() || entry.sql.to_lowercase().contains(&filter))
    }

    /// Writes the history; without a data folder nothing is written.
    pub fn save(&self) -> Result<(), config::ConfigError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        save_to(path, &self.entries)
    }
}

fn save_to(path: &Path, entries: &[HistoryEntry]) -> Result<(), config::ConfigError> {
    let file = HistoryFile {
        entries: entries.to_vec(),
    };
    let text = format!(
        "# SondaSQL query history, newest last.\n\n{}",
        toml::to_string_pretty(&file)?
    );
    config::write_private(path, text.as_bytes())
}

/// How long ago `then` was, in words, or the UTC date for older entries.
pub fn age(now: u64, then: u64) -> (&'static str, u64) {
    let seconds = now.saturating_sub(then);
    match seconds {
        0..60 => ("history.just_now", 0),
        60..3600 => ("history.minutes_ago", seconds / 60),
        3600..86_400 => ("history.hours_ago", seconds / 3600),
        _ => ("history.days_ago", seconds / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn statements(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn adding_merges_repeats_and_skips_blanks() {
        let mut history = History::default();
        history.add(
            1,
            "Local",
            Some("db"),
            &statements(&["SELECT 1", " ", "SELECT 2"]),
        );
        history.add(5, "Local", Some("db"), &statements(&["SELECT 2"]));
        assert_eq!(history.len(), 2);
        assert_eq!(history.entries[1].time, 5);
        history.add(6, "Other", Some("db"), &statements(&["SELECT 2"]));
        assert_eq!(history.len(), 3, "another session is another entry");
    }

    #[test]
    fn the_oldest_entries_are_dropped() {
        let mut history = History::default();
        let many: Vec<String> = (0..MAX_ENTRIES + 10)
            .map(|i| format!("SELECT {i}"))
            .collect();
        history.add(1, "s", None, &many);
        assert_eq!(history.len(), MAX_ENTRIES);
        assert_eq!(history.entries[0].sql, "SELECT 10");
    }

    #[test]
    fn search_is_newest_first_and_ignores_case() {
        let mut history = History::default();
        history.add(
            1,
            "s",
            None,
            &statements(&["SELECT * FROM Orders", "select 1"]),
        );
        let found: Vec<_> = history.search("SELECT").map(|e| e.sql.as_str()).collect();
        assert_eq!(found, ["select 1", "SELECT * FROM Orders"]);
        assert_eq!(history.search("orders").count(), 1);
        assert_eq!(history.search("").count(), 2);
    }

    #[test]
    fn saved_and_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.toml");
        let mut history = History::load(Some(path.clone()));
        assert!(history.is_empty());
        history.add(7, "Zoë's DB", Some("testdb"), &statements(&["SELECT 'ż';"]));
        history.save().unwrap();
        let loaded = History::load(Some(path.clone()));
        assert_eq!(loaded.entries, history.entries);
        std::fs::write(&path, "not [valid").unwrap();
        assert!(
            History::load(Some(path)).is_empty(),
            "a broken file is ignored"
        );
        assert!(History::load(None).is_empty());
        History::default().save().unwrap();
    }

    #[test]
    fn passwords_do_not_get_into_the_history() {
        let mut history = History::default();
        let run = [
            "CREATE USER a IDENTIFIED BY 'geheim'".to_owned(),
            "SELECT 1".to_owned(),
        ];
        history.add(1, "s", None, &run);
        let all: Vec<&str> = history.search("").map(|e| e.sql.as_str()).collect();
        assert_eq!(all, ["SELECT 1"]);
    }

    #[test]
    fn ages() {
        assert_eq!(age(100, 90), ("history.just_now", 0));
        assert_eq!(age(1000, 100), ("history.minutes_ago", 15));
        assert_eq!(age(10_000, 0), ("history.hours_ago", 2));
        assert_eq!(age(200_000, 0), ("history.days_ago", 2));
        assert_eq!(age(0, 10), ("history.just_now", 0), "clock went back");
    }
}
