//! Scripts of Transact-SQL. They are made of batches, which a client sends
//! one by one: a line with `GO` ends a batch and is no SQL. Statements in a
//! batch need no semicolon between them, so a batch is run as it is.

use super::split::Statement;
use super::tokens::{tokenize_with, Token, TokenKind};
use super::SqlSyntax;

/// The most often `GO n` runs a batch.
pub const MAX_REPEAT: usize = 10_000;
/// The longest all copies of a repeated batch may be together.
const MAX_REPEATED: usize = 64 * 1024 * 1024;

/// What is said of a batch that should run more often.
pub const TOO_OFTEN: &str = "GO cannot run a batch that many times";

fn tokens(sql: &str) -> Vec<Token> {
    tokenize_with(sql, SqlSyntax::TSql)
}

/// The count of a `GO` line, given what follows the word: nothing, a
/// number, a semicolon, a comment. `None` if the line says something else.
fn go_count(rest: &str) -> Option<usize> {
    let rest = rest.split("--").next().unwrap_or_default().trim();
    let rest = rest.strip_suffix(';').unwrap_or(rest).trim_end();
    if rest.is_empty() {
        return Some(1);
    }
    if !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(rest.parse().unwrap_or(usize::MAX))
}

/// A `GO` line: where it starts and ends (without the line break), and how
/// often the batch before it runs.
struct Go {
    start: usize,
    end: usize,
    count: usize,
}

/// The batches of a script, as far as a `GO` line ends them.
pub(super) struct Batches {
    pub statements: Vec<Statement>,
    /// Where what follows the last `GO` line starts.
    pub rest: usize,
}

/// The `GO` lines of `script`, and whether something other than space and
/// comments stands before each, and after the last.
fn go_lines(script: &str) -> (Vec<(Go, bool)>, bool) {
    let mut found = Vec::new();
    let mut significant = false;
    // Nothing but space on the line so far.
    let mut fresh = true;
    let mut skip_to = 0;
    for token in tokens(script) {
        if token.start < skip_to {
            fresh |= script[token.start..token.end].contains('\n');
            continue;
        }
        let text = &script[token.start..token.end];
        match token.kind {
            TokenKind::Whitespace => fresh |= text.contains('\n'),
            TokenKind::Comment => fresh = false,
            _ => {
                if fresh && text.eq_ignore_ascii_case("GO") {
                    let end = script[token.end..]
                        .find('\n')
                        .map_or(script.len(), |n| token.end + n);
                    if let Some(count) = go_count(&script[token.end..end]) {
                        let go = Go {
                            start: token.start,
                            end,
                            count,
                        };
                        found.push((go, std::mem::take(&mut significant)));
                        skip_to = end;
                        continue;
                    }
                }
                fresh = false;
                significant = true;
            }
        }
    }
    (found, significant)
}

fn line_breaks(text: &str) -> usize {
    text.bytes().filter(|b| *b == b'\n').count()
}

/// The batch in `script[from..to]`, if it has any: from its first
/// character, also when that is a comment, which belongs to the definition
/// of the procedure it stands before.
fn batch(script: &str, from: usize, to: usize, end: usize) -> Statement {
    let text = &script[from..to];
    let start = from + (text.len() - text.trim_start().len());
    Statement {
        text: text.trim().to_owned(),
        start,
        end,
        line: line_breaks(&script[..start]),
    }
}

/// The batches of `script` up to its last `GO` line.
pub(super) fn complete(script: &str) -> Batches {
    let mut statements = Vec::new();
    let mut rest = 0;
    for (go, significant) in go_lines(script).0 {
        if significant {
            let statement = batch(script, rest, go.start, go.end);
            if go.count > MAX_REPEAT
                || go.count.saturating_mul(statement.text.len()) > MAX_REPEATED && go.count > 1
            {
                // The driver refuses it with its `GO` line.
                let text = format!(
                    "{}\n{}",
                    statement.text,
                    script[go.start..go.end].trim_end()
                );
                statements.push(Statement { text, ..statement });
            } else {
                statements.extend(std::iter::repeat_n(statement, go.count));
            }
        }
        rest = go.end;
    }
    Batches { statements, rest }
}

