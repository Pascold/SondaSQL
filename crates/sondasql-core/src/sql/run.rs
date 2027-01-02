//! Running a script from the editor: which statements a run takes, where
//! an error is, and edits of the script.

use serde::{Deserialize, Serialize};

use super::split::{self, Statement};
use super::SqlSyntax;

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
    /// The plan of the statement at the cursor: `EXPLAIN` before it.
    Explain,
}

/// A statement to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunStatement {
    pub text: String,
    /// Line of its first character in the editor, counted from 0.
    pub line: usize,
}

/// The statements `mode` runs in a MySQL script; `start..end` is the
/// selection (or the cursor) as byte offsets.
pub fn statements(script: &str, mode: RunMode, start: usize, end: usize) -> Vec<RunStatement> {
    statements_in(script, mode, start, end, SqlSyntax::MySql, "EXPLAIN")
}

/// The statements `mode` runs in a script in `syntax`; `explain` comes
/// before the statement whose plan is shown.
pub fn statements_in(
    script: &str,
    mode: RunMode,
    start: usize,
    end: usize,
    syntax: SqlSyntax,
    explain: &str,
) -> Vec<RunStatement> {
    let split = |text: &str| split::split_with(text, syntax);
    let (start, end) = (start.min(script.len()), end.min(script.len()));
    let (start, end) = (start.min(end), start.max(end));
    let to_run = |statement: &Statement, line_offset: usize| RunStatement {
        text: statement.text.clone(),
        line: statement.line + line_offset,
    };
    match mode {
        RunMode::All => split(script).iter().map(|s| to_run(s, 0)).collect(),
        RunMode::Selection
            if start < end && script.is_char_boundary(start) && script.is_char_boundary(end) =>
        {
            let offset = script[..start].matches('\n').count();
            split(&script[start..end])
                .iter()
                .map(|s| to_run(s, offset))
                .collect()
        }
        RunMode::Selection | RunMode::Current => {
            let statements = split::pieces(script, syntax);
            split::statement_at(&statements, end)
                .map(|s| to_run(s, 0))
                .into_iter()
                .collect()
        }
        RunMode::Explain => {
            let statements = split::pieces(script, syntax);
            split::statement_at(&statements, end)
                .map(|s| {
                    let mut run = to_run(s, 0);
                    let first = run.text.split_whitespace().next().unwrap_or_default();
                    if !first.eq_ignore_ascii_case("EXPLAIN")
                        && !first.eq_ignore_ascii_case("DESCRIBE")
                    {
                        run.text = format!("{explain} {}", run.text);
                    }
                    run
                })
                .into_iter()
                .collect()
        }
    }
}

/// What stands before the line of an error of SQL Server, which sends the
/// line beside the message: of the batch, counted from 1. No server writes
/// it itself.
pub const LINE_MARK: &str = " – line ";

/// The editor line (from 0) of an error the server reported for a
/// statement starting at `statement_line`, and the message with the lines
/// after [`LINE_MARK`] counted in the editor. The first of them is left
/// out, as the error is shown with its line.
pub fn place_error(statement_line: usize, message: &str) -> (usize, String) {
    let mut parts = message.split(LINE_MARK);
    let mut text = parts.next().unwrap_or_default().to_owned();
    let mut first = None;
    for part in parts {
        let digits = part.len() - part.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let line = match part[..digits].parse::<usize>() {
            Ok(line) if line > 0 => statement_line + line,
            _ => {
                text.push_str(LINE_MARK);
                text.push_str(part);
                continue;
            }
        };
        if first.is_none() {
            first = Some(line - 1);
        } else {
            text.push_str(&format!("{LINE_MARK}{line}"));
        }
        text.push_str(&part[digits..]);
    }
    let line = first
        .unwrap_or_else(|| statement_line + split::error_line(message).map_or(0, |line| line - 1));
    (line, text)
}

