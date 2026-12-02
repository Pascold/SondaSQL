//! Rows as CSV or as `INSERT` statements.

use crate::edit::Dialect;
use crate::{ResultSet, Value};

/// How CSV is written.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CsvOptions {
    pub delimiter: char,
    pub header: bool,
    /// Text for NULL; empty by default.
    pub null: String,
    /// Starts the file with a UTF-8 byte order mark, which Excel needs to
    /// read accented letters correctly.
    pub bom: bool,
}

impl Default for CsvOptions {
    fn default() -> Self {
        Self {
            delimiter: ',',
            header: true,
            null: String::new(),
            bom: false,
        }
    }
}

/// `result` as CSV (RFC 4180): fields with the delimiter, a quote or a line
/// break are quoted, quotes doubled, lines end with CRLF.
pub fn csv(result: &ResultSet, options: &CsvOptions) -> String {
    let mut text = String::new();
    if options.bom {
        text.push('\u{FEFF}');
    }
    let field = |value: &str| -> String {
        let special = value.contains(options.delimiter) || value.contains(['"', '\n', '\r']);
        if special {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value.to_owned()
        }
    };
    let delimiter = options.delimiter.to_string();
    if options.header {
        let names: Vec<String> = result.columns.iter().map(|c| field(&c.name)).collect();
        text.push_str(&names.join(&delimiter));
        text.push_str("\r\n");
    }
    for row in &result.rows {
        let fields: Vec<String> = row
            .iter()
            .map(|value| match value {
                Value::Null => options.null.clone(),
                other => field(&other.to_text()),
            })
            .collect();
        text.push_str(&fields.join(&delimiter));
        text.push_str("\r\n");
    }
    text
}

/// `result` as `INSERT` statements into `table` (qualified with `database`
/// when given), `rows_per_statement` rows each (at least one).
pub fn inserts(
    dialect: &dyn Dialect,
    database: Option<&str>,
    table: &str,
    result: &ResultSet,
    rows_per_statement: usize,
) -> String {
    let target = match database {
        Some(database) => format!(
            "{}.{}",
            dialect.quote_identifier(database),
            dialect.quote_identifier(table)
        ),
        None => dialect.quote_identifier(table),
    };
    let columns: Vec<String> = result
        .columns
        .iter()
        .map(|c| dialect.quote_identifier(&c.name))
        .collect();
    let mut text = String::new();
    for chunk in result.rows.chunks(rows_per_statement.max(1)) {
        let rows: Vec<String> = chunk
            .iter()
            .map(|row| {
                let values: Vec<String> = row.iter().map(|v| dialect.literal(v)).collect();
                format!("({})", values.join(", "))
            })
            .collect();
        text.push_str(&format!(
            "INSERT INTO {target} ({}) VALUES\n  {};\n",
            columns.join(", "),
            rows.join(",\n  ")
        ));
    }
    text
}

/// Export format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    Csv,
    Sql,
}

impl Format {
    /// File name extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Sql => "sql",
        }
    }
}

/// Everything the user chooses for an export.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExportOptions {
    pub format: Format,
    pub csv: CsvOptions,
    pub rows_per_insert: usize,
    /// Name the database in `INSERT` statements.
    pub with_database: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: Format::Csv,
            csv: CsvOptions::default(),
            rows_per_insert: 100,
            with_database: true,
        }
    }
}

/// `result` in the chosen format. `database` and `table` name the target
/// of `INSERT` statements.
pub fn render(
    result: &ResultSet,
    options: &ExportOptions,
    dialect: &dyn Dialect,
    database: Option<&str>,
    table: &str,
) -> String {
    match options.format {
        Format::Csv => csv(result, &options.csv),
        Format::Sql => {
            let database = database.filter(|_| options.with_database);
            inserts(
                dialect,
                database,
                table.trim(),
                result,
                options.rows_per_insert,
            )
        }
    }
}

/// A file name from a table name: letters, digits, `-`, `_` and `.`.
pub fn file_name(table: &str, format: Format) -> String {
    let base: String = table
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base = if base.is_empty() {
        "export".into()
    } else {
        base
    };
    format!("{base}.{}", format.extension())
}

