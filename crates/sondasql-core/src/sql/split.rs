//! Splits a script into statements, the way the `mysql` client does: at
//! the delimiter (`;` unless a `DELIMITER` line changes it), but not inside
//! strings, quoted names or comments. PostgreSQL bodies in `$$` and the
//! `BEGIN … END` of SQLite triggers stay whole too.

use super::tokens::{is_executable_comment, tokenize_with, TokenKind};
use super::SqlSyntax;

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

/// The statements of a MySQL script.
pub fn split(script: &str) -> Vec<Statement> {
    split_with(script, SqlSyntax::MySql)
}

/// The statements of a script in `syntax`.
pub fn split_with(script: &str, syntax: SqlSyntax) -> Vec<Statement> {
    if syntax == SqlSyntax::TSql {
        return super::tsql::batches(script);
    }
    let mut part = split_part(script, ";", syntax);
    if let Some(from) = part.copy {
        // No rows follow the statement: what comes after it is more of the
        // script.
        let line = script.as_bytes()[..from]
            .iter()
            .filter(|b| **b == b'\n')
            .count();
        part.statements
            .extend(
                split_with(&script[from..], syntax)
                    .into_iter()
                    .map(|s| Statement {
                        text: s.text,
                        start: from + s.start,
                        end: from + s.end,
                        line: line + s.line,
                    }),
            );
    }
    if let Some(begin) = part.tail {
        let line = part.tail_line;
        part.statements.push(Statement {
            text: script[begin..].trim_end().to_owned(),
            start: begin,
            end: script.len(),
            line,
        });
    }
    part.statements
}

/// The statements the cursor can be in: those of [`split_with`], and in a
/// batch of Transact-SQL those that semicolons end.
pub fn pieces(script: &str, syntax: SqlSyntax) -> Vec<Statement> {
    match syntax {
        SqlSyntax::TSql => super::tsql::pieces(script),
        _ => split_with(script, syntax),
    }
}

/// The statements of a piece of a script, as far as they end with the
/// delimiter.
struct Part {
    statements: Vec<Statement>,
    /// Start and line of a statement without its delimiter at the end.
    tail: Option<usize>,
    tail_line: usize,
    /// Where a comment between statements starts that has no end yet.
    comment: Option<usize>,
    /// The delimiter after the piece.
    delimiter: String,
    /// The piece ends in the rows of a `COPY … FROM STDIN`, from here on.
    copy: Option<usize>,
}

/// `COPY … FROM STDIN` of PostgreSQL: rows follow it in the script, up to
/// a line with `\.`, and are no statements.
pub fn reads_rows(sql: &str) -> bool {
    copies(sql, "FROM", "STDIN")
}

/// `COPY … TO STDOUT`: the server answers with a stream of data.
pub fn writes_rows(sql: &str) -> bool {
    copies(sql, "TO", "STDOUT")
}

fn copies(sql: &str, direction: &str, stream: &str) -> bool {
    let start = sql.trim_start();
    // Not a word of a long script that is no COPY.
    if !start.starts_with(['c', 'C', '-', '/']) {
        return false;
    }
    let mut words = tokenize_with(sql, SqlSyntax::Postgres)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|t| &sql[t.start..t.end]);
    if !words.next().is_some_and(|w| w.eq_ignore_ascii_case("COPY")) {
        return false;
    }
    let mut before = "";
    words.any(|word| {
        let found = before.eq_ignore_ascii_case(direction) && word.eq_ignore_ascii_case(stream);
        before = word;
        found
    })
}

/// Where the rows of a `COPY` end: after the line `\.`.
fn rows_end(text: &str) -> Option<usize> {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        at += line.len();
        if line.trim_end_matches(['\n', '\r']) == "\\." {
            return Some(at);
        }
    }
    None
}

/// The statements of a piece of a script, without the rows of its `COPY`
/// statements.
fn split_part(script: &str, delimiter: &str, syntax: SqlSyntax) -> Part {
    let mut part = split_tokens(script, delimiter, syntax);
    while let Some(from) = part.copy {
        let Some(length) = rows_end(&script[from..]) else {
            return part;
        };
        let at = from + length;
        let line = script.as_bytes()[..at]
            .iter()
            .filter(|b| **b == b'\n')
            .count();
        let rest = split_tokens(&script[at..], &part.delimiter, syntax);
        part.statements
            .extend(rest.statements.into_iter().map(|s| Statement {
                text: s.text,
                start: at + s.start,
                end: at + s.end,
                line: line + s.line,
            }));
        part.tail = rest.tail.map(|tail| at + tail);
        part.tail_line = line + rest.tail_line;
        part.comment = rest.comment.map(|comment| at + comment);
        part.delimiter = rest.delimiter;
        part.copy = rest.copy.map(|copy| at + copy);
    }
    part
}

