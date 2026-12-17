//! Named parameters in a query, such as `WHERE id = :id`: their values are
//! asked for before the query runs and written into it as literals.

use std::collections::HashMap;

use super::tokens::{tokenize_with, TokenKind};
use super::SqlSyntax;
use crate::edit::Dialect;
use crate::Value;

/// A parameter: its name and the byte range of `:name` in the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub start: usize,
    pub end: usize,
}

/// The parameters of `sql`: a colon right before a name, outside strings,
/// comments and quoted names. A colon after a name, a number or a bracket
/// (`a[1:n]`, `12:30` in a word) is none, nor are `::type` of PostgreSQL
/// and `:=` of MySQL.
pub fn find(sql: &str, syntax: SqlSyntax) -> Vec<Param> {
    let tokens = tokenize_with(sql, syntax);
    let mut params = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if token.kind != TokenKind::Operator || &sql[token.start..token.end] != ":" {
            continue;
        }
        let Some(next) = tokens.get(i + 1) else {
            continue;
        };
        if !matches!(next.kind, TokenKind::Identifier | TokenKind::Keyword)
            || next.start != token.end
        {
            continue;
        }
        let after_value = i > 0 && {
            let before = &tokens[i - 1];
            before.end == token.start
                && (matches!(
                    before.kind,
                    TokenKind::Identifier
                        | TokenKind::Keyword
                        | TokenKind::Number
                        | TokenKind::QuotedIdentifier
                        | TokenKind::String
                        | TokenKind::Variable
                ) || matches!(&sql[before.start..before.end], ":" | "]" | ")"))
        };
        if after_value {
            continue;
        }
        params.push(Param {
            name: sql[next.start..next.end].to_owned(),
            start: token.start,
            end: next.end,
        });
    }
    params
}

/// The names of the parameters of `statements`, each once, in order.
pub fn names<'a>(statements: impl IntoIterator<Item = &'a str>, syntax: SqlSyntax) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for sql in statements {
        for param in find(sql, syntax) {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(&param.name)) {
                names.push(param.name);
            }
        }
    }
    names
}

/// A typed value as SQL: a number stays a number, `NULL` is NULL, text
/// after `=` is SQL as it is (`=NOW()`), anything else is a string.
pub fn literal(dialect: &dyn Dialect, text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.eq_ignore_ascii_case("null") {
        return "NULL".into();
    }
    if let Some(sql) = trimmed.strip_prefix('=') {
        return sql.trim().to_owned();
    }
    let number = trimmed.parse::<f64>().is_ok_and(f64::is_finite)
        && !trimmed.starts_with('+')
        && !trimmed.contains(['e', 'E'])
        && !(trimmed.len() > 1 && trimmed.starts_with('0') && !trimmed.starts_with("0."))
        && !(trimmed.len() > 2 && trimmed.starts_with("-0") && !trimmed.starts_with("-0."));
    if number {
        trimmed.to_owned()
    } else {
        dialect.literal(&Value::Text(text.to_owned()))
    }
}

/// `sql` with its parameters replaced by the literals of `values` (names
/// in any case). Fails with the name of a parameter without a value.
pub fn fill(
    sql: &str,
    syntax: SqlSyntax,
    values: &HashMap<String, String>,
    dialect: &dyn Dialect,
) -> Result<String, String> {
    let lower: HashMap<String, &String> = values
        .iter()
        .map(|(name, value)| (name.to_lowercase(), value))
        .collect();
    let mut text = String::with_capacity(sql.len());
    let mut at = 0;
    for param in find(sql, syntax) {
        let value = lower
            .get(&param.name.to_lowercase())
            .ok_or_else(|| param.name.clone())?;
        text.push_str(&sql[at..param.start]);
        text.push_str(&literal(dialect, value));
        at = param.end;
    }
    text.push_str(&sql[at..]);
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Plain;
    impl Dialect for Plain {
        fn quote_identifier(&self, name: &str) -> String {
            format!("`{name}`")
        }
        fn literal(&self, value: &Value) -> String {
            format!("'{}'", value.to_text().replace('\'', "''"))
        }
    }

    fn names_of(sql: &str, syntax: SqlSyntax) -> Vec<String> {
        names([sql], syntax)
    }

    #[test]
    fn parameters_are_found_outside_strings_and_comments() {
        let sql = "SELECT * FROM t WHERE id = :id AND name = ':no' -- :none\n AND (x = :Id OR y IN (:list, :other))";
        assert_eq!(names_of(sql, SqlSyntax::MySql), ["id", "list", "other"]);
        assert_eq!(
            names_of("SELECT a::text, b FROM t WHERE c = :c", SqlSyntax::Postgres),
            ["c"]
        );
        assert_eq!(
            names_of("SET @x := 1; SELECT @x:=2", SqlSyntax::MySql),
            Vec::<String>::new()
        );
        assert_eq!(
            names_of("SELECT a[1:n], f(x):y FROM t", SqlSyntax::Postgres),
            Vec::<String>::new()
        );
        assert_eq!(
            names_of("SELECT $$ :body $$, :real", SqlSyntax::Postgres),
            ["real"]
        );
        assert_eq!(names_of("SELECT ':' || :a", SqlSyntax::Sqlite), ["a"]);
    }

    #[test]
    fn values_are_written_as_literals() {
        let d = &Plain;
        assert_eq!(literal(d, "42"), "42");
        assert_eq!(literal(d, "-1.5"), "-1.5");
        assert_eq!(literal(d, "007"), "'007'");
        assert_eq!(literal(d, "1e5"), "'1e5'");
        assert_eq!(literal(d, " null "), "NULL");
        assert_eq!(literal(d, "=NOW()"), "NOW()");
        assert_eq!(literal(d, "O'Neil"), "'O''Neil'");
        let values = HashMap::from([
            ("ID".to_string(), "5".to_string()),
            ("name".into(), "Ala".into()),
        ]);
        assert_eq!(
            fill(
                "SELECT * FROM t WHERE id = :id AND n = :name AND m = ':id'",
                SqlSyntax::MySql,
                &values,
                d
            )
            .unwrap(),
            "SELECT * FROM t WHERE id = 5 AND n = 'Ala' AND m = ':id'"
        );
        assert_eq!(
            fill("SELECT :x", SqlSyntax::MySql, &values, d),
            Err("x".into())
        );
    }
}
