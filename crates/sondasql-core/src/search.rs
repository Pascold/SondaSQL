//! Finding text in a database: which tables have rows with a value that
//! matches, counted with one `SELECT COUNT(*)` per table. The condition of
//! a table also filters its Data tab.

use serde::{Deserialize, Serialize};

use crate::edit::Dialect;

/// How a value matches the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchMatch {
    /// The text anywhere in the value.
    #[default]
    Contains,
    /// The value is the text.
    Exact,
    StartsWith,
    /// A regular expression.
    Regex,
}

/// Which columns are searched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchColumns {
    /// Texts, `ENUM`, `SET` and JSON.
    #[default]
    Text,
    /// Every column but binary and spatial ones.
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchOptions {
    pub text: String,
    pub matching: SearchMatch,
    pub columns: SearchColumns,
}

/// A column of a table: table, column and data type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchColumn {
    pub table: String,
    pub column: String,
    pub data_type: String,
}

/// What to run for one table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableSearch {
    pub table: String,
    /// Columns searched.
    pub columns: usize,
    /// The condition alone, for the filter of the Data tab.
    pub condition: String,
    /// `SELECT COUNT(*)` of the matching rows.
    pub statement: String,
}

/// `text` as a `LIKE` pattern with `!` as the escape character.
pub fn like_pattern(text: &str, matching: SearchMatch) -> String {
    let mut pattern = String::with_capacity(text.len() + 2);
    if matching == SearchMatch::Contains {
        pattern.push('%');
    }
    for c in text.chars() {
        if matches!(c, '!' | '%' | '_') {
            pattern.push('!');
        }
        pattern.push(c);
    }
    pattern.push('%');
    pattern
}

/// Whether a column of `data_type` is searched.
fn searched(data_type: &str, columns: SearchColumns) -> bool {
    let base = data_type
        .split(['(', ' '])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let text = base.contains("char")
        || base.contains("text")
        || matches!(
            base.as_str(),
            "enum" | "set" | "json" | "uuid" | "inet4" | "inet6"
        );
    match columns {
        SearchColumns::Text => text,
        SearchColumns::All => {
            let binary = base.contains("binary") || base.contains("blob");
            let spatial = matches!(
                base.as_str(),
                "geometry"
                    | "point"
                    | "linestring"
                    | "polygon"
                    | "multipoint"
                    | "multilinestring"
                    | "multipolygon"
                    | "geometrycollection"
                    | "geomcollection"
            );
            text || !(binary || spatial)
        }
    }
}

/// One search per table that has columns to search, in the order the
/// columns come.
pub fn plan(
    dialect: &dyn Dialect,
    database: &str,
    columns: &[SearchColumn],
    options: &SearchOptions,
) -> Vec<TableSearch> {
    let mut out: Vec<TableSearch> = Vec::new();
    let mut table: Option<&str> = None;
    let mut parts: Vec<String> = Vec::new();
    let mut flush = |table: Option<&str>, parts: &mut Vec<String>| {
        if let Some(table) = table.filter(|_| !parts.is_empty()) {
            let condition = parts.join("\n  OR ");
            let statement = format!(
                "SELECT COUNT(*) FROM {}.{} WHERE {condition}",
                dialect.quote_identifier(database),
                dialect.quote_identifier(table)
            );
            out.push(TableSearch {
                table: table.to_owned(),
                columns: parts.len(),
                condition,
                statement,
            });
        }
        parts.clear();
    };
    for column in columns {
        if table != Some(column.table.as_str()) {
            flush(table, &mut parts);
            table = Some(&column.table);
        }
        if searched(&column.data_type, options.columns) {
            parts.push(dialect.search_match(
                &dialect.quote_identifier(&column.column),
                &options.text,
                options.matching,
            ));
        }
    }
    flush(table, &mut parts);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;

    struct Plain;
    impl Dialect for Plain {
        fn quote_identifier(&self, name: &str) -> String {
            format!("`{name}`")
        }
        fn literal(&self, value: &Value) -> String {
            match value {
                Value::Text(s) => format!("'{}'", s.replace('\'', "''")),
                _ => "NULL".into(),
            }
        }
    }

    fn column(table: &str, column: &str, data_type: &str) -> SearchColumn {
        SearchColumn {
            table: table.into(),
            column: column.into(),
            data_type: data_type.into(),
        }
    }

    #[test]
    fn patterns_escape_wildcards() {
        assert_eq!(
            like_pattern("50%_off!", SearchMatch::Contains),
            "%50!%!_off!!%"
        );
        assert_eq!(like_pattern("ab", SearchMatch::StartsWith), "ab%");
    }

    #[test]
    fn one_count_per_table_with_text_columns() {
        let columns = [
            column("a", "id", "int"),
            column("a", "name", "varchar"),
            column("a", "note", "mediumtext"),
            column("b", "id", "int"),
            column("c", "kind", "enum"),
        ];
        let options = SearchOptions {
            text: "it's".into(),
            ..SearchOptions::default()
        };
        let plan = plan(&Plain, "shop", &columns, &options);
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].table, "a");
        assert_eq!(plan[0].columns, 2);
        assert_eq!(
            plan[0].condition,
            "`name` LIKE '%it''s%' ESCAPE '!'\n  OR `note` LIKE '%it''s%' ESCAPE '!'"
        );
        assert_eq!(
            plan[0].statement,
            format!(
                "SELECT COUNT(*) FROM `shop`.`a` WHERE {}",
                plan[0].condition
            )
        );
        assert_eq!(plan[1].table, "c");
    }

    #[test]
    fn all_columns_leave_out_binary_and_spatial() {
        let columns = [
            column("a", "id", "int"),
            column("a", "photo", "blob"),
            column("a", "place", "point"),
            column("a", "born", "date"),
        ];
        let options = SearchOptions {
            text: "1".into(),
            matching: SearchMatch::Exact,
            columns: SearchColumns::All,
        };
        let plan = plan(&Plain, "shop", &columns, &options);
        assert_eq!(plan[0].condition, "`id` = '1'\n  OR `born` = '1'");
    }
}
