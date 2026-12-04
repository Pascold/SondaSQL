//! Name completion for the editor: the word before the cursor completed
//! with tables, columns and keywords; after `table.` only that table's
//! columns.

use super::split::{split, statement_at};
use super::tokens::{tokenize, Token, TokenKind, KEYWORDS};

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

/// The name `head` ends with, plain or in backticks.
fn last_name(head: &str) -> Option<String> {
    if let Some(inner) = head.strip_suffix('`') {
        // Back to the opening backtick; doubled backticks are part of the name.
        let bytes = inner.as_bytes();
        let mut i = inner.len();
        while i > 0 {
            i -= 1;
            if bytes[i] == b'`' {
                if i > 0 && bytes[i - 1] == b'`' {
                    i -= 1;
                    continue;
                }
                return Some(inner[i + 1..].replace("``", "`"));
            }
        }
        return None;
    }
    let name = head
        .rsplit(|c: char| !is_word_char(c))
        .next()
        .unwrap_or_default();
    Some(name.to_owned())
}

/// The name of an identifier token, without backticks.
fn token_name(text: &str, token: &Token) -> String {
    let raw = &text[token.start..token.end];
    match token.kind {
        TokenKind::QuotedIdentifier => raw
            .strip_prefix('`')
            .map(|r| r.strip_suffix('`').unwrap_or(r))
            .unwrap_or(raw)
            .replace("``", "`"),
        _ => raw.to_owned(),
    }
}

/// The table that the statement around `cursor` names `alias`, as in
/// `FROM customers c`, `JOIN orders AS o` or `UPDATE items i`.
fn table_of_alias(text: &str, cursor: usize, alias: &str) -> Option<String> {
    let statements = split(text);
    let range = statement_at(&statements, cursor).map_or(0..text.len(), |s| s.start..s.end);
    let sql = &text[range];
    let tokens: Vec<Token> = tokenize(sql)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .collect();
    let word = |i: usize| tokens.get(i).map(|t| &sql[t.start..t.end]);
    let is_name = |i: usize| {
        tokens
            .get(i)
            .is_some_and(|t| matches!(t.kind, TokenKind::Identifier | TokenKind::QuotedIdentifier))
    };
    let starts_list = |w: &str| {
        ["FROM", "JOIN", "UPDATE", "INTO", "STRAIGHT_JOIN"]
            .iter()
            .any(|k| w.eq_ignore_ascii_case(k))
    };

    let mut i = 0;
    while i < tokens.len() {
        if !word(i).is_some_and(starts_list) {
            i += 1;
            continue;
        }
        // A list of tables: `name [AS] alias, name [AS] alias …`.
        i += 1;
        loop {
            if !is_name(i) {
                break;
            }
            let mut table = token_name(sql, &tokens[i]);
            i += 1;
            // `database.table`
            if word(i) == Some(".") && is_name(i + 1) {
                table = token_name(sql, &tokens[i + 1]);
                i += 2;
            }
            if word(i).is_some_and(|w| w.eq_ignore_ascii_case("AS")) {
                i += 1;
            }
            if is_name(i) {
                if token_name(sql, &tokens[i]).eq_ignore_ascii_case(alias) {
                    return Some(table);
                }
                i += 1;
            }
            if word(i) != Some(",") {
                break;
            }
            i += 1;
        }
    }
    None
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
    let qualifier = text[..start]
        .strip_suffix('.')
        .map(|head| last_name(head).unwrap_or_default());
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
        Some(qualifier) => {
            // `alias.` stands for the table the statement gives that alias,
            // unless a table has the same name.
            let is_table = names
                .tables
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&qualifier));
            let table = if is_table {
                qualifier
            } else {
                table_of_alias(text, cursor, &qualifier).unwrap_or(qualifier)
            };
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
    fn columns_after_an_alias_and_a_dot() {
        let cases = [
            ("SELECT c. FROM customers c", 9),
            ("SELECT c. FROM customers AS c", 9),
            ("SELECT c. FROM shop.`customers` `c`", 9),
            ("SELECT o.total, c. FROM orders o JOIN customers c ON 1", 18),
            ("SELECT * FROM orders o, customers c WHERE c.", 44),
            ("UPDATE customers c SET c.", 25),
        ];
        for (text, cursor) in cases {
            assert_eq!(
                labels(&suggest(text, cursor, &names(), false)),
                ["id", "city"],
                "{text}"
            );
        }
        // The alias of another statement does not count.
        let text = "SELECT * FROM orders c;\nSELECT c. FROM customers c";
        assert_eq!(labels(&suggest(text, 33, &names(), false)), ["id", "city"]);
        let text = "SELECT * FROM customers c;\nSELECT c.";
        assert!(suggest(text, text.len(), &names(), false).is_none());
        // A table wins over an alias with the same name.
        let text = "SELECT orders. FROM customers orders";
        assert_eq!(
            labels(&suggest(text, 14, &names(), false)),
            ["customer_id", "total"]
        );
        // A quoted table name with a space.
        let text = "SELECT `order items`.";
        assert_eq!(labels(&suggest(text, text.len(), &names(), false)), ["id"]);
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
