//! A small SQL tokenizer for MariaDB and MySQL, and with [`SqlSyntax`] for
//! PostgreSQL, SQLite and SQL Server. It never fails: anything unknown becomes an
//! operator token, and unterminated strings and comments run to the end of
//! the text, so it can color text while it is typed.

use super::SqlSyntax;

/// What a token is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Whitespace,
    Keyword,
    Identifier,
    /// `` `name` ``
    QuotedIdentifier,
    /// `'text'` or `"text"`
    String,
    Number,
    /// `-- …`, `# …` and `/* … */`
    Comment,
    /// `@name` and `@@name`
    Variable,
    Operator,
}

/// A token as a byte range of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
}

/// Reserved and common words, upper case and sorted for binary search.
pub(crate) const KEYWORDS: &[&str] = &[
    "ADD",
    "AFTER",
    "ALL",
    "ALTER",
    "ANALYZE",
    "AND",
    "AS",
    "ASC",
    "AUTO_INCREMENT",
    "BEGIN",
    "BETWEEN",
    "BIGINT",
    "BINARY",
    "BLOB",
    "BOOLEAN",
    "BOTH",
    "BY",
    "CALL",
    "CASCADE",
    "CASE",
    "CHANGE",
    "CHAR",
    "CHARACTER",
    "CHARSET",
    "CHECK",
    "COLLATE",
    "COLUMN",
    "COLUMNS",
    "COMMENT",
    "COMMIT",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "DATABASE",
    "DATABASES",
    "DATE",
    "DATETIME",
    "DECIMAL",
    "DECLARE",
    "DEFAULT",
    "DELETE",
    "DELIMITER",
    "DESC",
    "DESCRIBE",
    "DISTINCT",
    "DIV",
    "DO",
    "DOUBLE",
    "DROP",
    "DUAL",
    "DUPLICATE",
    "EACH",
    "ELSE",
    "ELSEIF",
    "END",
    "ENGINE",
    "ENUM",
    "ESCAPE",
    "EVENT",
    "EXISTS",
    "EXPLAIN",
    "FALSE",
    "FETCH",
    "FLOAT",
    "FOR",
    "FOREIGN",
    "FROM",
    "FULL",
    "FULLTEXT",
    "FUNCTION",
    "GRANT",
    "GROUP",
    "HAVING",
    "IF",
    "IGNORE",
    "IN",
    "INDEX",
    "INNER",
    "INSERT",
    "INT",
    "INTEGER",
    "INTERVAL",
    "INTO",
    "IS",
    "JOIN",
    "JSON",
    "KEY",
    "KEYS",
    "KILL",
    "LEADING",
    "LEAVE",
    "LEFT",
    "LIKE",
    "LIMIT",
    "LOCK",
    "LONGTEXT",
    "LOOP",
    "MEDIUMINT",
    "MEDIUMTEXT",
    "MOD",
    "MODIFY",
    "NATURAL",
    "NOT",
    "NULL",
    "NUMERIC",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OUT",
    "OUTER",
    "OVER",
    "PARTITION",
    "PRIMARY",
    "PROCEDURE",
    "REFERENCES",
    "REGEXP",
    "RENAME",
    "REPEAT",
    "REPLACE",
    "RESTRICT",
    "RETURN",
    "RETURNS",
    "REVOKE",
    "RIGHT",
    "RLIKE",
    "ROLLBACK",
    "ROW",
    "ROWS",
    "SCHEMA",
    "SELECT",
    "SET",
    "SHOW",
    "SMALLINT",
    "START",
    "STATUS",
    "TABLE",
    "TABLES",
    "TEMPORARY",
    "TEXT",
    "THEN",
    "TIME",
    "TIMESTAMP",
    "TINYINT",
    "TO",
    "TRANSACTION",
    "TRIGGER",
    "TRUE",
    "TRUNCATE",
    "UNION",
    "UNIQUE",
    "UNLOCK",
    "UNSIGNED",
    "UPDATE",
    "USE",
    "USING",
    "VALUES",
    "VARBINARY",
    "VARCHAR",
    "VARIABLES",
    "VIEW",
    "WHEN",
    "WHERE",
    "WHILE",
    "WINDOW",
    "WITH",
    "XOR",
    "YEAR",
    "ZEROFILL",
];