/// Every batch of `script`.
pub(super) fn batches(script: &str) -> Vec<Statement> {
    let mut all = complete(script);
    if let Some(last) = last_batch(script, all.rest) {
        all.statements.push(last);
    }
    all.statements
}

/// The batches of `script`, each with the `GO` line that ends it.
pub(super) fn with_go(script: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut from = 0;
    for (go, _) in go_lines(script).0 {
        out.push((&script[from..go.start], script[go.start..go.end].trim_end()));
        from = go.end;
    }
    out.push((&script[from..], ""));
    out
}

/// What follows the last `GO` line, if it is more than comments.
pub(super) fn last_batch(script: &str, rest: usize) -> Option<Statement> {
    is_code(&script[rest..]).then(|| batch(script, rest, script.len(), script.len()))
}

/// The batch `script` ends with, without a `GO` line.
pub(super) fn last(script: &str) -> Option<String> {
    last_batch(script, complete(script).rest).map(|s| s.text)
}

fn is_code(text: &str) -> bool {
    tokens(text)
        .iter()
        .any(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
}

/// True if `sql` still has the `GO` line of a batch that should run too
/// often.
pub fn runs_too_often(sql: &str) -> bool {
    sql.lines()
        .next_back()
        .filter(|line| line.len() < 200)
        .and_then(|line| {
            let line = line.trim_start();
            let rest = line.get(2..)?;
            line.get(..2)?
                .eq_ignore_ascii_case("GO")
                .then(|| go_count(rest))?
        })
        .is_some_and(|count| count > 1)
}

/// The tokens of `sql` that are code, each with its text in capitals.
fn code(sql: &str) -> Vec<(String, TokenKind, Token)> {
    tokens(sql)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|t| (sql[t.start..t.end].to_ascii_uppercase(), t.kind, t))
        .collect()
}

/// Statements that must be alone in their batch; semicolons are part of
/// their bodies.
pub fn makes_module(sql: &str) -> bool {
    let words: Vec<String> = code(sql).into_iter().take(4).map(|t| t.0).collect();
    let word = |k: usize| words.get(k).map(String::as_str);
    let kind = match (word(0), word(1), word(2)) {
        (Some("CREATE"), Some("OR"), Some("ALTER")) => word(3),
        (Some("CREATE" | "ALTER"), kind, _) => kind,
        _ => None,
    };
    matches!(
        kind,
        Some("PROC" | "PROCEDURE" | "FUNCTION" | "TRIGGER" | "VIEW")
    )
}

