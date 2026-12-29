//! Collations to use in place of one that a server does not have, such as
//! an older one.

/// Languages as MySQL 8 names them (`utf8mb4_pl_0900_ai_ci`), and as older
/// collations and MariaDB do (`utf8mb4_polish_ci`).
const LANGUAGES: &[(&str, &str)] = &[
    ("cs", "czech"),
    ("da", "danish"),
    ("de_pb", "german2"),
    ("eo", "esperanto"),
    ("es", "spanish"),
    ("es_trad", "spanish2"),
    ("et", "estonian"),
    ("hr", "croatian"),
    ("hu", "hungarian"),
    ("is", "icelandic"),
    ("la", "roman"),
    ("lt", "lithuanian"),
    ("lv", "latvian"),
    ("pl", "polish"),
    ("ro", "romanian"),
    ("sk", "slovak"),
    ("sl", "slovenian"),
    ("sv", "swedish"),
    ("tr", "turkish"),
    ("vi", "vietnamese"),
];

/// The collations most like `name`, the best first; a server may not have
/// all of them. None of them takes texts for equal that a collation which
/// tells accents or case apart keeps apart, as copied rows could then break
/// a unique key.
pub(crate) fn similar(name: &str) -> Vec<String> {
    let name = name.to_ascii_lowercase();
    let Some((charset, rest)) = name.split_once('_') else {
        return Vec::new();
    };
    let mut parts: Vec<&str> = rest.split('_').collect();
    let mut take = |word: &str| {
        let at = parts.iter().position(|p| *p == word);
        at.map(|at| parts.remove(at)).is_some()
    };
    let (mysql, mariadb) = (take("0900"), take("uca1400"));
    // The new collations of MySQL count spaces at the end.
    let nopad = take("nopad") || mysql;
    let binary = take("bin");
    let exact_case = take("cs");
    let exact_accents = take("as");
    let _ = (take("ci"), take("ai"));
    let language = parts.join("_");
    let mut found: Vec<String> = Vec::new();
    let mut add = |rest: String| {
        let other = format!("{charset}_{rest}");
        if other != name && !found.contains(&other) {
            found.push(other);
        }
    };
    let pads = if nopad { &["nopad_", ""][..] } else { &[""] };
    if !mysql && !mariadb {
        // Such as `latin1_swedish_nopad_ci`, which only MariaDB has.
        if nopad {
            add(match (binary, language.as_str()) {
                (true, _) => "bin".into(),
                (false, language) => format!("{language}_ci"),
            });
        }
        return found;
    }
    if !binary {
        let (code, word) = LANGUAGES
            .iter()
            .find(|(code, word)| *code == language || *word == language)
            .copied()
            .unwrap_or((&language, &language));
        let strength = format!(
            "{}_{}",
            if exact_accents { "as" } else { "ai" },
            if exact_case { "cs" } else { "ci" }
        );
        let part = |text: &str| {
            if text.is_empty() {
                String::new()
            } else {
                format!("{text}_")
            }
        };
        let pad = if nopad { "nopad_" } else { "" };
        add(format!("uca1400_{}{pad}{strength}", part(word)));
        add(format!("{}0900_{strength}", part(code)));
        if !exact_accents && !exact_case {
            if word.is_empty() {
                for pad in pads {
                    add(format!("unicode_520_{pad}ci"));
                }
                for pad in pads {
                    add(format!("unicode_{pad}ci"));
                }
            } else {
                add(format!("{word}_ci"));
            }
            return found;
        }
    }
    for pad in pads {
        add(format!("{pad}bin"));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_similar_come_first() {
        let first = |name: &str, count: usize| {
            let mut found = similar(name);
            found.truncate(count);
            found.join(" ")
        };
        assert_eq!(
            first("utf8mb4_uca1400_ai_ci", 9),
            "utf8mb4_0900_ai_ci utf8mb4_unicode_520_ci utf8mb4_unicode_ci"
        );
        assert_eq!(
            first("utf8mb4_0900_ai_ci", 3),
            "utf8mb4_uca1400_nopad_ai_ci utf8mb4_unicode_520_nopad_ci utf8mb4_unicode_520_ci"
        );
        assert_eq!(
            first("utf8mb4_uca1400_polish_ai_ci", 9),
            "utf8mb4_pl_0900_ai_ci utf8mb4_polish_ci"
        );
        assert_eq!(
            first("utf8mb4_pl_0900_ai_ci", 9),
            "utf8mb4_uca1400_polish_nopad_ai_ci utf8mb4_polish_ci"
        );
        assert_eq!(
            first("utf8mb4_es_trad_0900_ai_ci", 9),
            "utf8mb4_uca1400_spanish2_nopad_ai_ci utf8mb4_spanish2_ci"
        );
    }

    #[test]
    fn what_was_apart_stays_apart() {
        for name in [
            "utf8mb4_uca1400_as_ci",
            "utf8mb4_uca1400_ai_cs",
            "utf8mb4_uca1400_polish_nopad_as_cs",
            "utf8mb4_0900_as_cs",
            "utf8mb4_ja_0900_as_cs",
        ] {
            let found = similar(name);
            assert_eq!(found.last().unwrap(), "utf8mb4_bin", "{name}");
            for other in found {
                assert!(
                    other.ends_with("bin") || other[8..].ends_with(&name[name.len() - 5..]),
                    "{name}: {other}"
                );
            }
        }
        assert_eq!(
            similar("utf8mb4_0900_bin"),
            ["utf8mb4_nopad_bin", "utf8mb4_bin"]
        );
        assert_eq!(similar("latin1_swedish_nopad_ci"), ["latin1_swedish_ci"]);
        assert_eq!(similar("latin1_nopad_bin"), ["latin1_bin"]);
        assert!(similar("utf8mb4_polish_ci").is_empty());
        assert!(similar("binary").is_empty());
    }
}
