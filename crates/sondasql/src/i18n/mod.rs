//! The current language of the egui window and text lookups. The texts
//! themselves come from [`sondasql_core::i18n`]. Placeholders use `{name}`
//! and are filled by [`tf`]; an unknown key shows `???`.

use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};

use sondasql_core::config::Language;
pub use sondasql_core::i18n::system_language;

static CURRENT: AtomicU8 = AtomicU8::new(0);

fn index(language: Language) -> usize {
    match language {
        Language::En => 0,
        Language::Pl => 1,
    }
}

pub fn set_language(language: Language) {
    CURRENT.store(index(language) as u8, Ordering::Relaxed);
}

pub fn language() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Language::Pl,
        _ => Language::En,
    }
}

/// Translated text for `key`.
pub fn t(key: &str) -> &'static str {
    sondasql_core::i18n::text(language(), key).unwrap_or("???")
}

/// Translated text with `{name}` placeholders replaced.
pub fn tf(key: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut text = t(key).to_owned();
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), &value.to_string());
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `t("...")` / `tf("...")` in the sources must exist.
    #[test]
    fn all_used_keys_exist() {
        let en = sondasql_core::i18n::texts(Language::En);
        let mut missing = Vec::new();
        let mut stack = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                for entry in std::fs::read_dir(&path).unwrap() {
                    stack.push(entry.unwrap().path());
                }
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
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
                    let looks_like_key = key.contains('.')
                        && key.starts_with(|c: char| c.is_ascii_lowercase())
                        && key.chars().all(|c| {
                            c.is_ascii_lowercase() || c.is_ascii_digit() || "._".contains(c)
                        });
                    if looks_like_key && !en.contains_key(key) {
                        missing.push(format!("{}: {key}", path.display()));
                    }
                }
            }
        }
        assert!(
            missing.is_empty(),
            "missing translations:\n{}",
            missing.join("\n")
        );
    }

    #[test]
    fn lookup_and_formatting() {
        set_language(Language::Pl);
        assert_eq!(language(), Language::Pl);
        assert_eq!(t("menu.file"), "Plik");
        set_language(Language::En);
        assert_eq!(t("menu.file"), "File");
        let unknown = "no.such.key";
        assert_eq!(t(unknown), "???");
        assert_eq!(
            tf("about.version", &[("version", &"1.2.3")]),
            "Version 1.2.3"
        );
    }
}
