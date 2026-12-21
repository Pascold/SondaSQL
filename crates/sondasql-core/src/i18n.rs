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

/// `text` with its placeholders filled in: `{rows}` is the value of
/// `rows`, and `{rows:row|rows}` the word that goes with that number. Two
/// forms are for one and for more; three are the Polish ones (1 wiersz,
/// 2 wiersze, 5 wierszy). The web view does the same in `i18n.tsx`.
pub fn fill(text: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find('}') else { break };
        let (name, forms) = match rest[1..end].split_once(':') {
            Some((name, forms)) => (name, Some(forms)),
            None => (&rest[1..end], None),
        };
        match args.iter().find(|(known, _)| *known == name) {
            Some((_, value)) => match forms {
                Some(forms) => out.push_str(form(value, forms)),
                None => out.push_str(value),
            },
            None => out.push_str(&rest[..=end]),
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// The form of `forms` for `number`, which may have spaces in it.
fn form<'a>(number: &str, forms: &'a str) -> &'a str {
    let digits: String = number.chars().filter(char::is_ascii_digit).collect();
    let n: u64 = digits.parse().unwrap_or(0);
    let forms: Vec<&str> = forms.split('|').collect();
    let few = matches!(n % 10, 2..=4) && !matches!(n % 100, 12..=14);
    let index = match forms.len() {
        _ if n == 1 => 0,
        3 if few => 1,
        count => count - 1,
    };
    forms[index]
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
            let inside = &rest[start + 1..start + len];
            found.insert(inside.split(':').next().unwrap_or_default().to_owned());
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
    fn numbers_take_their_form() {
        let pl = "{n} {n:wiersz|wiersze|wierszy}";
        for (n, text) in [
            ("0", "0 wierszy"),
            ("1", "1 wiersz"),
            ("2", "2 wiersze"),
            ("5", "5 wierszy"),
            ("12", "12 wierszy"),
            ("21", "21 wierszy"),
            ("24", "24 wiersze"),
            ("112", "112 wierszy"),
            ("1 003", "1 003 wiersze"),
        ] {
            assert_eq!(fill(pl, &[("n", n)]), text);
        }
        let en = "{n} {n:row|rows} of {t}, {x}";
        assert_eq!(fill(en, &[("n", "1"), ("t", "{n}")]), "1 row of {n}, {x}");
        assert_eq!(fill(en, &[("n", "0"), ("t", "a")]), "0 rows of a, {x}");
    }

    #[test]
    fn forms_fit_their_language() {
        for (language, count) in [(Language::En, 2), (Language::Pl, 3)] {
            for (key, text) in texts(language) {
                for part in text.split('{').skip(1) {
                    let inside = part.split('}').next().unwrap_or_default();
                    if let Some((_, forms)) = inside.split_once(':') {
                        assert_eq!(forms.split('|').count(), count, "{key}");
                    }
                }
            }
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
