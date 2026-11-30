//! Text for the clipboard: single values and tab-separated rows that paste
//! into spreadsheets.

use sondasql_core::Value;

/// One value as text. `NULL` is copied as the word, so a single copied
/// cell never looks empty.
pub fn cell(value: &Value) -> String {
    value.to_text()
}

/// Rows as tab-separated values, optionally with a header line. `NULL`
/// becomes an empty field; fields with tabs, line breaks or quotes are
/// quoted the way spreadsheets expect.
pub fn rows<'a>(header: Option<&[String]>, rows: impl IntoIterator<Item = &'a [Value]>) -> String {
    let mut text = String::new();
    if let Some(header) = header {
        push_line(&mut text, header.iter().map(|name| field(name)));
    }
    for row in rows {
        push_line(
            &mut text,
            row.iter().map(|value| match value {
                Value::Null => String::new(),
                other => field(&other.to_text()),
            }),
        );
    }
    text
}

fn push_line(text: &mut String, fields: impl Iterator<Item = String>) {
    let line: Vec<String> = fields.collect();
    text.push_str(&line.join("\t"));
    text.push('\n');
}

fn field(text: &str) -> String {
    if text.contains(['\t', '\n', '\r', '"']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_cells() {
        assert_eq!(cell(&Value::Null), "NULL");
        assert_eq!(cell(&Value::Text("a\tb".into())), "a\tb");
        assert_eq!(cell(&Value::Bytes(vec![1])), "0x01");
    }

    #[test]
    fn tab_separated_rows() {
        let header = vec!["id".to_owned(), "name".to_owned()];
        let rows = [
            vec![Value::Int(1), Value::Text("Zoë".into())],
            vec![Value::Int(2), Value::Null],
            vec![Value::Int(3), Value::Text("say \"hi\"\tnow\nplease".into())],
        ];
        let text = super::rows(Some(&header), rows.iter().map(Vec::as_slice));
        assert_eq!(
            text,
            "id\tname\n1\tZoë\n2\t\n3\t\"say \"\"hi\"\"\tnow\nplease\"\n"
        );
        assert_eq!(
            super::rows(None, rows[..1].iter().map(Vec::as_slice)),
            "1\tZoë\n"
        );
    }
}
