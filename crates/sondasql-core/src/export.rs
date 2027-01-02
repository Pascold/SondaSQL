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
    /// Writes `'` before texts that a spreadsheet would run as a formula
    /// (see [`is_formula`]). They no longer come back as they were.
    pub guard_formulas: bool,
}

impl Default for CsvOptions {
    fn default() -> Self {
        Self {
            delimiter: ',',
            header: true,
            null: String::new(),
            bom: false,
            guard_formulas: false,
        }
    }
}

/// Whether Excel and other spreadsheets may take `text` for a formula when
/// they open a CSV file. Quotes around the field do not stop them; a plain
/// number such as `-5` is no formula.
fn is_formula(text: &str) -> bool {
    let number = || {
        text.parse::<f64>().is_ok_and(f64::is_finite) && text.contains(|c: char| c.is_ascii_digit())
    };
    text.starts_with(['=', '+', '-', '@', '\t', '\r', '\n', '＝', '＋', '－', '＠']) && !number()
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
    let text_field = |value: &str| -> String {
        if options.guard_formulas && is_formula(value) {
            field(&format!("'{value}"))
        } else {
            field(value)
        }
    };
    let delimiter = options.delimiter.to_string();
    if options.header {
        let names: Vec<String> = result.columns.iter().map(|c| text_field(&c.name)).collect();
        text.push_str(&names.join(&delimiter));
        text.push_str("\r\n");
    }
    for row in &result.rows {
        let fields: Vec<String> = row
            .iter()
            .map(|value| match value {
                Value::Null => options.null.clone(),
                Value::Text(value) => text_field(value),
                other => field(&other.to_text()),
            })
            .collect();
        let line = fields.join(&delimiter);
        // A blank line would be no row.
        text.push_str(if line.is_empty() { "\"\"" } else { &line });
        text.push_str("\r\n");
    }
    text
}

/// An `INSERT` ends at this size, even with fewer rows. Servers refuse
/// longer statements than `max_allowed_packet`: 4 MB in MySQL 5.7, 16 MB in
/// MariaDB.
const INSERT_BYTES: usize = 1024 * 1024;

/// `result` as `INSERT` statements into `table` (qualified with `database`
/// when given), `rows_per_statement` rows each (at least one), or fewer of
/// long ones.
pub fn inserts(
    dialect: &dyn Dialect,
    database: Option<&str>,
    table: &str,
    result: &ResultSet,
    rows_per_statement: usize,
) -> String {
    let target = match database {
        Some(database) => dialect.qualify(database, table),
        None => dialect.quote_identifier(table),
    };
    let columns: Vec<String> = result
        .columns
        .iter()
        .map(|c| dialect.quote_identifier(&c.name))
        .collect();
    let start = format!(
        "INSERT INTO {target} ({}){} VALUES\n  ",
        columns.join(", "),
        dialect.insert_overriding()
    );
    let mut text = String::new();
    // Rows of the open statement, and where it began.
    let (mut rows, mut began) = (0, 0);
    for row in &result.rows {
        let values: Vec<String> = row.iter().map(|v| dialect.literal(v)).collect();
        let values = format!("({})", values.join(", "));
        let full =
            rows >= rows_per_statement.max(1) || text.len() - began + values.len() > INSERT_BYTES;
        if rows > 0 && !full {
            text.push_str(",\n  ");
        } else {
            if rows > 0 {
                text.push_str(";\n");
            }
            (rows, began) = (0, text.len());
            text.push_str(&start);
        }
        text.push_str(&values);
        rows += 1;
    }
    if rows > 0 {
        text.push_str(";\n");
    }
    text
}

/// The distinct values of `values` as an SQL list, `(1, 2, 'a')`, for
/// `IN (…)`; NULL is left out, since `IN` never matches it.
pub fn in_list<'a>(dialect: &dyn Dialect, values: impl IntoIterator<Item = &'a Value>) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut literals: Vec<String> = Vec::new();
    for value in values {
        if value.is_null() {
            continue;
        }
        let literal = dialect.literal(value);
        if seen.insert(literal.clone()) {
            literals.push(literal);
        }
    }
    format!("({})", literals.join(", "))
}

