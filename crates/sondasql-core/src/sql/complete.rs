//! Name completion for the editor: the word before the cursor completed
//! with tables, columns, functions and keywords; after `table.` (or an
//! alias) only that table's columns, after `database.` its tables.

use super::split::{split_with, statement_at};
use super::tokens::{tokenize_with, Token, TokenKind, KEYWORDS};
use super::SqlSyntax;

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
    Function,
    Keyword,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Suggestion {
    /// Shown in the list.
    pub label: String,
    /// Inserted in place of the word.
    pub text: String,
    pub kind: Kind,
    /// The table of a column, where the statement uses several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// What completion knows besides the text.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// Tables and columns of the database the editor runs in.
    pub names: &'a Names,
    pub syntax: SqlSyntax,
    /// Another database (or schema) the text names before a dot, and its
    /// names, for `other.table` and `other.table.column`.
    pub other: Option<(&'a str, &'a Names)>,
}

/// Functions offered after a few letters, by database.
const COMMON_FUNCTIONS: &[&str] = &[
    "ABS",
    "AVG",
    "CAST",
    "COALESCE",
    "COUNT",
    "DENSE_RANK",
    "FIRST_VALUE",
    "LAG",
    "LEAD",
    "LENGTH",
    "LOWER",
    "MAX",
    "MIN",
    "NULLIF",
    "RANK",
    "REPLACE",
    "ROUND",
    "ROW_NUMBER",
    "SUM",
    "TRIM",
    "UPPER",
];
const MYSQL_FUNCTIONS: &[&str] = &[
    "CEIL",
    "CHAR_LENGTH",
    "CONCAT",
    "CONCAT_WS",
    "CONVERT",
    "CURDATE",
    "CURTIME",
    "DATE",
    "DATEDIFF",
    "DATE_ADD",
    "DATE_FORMAT",
    "DATE_SUB",
    "DAY",
    "FLOOR",
    "FORMAT",
    "FROM_UNIXTIME",
    "GREATEST",
    "GROUP_CONCAT",
    "HOUR",
    "IF",
    "IFNULL",
    "INSTR",
    "JSON_ARRAY",
    "JSON_EXTRACT",
    "JSON_OBJECT",
    "JSON_UNQUOTE",
    "LAST_INSERT_ID",
    "LEAST",
    "LEFT",
    "LOCATE",
    "LPAD",
    "LTRIM",
    "MD5",
    "MINUTE",
    "MOD",
    "MONTH",
    "NOW",
    "RAND",
    "RIGHT",
    "RPAD",
    "RTRIM",
    "SECOND",
    "SHA2",
    "STR_TO_DATE",
    "SUBSTRING",
    "SUBSTRING_INDEX",
    "TIMESTAMPDIFF",
    "UNIX_TIMESTAMP",
    "UUID",
    "YEAR",
];
const POSTGRES_FUNCTIONS: &[&str] = &[
    "AGE",
    "ARRAY_AGG",
    "CEIL",
    "CONCAT",
    "CONCAT_WS",
    "DATE_PART",
    "DATE_TRUNC",
    "EXTRACT",
    "FLOOR",
    "FORMAT",
    "GENERATE_SERIES",
    "GEN_RANDOM_UUID",
    "GREATEST",
    "JSONB_AGG",
    "JSONB_BUILD_OBJECT",
    "JSONB_EXTRACT_PATH_TEXT",
    "JSON_AGG",
    "JSON_BUILD_OBJECT",
    "LEAST",
    "LEFT",
    "LPAD",
    "MAKE_DATE",
    "MD5",
    "MOD",
    "NOW",
    "PG_SIZE_PRETTY",
    "POSITION",
    "RANDOM",
    "REGEXP_MATCHES",
    "REGEXP_REPLACE",
    "RIGHT",
    "RPAD",
    "SPLIT_PART",
    "STRING_AGG",
    "STRPOS",
    "SUBSTRING",
    "TO_CHAR",
    "TO_DATE",
    "TO_TIMESTAMP",
    "UNNEST",
];
const SQLITE_FUNCTIONS: &[&str] = &[
    "CHANGES",
    "DATE",
    "DATETIME",
    "FORMAT",
    "GROUP_CONCAT",
    "HEX",
    "IFNULL",
    "IIF",
    "INSTR",
    "JSON",
    "JSON_ARRAY",
    "JSON_EXTRACT",
    "JSON_OBJECT",
    "JULIANDAY",
    "LAST_INSERT_ROWID",
    "LTRIM",
    "PRINTF",
    "QUOTE",
    "RANDOM",
    "RTRIM",
    "STRFTIME",
    "SUBSTR",
    "TIME",
    "TOTAL",
    "TYPEOF",
    "UNIXEPOCH",
];

