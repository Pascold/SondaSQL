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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Column;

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