/// `result` as a JSON array with one object per row, one row per line.
/// Numbers stay numbers, bytes are `0x…` hex, NULL is `null`; a column
/// name that comes twice gets `_2`, `_3`, … so every key is kept.
pub fn json(result: &ResultSet) -> String {
    let mut keys: Vec<String> = Vec::with_capacity(result.columns.len());
    for column in &result.columns {
        let mut key = column.name.clone();
        let mut n = 2;
        while keys.contains(&key) {
            key = format!("{}_{n}", column.name);
            n += 1;
        }
        keys.push(key);
    }
    let keys: Vec<String> = keys.iter().map(|k| json_string(k)).collect();
    let mut text = String::from("[");
    for (k, row) in result.rows.iter().enumerate() {
        text.push_str(if k == 0 { "\n  {" } else { ",\n  {" });
        let fields: Vec<String> = row
            .iter()
            .zip(&keys)
            .map(|(value, key)| format!("{key}: {}", json_value(value)))
            .collect();
        text.push_str(&fields.join(", "));
        text.push('}');
    }
    text.push_str(if result.rows.is_empty() {
        "]\n"
    } else {
        "\n]\n"
    });
    text
}

fn json_string(text: &str) -> String {
    serde_json::Value::String(text.to_owned()).to_string()
}

fn json_value(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Int(v) => v.to_string(),
        Value::UInt(v) => v.to_string(),
        Value::Float(v) if v.is_finite() => v.to_string(),
        Value::Float(_) => "null".into(),
        // A decimal keeps all its digits as a JSON number.
        Value::Decimal(s) if is_json_number(s) => s.clone(),
        other => json_string(&other.to_text()),
    }
}

/// A number as JSON writes it: no leading zeros, digits after a dot.
fn is_json_number(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    !whole.is_empty()
        && whole.chars().all(|c| c.is_ascii_digit())
        && (whole == "0" || !whole.starts_with('0'))
        && !fraction.is_empty()
        && fraction.chars().all(|c| c.is_ascii_digit())
}

/// `result` as a Markdown table. `|` and `\` are escaped, line breaks
/// become `<br>` and NULL is written as `NULL`.
pub fn markdown(result: &ResultSet) -> String {
    let cell = |text: &str| -> String {
        let text = text
            .replace('\\', "\\\\")
            .replace('|', "\\|")
            .replace("\r\n", "<br>")
            .replace(['\n', '\r'], "<br>");
        if text.is_empty() {
            " ".into()
        } else {
            text
        }
    };
    let line = |cells: Vec<String>| format!("| {} |\n", cells.join(" | "));
    let mut text = line(result.columns.iter().map(|c| cell(&c.name)).collect());
    text.push_str(&line(
        result.columns.iter().map(|_| "---".to_owned()).collect(),
    ));
    for row in &result.rows {
        text.push_str(&line(row.iter().map(|v| cell(&v.to_text())).collect()));
    }
    text
}

/// Export format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    Csv,
    Sql,
    Json,
    Markdown,
    /// An Excel workbook: a file only, never text.
    Xlsx,
}