/// True if `sql` only reads, so it may run in a read-only session:
/// `SELECT`, `SHOW`, `EXPLAIN`, `DESCRIBE`, `USE`, `HELP`, a `WITH` query,
/// `TABLE`, `VALUES` and `SET` of the session's own variables. `SELECT … INTO
/// OUTFILE` writes a file and is refused; a `WITH` that writes is refused by
/// the server, which runs the session read-only; what would switch that off
/// is refused here. `/*! … */` is code for MariaDB and MySQL.
pub fn reads_only(sql: &str, syntax: SqlSyntax) -> bool {
    if syntax == SqlSyntax::TSql {
        return super::tsql::reads_only(sql);
    }
    let words = code_words(sql, SqlSyntax::MySql);
    let first = words.iter().find(|w| w.as_str() != "(").map(String::as_str);
    let writes_file = words
        .windows(2)
        .any(|w| w[0] == "INTO" && matches!(w[1].as_str(), "OUTFILE" | "DUMPFILE"));
    match first {
        Some(
            "SELECT" | "SHOW" | "EXPLAIN" | "DESCRIBE" | "DESC" | "USE" | "HELP" | "WITH" | "TABLE"
            | "VALUES",
        ) => !writes_file && !words.iter().any(|w| w == "SET_CONFIG"),
        Some("SET") => {
            !words.iter().any(|w| {
                matches!(
                    w.as_str(),
                    "GLOBAL" | "PERSIST" | "PERSIST_ONLY" | "PASSWORD" | "ROLE" | "TRANSACTION"
                ) || w.contains("READ_ONLY")
            }) && !words.iter().any(|w| w.starts_with("@"))
                && words.get(1).is_none_or(|w| w != "STATEMENT")
        }
        _ => false,
    }
}

/// The words, strings and signs of `sql` in upper case, with those of
/// `/*! … */` comments, which MariaDB and MySQL run.
fn code_words(sql: &str, syntax: SqlSyntax) -> Vec<String> {
    use super::tokens::{is_executable_comment, tokenize_with, TokenKind};
    let mut words = Vec::new();
    for token in tokenize_with(sql, syntax) {
        let text = &sql[token.start..token.end];
        match token.kind {
            TokenKind::Whitespace => {}
            TokenKind::Comment => {
                if syntax == SqlSyntax::MySql && is_executable_comment(text) {
                    let code = text.trim_start_matches("/*").trim_start_matches(['M', 'm']);
                    let code = code
                        .trim_start_matches('!')
                        .trim_start_matches(|c: char| c.is_ascii_digit());
                    words.extend(code_words(code.trim_end_matches("*/"), syntax));
                }
            }
            _ => words.push(text.to_ascii_uppercase()),
        }
    }
    words
}

/// True if a server finds no second statement in `sql`. MariaDB and MySQL
/// read a backslash in a text as an escape or, by their `sql_mode`, as a
/// plain character: both readings must agree.
pub fn one_statement(sql: &str, syntax: SqlSyntax) -> bool {
    let single = |sql: &str| {
        code_words(sql, syntax)
            .iter()
            .skip_while(|w| w.as_str() != ";")
            .all(|w| w == ";")
    };
    single(sql) && (syntax != SqlSyntax::MySql || single(&sql.replace('\\', " ")))
}

/// What the drivers answer to a second statement where only one may run.
pub const ONE_STATEMENT: &str = "only one statement can run here";

/// True if `sql` is a `SELECT` of the rows of one table, each row of the
/// result one row of it: a single table after `FROM`, without joins,
/// `DISTINCT`, grouping or `UNION`. With the table of its columns (see
/// [`crate::source_table`]) such a result can be edited. Subqueries in a
/// condition are fine.
pub fn selects_one_table(sql: &str, syntax: SqlSyntax) -> bool {
    use super::tokens::{tokenize_with, TokenKind};
    let words: Vec<(String, TokenKind)> = tokenize_with(sql, syntax)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|t| (sql[t.start..t.end].to_ascii_uppercase(), t.kind))
        .collect();
    if words.first().map(|w| w.0.as_str()) != Some("SELECT") {
        return false;
    }
    // Old versions of rows have the keys of the new ones.
    if syntax == SqlSyntax::TSql
        && (!super::tsql::one_query(sql) || words.iter().any(|w| w.0 == "SYSTEM_TIME"))
    {
        return false;
    }
    let mut depth = 0usize;
    // Where the words of depth 0 are: 0 the columns, 1 after FROM, 2 after
    // the table list (WHERE, ORDER BY and the rest).
    let mut part = 0;
    let mut tables = 0;
    for (k, (word, kind)) in words.iter().enumerate() {
        let keyword = *kind == TokenKind::Keyword || *kind == TokenKind::Identifier;
        match word.as_str() {
            "(" => {
                // A derived table or a table function in the FROM list.
                // `WITH (NOLOCK)` of SQL Server is a hint.
                let hint = k > 0 && words[k - 1].0 == "WITH" && syntax == SqlSyntax::TSql;
                if depth == 0 && part == 1 && !hint {
                    return false;
                }
                depth += 1;
                continue;
            }
            ")" => {
                depth = depth.saturating_sub(1);
                continue;
            }
            _ => {}
        }
        if depth > 0 {
            continue;
        }
        if keyword {
            match word.as_str() {
                "DISTINCT" | "DISTINCTROW" | "GROUP" | "HAVING" | "UNION" | "INTERSECT"
                | "EXCEPT" | "INTO" | "WINDOW" | "JOIN" | "NATURAL" | "CROSS" | "LATERAL"
                | "STRAIGHT_JOIN" | "APPLY" | "PIVOT" | "UNPIVOT" => return false,
                "FROM" if part == 0 => {
                    part = 1;
                    continue;
                }
                "WHERE" | "ORDER" | "LIMIT" | "OFFSET" | "FETCH" | "FOR" | "LOCK" if part == 1 => {
                    part = 2;
                    continue;
                }
                _ => {}
            }
        }
        if part == 1 {
            if word == "," {
                return false;
            }
            tables = 1;
        }
    }
    part >= 1 && tables == 1
}

