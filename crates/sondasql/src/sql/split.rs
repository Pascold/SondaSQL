//! Splits a script into statements, the way the `mysql` client does: at
//! the delimiter (`;` unless a `DELIMITER` line changes it), but not inside
//! strings, quoted names or comments.

use super::tokens::{tokenize, TokenKind};

/// One statement of a script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    /// The statement without the delimiter and surrounding whitespace.
    pub text: String,
    /// Byte range in the script, from the first character to the end of the
    /// delimiter (or the end of the script).
    pub start: usize,
    pub end: usize,
    /// Line of the first character, counted from 0.
    pub line: usize,
}

pub fn split(script: &str) -> Vec<Statement> {
    let tokens = tokenize(script);
    let mut statements = Vec::new();
    let mut delimiter = ";".to_owned();
    // Start of the current statement and whether it has more than
    // whitespace and comments.
    let mut start: Option<usize> = None;
    let mut significant = false;
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        let text = &script[token.start..token.end];
        match token.kind {
            TokenKind::Whitespace => {}
            // Comments before a statement are not part of it, so its line
            // is the line of its first word. `/*! … */` is code for MySQL
            // (dump files use it), so it counts as a statement.
            TokenKind::Comment if !text.starts_with("/*!") => {}
            TokenKind::Comment | TokenKind::String | TokenKind::QuotedIdentifier => {
                start.get_or_insert(token.start);
                significant = true;
            }
            _ if !significant && text.eq_ignore_ascii_case("DELIMITER") => {
                // `DELIMITER $$` is a client command: it ends at the line end.
                let line_end = script[token.end..]
                    .find('\n')
                    .map_or(script.len(), |n| token.end + n);
                let new = script[token.end..line_end].trim();
                if !new.is_empty() {
                    delimiter = new.to_owned();
                }
                start = None;
                while i + 1 < tokens.len() && tokens[i + 1].start < line_end {
                    i += 1;
                }
            }
            _ => match delimiter_in(script, token.start, token.end, &delimiter) {
                // The delimiter can start inside a word (`END$$`) and reach
                // into the next tokens (`//` is two of them).
                Some(at) => {
                    if at > token.start {
                        start.get_or_insert(token.start);
                        significant = true;
                    }
                    let end = at + delimiter.len();
                    if let Some(begin) = start.take() {
                        if significant {
                            statements.push(statement(script, begin, at, end));
                        }
                    }
                    significant = false;
                    while i + 1 < tokens.len() && tokens[i + 1].start < end {
                        i += 1;
                    }
                    // Text of the same token after the delimiter starts the
                    // next statement.
                    if end < token.end {
                        start = Some(end);
                        significant = true;
                    }
                }
                None => {
                    start.get_or_insert(token.start);
                    significant = true;
                }
            },
        }
        i += 1;
    }
    if let Some(begin) = start {
        if significant {
            statements.push(statement(script, begin, script.len(), script.len()));
        }
    }
    statements
}

/// Where `delimiter` starts within the token `start..end`, if it does. The
/// delimiter itself may reach past the token.
fn delimiter_in(script: &str, start: usize, end: usize, delimiter: &str) -> Option<usize> {
    let mut window_end = (end + delimiter.len().saturating_sub(1)).min(script.len());
    while !script.is_char_boundary(window_end) {
        window_end += 1;
    }
    script[start..window_end]
        .find(delimiter)
        .map(|k| start + k)
        .filter(|at| *at < end)
}

fn statement(script: &str, start: usize, text_end: usize, end: usize) -> Statement {
    Statement {
        text: script[start..text_end].trim_end().to_owned(),
        start,
        end,
        line: script[..start].matches('\n').count(),
    }
}

/// The statement the cursor (a byte offset) is in: the one whose range
/// contains it, or else the last one before it.
pub fn statement_at(statements: &[Statement], offset: usize) -> Option<&Statement> {
    statements
        .iter()
        .find(|s| s.start <= offset && offset <= s.end)
        .or_else(|| statements.iter().rev().find(|s| s.end <= offset))
        .or_else(|| statements.first())
}