impl Format {
    /// File name extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Sql => "sql",
            Format::Json => "json",
            Format::Markdown => "md",
            Format::Xlsx => "xlsx",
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

/// `result` as the text of the chosen format, empty for a workbook.
/// `database` and `table` name the target of `INSERT` statements.
pub fn render(
    result: &ResultSet,
    options: &ExportOptions,
    dialect: &dyn Dialect,
    database: Option<&str>,
    table: &str,
) -> String {
    match options.format {
        Format::Csv => csv(result, &options.csv),
        Format::Json => json(result),
        Format::Markdown => markdown(result),
        Format::Xlsx => String::new(),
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

/// `result` as a file of the chosen format, and how many texts were cut
/// because a cell of Excel cannot hold them. See [`render`].
pub fn render_file(
    result: &ResultSet,
    options: &ExportOptions,
    dialect: &dyn Dialect,
    database: Option<&str>,
    table: &str,
) -> std::io::Result<(Vec<u8>, u64)> {
    match options.format {
        Format::Xlsx => crate::xlsx::workbook(result, table),
        _ => Ok((
            render(result, options, dialect, database, table).into_bytes(),
            0,
        )),
    }
}

/// A file name from a table name: letters, digits, `-`, `_` and `.`.
pub fn file_name(table: &str, format: Format) -> String {
    safe_file_name(table, format.extension())
}

/// `name` with the extension `extension`, made safe as a file name: letters,
/// digits, `-`, `_` and `.`; `export` when nothing is left.
pub fn safe_file_name(name: &str, extension: &str) -> String {
    let base: String = name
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
    format!("{base}.{extension}")
}

/// Writes an export to `path`; a file there stays if that fails.
pub fn write_file(path: &std::path::Path, bytes: &[u8]) -> Result<(), crate::config::ConfigError> {
    crate::config::write_atomic(path, bytes)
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
                source: None,
                read_only: false,
            }],
            rows: vec![vec![Value::Int(1)], vec![Value::Null]],
        };
        let render = |options: &ExportOptions| render(&result, options, &Plain, Some("db"), "t ");
        let mut options = ExportOptions::default();
        // Not a blank line, which is no row to whoever reads the file.
        assert_eq!(render(&options), "id\r\n1\r\n\"\"\r\n");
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
        write_file(&path, b"a,b\r\n").unwrap();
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
                    source: None,
                    read_only: false,
                },
                Column {
                    name: "note, text".into(),
                    type_name: "TEXT".into(),
                    source: None,
                    read_only: false,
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
            ..CsvOptions::default()
        };
        assert_eq!(
            csv(&result(), &options),
            "\u{FEFF}1;\"Zoë said \"\"hi\"\"\"\r\n2;NULL\r\n3;\"two\nlines;x\"\r\n"
        );
    }

    #[test]
    fn formulas_become_text_when_asked() {
        let texts = |texts: &[&str]| ResultSet {
            columns: vec![Column {
                name: "=name".into(),
                type_name: "TEXT".into(),
                source: None,
                read_only: false,
            }],
            rows: texts
                .iter()
                .map(|t| vec![Value::Text(t.to_string())])
                .collect(),
        };
        let guard = CsvOptions {
            guard_formulas: true,
            ..CsvOptions::default()
        };
        let lines = |values: &[&str], options| -> Vec<String> {
            let text = csv(&texts(values), options);
            text.split("\r\n").map(str::to_owned).collect()
        };
        assert_eq!(
            lines(
                &[
                    "=1+1",
                    "=A1,\"x\"",
                    "@SUM(A1)",
                    "+1+1",
                    "-1+1",
                    "\t=1",
                    "-inf"
                ],
                &guard
            ),
            [
                "'=name",
                "'=1+1",
                "\"'=A1,\"\"x\"\"\"",
                "'@SUM(A1)",
                "'+1+1",
                "'-1+1",
                "'\t=1",
                "'-inf",
                ""
            ]
        );
        // Numbers and other texts stay, and so does all without the option.
        assert_eq!(
            lines(&["-5", "+4.5e3", "a=1", "'=1", " =1"], &guard),
            ["'=name", "-5", "+4.5e3", "a=1", "'=1", " =1", ""]
        );
        assert_eq!(
            lines(&["=1+1"], &CsvOptions::default()),
            ["=name", "=1+1", ""]
        );
        let mut others = texts(&[]);
        others.rows = vec![
            vec![Value::Int(-5)],
            vec![Value::Decimal("-0.50".into())],
            vec![Value::Time("-01:00:00".into())],
            vec![Value::Null],
        ];
        assert_eq!(
            csv(&others, &guard),
            "'=name\r\n-5\r\n-0.50\r\n-01:00:00\r\n\"\"\r\n"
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
        // Long rows make a statement end early; one alone may be longer.
        let mut long = result();
        long.rows = [400_000, 400_000, 400_000, 2_000_000, 1]
            .map(|n| vec![Value::Text("x".repeat(n))])
            .to_vec();
        long.columns.truncate(1);
        let text = inserts(&Plain, None, "t", &long, 100);
        let rows: Vec<usize> = text
            .split("INSERT INTO")
            .skip(1)
            .map(|s| s.matches("('").count())
            .collect();
        assert_eq!(rows, [2, 1, 1, 1]);
    }

    #[test]
    fn json_keeps_types_and_every_column() {
        let mut result = result();
        result.columns.push(Column {
            name: "id".into(),
            type_name: "DECIMAL".into(),
            source: None,
            read_only: false,
        });
        result.rows[0].push(Value::Decimal("-0.50".into()));
        result.rows[1].push(Value::Bytes(vec![0, 255]));
        result.rows[2].push(Value::Decimal("007".into()));
        let text = json(&result);
        assert_eq!(
            text,
            r#"[
  {"id": 1, "note, text": "Zoë said \"hi\"", "id_2": -0.50},
  {"id": 2, "note, text": null, "id_2": "0x00FF"},
  {"id": 3, "note, text": "two\nlines;x", "id_2": "007"}
]
"#
        );
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed[0]["id_2"], serde_json::json!(-0.5));
        let empty = ResultSet {
            columns: result.columns,
            rows: vec![],
        };
        assert_eq!(json(&empty), "[]\n");
    }

    #[test]
    fn markdown_tables() {
        let mut result = result();
        result.rows[1][1] = Value::Text(r"a|b \ c".into());
        assert_eq!(
            markdown(&result),
            r#"| id | note, text |
| --- | --- |
| 1 | Zoë said "hi" |
| 2 | a\|b \\ c |
| 3 | two<br>lines;x |
"#
        );
        assert_eq!(file_name("t", Format::Markdown), "t.md");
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