/// True if `name` is a function that comes with the database: it changes
/// nothing.
pub(super) fn built_in(name: &str, syntax: SqlSyntax) -> bool {
    let name = name.to_ascii_uppercase();
    functions(syntax).contains(&name.as_str())
}

/// The functions of `syntax`, sorted.
fn functions(syntax: SqlSyntax) -> Vec<&'static str> {
    let own = match syntax {
        SqlSyntax::MySql => MYSQL_FUNCTIONS,
        SqlSyntax::Postgres => POSTGRES_FUNCTIONS,
        SqlSyntax::Sqlite => SQLITE_FUNCTIONS,
    };
    let mut all: Vec<&str> = COMMON_FUNCTIONS.iter().chain(own).copied().collect();
    all.sort_unstable();
    all.dedup();
    all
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

/// `name` as it can be typed in MySQL: plain, or in backticks when it
/// needs them.
#[cfg(test)]
fn identifier(name: &str) -> String {
    identifier_in(name, SqlSyntax::MySql)
}

/// `name` as it can be typed: plain, or quoted (backticks in MySQL, double
/// quotes elsewhere) when it needs it.
fn identifier_in(name: &str, syntax: SqlSyntax) -> String {
    let plain = !name.is_empty()
        && name.chars().all(is_word_char)
        && !name.starts_with(|c: char| c.is_ascii_digit())
        // Unquoted names are folded to lower case in PostgreSQL.
        && (syntax != SqlSyntax::Postgres || !name.chars().any(char::is_uppercase));
    let quote = if syntax == SqlSyntax::MySql { '`' } else { '"' };
    if plain {
        name.to_owned()
    } else {
        let doubled = format!("{quote}{quote}");
        format!("{quote}{}{quote}", name.replace(quote, &doubled))
    }
}

/// The name `head` ends with and where it starts: plain, in backticks or in
/// double quotes.
fn last_name_at(head: &str) -> Option<(String, usize)> {
    for quote in ['`', '"'] {
        let Some(inner) = head.strip_suffix(quote) else {
            continue;
        };
        // Back to the opening quote; doubled quotes are part of the name.
        let chars: Vec<(usize, char)> = inner.char_indices().collect();
        let mut i = chars.len();
        while i > 0 {
            i -= 1;
            if chars[i].1 == quote {
                if i > 0 && chars[i - 1].1 == quote {
                    i -= 1;
                    continue;
                }
                let start = chars[i].0;
                let doubled = format!("{quote}{quote}");
                return Some((
                    inner[start + 1..].replace(&doubled, &quote.to_string()),
                    start,
                ));
            }
        }
        return None;
    }
    let name = head
        .rsplit(|c: char| !is_word_char(c))
        .next()
        .unwrap_or_default();
    Some((name.to_owned(), head.len() - name.len()))
}

/// The name of an identifier token, without its quotes.
fn token_name(text: &str, token: &Token) -> String {
    let raw = &text[token.start..token.end];
    match token.kind {
        TokenKind::QuotedIdentifier => {
            let (open, close) = match raw.chars().next() {
                Some('[') => ('[', ']'),
                Some(c) => (c, c),
                None => return String::new(),
            };
            let inner = raw.strip_prefix(open).unwrap_or(raw);
            let inner = inner.strip_suffix(close).unwrap_or(inner);
            if open == '[' {
                inner.to_owned()
            } else {
                inner.replace(&format!("{close}{close}"), &close.to_string())
            }
        }
        _ => raw.to_owned(),
    }
}

/// The table that the statement around `cursor` names `alias`, as in
/// `FROM customers c`, `JOIN orders AS o` or `UPDATE items i`.
fn table_of_alias(text: &str, cursor: usize, alias: &str, syntax: SqlSyntax) -> Option<String> {
    statement_tables(text, cursor, syntax)
        .into_iter()
        .find(|(_, a)| a.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(alias)))
        .map(|(table, _)| table)
}