/// The table whose rows `sql` changes or deletes all, because it has no
/// `WHERE`: `UPDATE` and `DELETE`, also after a `WITH`. One with a `LIMIT`
/// or a `JOIN` picks its rows in another way.
pub fn changes_every_row(sql: &str, syntax: SqlSyntax) -> Option<String> {
    use super::tokens::{tokenize_with, TokenKind};
    if syntax == SqlSyntax::TSql {
        let parts = super::tsql::statements(sql);
        if parts.len() > 1 {
            return parts.iter().find_map(|sql| changes_every_row(sql, syntax));
        }
    }
    let mut depth = 0usize;
    // What is not in parentheses.
    let outer: Vec<(&str, TokenKind)> = tokenize_with(sql, syntax)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|t| (&sql[t.start..t.end], t.kind))
        .filter(|(text, _)| {
            match *text {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                _ => return depth == 0,
            }
            false
        })
        .collect();
    let at = |k: usize, word: &str| outer.get(k).is_some_and(|t| t.0.eq_ignore_ascii_case(word));
    let has = |word: &str| (0..outer.len()).any(|k| at(k, word));
    let verb = if at(0, "WITH") {
        (0..outer.len()).find(|k| {
            ["SELECT", "INSERT", "UPDATE", "DELETE"]
                .iter()
                .any(|w| at(*k, w))
        })?
    } else {
        0
    };
    if !(at(verb, "UPDATE") || at(verb, "DELETE"))
        || ["WHERE", "LIMIT", "JOIN"].into_iter().any(has)
        || (syntax == SqlSyntax::TSql && at(verb + 1, "TOP"))
    {
        return None;
    }
    let mut k = verb + 1;
    // Words that may come before the name.
    while ["LOW_PRIORITY", "QUICK", "IGNORE", "FROM", "ONLY"]
        .iter()
        .any(|w| at(k, w))
        || at(k, "OR")
    {
        k += if at(k, "OR") { 2 } else { 1 };
    }
    let mut name = outer.get(k)?.0.to_owned();
    while at(k + 1, ".") {
        name = format!("{name}.{}", outer.get(k + 2)?.0);
        k += 2;
    }
    Some(name)
}

/// How many rows past the kept ones are read before reading stops: the
/// count of a result a little over the limit stays exact, and small
/// results are not worth a cancel.
const READ_ON: u64 = 10_000;

