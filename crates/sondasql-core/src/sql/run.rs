//! Running a script from the editor: which statements a run takes, where
//! an error is, and edits of the script.

use serde::{Deserialize, Serialize};

use super::split::{self, Statement};

/// What a run takes from the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunMode {
    /// Every statement (F9).
    All,
    /// The selected text, split into statements (Ctrl+F9); without a
    /// selection the statement at the cursor.
    Selection,
    /// The statement at the cursor (Ctrl+Enter).
    Current,
}

/// A statement to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunStatement {
    pub text: String,
    /// Line of its first character in the editor, counted from 0.
    pub line: usize,
}

/// The statements `mode` runs; `start..end` is the selection (or the
/// cursor) as byte offsets.
pub fn statements(script: &str, mode: RunMode, start: usize, end: usize) -> Vec<RunStatement> {
    let (start, end) = (start.min(script.len()), end.min(script.len()));
    let (start, end) = (start.min(end), start.max(end));
    let to_run = |statement: &Statement, line_offset: usize| RunStatement {
        text: statement.text.clone(),
        line: statement.line + line_offset,
    };
    match mode {
        RunMode::All => split::split(script).iter().map(|s| to_run(s, 0)).collect(),
        RunMode::Selection
            if start < end && script.is_char_boundary(start) && script.is_char_boundary(end) =>
        {
            let offset = script[..start].matches('\n').count();
            split::split(&script[start..end])
                .iter()
                .map(|s| to_run(s, offset))
                .collect()
        }
        RunMode::Selection | RunMode::Current => {
            let statements = split::split(script);
            split::statement_at(&statements, end)
                .map(|s| to_run(s, 0))
                .into_iter()
                .collect()
        }
    }
}

/// The editor line (from 0) of an error the server reported for a
/// statement starting at `statement_line`.
pub fn error_line(statement_line: usize, message: &str) -> usize {
    statement_line + split::error_line(message).map_or(0, |line| line - 1)
}

/// True if `sql` can change the names of tables and columns, so the names
/// for completion have to be read again.
pub fn changes_names(sql: &str) -> bool {
    let first = sql
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    matches!(first.as_str(), "CREATE" | "ALTER" | "DROP" | "RENAME")
}

/// `text` with `sql` added as a statement at its end.
pub fn append_statement(text: &str, sql: &str) -> String {
    let mut text = text.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let sql = sql.trim_end();
    text.push_str(sql);
    if !sql.ends_with(';') {
        text.push(';');
    }
    text.push('\n');
    text
}

/// The byte offset of a position counted in UTF-16 code units, as web
/// editors count; past the end gives the length.
pub fn byte_offset(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (index, c) in text.char_indices() {
        if units >= utf16 {
            return index;
        }
        units += c.len_utf16();
    }
    text.len()
}

/// The position in UTF-16 code units of a byte offset.
pub fn utf16_offset(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].encode_utf16().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(statements: &[RunStatement]) -> Vec<(&str, usize)> {
        statements
            .iter()
            .map(|s| (s.text.as_str(), s.line))
            .collect()
    }

    #[test]
    fn modes() {
        let script = "SELECT 1;\nSELECT 2;\n\nSELECT 3;";
        assert_eq!(
            texts(&statements(script, RunMode::All, 0, 0)),
            [("SELECT 1", 0), ("SELECT 2", 1), ("SELECT 3", 3)]
        );
        // The cursor in the second statement.
        assert_eq!(
            texts(&statements(script, RunMode::Current, 12, 12)),
            [("SELECT 2", 1)]
        );
        // A selection of the last two lines keeps their editor lines.
        let from = script.find("SELECT 2").unwrap();
        assert_eq!(
            texts(&statements(script, RunMode::Selection, from, script.len())),
            [("SELECT 2", 1), ("SELECT 3", 3)]
        );
        // Without a selection, Ctrl+F9 runs the statement at the cursor.
        assert_eq!(
            texts(&statements(script, RunMode::Selection, 3, 3)),
            [("SELECT 1", 0)]
        );
        assert!(statements("", RunMode::All, 0, 0).is_empty());
    }

    #[test]
    fn error_lines() {
        let message = "You have an error in your SQL syntax near 'x' at line 2";
        assert_eq!(error_line(4, message), 5);
        assert_eq!(error_line(4, "Table 'a' doesn't exist"), 4);
    }

    #[test]
    fn statements_that_change_names() {
        assert!(changes_names("  create table t (id int)"));
        assert!(changes_names("DROP VIEW v"));
        assert!(!changes_names("SELECT * FROM t"));
        assert!(!changes_names(""));
    }

    #[test]
    fn appending() {
        let text = append_statement("SELECT 1", "SELECT 2  ");
        let text = append_statement(&text, "SELECT 3;");
        assert_eq!(text, "SELECT 1\nSELECT 2;\nSELECT 3;\n");
        assert_eq!(append_statement("", "SELECT 4"), "SELECT 4;\n");
    }

    #[test]
    fn utf16_positions() {
        let text = "Zoë 😀 x";
        // 'ë' is one UTF-16 unit and two bytes; the emoji two units, four bytes.
        assert_eq!(byte_offset(text, 3), 4);
        assert_eq!(byte_offset(text, 6), 9);
        assert_eq!(byte_offset(text, 99), text.len());
        assert_eq!(utf16_offset(text, 9), 6);
        assert_eq!(utf16_offset(text, text.len()), 8);
    }
}
