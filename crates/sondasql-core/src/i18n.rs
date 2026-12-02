//! Texts of the user interface in every language.
//!
//! Texts live in `assets/i18n/<lang>.toml` (embedded into the binary). Nested
//! tables become dotted keys, so `[menu] file = "File"` is `menu.file`.
//! Placeholders use `{name}`; the user interface fills them in. A missing
//! key falls back to English, so a mistake never crashes.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::config::Language;

const EN: &str = include_str!("../../../assets/i18n/en.toml");
const PL: &str = include_str!("../../../assets/i18n/pl.toml");

/// Dotted key → text.
pub type Texts = HashMap<String, String>;

fn tables() -> &'static [Texts; 2] {
    static TABLES: OnceLock<[Texts; 2]> = OnceLock::new();
    TABLES.get_or_init(|| [parse(EN), parse(PL)])
}

/// All texts of `language`. Keys missing there are taken from English.
pub fn texts(language: Language) -> &'static Texts {
    let [en, pl] = tables();
    match language {
        Language::En => en,
        Language::Pl => pl,
    }
}

/// The text of `key` in `language`, else in English.
pub fn text(language: Language, key: &str) -> Option<&'static str> {
    texts(language)
        .get(key)
        .or_else(|| texts(Language::En).get(key))
        .map(String::as_str)
}

/// Language of the operating system (English unless it is Polish).
pub fn system_language() -> Language {
    sys_locale::get_locale()
        .map(|locale| Language::from_locale(&locale))
        .unwrap_or(Language::En)
}

/// Flattens a TOML document into dotted keys. Invalid files yield an empty
/// table (the tests make sure the shipped files are valid).
fn parse(text: &str) -> Texts {
    let mut table = Texts::new();
    if let Ok(root) = toml::from_str::<toml::Table>(text) {
        flatten("", &root, &mut table);
    }
    table
}

fn flatten(prefix: &str, source: &toml::Table, out: &mut Texts) {
    for (key, value) in source {
        let full = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            toml::Value::Table(inner) => flatten(&full, inner, out),
            toml::Value::String(s) => {
                out.insert(full, s.clone());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn placeholders(text: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            let Some(len) = rest[start..].find('}') else {
                break;
            };
            found.insert(rest[start + 1..start + len].to_owned());
            rest = &rest[start + len..];
        }
        found
    }

    #[test]
    fn files_are_valid_toml() {
        assert!(toml::from_str::<toml::Table>(EN).is_ok());
        assert!(toml::from_str::<toml::Table>(PL).is_ok());
    }

    #[test]
    fn languages_define_the_same_keys_and_placeholders() {
        let [en, pl] = tables();
        assert!(!en.is_empty());
        let en_keys: BTreeSet<_> = en.keys().collect();
        let pl_keys: BTreeSet<_> = pl.keys().collect();
        assert_eq!(
            en_keys.symmetric_difference(&pl_keys).collect::<Vec<_>>(),
            Vec::<&&String>::new()
        );
        for (key, text) in en {
            assert_eq!(placeholders(text), placeholders(&pl[key]), "{key}");
        }
    }

    #[test]
    fn lookup() {
        assert_eq!(text(Language::Pl, "menu.file"), Some("Plik"));
        assert_eq!(text(Language::En, "menu.file"), Some("File"));
        assert_eq!(text(Language::Pl, "no.such.key"), None);
        assert_eq!(texts(Language::En)["about.version"], "Version {version}");
    }
}