/// After how many rows reading the result of `sql` can stop, when only
/// `max_rows` are kept; `None` if it has to be read to its end. Stopping
/// cancels the statement, and what it did is undone. So it must only read
/// for certain: one query without locks (`FOR UPDATE`), without a
/// statement that writes in its `WITH`, and with no function but those
/// that come with the database, as others may change something.
pub fn stop_reading_at(sql: &str, max_rows: usize, syntax: SqlSyntax) -> Option<u64> {
    use super::tokens::{tokenize_with, TokenKind};
    // Empty for a query in parentheses.
    if !matches!(
        first_word(sql).as_str(),
        "SELECT" | "WITH" | "TABLE" | "VALUES" | ""
    ) {
        return None;
    }
    if syntax == SqlSyntax::TSql && !super::tsql::one_query(sql) {
        return None;
    }
    let tokens: Vec<(&str, TokenKind)> = tokenize_with(sql, syntax)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|t| (&sql[t.start..t.end], t.kind))
        .collect();
    let is = |text: &str, words: &[&str]| words.iter().any(|w| text.eq_ignore_ascii_case(w));
    let first = tokens.iter().find(|(text, _)| *text != "(")?;
    if !is(first.0, &["SELECT", "WITH", "TABLE", "VALUES"]) {
        return None;
    }
    const WRITES: &[&str] = &[
        "INSERT", "UPDATE", "DELETE", "MERGE", "INTO", "CALL", "FOR", "LOCK",
    ];
    for (k, (text, kind)) in tokens.iter().enumerate() {
        // Several statements in one piece.
        if *text == ";" && k + 1 < tokens.len() {
            return None;
        }
        if is(text, WRITES) {
            return None;
        }
        let called = tokens.get(k + 1).is_some_and(|(next, _)| *next == "(");
        let named = text.starts_with(|c: char| c.is_alphabetic() || "_`\"[".contains(c));
        let of_schema = k > 0 && tokens[k - 1].0 == ".";
        let known =
            (*kind == TokenKind::Keyword || super::complete::built_in(text, syntax)) && !of_schema;
        // `WITH RECURSIVE n (i) AS`: a name with its columns.
        let table = k > 0 && is(tokens[k - 1].0, &["WITH", "RECURSIVE"]);
        if called && named && !known && !table {
            return None;
        }
    }
    Some((max_rows as u64).saturating_add(READ_ON))
}

/// What a statement does to the transaction of its connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionControl {
    /// `BEGIN`, `START TRANSACTION`.
    Begin,
    /// `COMMIT`, `END`.
    Commit,
    /// `ROLLBACK`, `ABORT`, but not `ROLLBACK TO` a savepoint.
    Rollback,
}

/// The first word of `sql` in capitals, after whitespace and comments;
/// empty if it starts with something else. It does not read further, so a
/// statement of megabytes costs nothing.
pub fn first_word(sql: &str) -> String {
    let mut rest = sql.trim_start();
    loop {
        let after = if rest.starts_with("--") || rest.starts_with('#') {
            rest.split_once('\n').map(|(_, after)| after)
        } else if rest.starts_with("/*") {
            rest.split_once("*/").map(|(_, after)| after)
        } else {
            break;
        };
        rest = after.unwrap_or_default().trim_start();
    }
    rest.chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect::<String>()
        .to_ascii_uppercase()
}

/// The words of `sql` in capitals, without whitespace and comments.
pub fn words(sql: &str) -> Vec<String> {
    use super::tokens::{tokenize, TokenKind};
    tokenize(sql)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|t| sql[t.start..t.end].to_ascii_uppercase())
        .collect()
}

/// Whether `sql` starts, commits or rolls back a transaction. A block of
/// MariaDB (`BEGIN NOT ATOMIC`), a rollback to a savepoint and the
/// statements of prepared transactions (`COMMIT PREPARED`) do not.
pub fn transaction_control(sql: &str) -> Option<TransactionControl> {
    if !matches!(
        first_word(sql).as_str(),
        "BEGIN" | "START" | "COMMIT" | "END" | "ROLLBACK" | "ABORT"
    ) {
        return None;
    }
    let words = words(sql);
    let second = words.get(1).map(String::as_str);
    let rest_has = |word: &str| words.iter().skip(1).any(|w| w == word);
    match words.first().map(String::as_str)? {
        "BEGIN" => match second {
            None
            | Some(
                ";" | "WORK" | "TRAN" | "TRANSACTION" | "DEFERRED" | "IMMEDIATE" | "EXCLUSIVE"
                | "ISOLATION" | "READ",
            ) => Some(TransactionControl::Begin),
            _ => None,
        },
        "START" if second == Some("TRANSACTION") => Some(TransactionControl::Begin),
        "COMMIT" if !rest_has("PREPARED") => Some(TransactionControl::Commit),
        "END" => match second {
            None | Some(";" | "WORK" | "TRANSACTION") => Some(TransactionControl::Commit),
            _ => None,
        },
        "ROLLBACK" | "ABORT" if !rest_has("TO") && !rest_has("PREPARED") => {
            Some(TransactionControl::Rollback)
        }
        _ => None,
    }
}