/// The line of a server error inside a statement: MySQL and MariaDB end
/// syntax errors with "at line N" (counted from 1).
pub fn error_line(message: &str) -> Option<usize> {
    let rest = &message[message.rfind("at line ")? + "at line ".len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<usize>().ok().filter(|line| *line > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(script: &str) -> Vec<String> {
        split(script).into_iter().map(|s| s.text).collect()
    }

    #[test]
    fn simple_statements() {
        assert_eq!(
            texts("SELECT 1; SELECT 2;\n\nSELECT 3"),
            ["SELECT 1", "SELECT 2", "SELECT 3"]
        );
        assert_eq!(texts(";;  ;"), Vec::<String>::new());
        assert_eq!(texts(""), Vec::<String>::new());
    }

    #[test]
    fn delimiters_inside_strings_names_and_comments_do_not_split() {
        assert_eq!(
            texts("SELECT 'a;b', `c;d` -- e;f\n; /* g;h */ SELECT \"i;\\\";j\";"),
            ["SELECT 'a;b', `c;d` -- e;f", "SELECT \"i;\\\";j\""]
        );
    }

    #[test]
    fn comment_only_parts_are_skipped() {
        assert_eq!(texts("-- just a note\n;\nSELECT 1;"), ["SELECT 1"]);
    }

    #[test]
    fn a_comment_after_the_delimiter_does_not_move_the_next_line() {
        let statements = split("SELECT 1; -- note\nSELECT 2;");
        assert_eq!(statements[1].text, "SELECT 2");
        assert_eq!(statements[1].line, 1);
    }

    #[test]
    fn executable_comments_are_statements() {
        assert_eq!(
            texts("/*!40101 SET NAMES utf8mb4 */;\n/* plain */;\nSELECT /* inside */ 1;"),
            ["/*!40101 SET NAMES utf8mb4 */", "SELECT /* inside */ 1"]
        );
    }

    #[test]
    fn delimiter_command() {
        let script = "DELIMITER $$\nCREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\n  SELECT 2;\nEND$$\nDELIMITER ;\nCALL p();";
        assert_eq!(
            texts(script),
            [
                "CREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\n  SELECT 2;\nEND",
                "CALL p()"
            ]
        );
        assert_eq!(
            texts("delimiter //\nSELECT 1//\nSELECT 2 //"),
            ["SELECT 1", "SELECT 2"]
        );
    }

    #[test]
    fn positions_and_lines() {
        let script = "SELECT 1;\n\n  SELECT\n  2;";
        let statements = split(script);
        assert_eq!(statements[0].start, 0);
        assert_eq!(statements[0].end, 9);
        assert_eq!(statements[0].line, 0);
        assert_eq!(
            &script[statements[1].start..statements[1].start + 6],
            "SELECT"
        );
        assert_eq!(statements[1].line, 2);
        assert_eq!(statements[1].end, script.len());
    }

    #[test]
    fn statement_under_the_cursor() {
        let script = "SELECT 1;  SELECT 2;\n\n";
        let statements = split(script);
        assert_eq!(statement_at(&statements, 3).unwrap().text, "SELECT 1");
        assert_eq!(statement_at(&statements, 9).unwrap().text, "SELECT 1");
        assert_eq!(statement_at(&statements, 12).unwrap().text, "SELECT 2");
        assert_eq!(
            statement_at(&statements, script.len()).unwrap().text,
            "SELECT 2",
            "after the last statement"
        );
        assert!(statement_at(&[], 0).is_none());
    }

    #[test]
    fn error_lines() {
        assert_eq!(
            error_line("You have an error in your SQL syntax; ... near 'FRM dual' at line 2"),
            Some(2)
        );
        assert_eq!(error_line("Table 'x' doesn't exist"), None);
        assert_eq!(error_line("... at line 0"), None);
    }
}