/// Words a statement starts with, to know a SQLite trigger, whose body
/// has semicolons inside `BEGIN … END`, and a PostgreSQL function with a
/// `BEGIN ATOMIC … END` body.
#[derive(Default)]
struct Block {
    words: Vec<String>,
    /// The last word was `BEGIN`.
    begin: bool,
    depth: usize,
}

impl Block {
    fn word(&mut self, word: &str) {
        let word = word.to_ascii_uppercase();
        if self.words.len() < 4 {
            self.words.push(word.clone());
        }
        if self.is_function() {
            match word.as_str() {
                "ATOMIC" if self.begin && self.depth == 0 => self.depth = 1,
                "CASE" if self.depth > 0 => self.depth += 1,
                "END" => self.depth = self.depth.saturating_sub(1),
                _ => {}
            }
            self.begin = word == "BEGIN";
        } else if self.is_trigger() {
            match word.as_str() {
                "BEGIN" | "CASE" => self.depth += 1,
                "END" => self.depth = self.depth.saturating_sub(1),
                _ => {}
            }
        }
    }

    fn is_function(&self) -> bool {
        self.words.first().is_some_and(|w| w == "CREATE")
            && self.words[1..]
                .iter()
                .any(|w| w == "FUNCTION" || w == "PROCEDURE")
    }

    fn is_trigger(&self) -> bool {
        let w = &self.words;
        w.first().is_some_and(|w| w == "CREATE")
            && (w.get(1).is_some_and(|w| w == "TRIGGER")
                || (w.get(1).is_some_and(|w| w == "TEMP" || w == "TEMPORARY")
                    && w.get(2).is_some_and(|w| w == "TRIGGER")))
    }

    /// Inside a block a delimiter does not end the statement.
    fn open(&self) -> bool {
        self.depth > 0
    }
}

/// Stops after a `COPY … FROM STDIN`.
fn split_tokens(script: &str, delimiter: &str, syntax: SqlSyntax) -> Part {
    let tokens = tokenize_with(script, syntax);
    let mut block = Block::default();
    let mut statements = Vec::new();
    let mut delimiter = delimiter.to_owned();
    let mut lines = LineCounter::default();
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
            TokenKind::Comment if !is_executable_comment(text) => {}
            TokenKind::Comment | TokenKind::String | TokenKind::QuotedIdentifier => {
                start.get_or_insert(token.start);
                significant = true;
            }
            TokenKind::Keyword | TokenKind::Identifier
                if syntax != SqlSyntax::MySql && (block.open() || !text.contains(';')) =>
            {
                block.word(text);
                start.get_or_insert(token.start);
                significant = true;
            }
            TokenKind::Operator if block.open() => {
                start.get_or_insert(token.start);
                significant = true;
            }
            _ if syntax == SqlSyntax::MySql
                && !significant
                && text.eq_ignore_ascii_case("DELIMITER") =>
            {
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
            // A dump of `pg_dump` keeps `psql` from running commands with
            // these lines.
            _ if syntax == SqlSyntax::Postgres
                && !significant
                && ["\\restrict ", "\\unrestrict "]
                    .iter()
                    .any(|w| script[token.start..].starts_with(w)) =>
            {
                let line_end = script[token.end..]
                    .find('\n')
                    .map_or(script.len(), |n| token.end + n);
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
                            statements.push(Statement {
                                text: script[begin..at].trim_end().to_owned(),
                                start: begin,
                                end,
                                line: lines.line_at(script, begin),
                            });
                        }
                    }
                    if syntax == SqlSyntax::Postgres
                        && statements
                            .last()
                            .is_some_and(|s| s.end == end && reads_rows(&s.text))
                    {
                        return Part {
                            statements,
                            tail: None,
                            tail_line: 0,
                            comment: None,
                            delimiter,
                            copy: Some(end),
                        };
                    }
                    significant = false;
                    block = Block::default();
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
    let tail = start.filter(|_| significant);
    let tail_line = tail.map_or(0, |begin| lines.line_at(script, begin));
    let comment = tokens
        .last()
        .filter(|t| t.kind == TokenKind::Comment && script[t.start..].starts_with("/*"))
        .map(|t| t.start);
    Part {
        statements,
        tail,
        tail_line,
        comment,
        delimiter,
        copy: None,
    }
}