/// Writes an export to `path`.
pub fn write_file(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    std::fs::write(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Column;

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name("orders", Format::Csv), "orders.csv");
        assert_eq!(file_name("a/b:c", Format::Sql), "a_b_c.sql");
        assert_eq!(file_name("zażółć", Format::Csv), "zażółć.csv");
        assert_eq!(file_name("", Format::Csv), "export.csv");
    }

    #[test]
    fn rendering_follows_the_options() {
        let result = ResultSet {
            columns: vec![Column {
                name: "id".into(),
                type_name: "INT".into(),
            }],
            rows: vec![vec![Value::Int(1)], vec![Value::Null]],
        };
        let render = |options: &ExportOptions| render(&result, options, &Plain, Some("db"), "t ");
        let mut options = ExportOptions::default();
        assert_eq!(render(&options), "id\r\n1\r\n\r\n");
        options.format = Format::Sql;
        assert_eq!(
            render(&options),
            "INSERT INTO `db`.`t` (`id`) VALUES\n  (1),\n  (NULL);\n"
        );
        options.with_database = false;
        options.rows_per_insert = 1;
        assert_eq!(
            render(&options),
            "INSERT INTO `t` (`id`) VALUES\n  (1);\nINSERT INTO `t` (`id`) VALUES\n  (NULL);\n"
        );
    }

    #[test]
    fn files_are_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.csv");
        write_file(&path, "a,b\r\n").unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "a,b\r\n");
    }

    #[test]
    fn export_options_from_json() {
        let options: ExportOptions =
            serde_json::from_str(r#"{"format":"sql","rowsPerInsert":5}"#).unwrap();
        assert_eq!(options.format, Format::Sql);
        assert_eq!(options.rows_per_insert, 5);
        assert!(options.with_database);
    }

    fn result() -> ResultSet {
        ResultSet {
            columns: vec![
                Column {
                    name: "id".into(),
                    type_name: "INT".into(),
                },
                Column {
                    name: "note, text".into(),
                    type_name: "TEXT".into(),
                },
            ],
            rows: vec![
                vec![Value::Int(1), Value::Text("Zoë said \"hi\"".into())],
                vec![Value::Int(2), Value::Null],
                vec![Value::Int(3), Value::Text("two\nlines;x".into())],
            ],
        }
    }

    #[test]
    fn csv_quotes_what_needs_it() {
        assert_eq!(
            csv(&result(), &CsvOptions::default()),
            "id,\"note, text\"\r\n1,\"Zoë said \"\"hi\"\"\"\r\n2,\r\n3,\"two\nlines;x\"\r\n"
        );
    }

    #[test]
    fn csv_options() {
        let options = CsvOptions {
            delimiter: ';',
            header: false,
            null: "NULL".into(),
            bom: true,
        };
        assert_eq!(
            csv(&result(), &options),
            "\u{FEFF}1;\"Zoë said \"\"hi\"\"\"\r\n2;NULL\r\n3;\"two\nlines;x\"\r\n"
        );
    }

    struct Plain;

    impl Dialect for Plain {
        fn quote_identifier(&self, name: &str) -> String {
            format!("`{name}`")
        }

        fn literal(&self, value: &Value) -> String {
            match value {
                Value::Null => "NULL".into(),
                Value::Text(s) => format!("'{s}'"),
                other => other.to_text(),
            }
        }
    }

    #[test]
    fn inserts_in_batches() {
        let text = inserts(&Plain, Some("db"), "t", &result(), 2);
        assert_eq!(
            text,
            "INSERT INTO `db`.`t` (`id`, `note, text`) VALUES\n  (1, 'Zoë said \"hi\"'),\n  (2, NULL);\n\
             INSERT INTO `db`.`t` (`id`, `note, text`) VALUES\n  (3, 'two\nlines;x');\n"
        );
        let single = inserts(&Plain, None, "t", &result(), 0);
        assert_eq!(single.matches("INSERT INTO `t`").count(), 3);
        let empty = ResultSet {
            columns: result().columns,
            rows: vec![],
        };
        assert_eq!(inserts(&Plain, None, "t", &empty, 100), "");
    }

    #[test]
    fn csv_options_from_json() {
        let options: CsvOptions = serde_json::from_str(r#"{"delimiter":";","bom":true}"#).unwrap();
        assert_eq!(
            options,
            CsvOptions {
                delimiter: ';',
                bom: true,
                ..CsvOptions::default()
            }
        );
    }
}
