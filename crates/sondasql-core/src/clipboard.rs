//! Text for the clipboard: single values and tab-separated rows that paste
//! into spreadsheets.

use crate::Value;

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

/// Rows of pasted text, as spreadsheets copy them: tab-separated fields,
/// one row per line; a field in quotes may hold tabs, line breaks and
/// doubled quotes. The line break after the last row is not a row.
pub fn parse(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    // At the start of a field a quote opens a quoted one.
    let mut start = true;
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if start => {
                quoted = true;
                start = false;
            }
            '\t' => {
                row.push(std::mem::take(&mut field));
                start = true;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                start = true;
            }
            other => {
                field.push(other);
                start = false;
            }
        }
    }
    if !field.is_empty() || !row.is_empty() || (!start && quoted) {
        row.push(field);
        rows.push(row);
    }
    rows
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
    fn pasted_rows() {
        assert_eq!(parse(""), Vec::<Vec<String>>::new());
        assert_eq!(parse("7"), vec![vec!["7"]]);
        assert_eq!(
            parse("1\ta\r\n2\t\r\n"),
            vec![vec!["1", "a"], vec!["2", ""]]
        );
        assert_eq!(
            parse("\"say \"\"hi\"\"\tnow\nplease\"\tx\n"),
            vec![vec!["say \"hi\"\tnow\nplease", "x"]]
        );
        // A quote inside a field is only a quote.
        assert_eq!(parse("5\" screen\t2"), vec![vec!["5\" screen", "2"]]);
        // What the grid copies comes back the same.
        let rows = [
            vec![Value::Int(3), Value::Text("a\tb \"c\"\nd".into())],
            vec![Value::Int(4), Value::Text("e".into())],
        ];
        let copied = super::rows(None, rows.iter().map(Vec::as_slice));
        assert_eq!(
            parse(&copied),
            vec![vec!["3", "a\tb \"c\"\nd"], vec!["4", "e"]]
        );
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