/// Lines of increasing offsets, without counting from the start each time.
#[derive(Default)]
struct LineCounter {
    offset: usize,
    line: usize,
}

impl LineCounter {
    fn line_at(&mut self, script: &str, offset: usize) -> usize {
        self.line += script.as_bytes()[self.offset..offset]
            .iter()
            .filter(|b| **b == b'\n')
            .count();
        self.offset = offset;
        self.line
    }
}

/// Splits a script that arrives in pieces, such as a large file read in
/// chunks: [`Splitter::push`] gives the statements that are complete so
/// far, [`Splitter::finish`] the rest. Lines count from the start of the
/// whole script; `start` and `end` are not kept.
#[derive(Debug)]
pub struct Splitter {
    buffer: String,
    delimiter: String,
    /// Line of the start of `buffer`.
    line: usize,
    syntax: SqlSyntax,
    /// The rows of a `COPY` go on.
    rows: bool,
    /// How long `buffer` has to be before it is looked at again.
    enough: usize,
}

/// A longer unfinished statement is only looked at again once twice as much
/// of it is there: each look starts at its beginning.
const LONG: usize = 4 * 1024 * 1024;

impl Default for Splitter {
    fn default() -> Self {
        Self::new(SqlSyntax::MySql)
    }
}

impl Splitter {
    pub fn new(syntax: SqlSyntax) -> Self {
        Self {
            buffer: String::new(),
            delimiter: ";".into(),
            line: 0,
            syntax,
            rows: false,
            enough: 0,
        }
    }

    /// Bytes of the statement that is not complete yet.
    pub fn pending(&self) -> usize {
        self.buffer.len()
    }

    /// Adds text and returns the statements it completes.
    pub fn push(&mut self, text: &str) -> Vec<Statement> {
        self.buffer.push_str(text);
        if self.buffer.len() < self.enough {
            return Vec::new();
        }
        // Only whole lines: a `DELIMITER` line must be complete.
        let statements = match self.buffer.rfind('\n') {
            Some(newline) => self.take(newline + 1),
            None => Vec::new(),
        };
        self.enough = if self.buffer.len() > LONG {
            self.buffer.len() * 2
        } else {
            0
        };
        statements
    }

    /// The statements left at the end of the script.
    pub fn finish(&mut self) -> Vec<Statement> {
        let mut statements = self.take(self.buffer.len());
        if self.syntax == SqlSyntax::TSql {
            if let Some(last) = super::tsql::last_batch(&self.buffer, 0) {
                statements.push(Statement {
                    start: 0,
                    end: 0,
                    line: self.line + last.line,
                    text: last.text,
                });
            }
            self.buffer.clear();
            return statements;
        }
        // What is left is one statement without its delimiter.
        let last = split_part(&self.buffer, &self.delimiter, self.syntax);
        if let Some(begin) = last.tail {
            statements.push(Statement {
                text: self.buffer[begin..].trim_end().to_owned(),
                start: 0,
                end: 0,
                line: self.line + last.tail_line,
            });
        }
        self.buffer.clear();
        statements
    }

    fn skip(&mut self, bytes: usize) {
        self.line += self.buffer.as_bytes()[..bytes]
            .iter()
            .filter(|b| **b == b'\n')
            .count();
        self.buffer.drain(..bytes);
    }

    /// Splits `buffer[..upto]` and keeps an unfinished statement.
    fn take(&mut self, mut upto: usize) -> Vec<Statement> {
        if self.rows {
            let end = rows_end(&self.buffer[..upto]);
            self.rows = end.is_none();
            self.skip(end.unwrap_or(upto));
            if self.rows {
                return Vec::new();
            }
            upto -= end.unwrap_or_default();
        }
        if self.syntax == SqlSyntax::TSql {
            let batches = super::tsql::complete(&self.buffer[..upto]);
            let line = self.line;
            self.skip(batches.rest);
            return batches
                .statements
                .into_iter()
                .map(|s| Statement {
                    start: 0,
                    end: 0,
                    line: line + s.line,
                    text: s.text,
                })
                .collect();
        }
        let part = split_part(&self.buffer[..upto], &self.delimiter, self.syntax);
        self.rows = part.copy.is_some();
        // The rest of an unfinished comment must not be read as statements.
        let consumed = part.tail.or(part.comment).unwrap_or(upto);
        let line = self.line;
        self.skip(consumed);
        self.delimiter = part.delimiter;
        part.statements
            .into_iter()
            .map(|s| Statement {
                start: 0,
                end: 0,
                line: line + s.line,
                text: s.text,
            })
            .collect()
    }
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

