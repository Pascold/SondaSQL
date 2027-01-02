//! Formats SQL for reading: keywords in capitals, every clause on its own
//! line, the select list and `SET` one item per line, `AND` and `OR` of a
//! condition on their own lines, subqueries indented. Strings, names and
//! comments stay as they are. A script with `DELIMITER` (procedure bodies)
//! is left alone.

use super::tokens::TokenKind;

const INDENT: &str = "  ";

/// Characters of operators; the tokenizer gives one token per character.
const OPERATOR_CHARS: &str = "+-*/<>=~!@#%^&|`?";

/// Keywords that can name a table without quotes.
const TABLE_NAMES: &[&str] = &[
    "BEGIN",
    "CHARSET",
    "COLUMNS",
    "COMMENT",
    "DATE",
    "DATETIME",
    "DO",
    "END",
    "ENGINE",
    "ENUM",
    "EVENT",
    "FUNCTION",
    "JSON",
    "OFFSET",
    "START",
    "STATUS",
    "TABLES",
    "TEMPORARY",
    "TEXT",
    "TIME",
    "TIMESTAMP",
    "TRANSACTION",
    "VARIABLES",
    "VIEW",
    "YEAR",
];

/// Clauses that start a line of the query they are in.
const CLAUSES: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "GROUP",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "UNION",
    "VALUES",
    "WINDOW",
    "RETURNING",
];

/// Words that start a join.
const JOIN_STARTS: &[&str] = &[
    "LEFT",
    "RIGHT",
    "INNER",
    "CROSS",
    "FULL",
    "NATURAL",
    "STRAIGHT_JOIN",
    "JOIN",
];

/// Keywords followed by a space before `(`; after others `(` is a call.
const SPACE_BEFORE_PAREN: &[&str] = &[
    "IN", "VALUES", "AS", "ON", "USING", "AND", "OR", "NOT", "EXISTS", "FROM", "JOIN", "INTO",
    "WHERE", "SELECT", "SET", "THEN", "ELSE", "WHEN", "BY", "OVER", "ALL", "ANY", "SOME", "UNION",
    "TABLE", "IS", "LIKE", "BETWEEN", "HAVING", "RETURN", "CASE", "KEY", "INDEX", "DISTINCT",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Word,
    Name,
    Literal,
    Operator,
    Comment,
    LineComment,
}

#[derive(Debug, Clone)]
struct Piece {
    kind: Kind,
    /// Keywords in capitals.
    text: String,
    /// No space before it: `::`, `:name` and `[1:2]` as they were written.
    glued: bool,
}

/// An open parenthesis.
struct Paren {
    /// A subquery or the column list of `CREATE TABLE`: its content is laid
    /// out on lines of its own.
    block: bool,
    clause: String,
    base: usize,
}