/// The tables of the statement around `cursor` and their aliases, in the
/// order the statement names them.
fn statement_tables(text: &str, cursor: usize, syntax: SqlSyntax) -> Vec<(String, Option<String>)> {
    let statements = split_with(text, syntax);
    let range = statement_at(&statements, cursor).map_or(0..text.len(), |s| s.start..s.end);
    let sql = &text[range];
    let tokens: Vec<Token> = tokenize_with(sql, syntax)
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

    let mut found = Vec::new();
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
            let mut alias = None;
            if is_name(i) {
                alias = Some(token_name(sql, &tokens[i]));
                i += 1;
            }
            found.push((table, alias));
            if word(i) != Some(",") {
                break;
            }
            i += 1;
        }
    }
    found
}

/// Suggestions for the word before `cursor` (a byte offset) in MySQL. Without
/// a prefix there are suggestions only after `table.` or when `explicit`
/// (Ctrl+Space).
pub fn suggest(text: &str, cursor: usize, names: &Names, explicit: bool) -> Option<Suggestions> {
    let context = Context {
        names,
        syntax: SqlSyntax::MySql,
        other: None,
    };
    suggest_in(text, cursor, &context, explicit)
}

/// The name before the dot that ends `head`, if any: `db` of `db.`.
fn qualifier_of(head: &str) -> Option<(String, usize)> {
    head.strip_suffix('.').and_then(last_name_at)
}