    #[test]
    fn rows_of_copy_are_no_statements() {
        let script = "SET a = 1;\nCOPY public.t (a, b) FROM stdin;\n1\tit's; DROP TABLE t;\n\
                      2\t\\\\.\n\\.\n\nCOPY u FROM STDIN WITH (FORMAT csv);\r\n\\.\r\nSELECT 2;\nSELECT 3";
        let expected = [
            ("SET a = 1", 0),
            ("COPY public.t (a, b) FROM stdin", 1),
            ("COPY u FROM STDIN WITH (FORMAT csv)", 6),
            ("SELECT 2", 8),
            ("SELECT 3", 9),
        ];
        let seen = |statements: &[Statement]| {
            let all: Vec<(String, usize)> = statements
                .iter()
                .map(|s| (s.text.clone(), s.line))
                .collect();
            all
        };
        let whole = split_with(script, SqlSyntax::Postgres);
        assert_eq!(seen(&whole), expected.map(|(t, l)| (t.to_owned(), l)));
        assert_eq!(&script[whole[3].start..whole[3].end], "SELECT 2;");
        for size in [1, 7, 30, 1000] {
            let mut splitter = Splitter::new(SqlSyntax::Postgres);
            let mut all = Vec::new();
            for piece in script.as_bytes().chunks(size) {
                all.extend(splitter.push(std::str::from_utf8(piece).unwrap()));
            }
            all.extend(splitter.finish());
            assert_eq!(
                seen(&all),
                expected.map(|(t, l)| (t.to_owned(), l)),
                "{size}"
            );
        }
        assert_eq!(
            texts_in(
                "\\restrict aB3\n\nSET a = 1;\n\\unrestrict aB3\n\n",
                SqlSyntax::Postgres
            ),
            ["SET a = 1"]
        );
        // Without the end of the rows, the statement is only a mistake.
        let typed = "COPY t FROM STDIN;\nSELECT 1;";
        assert_eq!(
            texts_in(typed, SqlSyntax::Postgres),
            ["COPY t FROM STDIN", "SELECT 1"]
        );
        assert_eq!(
            texts_in("COPY t FROM 'stdin'; SELECT 1", SqlSyntax::Postgres),
            ["COPY t FROM 'stdin'", "SELECT 1"]
        );
    }

    #[test]
    fn long_statements_are_not_read_again_for_each_piece() {
        let piece = format!("{}\n", "x".repeat(1024 * 1024 - 1));
        let mut splitter = Splitter::default();
        assert!(splitter.push("INSERT INTO t VALUES ('").is_empty());
        let start = std::time::Instant::now();
        for _ in 0..64 {
            assert!(splitter.push(&piece).is_empty());
        }
        assert!(splitter.pending() > 64 * 1024 * 1024);
        splitter.push("');\nSELECT 1");
        let statements = splitter.finish();
        assert_eq!(statements.len(), 2, "after {:?}", start.elapsed());
        assert_eq!(
            (statements[1].text.as_str(), statements[1].line),
            ("SELECT 1", 65)
        );
    }

    fn texts_in(script: &str, syntax: SqlSyntax) -> Vec<String> {
        split_with(script, syntax)
            .into_iter()
            .map(|s| s.text)
            .collect()
    }

    #[test]
    fn postgres_bodies_and_strings_stay_whole() {
        let script = "CREATE FUNCTION f() RETURNS int AS $$ SELECT 1; $$ LANGUAGE sql;
            SELECT 'it''s; here', E'a\\'; b', \"semi;colon\" FROM t; -- note;
            DO $body$ BEGIN RAISE NOTICE 'x;'; END $body$; SELECT $1 # 2";
        assert_eq!(
            texts_in(script, SqlSyntax::Postgres),
            [
                "CREATE FUNCTION f() RETURNS int AS $$ SELECT 1; $$ LANGUAGE sql",
                "SELECT 'it''s; here', E'a\\'; b', \"semi;colon\" FROM t",
                "DO $body$ BEGIN RAISE NOTICE 'x;'; END $body$",
                "SELECT $1 # 2",
            ]
        );
        // A backslash ends nothing in a plain string.
        assert_eq!(
            texts_in("SELECT 'C:\\'; SELECT 2", SqlSyntax::Postgres).len(),
            2
        );
        assert_eq!(
            texts_in("SELECT 'C:\\'; SELECT 2", SqlSyntax::MySql).len(),
            1
        );
    }