/// The same for Transact-SQL.
pub(crate) const TSQL_KEYWORDS: &[&str] = &[
    "ADD",
    "ALL",
    "ALTER",
    "AND",
    "ANY",
    "APPLY",
    "AS",
    "ASC",
    "AUTHORIZATION",
    "BACKUP",
    "BEGIN",
    "BETWEEN",
    "BIGINT",
    "BINARY",
    "BIT",
    "BREAK",
    "BROWSE",
    "BULK",
    "BY",
    "CASCADE",
    "CASE",
    "CATCH",
    "CHAR",
    "CHECK",
    "CHECKPOINT",
    "CLOSE",
    "CLUSTERED",
    "COLLATE",
    "COLUMN",
    "COLUMNSTORE",
    "COMMIT",
    "COMPUTE",
    "CONSTRAINT",
    "CONTAINS",
    "CONTAINSTABLE",
    "CONTINUE",
    "CREATE",
    "CROSS",
    "CURRENT",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURRENT_USER",
    "CURSOR",
    "DATABASE",
    "DATE",
    "DATETIME",
    "DATETIME2",
    "DATETIMEOFFSET",
    "DBCC",
    "DEALLOCATE",
    "DECIMAL",
    "DECLARE",
    "DEFAULT",
    "DELETE",
    "DENY",
    "DESC",
    "DISABLE",
    "DISTINCT",
    "DISTRIBUTED",
    "DOUBLE",
    "DROP",
    "ELSE",
    "ENABLE",
    "END",
    "ERRLVL",
    "ESCAPE",
    "EXCEPT",
    "EXEC",
    "EXECUTE",
    "EXISTS",
    "EXIT",
    "EXTERNAL",
    "FETCH",
    "FILE",
    "FILLFACTOR",
    "FLOAT",
    "FOR",
    "FOREIGN",
    "FREETEXT",
    "FREETEXTTABLE",
    "FROM",
    "FULL",
    "FUNCTION",
    "GEOGRAPHY",
    "GEOMETRY",
    "GO",
    "GOTO",
    "GRANT",
    "GROUP",
    "HAVING",
    "HIERARCHYID",
    "HOLDLOCK",
    "IDENTITY",
    "IDENTITYCOL",
    "IDENTITY_INSERT",
    "IF",
    "IMAGE",
    "IN",
    "INCLUDE",
    "INDEX",
    "INNER",
    "INSERT",
    "INT",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "JSON",
    "KEY",
    "KILL",
    "LEFT",
    "LIKE",
    "LINENO",
    "LOAD",
    "LOGIN",
    "MERGE",
    "MONEY",
    "NATIONAL",
    "NCHAR",
    "NEXT",
    "NOCHECK",
    "NOCOUNT",
    "NOLOCK",
    "NONCLUSTERED",
    "NOT",
    "NTEXT",
    "NULL",
    "NUMERIC",
    "NVARCHAR",
    "OF",
    "OFF",
    "OFFSET",
    "OFFSETS",
    "ON",
    "ONLY",
    "OPEN",
    "OPENDATASOURCE",
    "OPENJSON",
    "OPENQUERY",
    "OPENROWSET",
    "OPENXML",
    "OPTION",
    "OR",
    "ORDER",
    "OUT",
    "OUTER",
    "OUTPUT",
    "OVER",
    "PARTITION",
    "PERCENT",
    "PIVOT",
    "PLAN",
    "PRIMARY",
    "PRINT",
    "PROC",
    "PROCEDURE",
    "PUBLIC",
    "RAISERROR",
    "READ",
    "READTEXT",
    "REAL",
    "RECONFIGURE",
    "REFERENCES",
    "REPLICATION",
    "RESTORE",
    "RESTRICT",
    "RETURN",
    "RETURNS",
    "REVERT",
    "REVOKE",
    "RIGHT",
    "ROLLBACK",
    "ROW",
    "ROWCOUNT",
    "ROWGUIDCOL",
    "ROWS",
    "ROWVERSION",
    "RULE",
    "SAVE",
    "SCHEMA",
    "SELECT",
    "SEQUENCE",
    "SESSION_USER",
    "SET",
    "SETUSER",
    "SHUTDOWN",
    "SMALLDATETIME",
    "SMALLINT",
    "SMALLMONEY",
    "SOME",
    "SPARSE",
    "SQL_VARIANT",
    "STATISTICS",
    "SYNONYM",
    "SYSTEM_USER",
    "TABLE",
    "TABLESAMPLE",
    "TEXT",
    "TEXTSIZE",
    "THEN",
    "THROW",
    "TIME",
    "TIMESTAMP",
    "TINYINT",
    "TO",
    "TOP",
    "TRAN",
    "TRANSACTION",
    "TRIGGER",
    "TRUNCATE",
    "TRY",
    "TSEQUAL",
    "TYPE",
    "UNION",
    "UNIQUE",
    "UNIQUEIDENTIFIER",
    "UNPIVOT",
    "UPDATE",
    "UPDATETEXT",
    "USE",
    "USER",
    "VALUES",
    "VARBINARY",
    "VARCHAR",
    "VARYING",
    "VECTOR",
    "VIEW",
    "WAITFOR",
    "WHEN",
    "WHERE",
    "WHILE",
    "WITH",
    "WITHIN",
    "WRITETEXT",
    "XML",
];