/// Suggestions for the word before `cursor` (a byte offset), as [`suggest`]
/// with what `context` knows.
pub fn suggest_in(
    text: &str,
    cursor: usize,
    context: &Context,
    explicit: bool,
) -> Option<Suggestions> {
    let names = context.names;
    let syntax = context.syntax;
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
    let qualified = qualifier_of(&text[..start]);
    // `a.b.`: what stands before the qualifier, such as a database.
    let outer = qualified
        .as_ref()
        .and_then(|(_, at)| qualifier_of(&text[..*at]))
        .map(|(name, _)| name);
    let qualifier = qualified.map(|(name, _)| name);
    if prefix.is_empty() && qualifier.is_none() && !explicit {
        return None;
    }
    let lower = prefix.to_lowercase();
    let matches = |name: &str| {
        let candidate = name.to_lowercase();
        candidate.starts_with(&lower) && candidate != lower
    };

    let name = |name: &str| identifier_in(name, syntax);
    let suggestion = |label: &str, kind, detail: Option<&str>| Suggestion {
        label: label.to_owned(),
        text: name(label),
        kind,
        detail: detail.map(str::to_owned),
    };
    let other = |q: &str| {
        context
            .other
            .filter(|(o, _)| o.eq_ignore_ascii_case(q))
            .map(|(_, n)| n)
    };
    let columns_of = |names: &Names, table: &str, items: &mut Vec<Suggestion>| {
        for (_, column) in names
            .columns
            .iter()
            .filter(|(t, _)| t.eq_ignore_ascii_case(table))
        {
            if matches(column) {
                items.push(suggestion(column, Kind::Column, None));
            }
        }
    };

    let mut items: Vec<Suggestion> = Vec::new();
    match qualifier.filter(|q| !q.is_empty()) {
        // `db.table.`: the columns of a table of another database.
        Some(table) if outer.as_deref().and_then(other).is_some() => {
            let names = outer.as_deref().and_then(other).expect("checked");
            columns_of(names, &table, &mut items);
        }
        Some(qualifier) => {
            // `alias.` stands for the table the statement gives that alias,
            // unless a table has the same name; `db.` lists the tables of
            // another database.
            let is_table = names
                .tables
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&qualifier));
            if !is_table {
                if let Some(names) = other(&qualifier) {
                    for table in names.tables.iter().filter(|t| matches(t)) {
                        items.push(suggestion(table, Kind::Table, None));
                    }
                }
            }
            let table = if is_table {
                qualifier
            } else {
                table_of_alias(text, cursor, &qualifier, syntax).unwrap_or(qualifier)
            };
            columns_of(names, &table, &mut items);
        }
        None => {
            // Columns of the tables the statement uses come first.
            let used = statement_tables(text, cursor, syntax);
            let several = used.len() > 1;
            let mut seen: Vec<String> = Vec::new();
            for (table, _) in &used {
                for (t, column) in names
                    .columns
                    .iter()
                    .filter(|(t, _)| t.eq_ignore_ascii_case(table))
                {
                    if matches(column) && !seen.iter().any(|s| s.eq_ignore_ascii_case(column)) {
                        seen.push(column.clone());
                        items.push(suggestion(
                            column,
                            Kind::Column,
                            several.then_some(t.as_str()),
                        ));
                    }
                }
            }
            for table in names.tables.iter().filter(|t| matches(t)) {
                items.push(suggestion(table, Kind::Table, None));
            }
            let mut columns: Vec<&str> = names
                .columns
                .iter()
                .map(|(_, c)| c.as_str())
                .filter(|c| matches(c) && !seen.iter().any(|s| s.eq_ignore_ascii_case(c)))
                .collect();
            columns.sort_by_key(|c| c.to_lowercase());
            columns.dedup();
            items.extend(
                columns
                    .into_iter()
                    .map(|column| suggestion(column, Kind::Column, None)),
            );
            // Functions and keywords need a prefix; keywords also come when
            // the list was asked for (Ctrl+Space).
            if !prefix.is_empty() {
                items.extend(
                    functions(syntax)
                        .into_iter()
                        .filter(|f| matches(f))
                        .map(|f| Suggestion {
                            label: format!("{f}()"),
                            text: format!("{f}("),
                            kind: Kind::Function,
                            detail: None,
                        }),
                );
            }
            if !prefix.is_empty() || explicit {
                items.extend(KEYWORDS.iter().filter(|k| matches(k)).map(|k| Suggestion {
                    label: (*k).to_owned(),
                    text: (*k).to_owned(),
                    kind: Kind::Keyword,
                    detail: None,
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
    fn columns_of_the_statement_come_first() {
        let text = "SELECT i FROM orders o JOIN customers c ON 1";
        let found = suggest(text, 8, &names(), true).unwrap();
        assert_eq!(found.items[0].label, "id");
        assert_eq!(found.items[0].detail.as_deref(), Some("customers"));
        let text = "SELECT t FROM orders";
        let found = suggest(text, 8, &names(), false).unwrap();
        assert_eq!(found.items[0].label, "total");
        assert_eq!(found.items[0].detail, None, "one table needs no name");
    }

    #[test]
    fn functions_of_the_database() {
        let empty = Names::default();
        let context = |syntax| Context {
            names: &empty,
            syntax,
            other: None,
        };
        let labels_in = |text: &str, syntax| {
            labels(&suggest_in(text, text.len(), &context(syntax), false))
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert!(
            labels_in("SELECT group_c", SqlSyntax::MySql).contains(&"GROUP_CONCAT()".to_string())
        );
        assert!(
            labels_in("SELECT string_", SqlSyntax::Postgres).contains(&"STRING_AGG()".to_string())
        );
        assert!(
            !labels_in("SELECT string_", SqlSyntax::MySql).contains(&"STRING_AGG()".to_string())
        );
        let found = suggest_in("SELECT coal", 11, &context(SqlSyntax::Sqlite), false).unwrap();
        assert_eq!(found.items[0].text, "COALESCE(");
    }

    #[test]
    fn names_of_postgres_are_quoted_with_double_quotes() {
        let names = Names::from_columns(vec![
            ("Orders".into(), "Total".into()),
            ("Orders".into(), "id".into()),
        ]);
        let context = Context {
            names: &names,
            syntax: SqlSyntax::Postgres,
            other: None,
        };
        let text = "SELECT o. FROM \"Orders\" o";
        let found = suggest_in(text, 9, &context, false).unwrap();
        assert_eq!(found.items[0].text, "\"Total\"");
        assert_eq!(found.items[1].text, "id");
        let text = "SELECT \"Orders\".";
        assert_eq!(
            suggest_in(text, text.len(), &context, false)
                .unwrap()
                .items
                .len(),
            2
        );
    }

    #[test]
    fn tables_and_columns_of_another_database() {
        let other = Names::from_columns(vec![
            ("logs".into(), "level".into()),
            ("logs".into(), "message".into()),
        ]);
        let context = Context {
            names: &names(),
            syntax: SqlSyntax::MySql,
            other: Some(("audit", &other)),
        };
        let text = "SELECT * FROM audit.";
        let found = suggest_in(text, text.len(), &context, false).unwrap();
        assert_eq!(labels(&Some(found)), ["logs"]);
        let text = "SELECT audit.logs.m";
        let found = suggest_in(text, text.len(), &context, false).unwrap();
        assert_eq!(labels(&Some(found)), ["message"]);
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
