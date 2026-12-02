//! A small SQL tokenizer for MariaDB and MySQL. It never fails: anything
//! unknown becomes an operator token, and unterminated strings and comments
//! run to the end of the text, so it can color text while it is typed.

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

pub fn is_keyword(word: &str) -> bool {
    KEYWORDS
        .binary_search(&word.to_ascii_uppercase().as_str())
        .is_ok()
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

pub fn tokenize(text: &str) -> Vec<Token> {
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
            '#' => {
                i = line_end(&chars, i);
                TokenKind::Comment
            }
            // MySQL needs a space or control character after `--`.
            '-' if char_at(i + 1) == Some('-')
                && char_at(i + 2).is_none_or(|c| c.is_whitespace() || c.is_control()) =>
            {
                i = line_end(&chars, i);
                TokenKind::Comment
            }
            '/' if char_at(i + 1) == Some('*') => {
                i += 2;
                while i < chars.len() && !(char_at(i) == Some('*') && char_at(i + 1) == Some('/')) {
                    i += 1;
                }
                i = (i + 2).min(chars.len());
                TokenKind::Comment
            }
            '\'' | '"' => {
                i = quoted_end(&chars, i, c, true);
                TokenKind::String
            }
            '`' => {
                i = quoted_end(&chars, i, '`', false);
                TokenKind::QuotedIdentifier
            }
            '@' => {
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
                if char_at(i).is_some_and(is_word_char) {
                    while char_at(i).is_some_and(is_word_char) {
                        i += 1;
                    }
                    TokenKind::Identifier
                } else {
                    TokenKind::Number
                }
            }
            c if is_word_char(c) => {
                while char_at(i).is_some_and(is_word_char) {
                    i += 1;
                }
                if is_keyword(&text[byte_at(start)..byte_at(i)]) {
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
        let mut sorted = KEYWORDS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted, KEYWORDS);
        assert!(KEYWORDS.iter().all(|k| k.to_ascii_uppercase() == *k));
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