/// The statements of a batch as far as semicolons tell them apart, with
/// `BEGIN … END` blocks whole.
fn parts(batch: &Statement) -> Vec<Statement> {
    let sql = batch.text.as_str();
    if makes_module(sql) {
        return vec![batch.clone()];
    }
    let code = code(sql);
    let word = |k: usize| code.get(k).map(|t| t.0.as_str());
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut first: Option<usize> = None;
    let mut push = |from: usize, to: usize, end: usize| {
        out.push(Statement {
            text: sql[from..to].trim_end().to_owned(),
            start: batch.start + from,
            end: batch.start + end,
            line: batch.line + line_breaks(&sql[..from]),
        });
    };
    for (k, (text, kind, token)) in code.iter().enumerate() {
        if *kind == TokenKind::Keyword {
            match text.as_str() {
                "BEGIN"
                    if !matches!(
                        word(k + 1),
                        Some("TRAN" | "TRANSACTION" | "DISTRIBUTED" | "DIALOG" | "CONVERSATION")
                    ) =>
                {
                    depth += 1;
                }
                "CASE" => depth += 1,
                "END" if word(k + 1) != Some("CONVERSATION") => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        if text != ";" {
            first.get_or_insert(token.start);
            continue;
        }
        let goes_on = word(k + 1) == Some("ELSE")
            || (word(k + 1) == Some("BEGIN") && word(k + 2) == Some("CATCH"));
        if depth > 0 || goes_on {
            continue;
        }
        if let Some(from) = first.take() {
            push(from, token.start, token.end);
        }
    }
    if let Some(from) = first {
        push(from, sql.len(), sql.len());
    }
    out
}

/// The pieces of a script the cursor chooses from: the batches, and in
/// them the statements that semicolons end.
pub(super) fn pieces(script: &str) -> Vec<Statement> {
    let mut batches = batches(script);
    // `GO 5` gives the same batch several times.
    batches.dedup_by_key(|b| b.start);
    batches.iter().flat_map(parts).collect()
}

/// The statements of one batch that semicolons tell apart.
pub fn statements(sql: &str) -> Vec<String> {
    let whole = Statement {
        text: sql.to_owned(),
        start: 0,
        end: sql.len(),
        line: 0,
    };
    parts(&whole).into_iter().map(|s| s.text).collect()
}

/// Words that change something, or can reach what does.
const WRITES: &[&str] = &[
    "ADD",
    "ALTER",
    "BACKUP",
    "BULK",
    "CHECKPOINT",
    "CONVERSATION",
    "CREATE",
    "DBCC",
    "DELETE",
    "DENY",
    "DIALOG",
    "DISABLE",
    "DROP",
    "ENABLE",
    "EXEC",
    "EXECUTE",
    "GRANT",
    "INSERT",
    "INTO",
    "KILL",
    "MERGE",
    "OPENDATASOURCE",
    "OPENQUERY",
    "OPENROWSET",
    "RECEIVE",
    "RECONFIGURE",
    "RESTORE",
    "REVERT",
    "REVOKE",
    "SETUSER",
    "SHUTDOWN",
    "TRUNCATE",
    "UPDATE",
    "UPDATETEXT",
    "WRITETEXT",
];

/// True if a batch only reads: SQL Server has no read-only sessions, so
/// this is all that keeps one from writing. It starts with a word that
/// starts no procedure (`sp_rename …` runs one without `EXEC`), and no word
/// that writes stands anywhere outside texts, comments and quoted names.
pub(super) fn reads_only(sql: &str) -> bool {
    let code = code(sql);
    let Some(first) = code.iter().find(|t| t.0 != "(" && t.0 != ";") else {
        return false;
    };
    let starts = matches!(
        first.0.as_str(),
        "SELECT"
            | "WITH"
            | "DECLARE"
            | "SET"
            | "PRINT"
            | "IF"
            | "USE"
            | "BEGIN"
            | "WHILE"
            | "WAITFOR"
            | "RAISERROR"
            | "THROW"
            | "COMMIT"
            | "ROLLBACK"
            | "SAVE"
            | "EXPLAIN"
    );
    let bare = |kind: TokenKind| matches!(kind, TokenKind::Keyword | TokenKind::Identifier);
    starts
        && !code
            .iter()
            .any(|(word, kind, _)| bare(*kind) && WRITES.contains(&word.as_str()))
        && !code
            .windows(3)
            .any(|w| w[0].0 == "NEXT" && w[1].0 == "VALUE" && w[2].0 == "FOR")
}

/// Words that start a statement and cannot stand in a query.
const STARTS: &[&str] = &[
    "BEGIN",
    "BREAK",
    "CLOSE",
    "COMMIT",
    "CONTINUE",
    "DEALLOCATE",
    "DECLARE",
    "EXEC",
    "EXECUTE",
    "GO",
    "GOTO",
    "IF",
    "OPEN",
    "PRINT",
    "RAISERROR",
    "RETURN",
    "ROLLBACK",
    "SAVE",
    "SET",
    "THROW",
    "USE",
    "WAITFOR",
    "WHILE",
];

/// True if a batch is one query and nothing else: with no semicolon needed
/// between statements, a second `SELECT` may follow the first.
pub fn one_query(sql: &str) -> bool {
    let code = code(sql);
    let mut code = code.as_slice();
    while let Some((_, rest)) = code.split_last().filter(|(t, _)| t.0 == ";") {
        code = rest;
    }
    let first = code.first().map(|t| t.0.as_str());
    if !matches!(first, Some("SELECT" | "WITH" | "(")) {
        return false;
    }
    let mut depth = 0usize;
    let mut queries = 0;
    for (k, (word, kind, _)) in code.iter().enumerate() {
        match word.as_str() {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            ";" => return false,
            "SELECT" if depth == 0 => {
                let before = k.checked_sub(1).map(|b| code[b].0.as_str());
                if !matches!(before, Some("UNION" | "ALL" | "EXCEPT" | "INTERSECT")) {
                    queries += 1;
                }
            }
            _ if depth == 0
                && matches!(kind, TokenKind::Keyword | TokenKind::Identifier)
                && (STARTS.contains(&word.as_str()) || WRITES.contains(&word.as_str())) =>
            {
                return false
            }
            _ => {}
        }
    }
    queries <= 1
}

/// True if a batch starts a transaction somewhere.
pub(super) fn begins_transaction(sql: &str) -> bool {
    code(sql).windows(2).any(|w| {
        w[0].0 == "BEGIN" && matches!(w[1].0.as_str(), "TRAN" | "TRANSACTION" | "DISTRIBUTED")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::split::{split_with, Splitter};

    fn texts(script: &str) -> Vec<(String, usize)> {
        split_with(script, SqlSyntax::TSql)
            .into_iter()
            .map(|s| (s.text, s.line))
            .collect()
    }

    fn expect(script: &str, expected: &[(&str, usize)]) {
        let expected: Vec<(String, usize)> =
            expected.iter().map(|(t, l)| ((*t).into(), *l)).collect();
        assert_eq!(texts(script), expected, "{script}");
        // A file read in pieces gives the same.
        for size in [1, 3, 17, 1000] {
            let mut splitter = Splitter::new(SqlSyntax::TSql);
            let mut all = Vec::new();
            let chars: Vec<char> = script.chars().collect();
            for piece in chars.chunks(size) {
                all.extend(splitter.push(&piece.iter().collect::<String>()));
            }
            all.extend(splitter.finish());
            let all: Vec<(String, usize)> = all.into_iter().map(|s| (s.text, s.line)).collect();
            assert_eq!(all, expected, "{script} by {size}");
        }
    }

    #[test]
    fn go_ends_a_batch() {
        expect(
            "SELECT 1; SELECT 2\nGO\n\n-- note\nSELECT 3\r\ngo\r\nSELECT 4",
            &[
                ("SELECT 1; SELECT 2", 0),
                ("-- note\nSELECT 3", 3),
                ("SELECT 4", 6),
            ],
        );
        expect("GO\nGO\n-- only this\nGO\n", &[]);
        expect("", &[]);
        expect(
            "SELECT 1\n  Go ; -- done\nSELECT 2",
            &[("SELECT 1", 0), ("SELECT 2", 2)],
        );
    }

    #[test]
    fn go_repeats_a_batch() {
        expect(
            "INSERT t DEFAULT VALUES\nGO 3\nSELECT 1\nGO 0\nSELECT 2",
            &[
                ("INSERT t DEFAULT VALUES", 0),
                ("INSERT t DEFAULT VALUES", 0),
                ("INSERT t DEFAULT VALUES", 0),
                ("SELECT 2", 4),
            ],
        );
        let refused = texts("SELECT 1\nGO 99999999999999999999999\n");
        assert_eq!(refused.len(), 1);
        assert!(runs_too_often(&refused[0].0));
        assert!(!runs_too_often("SELECT 1\nAS go"));
        assert!(!runs_too_often("SELECT 1"));
    }

    #[test]
    fn go_is_no_separator_inside_of_something() {
        for script in [
            "SELECT 'a\nGO\nb'",
            "SELECT N'it''s\nGO\n'",
            "/* a\nGO\n/* b\nGO\n*/\nGO\n*/ SELECT 1",
            "SELECT 1 AS [x\nGO\n]",
            "SELECT 1 AS \"x\nGO\n\"",
            "SELECT go FROM t",
            "SELECT 1\nGOTO done",
            "SELECT 1 AS\nGO_1",
            "SELECT a,\nGO, b FROM t",
            "SELECT 1 GO",
        ] {
            expect(script, &[(script, 0)]);
        }
        // A text that never ends takes the rest.
        expect("SELECT 'a\nGO\nSELECT 1", &[("SELECT 'a\nGO\nSELECT 1", 0)]);
        // A comment up to the line end ends there.
        expect(
            "SELECT 1 -- it's\nGO\nSELECT 2",
            &[("SELECT 1 -- it's", 0), ("SELECT 2", 2)],
        );
    }

    fn pieces_of(script: &str) -> Vec<(String, usize)> {
        pieces(script)
            .into_iter()
            .map(|s| (s.text, s.line))
            .collect()
    }

    #[test]
    fn the_cursor_is_in_a_statement_of_a_batch() {
        assert_eq!(
            pieces_of("DECLARE @a int = 1;\nSELECT @a;\nGO 5\nSELECT 1\nSELECT 2"),
            [
                ("DECLARE @a int = 1".to_owned(), 0),
                ("SELECT @a".into(), 1),
                ("SELECT 1\nSELECT 2".into(), 3),
            ]
        );
        for whole in [
            "BEGIN TRY SELECT 1; SELECT 2; END TRY BEGIN CATCH THROW; END CATCH",
            "IF 1 = 1 SELECT 1; ELSE SELECT 2",
            "CREATE OR ALTER PROC p AS SELECT 1; SELECT 2",
            "WHILE @i < 3 BEGIN SET @i += 1; PRINT CASE WHEN @i = 1 THEN 'a' END; END",
        ] {
            assert_eq!(pieces_of(whole), [(whole.to_owned(), 0)]);
        }
        assert_eq!(pieces_of("BEGIN TRAN; UPDATE t SET a = 1; COMMIT").len(), 3);
    }

    #[test]
    fn what_only_reads() {
        for sql in [
            "SELECT * FROM t",
            ";WITH a AS (SELECT 1 x) SELECT * FROM a",
            "DECLARE @a int = 1; SELECT @a, 'DELETE', [update] FROM t -- drop",
            "SET STATISTICS IO ON",
            "USE shop",
            "IF 1 = 1 SELECT 1 ELSE PRINT 'x'",
        ] {
            assert!(reads_only(sql), "{sql}");
        }
        for sql in [
            "sp_rename 'a', 'b'",
            "EXEC p",
            "SELECT 1 DELETE FROM t",
            "SELECT * INTO copy FROM t",
            "WITH a AS (SELECT * FROM t) DELETE FROM a",
            "DECLARE @a int; EXECUTE ('DROP TABLE t')",
            "SELECT NEXT VALUE FOR s",
            "SELECT * FROM OPENROWSET('a', 'b', 'c')",
            "/* x */ TRUNCATE TABLE t",
            "",
        ] {
            assert!(!reads_only(sql), "{sql}");
        }
    }

    #[test]
    fn one_query_and_nothing_else() {
        for sql in [
            "SELECT * FROM t;",
            "SELECT 1 UNION ALL SELECT 2",
            "WITH a AS (SELECT 1 x) SELECT * FROM a WHERE x IN (SELECT 1)",
            "(SELECT 1)",
        ] {
            assert!(one_query(sql), "{sql}");
        }
        for sql in [
            "SELECT 1 SELECT 2",
            "SELECT 1; SELECT 2",
            "SELECT 1 PRINT 'x'",
            "SELECT 1 UPDATE t SET a = 1",
            "PRINT 'x'",
            "SELECT * INTO a FROM t",
        ] {
            assert!(!one_query(sql), "{sql}");
        }
    }
}
