//! Favorite queries: SQL saved with a name, kept in `favorites.toml` in the
//! data folder and added to a query editor from the list.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Favorite {
    pub name: String,
    pub sql: String,
    /// Seconds since 1970 (UTC).
    #[serde(default)]
    pub created: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct FavoritesFile {
    #[serde(default)]
    favorites: Vec<Favorite>,
}

#[derive(Debug, Default)]
pub struct Favorites {
    items: Vec<Favorite>,
    path: Option<PathBuf>,
}

impl Favorites {
    /// Reads the favorites; a missing or broken file gives none.
    pub fn load(path: Option<PathBuf>) -> Self {
        let items = path
            .as_deref()
            .and_then(|path| match std::fs::read_to_string(path) {
                Ok(text) => toml::from_str::<FavoritesFile>(&text)
                    .map_err(|e| tracing::warn!("ignoring the favorite queries: {e}"))
                    .ok(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    tracing::warn!("cannot read the favorite queries: {e}");
                    None
                }
            })
            .map(|file| file.favorites)
            .unwrap_or_default();
        Self { items, path }
    }

    /// In the order they were saved, sorted by name.
    pub fn items(&self) -> &[Favorite] {
        &self.items
    }

    /// Replaces the list, sorted by name, without blank entries.
    pub fn set(&mut self, items: Vec<Favorite>) {
        let mut items: Vec<Favorite> = items
            .into_iter()
            .filter(|f| !f.name.trim().is_empty() && !f.sql.trim().is_empty())
            .map(|f| Favorite {
                name: f.name.trim().to_owned(),
                ..f
            })
            .collect();
        items.sort_by_key(|f| f.name.to_lowercase());
        self.items = items;
    }

    /// Writes the list; without a data folder nothing is written.
    pub fn save(&self) -> Result<(), config::ConfigError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        save_to(path, &self.items)
    }
}

fn save_to(path: &Path, items: &[Favorite]) -> Result<(), config::ConfigError> {
    let file = FavoritesFile {
        favorites: items.to_vec(),
    };
    let text = format!(
        "# SondaSQL favorite queries.\n\n{}",
        toml::to_string_pretty(&file)?
    );
    config::write_private(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn favorite(name: &str, sql: &str) -> Favorite {
        Favorite {
            name: name.into(),
            sql: sql.into(),
            created: 1,
        }
    }

    #[test]
    fn sorted_without_blanks() {
        let mut favorites = Favorites::default();
        favorites.set(vec![
            favorite(" orders ", "SELECT * FROM orders"),
            favorite("Active users", "SELECT 1"),
            favorite("", "SELECT 2"),
            favorite("empty", "  "),
        ]);
        let names: Vec<_> = favorites.items().iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Active users", "orders"]);
    }

    #[test]
    fn saved_and_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("favorites.toml");
        let mut favorites = Favorites::load(Some(path.clone()));
        assert!(favorites.items().is_empty());
        favorites.set(vec![favorite("Zoë", "SELECT 'ż';\nSELECT 2;")]);
        favorites.save().unwrap();
        assert_eq!(
            Favorites::load(Some(path.clone())).items(),
            favorites.items()
        );
        std::fs::write(&path, "not [valid").unwrap();
        assert!(Favorites::load(Some(path)).items().is_empty());
        Favorites::default().save().unwrap();
    }
}