/// The same in `syntax`. Of a batch of Transact-SQL with more statements than
/// one it is not said.
pub fn transaction_control_in(sql: &str, syntax: SqlSyntax) -> Option<TransactionControl> {
    let control = transaction_control(sql)?;
    (syntax != SqlSyntax::TSql || super::tsql::statements(sql).len() == 1).then_some(control)
}

/// True if `sql` starts a transaction itself, as a batch of Transact-SQL can
/// among other statements.
pub fn begins_transaction(sql: &str, syntax: SqlSyntax) -> bool {
    syntax == SqlSyntax::TSql && super::tsql::begins_transaction(sql)
}

/// True if `sql` can change the names of tables and columns, so the names
/// for completion have to be read again.
pub fn changes_names(sql: &str, syntax: SqlSyntax) -> bool {
    if syntax == SqlSyntax::TSql {
        return code_words(sql, syntax).iter().any(|w| {
            matches!(
                w.as_str(),
                "CREATE" | "ALTER" | "DROP" | "INTO" | "SP_RENAME"
            )
        });
    }
    let first = sql
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    matches!(first.as_str(), "CREATE" | "ALTER" | "DROP" | "RENAME")
}

/// `text` with `sql` added as a statement at its end; in Transact-SQL as a
/// batch where one of them must be alone in its.
pub fn append_statement(text: &str, sql: &str, syntax: SqlSyntax) -> String {
    let mut text = text.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if syntax == SqlSyntax::TSql {
        let rest = super::tsql::last(&text);
        if rest
            .as_deref()
            .is_some_and(|last| super::tsql::makes_module(last) || super::tsql::makes_module(sql))
        {
            text.push_str("GO\n");
        }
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

    #[test]
    fn first_words() {
        for (sql, word) in [
            ("insert into t values (1)", "INSERT"),
            ("  -- INSERT\n # x\n /* y */ Update t", "UPDATE"),
            ("BEGIN;", "BEGIN"),
            ("/*!40101 SET NAMES utf8 */", ""),
            ("(SELECT 1)", ""),
            ("-- only a comment", ""),
            ("", ""),
        ] {
            assert_eq!(first_word(sql), word, "{sql}");
        }
    }

    #[test]
    fn statements_that_change_every_row() {
        for (sql, table) in [
            ("UPDATE orders SET status = 'paid'", "orders"),
            (
                "update shop.orders set a = (select 1 from b where b.id = 1);",
                "shop.orders",
            ),
            ("DELETE FROM `my table`", "`my table`"),
            ("DELETE LOW_PRIORITY QUICK FROM t -- WHERE id = 1", "t"),
            ("WITH x AS (SELECT 1 WHERE true) DELETE FROM t", "t"),
        ] {
            let found = changes_every_row(sql, SqlSyntax::MySql);
            assert_eq!(found.as_deref(), Some(table), "{sql}");
        }
        let one = |sql, syntax| changes_every_row(sql, syntax);
        assert_eq!(
            one("DELETE FROM ONLY \"a b\".\"c\"", SqlSyntax::Postgres).as_deref(),
            Some("\"a b\".\"c\"")
        );
        assert_eq!(
            one("UPDATE OR IGNORE t SET a = 1", SqlSyntax::Sqlite).as_deref(),
            Some("t")
        );
        for sql in [
            "UPDATE t SET a = 1 WHERE id = 2",
            "DELETE FROM t WHERE 1 = 1",
            "DELETE FROM t ORDER BY id LIMIT 10",
            "DELETE a FROM a JOIN b ON a.id = b.a",
            "EXPLAIN UPDATE t SET a = 1",
            "INSERT INTO t VALUES (1) ON DUPLICATE KEY UPDATE a = 1",
            "SELECT * FROM t FOR UPDATE",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "CREATE TRIGGER g AFTER INSERT ON t FOR EACH ROW DELETE FROM u",
            "TRUNCATE t",
            "DELETE",
            "",
        ] {
            assert_eq!(one(sql, SqlSyntax::MySql), None, "{sql}");
        }
    }

    #[test]
    fn reading_stops_only_where_nothing_changes() {
        for sql in [
            "SELECT * FROM big",
            "(select a, count(*) from big group by a);",
            "WITH x AS (SELECT * FROM big WHERE a IN (1, 2)) SELECT upper(a) FROM x",
            "SELECT 'update; my_function(1)' FROM big -- FOR UPDATE",
            "TABLE big",
            "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n",
        ] {
            let at = stop_reading_at(sql, 5, SqlSyntax::Postgres);
            assert_eq!(at, Some(10_005), "{sql}");
        }
        for sql in [
            "SELECT touch(id) FROM big",
            "SELECT audit.count(id) FROM big",
            "SELECT \"touch\"(id) FROM big",
            "SELECT * FROM big FOR UPDATE",
            "SELECT * INTO copy FROM big",
            "WITH gone AS (DELETE FROM big RETURNING *) SELECT * FROM gone",
            "SELECT 1; SELECT * FROM big",
            "INSERT INTO big SELECT * FROM big RETURNING *",
            "UPDATE big SET a = 1 RETURNING *",
            "SHOW TABLES",
            "CALL report()",
            "",
        ] {
            assert_eq!(stop_reading_at(sql, 5, SqlSyntax::Postgres), None, "{sql}");
        }
    }

    #[test]
    fn statements_that_control_transactions() {
        use TransactionControl::*;
        for (sql, control) in [
            ("BEGIN", Some(Begin)),
            ("begin;", Some(Begin)),
            ("BEGIN WORK", Some(Begin)),
            ("BEGIN IMMEDIATE TRANSACTION", Some(Begin)),
            ("BEGIN ISOLATION LEVEL SERIALIZABLE", Some(Begin)),
            ("START TRANSACTION READ ONLY", Some(Begin)),
            ("/* x */ start transaction", Some(Begin)),
            ("BEGIN NOT ATOMIC SELECT 1; END", None),
            ("COMMIT", Some(Commit)),
            ("COMMIT WORK", Some(Commit)),
            ("COMMIT AND NO CHAIN", Some(Commit)),
            ("END", Some(Commit)),
            ("END TRANSACTION", Some(Commit)),
            ("COMMIT PREPARED 'x'", None),
            ("ROLLBACK", Some(Rollback)),
            ("ROLLBACK WORK", Some(Rollback)),
            ("ABORT", Some(Rollback)),
            ("ROLLBACK TO SAVEPOINT a", None),
            ("ROLLBACK TO a", None),
            ("ROLLBACK PREPARED 'x'", None),
            ("SAVEPOINT a", None),
            ("SELECT 1", None),
            ("UPDATE t SET begin = 1", None),
            ("", None),
        ] {
            assert_eq!(transaction_control(sql), control, "{sql}");
        }
    }

    fn texts(statements: &[RunStatement]) -> Vec<(&str, usize)> {
        statements
            .iter()
            .map(|s| (s.text.as_str(), s.line))
            .collect()
    }

    #[test]
    fn selects_of_one_table() {
        for (sql, syntax) in [
            ("SELECT * FROM t", SqlSyntax::MySql),
            (
                "select id, name from `shop`.`orders` o where id > 3 order by name limit 10",
                SqlSyntax::MySql,
            ),
            (
                "SELECT * FROM t WHERE id IN (SELECT id FROM u JOIN v USING (id))",
                SqlSyntax::MySql,
            ),
            (
                "SELECT * FROM \"public\".\"t\" FOR UPDATE",
                SqlSyntax::Postgres,
            ),
            (
                "SELECT * FROM t OFFSET 5 FETCH FIRST 3 ROWS ONLY",
                SqlSyntax::Postgres,
            ),
            ("SELECT * FROM [t] LIMIT 1", SqlSyntax::Sqlite),
        ] {
            assert!(selects_one_table(sql, syntax), "{sql}");
        }
        for sql in [
            "SELECT * FROM a JOIN b USING (id)",
            "SELECT * FROM a, b",
            "SELECT * FROM a LEFT OUTER JOIN b ON a.id = b.id",
            "SELECT * FROM a NATURAL JOIN b",
            "SELECT * FROM (SELECT * FROM a) x",
            "SELECT DISTINCT name FROM a",
            "SELECT name, count(*) FROM a GROUP BY name",
            "SELECT * FROM a UNION SELECT * FROM b",
            "SELECT 1",
            "SELECT * INTO b FROM a",
            "WITH c AS (SELECT * FROM a) SELECT * FROM c",
            "UPDATE a SET b = 1",
            "SHOW TABLES",
            "SELECT * FROM generate_series(1, 3)",
        ] {
            assert!(!selects_one_table(sql, SqlSyntax::Postgres), "{sql}");
        }
    }

    #[test]
    fn what_reads_only() {
        for sql in [
            "select * from t",
            "-- note
  SHOW TABLES",
            "(SELECT 1) UNION (SELECT 2)",
            "EXPLAIN DELETE FROM t",
            "WITH c AS (SELECT 1) SELECT * FROM c",
            "SET  = 1",
            "SET NAMES utf8mb4",
            "USE shop",
        ] {
            assert!(reads_only(sql, SqlSyntax::MySql), "{sql}");
        }
        for sql in [
            "INSERT INTO t VALUES (1)",
            "update t set a = 1",
            "DROP TABLE t",
            "CALL p()",
            "SELECT * FROM t INTO OUTFILE '/tmp/x'",
            "SET GLOBAL max_connections = 10",
            "SET @@global.sql_mode = ''",
            "SET SESSION TRANSACTION READ WRITE",
            "SET SESSION transaction_read_only = 0",
            "SET tx_read_only = OFF",
            "SET default_transaction_read_only = off",
            "SET STATEMENT max_statement_time = 1 FOR DELETE FROM t",
            "SELECT set_config('default_transaction_read_only', 'off', false)",
            "SELECT 1 /*!50000 INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /*M!100100 INTO DUMPFILE '/tmp/x' */",
            "SET /*!GLOBAL*/ max_connections = 10",
            "",
        ] {
            assert!(!reads_only(sql, SqlSyntax::MySql), "{sql}");
        }
    }

    #[test]
    fn more_than_one_statement() {
        for sql in [
            "SELECT 1",
            "SELECT 1; -- done",
            "SELECT 'a;b', `c;d` /* e; f */",
            "SELECT 'it\\'s'",
        ] {
            assert!(one_statement(sql, SqlSyntax::MySql), "{sql}");
        }
        for sql in [
            "SELECT 1; DELETE FROM t",
            "SELECT 1 /*! ; DELETE FROM t */",
            // The server may read the backslash as a plain character.
            r"SELECT '\'; DELETE FROM t; -- '",
            r#"SELECT "\"; DELETE FROM t; -- ""#,
        ] {
            assert!(!one_statement(sql, SqlSyntax::MySql), "{sql}");
        }
        assert!(one_statement(r"SELECT 'C:\'", SqlSyntax::Postgres));
        assert!(!one_statement(
            r"SELECT 'C:\'; DELETE FROM t",
            SqlSyntax::Postgres
        ));
    }

    #[test]
    fn explain_the_statement_at_the_cursor() {
        let script = "SELECT 1;
SELECT *
FROM t;
explain SELECT 3;";
        assert_eq!(
            texts(&statements(script, RunMode::Explain, 12, 12)),
            [(
                "EXPLAIN SELECT *
FROM t",
                1
            )]
        );
        let end = script.len();
        assert_eq!(
            texts(&statements(script, RunMode::Explain, end, end)),
            [("explain SELECT 3", 3)]
        );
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
        assert_eq!(place_error(4, message), (5, message.to_owned()));
        let message = "Table 'a' doesn't exist";
        assert_eq!(place_error(4, message), (4, message.to_owned()));
        // SQL Server counts from the start of the batch, the editor does not.
        assert_eq!(
            place_error(
                71,
                "Conversion failed. – line 7 (error 241)\nNo – line here – line 9 (error 1)"
            ),
            (
                77,
                "Conversion failed. (error 241)\nNo – line here – line 80 (error 1)".to_owned()
            )
        );
    }

    #[test]
    fn statements_that_change_names() {
        assert!(changes_names("  create table t (id int)", SqlSyntax::MySql));
        assert!(changes_names("DROP VIEW v", SqlSyntax::MySql));
        assert!(!changes_names("SELECT * FROM t", SqlSyntax::MySql));
        assert!(!changes_names("", SqlSyntax::MySql));
    }

    #[test]
    fn appending() {
        let text = append_statement("SELECT 1", "SELECT 2  ", SqlSyntax::MySql);
        let text = append_statement(&text, "SELECT 3;", SqlSyntax::MySql);
        assert_eq!(text, "SELECT 1\nSELECT 2;\nSELECT 3;\n");
        assert_eq!(
            append_statement("", "SELECT 4", SqlSyntax::MySql),
            "SELECT 4;\n"
        );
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