    #[test]
    fn postgres_comments_nest() {
        assert_eq!(
            texts_in(
                "SELECT 1; /* old: /* note */ DROP TABLE a; */ SELECT 2;",
                SqlSyntax::Postgres
            ),
            ["SELECT 1", "SELECT 2"]
        );
        // They do not in the other databases.
        assert_eq!(
            texts_in("/* a /* b */ SELECT 1; SELECT 2", SqlSyntax::MySql),
            ["SELECT 1", "SELECT 2"]
        );
    }

    #[test]
    fn postgres_atomic_bodies_stay_whole() {
        let function = "CREATE OR REPLACE FUNCTION f(a int) RETURNS int LANGUAGE sql\nBEGIN ATOMIC\n  SELECT CASE WHEN a > 1 THEN 2 END;\n  SELECT 3;\nEND";
        let script = format!("{function};\nBEGIN; SELECT 1; END;");
        assert_eq!(
            texts_in(&script, SqlSyntax::Postgres),
            [function, "BEGIN", "SELECT 1", "END"]
        );
    }

    #[test]
    fn sqlite_triggers_keep_their_body() {
        let script = "CREATE TRIGGER t AFTER INSERT ON a BEGIN\n  UPDATE b SET n = CASE WHEN 1 THEN 2 END;\n  DELETE FROM c;\nEND;\nSELECT [odd;name] FROM a;\nBEGIN; COMMIT;";
        assert_eq!(
            texts_in(script, SqlSyntax::Sqlite),
            [
                "CREATE TRIGGER t AFTER INSERT ON a BEGIN\n  UPDATE b SET n = CASE WHEN 1 THEN 2 END;\n  DELETE FROM c;\nEND",
                "SELECT [odd;name] FROM a",
                "BEGIN",
                "COMMIT",
            ]
        );
        let mut splitter = Splitter::new(SqlSyntax::Sqlite);
        let mut all = splitter.push(&script[..40]);
        all.extend(splitter.push(&script[40..]));
        all.extend(splitter.finish());
        assert_eq!(all.len(), 4);
    }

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
        // The ones of MariaDB, as its dumps write them.
        assert_eq!(
            texts("/*M!100616 SET NOTE_VERBOSITY=0 */;"),
            ["/*M!100616 SET NOTE_VERBOSITY=0 */"]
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

    /// Every way to cut a script into pieces gives the statements of the
    /// whole script.
    fn streamed(script: &str, piece: usize) -> Vec<(String, usize)> {
        let mut splitter = Splitter::default();
        let mut out = Vec::new();
        let mut rest = script;
        while !rest.is_empty() {
            let mut cut = piece.min(rest.len());
            while !rest.is_char_boundary(cut) {
                cut += 1;
            }
            out.extend(splitter.push(&rest[..cut]));
            rest = &rest[cut..];
        }
        out.extend(splitter.finish());
        out.into_iter().map(|s| (s.text, s.line)).collect()
    }

    #[test]
    fn scripts_split_in_pieces() {
        let script = "-- dump\n/*!40101 SET NAMES utf8mb4 */;\n\
            INSERT INTO t VALUES ('1;\n2'),('ż');\n\n\
            DELIMITER $$\nCREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND$$\n\
            DELIMITER ;\nSELECT 2;\nSELECT 3";
        let whole: Vec<(String, usize)> = split(script)
            .into_iter()
            .map(|s| (s.text, s.line))
            .collect();
        assert_eq!(whole.len(), 5);
        assert_eq!(whole[4], ("SELECT 3".to_owned(), 12));
        for piece in 1..=script.len() {
            assert_eq!(streamed(script, piece), whole, "pieces of {piece} bytes");
        }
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

    #[test]
    fn a_comment_across_two_pieces_is_not_run() {
        let script = "SELECT 1;\n/* off:\nDROP TABLE a;\n /* DROP TABLE b;\n*/\nSELECT 2;\n/* open\nDROP c;\n";
        for syntax in [SqlSyntax::MySql, SqlSyntax::Sqlite] {
            for cut in 0..=script.len() {
                let mut splitter = Splitter::new(syntax);
                let mut found = splitter.push(&script[..cut]);
                found.extend(splitter.push(&script[cut..]));
                found.extend(splitter.finish());
                let found: Vec<_> = found.iter().map(|s| (s.text.as_str(), s.line)).collect();
                assert_eq!(found, [("SELECT 1", 0), ("SELECT 2", 5)], "{cut}");
            }
        }
    }
}