/// The tokens without whitespace, with long operators joined.
fn pieces(sql: &str, syntax: super::SqlSyntax) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut last_end = None;
    for token in super::tokens::tokenize_with(sql, syntax) {
        let text = &sql[token.start..token.end];
        let kind = match token.kind {
            TokenKind::Whitespace => {
                last_end = None;
                continue;
            }
            TokenKind::Keyword => Kind::Word,
            TokenKind::Identifier | TokenKind::QuotedIdentifier | TokenKind::Variable => Kind::Name,
            TokenKind::String | TokenKind::Number => Kind::Literal,
            TokenKind::Comment if text.starts_with("--") || text.starts_with('#') => {
                Kind::LineComment
            }
            TokenKind::Comment => Kind::Comment,
            TokenKind::Operator => Kind::Operator,
        };
        let touches = last_end == Some(token.start);
        last_end = Some(token.end);
        if let Some(prev) = out
            .last_mut()
            .filter(|p| touches && kind == Kind::Operator && p.kind == Kind::Operator)
        {
            if one_operator(&prev.text, text) {
                prev.text.push_str(text);
                continue;
            }
        }
        let after_dot = out.last().is_some_and(|p| p.text == ".");
        let before_dot = sql[token.end..].starts_with('.');
        let of_table = TABLE_NAMES.contains(&text.to_ascii_uppercase().as_str())
            && match out.as_slice() {
                [.., word] if word.kind == Kind::Word => matches!(
                    word.text.as_str(),
                    "FROM" | "JOIN" | "INTO" | "UPDATE" | "TABLE"
                ),
                [.., comma] if comma.text == "," => out
                    .iter()
                    .rev()
                    .find(|p| p.kind == Kind::Word && CLAUSES.contains(&p.text.as_str()))
                    .is_some_and(|p| p.text == "FROM"),
                _ => false,
            };
        let kind = if kind == Kind::Word && (after_dot || before_dot || of_table) {
            Kind::Name
        } else {
            kind
        };
        let glues = |text: &str| matches!(text, ":" | "::" | "[" | "]");
        let prev = out.last();
        out.push(Piece {
            glued: touches
                && !matches!(kind, Kind::Comment | Kind::LineComment)
                && (glues(text) && !prev.is_some_and(|p| p.text == ",")
                    || prev.is_some_and(|p| p.text != "]" && glues(&p.text))),
            // The name of a parameter: `:limit`.
            kind: if touches && prev.is_some_and(|p| p.text == ":") && kind == Kind::Word {
                Kind::Name
            } else {
                kind
            },
            text: if kind == Kind::Word && !(touches && prev.is_some_and(|p| p.text == ":")) {
                text.to_ascii_uppercase()
            } else {
                text.to_owned()
            },
        });
    }
    // A sign after an operator is no part of it (`a=-1`), unless a
    // character only operators of PostgreSQL have makes it one (`-|-`).
    let mut split = Vec::with_capacity(out.len());
    for mut piece in out {
        let mut signs = Vec::new();
        while piece.kind == Kind::Operator
            && piece.text.len() > 1
            && piece.text.ends_with(['+', '-'])
            && (syntax != super::SqlSyntax::Postgres
                || !piece
                    .text
                    .contains(['~', '!', '@', '#', '%', '^', '&', '|', '`', '?']))
        {
            signs.extend(piece.text.pop());
        }
        split.push(piece);
        split.extend(signs.into_iter().rev().map(|sign| Piece {
            kind: Kind::Operator,
            text: sign.into(),
            glued: false,
        }));
    }
    split
}

/// Whether `next`, right after the operator `text`, belongs to it.
fn one_operator(text: &str, next: &str) -> bool {
    let part = |s: &str| s.chars().all(|c| OPERATOR_CHARS.contains(c));
    (part(text) && part(next)) || (text == ":" && matches!(next, ":" | "="))
}

struct Formatter {
    out: String,
    at_line_start: bool,
    /// Indent of the clauses of the current query.
    base: usize,
    clause: String,
    /// First word of the statement.
    statement: Option<String>,
    parens: Vec<Paren>,
    /// The next item of a list starts a line.
    item_on_new_line: bool,
    /// `AND` of `BETWEEN … AND` stays on the line.
    between: bool,
    /// The last operator was a sign (`-1`), so no space follows.
    sign: bool,
}

impl Formatter {
    fn newline(&mut self, level: usize) {
        let trimmed = self.out.trim_end_matches(' ').len();
        self.out.truncate(trimmed);
        if !self.out.is_empty() {
            self.out.push('\n');
        }
        for _ in 0..level {
            self.out.push_str(INDENT);
        }
        self.at_line_start = true;
    }

    fn push(&mut self, text: &str, space: bool) {
        if space && !self.at_line_start && !self.out.is_empty() {
            self.out.push(' ');
        }
        self.out.push_str(text);
        self.at_line_start = false;
    }

    /// Directly in the current query, not inside a call or a list.
    fn in_clause_context(&self) -> bool {
        self.parens.last().is_none_or(|p| p.block)
    }
}

/// Formats `sql`; text with `DELIMITER` comes back unchanged.
pub fn format(sql: &str) -> String {
    format_with(sql, super::SqlSyntax::MySql)
}

/// `sql` in `syntax`, formatted for reading.
pub fn format_with(sql: &str, syntax: super::SqlSyntax) -> String {
    if syntax == super::SqlSyntax::TSql {
        let parts = super::tsql::with_go(sql);
        if parts.len() > 1 {
            let mut out = String::with_capacity(sql.len() + sql.len() / 4);
            for (batch, go) in parts {
                let batch = format_batch(batch, syntax);
                if !batch.trim().is_empty() {
                    out.push_str(batch.trim_end());
                    out.push('\n');
                }
                if !go.is_empty() {
                    out.push_str(go);
                    out.push('\n');
                }
            }
            return out;
        }
    }
    format_batch(sql, syntax)
}

