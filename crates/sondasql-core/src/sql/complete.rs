//! Name completion for the editor: the word before the cursor completed
//! with tables, columns and keywords; after `table.` only that table's
//! columns.

use super::tokens::KEYWORDS;

/// Tables and columns of the database the editor runs in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names {
    pub tables: Vec<String>,
    /// (table, column) pairs.
    pub columns: Vec<(String, String)>,
}

impl Names {
    /// Builds the names from (table, column) pairs as the server lists
    /// them (by table).
    pub fn from_columns(columns: Vec<(String, String)>) -> Self {
        let mut tables: Vec<String> = Vec::new();
        for (table, _) in &columns {
            if tables.last() != Some(table) {
                tables.push(table.clone());
            }
        }
        tables.sort_by_key(|t| t.to_lowercase());
        tables.dedup();
        Self { tables, columns }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Table,
    Column,
    Keyword,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Suggestion {
    /// Shown in the list.
    pub label: String,
    /// Inserted in place of the word.
    pub text: String,
    pub kind: Kind,
}

/// What can replace the word that ends at the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestions {
    /// Byte range of the word in the text.
    pub start: usize,
    pub end: usize,
    pub items: Vec<Suggestion>,
}

/// Most suggestions shown.
const LIMIT: usize = 50;

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// `name` as it can be typed: plain, or in backticks when it needs them.
fn identifier(name: &str) -> String {
    let plain = !name.is_empty()
        && name.chars().all(is_word_char)
        && !name.starts_with(|c: char| c.is_ascii_digit());
    if plain {
        name.to_owned()
    } else {
        format!("`{}`", name.replace('`', "``"))
    }
}

/// Suggestions for the word before `cursor` (a byte offset). Without a
/// prefix there are suggestions only after `table.` or when `explicit`
/// (Ctrl+Space).
pub fn suggest(text: &str, cursor: usize, names: &Names, explicit: bool) -> Option<Suggestions> {
    let cursor = cursor.min(text.len());
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let before = &text[..cursor];
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word_char(*c))
        .last()
        .map_or(cursor, |(i, _)| i);
    let prefix = &text[start..cursor];
    let qualifier = text[..start].strip_suffix('.').map(|head| {
        let name = head
            .trim_end_matches('`')
            .rsplit(|c: char| !is_word_char(c))
            .next()
            .unwrap_or_default();
        name.to_owned()
    });
    if prefix.is_empty() && qualifier.is_none() && !explicit {
        return None;
    }
    let lower = prefix.to_lowercase();
    let matches = |name: &str| {
        let candidate = name.to_lowercase();
        candidate.starts_with(&lower) && candidate != lower
    };

    let mut items: Vec<Suggestion> = Vec::new();
    match qualifier.filter(|q| !q.is_empty()) {
        Some(table) => {
            for (_, column) in names
                .columns
                .iter()
                .filter(|(t, _)| t.eq_ignore_ascii_case(&table))
            {
                if matches(column) {
                    items.push(Suggestion {
                        label: column.clone(),
                        text: identifier(column),
                        kind: Kind::Column,
                    });
                }
            }
        }
        None => {
            for table in names.tables.iter().filter(|t| matches(t)) {
                items.push(Suggestion {
                    label: table.clone(),
                    text: identifier(table),
                    kind: Kind::Table,
                });
            }
            let mut columns: Vec<&str> = names
                .columns
                .iter()
                .map(|(_, c)| c.as_str())
                .filter(|c| matches(c))
                .collect();
            columns.sort_by_key(|c| c.to_lowercase());
            columns.dedup();
            items.extend(columns.into_iter().map(|column| Suggestion {
                label: column.to_owned(),
                text: identifier(column),
                kind: Kind::Column,
            }));
            // Keywords need a prefix, unless the list was asked for (Ctrl+Space).
            if !prefix.is_empty() || explicit {
                items.extend(KEYWORDS.iter().filter(|k| matches(k)).map(|k| Suggestion {
                    label: (*k).to_owned(),
                    text: (*k).to_owned(),
                    kind: Kind::Keyword,
                }));
            }
        }
    }
    items.truncate(LIMIT);
    (!items.is_empty()).then_some(Suggestions {
        start,
        end: cursor,
        items,
    })
}