/// The keywords of `syntax`.
pub(crate) fn keywords(syntax: SqlSyntax) -> &'static [&'static str] {
    match syntax {
        SqlSyntax::TSql => TSQL_KEYWORDS,
        _ => KEYWORDS,
    }
}

pub fn is_keyword(word: &str, syntax: SqlSyntax) -> bool {
    keywords(syntax)
        .binary_search(&word.to_ascii_uppercase().as_str())
        .is_ok()
}

/// True for `/*! … */` and MariaDB's `/*M! … */`: code for the server.
pub fn is_executable_comment(comment: &str) -> bool {
    ["/*!", "/*M!", "/*m!"]
        .iter()
        .any(|start| comment.starts_with(start))
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The tokens of MySQL text.
pub fn tokenize(text: &str) -> Vec<Token> {
    tokenize_with(text, SqlSyntax::MySql)
}

/// The end of a `$tag$ … $tag$` string starting at `i`, if one starts.
fn dollar_quoted_end(chars: &[(usize, char)], i: usize) -> Option<usize> {
    // `$1` is a parameter, not a quote.
    if chars.get(i + 1).is_some_and(|(_, c)| c.is_ascii_digit()) {
        return None;
    }
    let mut k = i + 1;
    while chars
        .get(k)
        .is_some_and(|(_, c)| c.is_alphanumeric() || *c == '_')
    {
        k += 1;
    }
    if chars.get(k).map(|(_, c)| *c) != Some('$') {
        return None;
    }
    let tag: Vec<char> = chars[i..=k].iter().map(|(_, c)| *c).collect();
    let mut j = k + 1;
    while j + tag.len() <= chars.len() {
        if chars[j..j + tag.len()]
            .iter()
            .map(|(_, c)| *c)
            .eq(tag.iter().copied())
        {
            return Some(j + tag.len());
        }
        j += 1;
    }
    Some(chars.len())
}

/// The tokens of text in `syntax`.
pub fn tokenize_with(text: &str, syntax: SqlSyntax) -> Vec<Token> {
    let mysql = syntax == SqlSyntax::MySql;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let byte_at = |i: usize| chars.get(i).map_or(text.len(), |(b, _)| *b);
    let char_at = |i: usize| chars.get(i).map(|(_, c)| *c);
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i].1;
        let start = i;
        let kind = match c {
            c if c.is_whitespace() => {
                while char_at(i).is_some_and(char::is_whitespace) {
                    i += 1;
                }
                TokenKind::Whitespace
            }
            '#' if mysql => {
                i = line_end(&chars, i);
                TokenKind::Comment
            }
            // MySQL needs a space or control character after `--`.
            '-' if char_at(i + 1) == Some('-')
                && (!mysql
                    || char_at(i + 2).is_none_or(|c| c.is_whitespace() || c.is_control())) =>
            {
                i = line_end(&chars, i);
                TokenKind::Comment
            }
            '/' if char_at(i + 1) == Some('*') => {
                i += 2;
                let mut depth = 1;
                while i < chars.len() && depth > 0 {
                    match (char_at(i), char_at(i + 1)) {
                        (Some('*'), Some('/')) => {
                            depth -= 1;
                            i += 2;
                        }
                        // MySQL and SQLite know no comments in comments.
                        (Some('/'), Some('*'))
                            if matches!(syntax, SqlSyntax::Postgres | SqlSyntax::TSql) =>
                        {
                            depth += 1;
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
                TokenKind::Comment
            }
            '\'' | '"' if mysql => {
                i = quoted_end(&chars, i, c, true);
                TokenKind::String
            }
            '\'' => {
                i = quoted_end(&chars, i, c, false);
                TokenKind::String
            }
            '"' => {
                i = quoted_end(&chars, i, '"', false);
                TokenKind::QuotedIdentifier
            }
            '[' if syntax == SqlSyntax::Sqlite => {
                while i < chars.len() && chars[i].1 != ']' {
                    i += 1;
                }
                i = (i + 1).min(chars.len());
                TokenKind::QuotedIdentifier
            }
            // A doubled `]` stays inside.
            '[' if syntax == SqlSyntax::TSql => {
                i = quoted_end(&chars, i, ']', false);
                TokenKind::QuotedIdentifier
            }
            // `N'…'`.
            'N' | 'n'
                if syntax == SqlSyntax::TSql
                    && char_at(i + 1) == Some('\'')
                    && (i == 0 || !is_word_char(chars[i - 1].1)) =>
            {
                i = quoted_end(&chars, i + 1, '\'', false);
                TokenKind::String
            }
            // `#temp` and `##global` tables.
            '#' if syntax == SqlSyntax::TSql => {
                while char_at(i).is_some_and(|c| is_word_char(c) || matches!(c, '#' | '@')) {
                    i += 1;
                }
                TokenKind::Identifier
            }
            '@' if syntax == SqlSyntax::TSql => {
                while char_at(i).is_some_and(|c| is_word_char(c) || matches!(c, '#' | '@')) {
                    i += 1;
                }
                TokenKind::Variable
            }
            '$' if syntax == SqlSyntax::Postgres && dollar_quoted_end(&chars, i).is_some() => {
                i = dollar_quoted_end(&chars, i).unwrap_or(chars.len());
                TokenKind::String
            }
            // `E'…'` strings of PostgreSQL know backslash escapes.
            'E' | 'e'
                if syntax == SqlSyntax::Postgres
                    && char_at(i + 1) == Some('\'')
                    && (i == 0 || !is_word_char(chars[i - 1].1)) =>
            {
                i = quoted_end(&chars, i + 1, '\'', true);
                TokenKind::String
            }
            '`' if syntax != SqlSyntax::TSql => {
                i = quoted_end(&chars, i, '`', false);
                TokenKind::QuotedIdentifier
            }
            '@' if mysql => {
                i += 1;
                if char_at(i) == Some('@') {
                    i += 1;
                }
                match char_at(i) {
                    Some(q @ ('`' | '\'' | '"')) => i = quoted_end(&chars, i, q, q != '`'),
                    _ => {
                        while char_at(i).is_some_and(|c| is_word_char(c) || c == '.') {
                            i += 1;
                        }
                    }
                }
                TokenKind::Variable
            }
            c if c.is_ascii_digit()
                || (c == '.' && char_at(i + 1).is_some_and(|d| d.is_ascii_digit())) =>
            {
                i = number_end(&chars, i);
                // `1abc` is an identifier in MySQL.
                if syntax != SqlSyntax::TSql && char_at(i).is_some_and(is_word_char) {
                    while char_at(i).is_some_and(is_word_char) {
                        i += 1;
                    }
                    TokenKind::Identifier
                } else {
                    TokenKind::Number
                }
            }
            c if is_word_char(c) && (mysql || c != '$') => {
                let tsql = syntax == SqlSyntax::TSql;
                while char_at(i)
                    .is_some_and(|c| is_word_char(c) || (tsql && matches!(c, '#' | '@')))
                {
                    i += 1;
                }
                if is_keyword(&text[byte_at(start)..byte_at(i)], syntax) {
                    TokenKind::Keyword
                } else {
                    TokenKind::Identifier
                }
            }
            _ => {
                i += 1;
                TokenKind::Operator
            }
        };
        tokens.push(Token {
            kind,
            start: byte_at(start),
            end: byte_at(i),
        });
    }
    tokens
}

/// Index after the last character of the line (the line break stays out).
fn line_end(chars: &[(usize, char)], mut i: usize) -> usize {
    while i < chars.len() && chars[i].1 != '\n' {
        i += 1;
    }
    i
}

/// Index after a quoted run that starts at `i`. A doubled quote stays
/// inside; with `backslash`, so does a quote after a backslash.
fn quoted_end(chars: &[(usize, char)], start: usize, quote: char, backslash: bool) -> usize {
    let mut i = start + 1;
    while i < chars.len() {
        let c = chars[i].1;
        if backslash && c == '\\' {
            i += 2;
        } else if c == quote {
            if chars.get(i + 1).is_some_and(|(_, next)| *next == quote) {
                i += 2;
            } else {
                return i + 1;
            }
        } else {
            i += 1;
        }
    }
    chars.len()
}

fn number_end(chars: &[(usize, char)], start: usize) -> usize {
    let at = |i: usize| chars.get(i).map(|(_, c)| *c);
    let mut i = start;
    if at(i) == Some('0') && matches!(at(i + 1), Some('x' | 'X' | 'b' | 'B')) {
        i += 2;
        while at(i).is_some_and(|c| c.is_ascii_hexdigit()) {
            i += 1;
        }
        return i;
    }
    while at(i).is_some_and(|c| c.is_ascii_digit()) {
        i += 1;
    }
    if at(i) == Some('.') {
        i += 1;
        while at(i).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
        }
    }
    if matches!(at(i), Some('e' | 'E'))
        && (at(i + 1).is_some_and(|c| c.is_ascii_digit())
            || (matches!(at(i + 1), Some('+' | '-'))
                && at(i + 2).is_some_and(|c| c.is_ascii_digit())))
    {
        i += 2;
        while at(i).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
        }
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(TokenKind, &str)> {
        tokenize(text)
            .into_iter()
            .filter(|t| t.kind != TokenKind::Whitespace)
            .map(|t| (t.kind, &text[t.start..t.end]))
            .collect()
    }

    #[test]
    fn keywords_are_sorted_and_upper_case() {
        for keywords in [KEYWORDS, TSQL_KEYWORDS] {
            let mut sorted = keywords.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted, keywords);
            assert!(keywords.iter().all(|k| k.to_ascii_uppercase() == *k));
        }
    }

    #[test]
    fn transact_sql() {
        use TokenKind::*;
        let text = "SELECT [a]]b], N'it''s', \"q\", @x, @@ROWCOUNT, 0xAB FROM #t -- c\n/* a /* b */ c */ `";
        let seen: Vec<(TokenKind, &str)> = tokenize_with(text, SqlSyntax::TSql)
            .into_iter()
            .filter(|t| t.kind != Whitespace && &text[t.start..t.end] != ",")
            .map(|t| (t.kind, &text[t.start..t.end]))
            .collect();
        assert_eq!(
            seen,
            [
                (Keyword, "SELECT"),
                (QuotedIdentifier, "[a]]b]"),
                (String, "N'it''s'"),
                (QuotedIdentifier, "\"q\""),
                (Variable, "@x"),
                (Variable, "@@ROWCOUNT"),
                (Number, "0xAB"),
                (Keyword, "FROM"),
                (Identifier, "#t"),
                (Comment, "-- c"),
                (Comment, "/* a /* b */ c */"),
                (Operator, "`"),
            ]
        );
    }

    #[test]
    fn a_select() {
        use TokenKind::*;
        assert_eq!(
            kinds("select `a``b`, 'it''s', \"x\\\"y\" from t1 where n>=1.5e3 -- c\n"),
            vec![
                (Keyword, "select"),
                (QuotedIdentifier, "`a``b`"),
                (Operator, ","),
                (String, "'it''s'"),
                (Operator, ","),
                (String, "\"x\\\"y\""),
                (Keyword, "from"),
                (Identifier, "t1"),
                (Keyword, "where"),
                (Identifier, "n"),
                (Operator, ">"),
                (Operator, "="),
                (Number, "1.5e3"),
                (Comment, "-- c"),
            ]
        );
    }

    #[test]
    fn comments_variables_and_numbers() {
        use TokenKind::*;
        assert_eq!(
            kinds("/* a */ # b\n@x @@global.y 0xFF .5 1abc a--b"),
            vec![
                (Comment, "/* a */"),
                (Comment, "# b"),
                (Variable, "@x"),
                (Variable, "@@global.y"),
                (Number, "0xFF"),
                (Number, ".5"),
                (Identifier, "1abc"),
                (Identifier, "a"),
                (Operator, "-"),
                (Operator, "-"),
                (Identifier, "b"),
            ]
        );
    }

    #[test]
    fn unterminated_runs_to_the_end_and_unicode_works() {
        use TokenKind::*;
        assert_eq!(kinds("'abc"), vec![(String, "'abc")]);
        assert_eq!(kinds("/* x"), vec![(Comment, "/* x")]);
        assert_eq!(
            kinds("SELECT zażółć FROM łąka"),
            vec![
                (Keyword, "SELECT"),
                (Identifier, "zażółć"),
                (Keyword, "FROM"),
                (Identifier, "łąka"),
            ]
        );
        let text = "a 'ż' b";
        let tokens = tokenize(text);
        assert_eq!(tokens.last().unwrap().end, text.len());
    }
}