fn format_batch(sql: &str, syntax: super::SqlSyntax) -> String {
    let pieces = pieces(sql, syntax);
    if pieces
        .iter()
        .any(|p| p.kind == Kind::Word && p.text == "DELIMITER")
        || pieces
            .iter()
            .any(|p| p.kind == Kind::Name && p.text.eq_ignore_ascii_case("DELIMITER"))
    {
        return sql.to_owned();
    }
    let mut f = Formatter {
        out: String::with_capacity(sql.len() + sql.len() / 4),
        at_line_start: true,
        base: 0,
        clause: String::new(),
        statement: None,
        parens: Vec::new(),
        item_on_new_line: false,
        between: false,
        sign: false,
    };
    let mut prev: Option<&Piece> = None;
    let mut before_prev: Option<&Piece> = None;
    for (i, piece) in pieces.iter().enumerate() {
        let next = pieces[i + 1..].iter().find(|p| p.kind != Kind::Comment);
        let word = (piece.kind == Kind::Word).then_some(piece.text.as_str());
        let first =
            f.statement.is_none() && !matches!(piece.kind, Kind::Comment | Kind::LineComment);
        let mut space = true;

        if first {
            if !f.out.is_empty() && !f.at_line_start {
                f.newline(0);
            }
            f.statement = Some(piece.text.to_ascii_uppercase());
            f.clause = piece.text.to_ascii_uppercase();
        }

        match (piece.kind, piece.text.as_str()) {
            (Kind::Operator, ";") => {
                f.push(";", false);
                f.base = 0;
                f.parens.clear();
                f.statement = None;
                f.clause.clear();
                f.item_on_new_line = false;
                f.between = false;
                if next.is_some() {
                    f.newline(0);
                    f.out.push('\n');
                }
                before_prev = prev;
                prev = Some(piece);
                continue;
            }
            (Kind::Operator, "(") => {
                let subquery = next.is_some_and(|n| {
                    n.kind == Kind::Word && (n.text == "SELECT" || n.text == "WITH")
                });
                let column_list = f.parens.is_empty()
                    && f.statement.as_deref() == Some("CREATE")
                    && f.in_clause_context()
                    && prev.is_some_and(|p| p.kind == Kind::Name);
                space = match prev {
                    None => false,
                    Some(p) if p.kind == Kind::Operator => p.text != "." && p.text != "(",
                    Some(p) if p.kind == Kind::Word => {
                        SPACE_BEFORE_PAREN.contains(&p.text.as_str())
                    }
                    Some(_) => {
                        // `INSERT INTO t (a, b)`, `CREATE TABLE t (`
                        before_prev.is_some_and(|b| {
                            b.kind == Kind::Word && matches!(b.text.as_str(), "INTO" | "TABLE")
                        }) || column_list
                    }
                };
                f.push("(", space);
                f.parens.push(Paren {
                    block: subquery || column_list,
                    clause: std::mem::take(&mut f.clause),
                    base: f.base,
                });
                if subquery || column_list {
                    f.base += 1;
                    if column_list {
                        f.clause = "COLUMNS".into();
                        f.newline(f.base);
                    }
                } else {
                    f.clause = "CALL".into();
                }
                before_prev = prev;
                prev = Some(piece);
                continue;
            }
            (Kind::Operator, ")") => {
                if let Some(paren) = f.parens.pop() {
                    if paren.block {
                        f.newline(paren.base);
                    }
                    f.base = paren.base;
                    f.clause = paren.clause;
                    f.item_on_new_line = false;
                }
                f.push(")", false);
                before_prev = prev;
                prev = Some(piece);
                continue;
            }
            (Kind::Operator, ",") => {
                f.push(",", false);
                let list = matches!(f.clause.as_str(), "SELECT" | "SET" | "COLUMNS");
                if f.in_clause_context() && list {
                    // Column definitions are already indented by their parenthesis.
                    let level = if f.clause == "COLUMNS" {
                        f.base
                    } else {
                        f.base + 1
                    };
                    f.newline(level);
                }
                before_prev = prev;
                prev = Some(piece);
                continue;
            }
            _ => {}
        }

        // Clause words start a line of the current query.
        if let Some(word) = word.filter(|_| f.in_clause_context() && !first) {
            let starts_clause = CLAUSES.contains(&word)
                || (word == "SET" && f.statement.as_deref() == Some("UPDATE"))
                || (JOIN_STARTS.contains(&word)
                    && next.is_none_or(|n| n.text != "(")
                    && !prev.is_some_and(|p| {
                        p.kind == Kind::Word
                            && (JOIN_STARTS.contains(&p.text.as_str()) || p.text == "OUTER")
                    }));
            if starts_clause && f.clause != "COLUMNS" {
                f.newline(f.base);
                f.clause = word.to_owned();
                f.item_on_new_line = false;
            } else if matches!(word, "AND" | "OR")
                && matches!(
                    f.clause.as_str(),
                    "WHERE"
                        | "HAVING"
                        | "ON"
                        | "JOIN"
                        | "LEFT"
                        | "RIGHT"
                        | "INNER"
                        | "CROSS"
                        | "FULL"
                        | "NATURAL"
                        | "STRAIGHT_JOIN"
                )
            {
                if word == "AND" && f.between {
                    f.between = false;
                } else {
                    f.newline(f.base + 1);
                }
            }
        }
        if word == Some("BETWEEN") {
            f.between = true;
        }

        // The first item of the select list and of `SET`.
        if f.item_on_new_line
            && !matches!(
                word,
                Some("DISTINCT" | "ALL" | "DISTINCTROW" | "STRAIGHT_JOIN" | "HIGH_PRIORITY")
            )
            && !(piece.kind == Kind::Name && piece.text.to_ascii_uppercase().starts_with("SQL_"))
        {
            f.newline(f.base + 1);
            f.item_on_new_line = false;
        }

        match piece.kind {
            Kind::Operator if piece.text == "." => space = false,
            _ if prev
                .is_some_and(|p| p.kind == Kind::Operator && (p.text == "." || p.text == "(")) =>
            {
                space = false
            }
            // `--` would start a comment.
            _ if f.sign => {
                space = matches!(
                    piece.kind,
                    Kind::Operator | Kind::Comment | Kind::LineComment
                )
            }
            _ if piece.glued => space = false,
            _ => {}
        }
        f.sign = piece.kind == Kind::Operator
            && matches!(piece.text.as_str(), "-" | "+")
            && prev.is_none_or(|p| matches!(p.kind, Kind::Operator | Kind::Word) && p.text != ")");
        f.push(&piece.text, space);

        if piece.kind == Kind::LineComment {
            f.newline(f.base + usize::from(!f.at_line_start && f.statement.is_some()));
            // A comment line between statements keeps no indent.
            if f.statement.is_none() {
                let trimmed = f.out.trim_end_matches(' ').len();
                f.out.truncate(trimmed);
            }
        }
        if matches!(word, Some("SELECT")) && f.in_clause_context() {
            f.item_on_new_line = true;
        }
        if matches!(word, Some("SET")) && f.clause == "SET" {
            f.item_on_new_line = true;
        }
        before_prev = prev;
        prev = Some(piece);
    }
    let mut out = f.out.trim_end().to_owned();
    if sql.ends_with('\n') {
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::SqlSyntax;

    #[test]
    fn a_select_gets_one_clause_per_line() {
        assert_eq!(
            format("select a, b.c as d, count(*) from t join u on t.id = u.t_id and u.x >= -1 where a between 1 and 5 and (b = 'x' or c <> 2) group by a order by d desc limit 10"),
            "SELECT\n  a,\n  b.c AS d,\n  count(*)\nFROM t\nJOIN u ON t.id = u.t_id\n  AND u.x >= -1\nWHERE a BETWEEN 1 AND 5\n  AND (b = 'x' OR c <> 2)\nGROUP BY a\nORDER BY d DESC\nLIMIT 10"
        );
    }

    #[test]
    fn subqueries_are_indented() {
        assert_eq!(
            format("SELECT * FROM t WHERE id IN (SELECT t_id FROM u WHERE x = 1) AND y IS NOT NULL;"),
            "SELECT\n  *\nFROM t\nWHERE id IN (\n  SELECT\n    t_id\n  FROM u\n  WHERE x = 1\n)\n  AND y IS NOT NULL;"
        );
    }

    #[test]
    fn statements_comments_and_strings_stay() {
        let sql = "-- report\nupdate `t` set a = 'x;  y', b=@v where id=1; insert into t (a, b) values (1, 'z');\n";
        assert_eq!(
            format(sql),
            "-- report\nUPDATE `t`\nSET\n  a = 'x;  y',\n  b = @v\nWHERE id = 1;\n\nINSERT INTO t (a, b)\nVALUES (1, 'z');\n"
        );
    }

    #[test]
    fn create_table_lists_its_columns() {
        assert_eq!(
            format("create table t (id int not null, name varchar(20), primary key (id)) engine=InnoDB"),
            "CREATE TABLE t (\n  id INT NOT NULL,\n  name VARCHAR(20),\n  PRIMARY KEY (id)\n) ENGINE = InnoDB"
        );
    }

    #[test]
    fn left_joins_and_functions() {
        assert_eq!(
            format("select left(name, 2) from a left join b using (id) left outer join c on c.x=a.x"),
            "SELECT\n  LEFT(name, 2)\nFROM a\nLEFT JOIN b USING (id)\nLEFT OUTER JOIN c ON c.x = a.x"
        );
    }

    #[test]
    fn delimiter_scripts_are_left_alone() {
        let sql = "DELIMITER $$\nCREATE PROCEDURE p() BEGIN SELECT 1; END$$\nDELIMITER ;";
        assert_eq!(format(sql), sql);
    }

    /// Formatting changes only whitespace and the case of keywords.
    #[test]
    fn the_tokens_stay_the_same() {
        let sql = "insert into `t``x` (a,b) values (1,'it''s; -- no'),(-2, x'FF') on duplicate key update b=values(b);
\n                   select /*!40101 sql_no_cache */ a<=>b, c->>'$.k', :=1, -- note
 e||f from t where a not in (select 1 union all select 2) # end
;
\n                   update t set a=a- -1 where b like '%;%' and c is null";
        let shape = |text: &str| -> Vec<String> {
            super::super::tokens::tokenize(text)
                .into_iter()
                .filter(|t| t.kind != TokenKind::Whitespace)
                .map(|t| {
                    let s = &text[t.start..t.end];
                    if t.kind == TokenKind::Keyword {
                        s.to_ascii_uppercase()
                    } else {
                        s.to_owned()
                    }
                })
                .collect()
        };
        let formatted = format(sql);
        assert_eq!(shape(&formatted), shape(sql), "{formatted}");
        assert_eq!(super::super::split::split(&formatted).len(), 3);
    }

    #[test]
    fn formatting_twice_changes_nothing() {
        let once = format("select a,b from t where x=1 and y in (1,2) order by a");
        assert_eq!(format(&once), once);
    }

    /// The text without the space between tokens, in one case.
    fn tokens(sql: &str, syntax: SqlSyntax) -> Vec<String> {
        crate::sql::tokens::tokenize_with(sql, syntax)
            .into_iter()
            .filter(|t| t.kind != TokenKind::Whitespace)
            .map(|t| sql[t.start..t.end].to_lowercase())
            .collect()
    }

    #[test]
    fn operators_stay_whole() {
        for expression in [
            "a::text",
            "'{}'::jsonb @> b",
            "a <@ b",
            "a #>> '{x}'",
            "a !~* b",
            "a ~~ b",
            "a @@ b",
            "a <-> b",
            "f(x => 1)",
            "a -|- b",
            "a >>= b",
            "a[1:2]",
            "a = :limit",
            "a = :id",
            "a = -1",
            "2 * -1",
        ] {
            let sql = format!("SELECT {expression} FROM t");
            assert_eq!(
                format_with(&sql, SqlSyntax::Postgres),
                format!("SELECT\n  {}\nFROM t", expression.replace("text", "TEXT"))
            );
        }
        for sql in [
            "SELECT - -1",
            "SELECT 1 - - -a",
            "SELECT 1 -\n-- one\n1",
            "SELECT - /* a */ 1",
            "SELECT a=-1, b*-1, c<-1",
            "SELECT @a := 1, a->>'$.b', a<=>b, a||b, a&&b, !a",
        ] {
            for syntax in [
                SqlSyntax::MySql,
                SqlSyntax::Postgres,
                SqlSyntax::Sqlite,
                SqlSyntax::TSql,
            ] {
                assert_eq!(
                    tokens(&format_with(sql, syntax), syntax),
                    tokens(sql, syntax)
                );
            }
        }
    }

    /// Table names can depend on capitals, and a word after a dot is a name.
    #[test]
    fn names_that_are_keywords_stay_as_written() {
        assert_eq!(
            format("select status.date, l.order from status join view on l.key = 1, event e where l.limit > 1"),
            "SELECT\n  status.date,\n  l.order\nFROM status\nJOIN view ON l.key = 1, event e\nWHERE l.limit > 1"
        );
        assert_eq!(
            format("insert into comment values (1); update time set a = 1"),
            "INSERT INTO comment\nVALUES (1);\n\nUPDATE time\nSET\n  a = 1"
        );
    }
}