/// `text` with the suggested word put in; returns the new text and the
/// cursor (a byte offset) after the inserted word.
pub fn apply(text: &str, suggestions: &Suggestions, item: &Suggestion) -> (String, usize) {
    let mut result = String::with_capacity(text.len() + item.text.len());
    result.push_str(&text[..suggestions.start]);
    result.push_str(&item.text);
    let cursor = result.len();
    result.push_str(&text[suggestions.end..]);
    (result, cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        Names::from_columns(vec![
            ("customers".into(), "id".into()),
            ("customers".into(), "city".into()),
            ("order items".into(), "id".into()),
            ("orders".into(), "customer_id".into()),
            ("orders".into(), "total".into()),
        ])
    }

    fn labels(s: &Option<Suggestions>) -> Vec<&str> {
        s.as_ref()
            .map(|s| s.items.iter().map(|i| i.label.as_str()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn names_from_columns() {
        assert_eq!(names().tables, ["customers", "order items", "orders"]);
    }

    #[test]
    fn tables_then_columns_then_keywords() {
        let text = "SELECT * FROM or";
        let s = suggest(text, text.len(), &names(), false);
        assert_eq!(labels(&s), ["order items", "orders", "ORDER"]);
        let s = s.unwrap();
        assert_eq!(&text[s.start..s.end], "or");
        assert_eq!(s.items[0].text, "`order items`");
        let text = "SELECT cust";
        assert_eq!(
            labels(&suggest(text, text.len(), &names(), false)),
            ["customers", "customer_id"]
        );
    }

    #[test]
    fn columns_after_a_table_and_a_dot() {
        let text = "SELECT orders.";
        assert_eq!(
            labels(&suggest(text, text.len(), &names(), false)),
            ["customer_id", "total"]
        );
        let text = "SELECT `Orders`.to";
        assert_eq!(
            labels(&suggest(text, text.len(), &names(), false)),
            ["total"]
        );
    }

    #[test]
    fn nothing_without_a_prefix_unless_asked() {
        let text = "SELECT ";
        assert!(suggest(text, text.len(), &names(), false).is_none());
        let all = suggest(text, text.len(), &names(), true).unwrap();
        // Tables and distinct columns first, then keywords.
        let kinds: Vec<Kind> = all.items.iter().map(|i| i.kind).collect();
        assert!(kinds[..3 + 4].iter().all(|k| *k != Kind::Keyword));
        assert!(kinds[3 + 4..].iter().all(|k| *k == Kind::Keyword));
        assert!(kinds.len() > 3 + 4);
        // A complete word has nothing left to complete.
        let text = "SELECT total";
        assert!(suggest(text, text.len(), &names(), false).is_none());
    }

    #[test]
    fn cursor_in_the_middle_and_unicode() {
        let text = "SELECT ci FROM łąka";
        let s = suggest(text, 9, &names(), false).unwrap();
        assert_eq!(labels(&Some(s.clone())), ["city"]);
        let (new, cursor) = apply(text, &s, &s.items[0]);
        assert_eq!(new, "SELECT city FROM łąka");
        assert_eq!(&new[..cursor], "SELECT city");
        assert!(
            suggest(text, 17, &names(), false).is_none(),
            "not a char boundary"
        );
    }

    #[test]
    fn identifiers_are_quoted_when_needed() {
        assert_eq!(identifier("orders"), "orders");
        assert_eq!(identifier("zażółć"), "zażółć");
        assert_eq!(identifier("order items"), "`order items`");
        assert_eq!(identifier("1st"), "`1st`");
        assert_eq!(identifier("we`ird"), "`we``ird`");
    }

    #[test]
    fn ctrl_space_without_names_still_lists_keywords() {
        let empty = Names::default();
        let found = suggest("SELECT ", 7, &empty, true).unwrap();
        assert!(found.items.iter().all(|i| i.kind == Kind::Keyword));
        assert!(!found.items.is_empty());
        assert!(suggest("SELECT ", 7, &empty, false).is_none());
    }
}
