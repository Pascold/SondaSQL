//! Name completion for the editor: the word before the cursor completed
//! with tables, columns, functions and keywords; after `table.` (or an
//! alias) only that table's columns, after `database.` its tables.

use super::split::{pieces, statement_at};
use super::tokens::{keywords, tokenize_with, Token, TokenKind};
use super::SqlSyntax;

/// Tables and columns of the database the editor runs in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names {
    pub tables: Vec<String>,
    /// (table, column) pairs.
    pub columns: Vec<(String, String)>,
}

impl Names {
    /// Builds the names from (table, column) pairs as the server lists
    /// them (by table).
    pub fn from_columns(columns: Vec<(String, String)>) -> Self {
        let mut tables: Vec<String> = Vec::new();
        for (table, _) in &columns {
            if tables.last() != Some(table) {
                tables.push(table.clone());
            }
        }
        tables.sort_by_key(|t| t.to_lowercase());
        tables.dedup();
        Self { tables, columns }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Table,
    Column,
    Function,
    Keyword,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Suggestion {
    /// Shown in the list.
    pub label: String,
    /// Inserted in place of the word.
    pub text: String,
    pub kind: Kind,
    /// The table of a column, where the statement uses several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// What completion knows besides the text.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// Tables and columns of the database the editor runs in.
    pub names: &'a Names,
    pub syntax: SqlSyntax,
    /// The schema of `names`, where a table of it is only found with the
    /// schema before its name.
    pub schema: Option<&'a str>,
    /// Other databases (or schemas) the text names before a dot, and their
    /// names, for `other.table`, `other.table.column` and the columns of
    /// `FROM other.table alias`.
    pub others: &'a [(&'a str, &'a Names)],
}

/// Functions offered after a few letters, by database. Only those that
/// change nothing: reading a long result stops only if all its functions
/// are here (see `run::stop_reading_at`), and stopping undoes the statement.
/// So no `nextval`, `set_config`, `pg_advisory_lock` or `get_lock`.
const COMMON_FUNCTIONS: &[&str] = &[
    "ABS",
    "AVG",
    "CAST",
    "COALESCE",
    "COUNT",
    "CUME_DIST",
    "DENSE_RANK",
    "FIRST_VALUE",
    "LAG",
    "LAST_VALUE",
    "LEAD",
    "LENGTH",
    "LOWER",
    "LTRIM",
    "MAX",
    "MIN",
    "NTH_VALUE",
    "NTILE",
    "NULLIF",
    "PERCENT_RANK",
    "RANK",
    "REPLACE",
    "ROUND",
    "ROW_NUMBER",
    "RTRIM",
    "SIGN",
    "SUBSTRING",
    "SUM",
    "TRIM",
    "UPPER",
];
const MYSQL_FUNCTIONS: &[&str] = &[
    "ACOS",
    "ADDDATE",
    "ADDTIME",
    "ASCII",
    "ASIN",
    "ATAN",
    "ATAN2",
    "BIN",
    "BIT_AND",
    "BIT_COUNT",
    "BIT_LENGTH",
    "BIT_OR",
    "BIT_XOR",
    "CEIL",
    "CEILING",
    "CHAR",
    "CHARACTER_LENGTH",
    "CHAR_LENGTH",
    "CONCAT",
    "CONCAT_WS",
    "CONV",
    "CONVERT",
    "CONVERT_TZ",
    "COS",
    "COT",
    "CRC32",
    "CURDATE",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURTIME",
    "DATE",
    "DATEDIFF",
    "DATE_ADD",
    "DATE_FORMAT",
    "DATE_SUB",
    "DAY",
    "DAYNAME",
    "DAYOFMONTH",
    "DAYOFWEEK",
    "DAYOFYEAR",
    "DEGREES",
    "ELT",
    "EXP",
    "EXTRACT",
    "FIELD",
    "FIND_IN_SET",
    "FLOOR",
    "FORMAT",
    "FROM_BASE64",
    "FROM_DAYS",
    "FROM_UNIXTIME",
    "GREATEST",
    "GROUP_CONCAT",
    "HEX",
    "HOUR",
    "IF",
    "IFNULL",
    "INET6_ATON",
    "INET6_NTOA",
    "INET_ATON",
    "INET_NTOA",
    "INSTR",
    "ISNULL",
    "JSON_ARRAY",
    "JSON_ARRAYAGG",
    "JSON_CONTAINS",
    "JSON_CONTAINS_PATH",
    "JSON_DEPTH",
    "JSON_EXTRACT",
    "JSON_KEYS",
    "JSON_LENGTH",
    "JSON_MERGE_PATCH",
    "JSON_MERGE_PRESERVE",
    "JSON_OBJECT",
    "JSON_OBJECTAGG",
    "JSON_QUOTE",
    "JSON_REMOVE",
    "JSON_REPLACE",
    "JSON_SEARCH",
    "JSON_SET",
    "JSON_TYPE",
    "JSON_UNQUOTE",
    "JSON_VALID",
    "JSON_VALUE",
    "LAST_DAY",
    "LAST_INSERT_ID",
    "LCASE",
    "LEAST",
    "LEFT",
    "LN",
    "LOCATE",
    "LOG",
    "LOG10",
    "LOG2",
    "LPAD",
    "LTRIM",
    "MAKEDATE",
    "MAKETIME",
    "MD5",
    "MICROSECOND",
    "MID",
    "MINUTE",
    "MOD",
    "MONTH",
    "MONTHNAME",
    "NOW",
    "OCT",
    "PERIOD_ADD",
    "PERIOD_DIFF",
    "PI",
    "POSITION",
    "POW",
    "POWER",
    "QUARTER",
    "QUOTE",
    "RADIANS",
    "RAND",
    "REGEXP_INSTR",
    "REGEXP_LIKE",
    "REGEXP_REPLACE",
    "REGEXP_SUBSTR",
    "REPEAT",
    "REVERSE",
    "RIGHT",
    "RPAD",
    "RTRIM",
    "SECOND",
    "SEC_TO_TIME",
    "SHA",
    "SHA1",
    "SHA2",
    "SIN",
    "SOUNDEX",
    "SPACE",
    "SQRT",
    "STD",
    "STDDEV",
    "STDDEV_POP",
    "STDDEV_SAMP",
    "STRCMP",
    "STR_TO_DATE",
    "SUBDATE",
    "SUBSTR",
    "SUBSTRING",
    "SUBSTRING_INDEX",
    "SUBTIME",
    "SYSDATE",
    "TAN",
    "TIME",
    "TIMEDIFF",
    "TIMESTAMP",
    "TIMESTAMPADD",
    "TIMESTAMPDIFF",
    "TIME_FORMAT",
    "TIME_TO_SEC",
    "TO_BASE64",
    "TO_DAYS",
    "TO_SECONDS",
    "UCASE",
    "UNHEX",
    "UNIX_TIMESTAMP",
    "UTC_DATE",
    "UTC_TIME",
    "UTC_TIMESTAMP",
    "UUID",
    "VARIANCE",
    "VAR_POP",
    "VAR_SAMP",
    "VERSION",
    "WEEK",
    "WEEKDAY",
    "WEEKOFYEAR",
    "YEAR",
    "YEARWEEK",
];
const POSTGRES_FUNCTIONS: &[&str] = &[
    "ACOS",
    "AGE",
    "ARRAY_AGG",
    "ARRAY_APPEND",
    "ARRAY_CAT",
    "ARRAY_LENGTH",
    "ARRAY_LOWER",
    "ARRAY_POSITION",
    "ARRAY_POSITIONS",
    "ARRAY_PREPEND",
    "ARRAY_REMOVE",
    "ARRAY_REPLACE",
    "ARRAY_TO_JSON",
    "ARRAY_TO_STRING",
    "ARRAY_UPPER",
    "ASCII",
    "ASIN",
    "ATAN",
    "ATAN2",
    "BIT_AND",
    "BIT_LENGTH",
    "BIT_OR",
    "BOOL_AND",
    "BOOL_OR",
    "BTRIM",
    "CARDINALITY",
    "CBRT",
    "CEIL",
    "CEILING",
    "CHAR_LENGTH",
    "CHR",
    "CLOCK_TIMESTAMP",
    "CONCAT",
    "CONCAT_WS",
    "CORR",
    "COS",
    "COT",
    "COVAR_POP",
    "COVAR_SAMP",
    "CURRENT_DATABASE",
    "CURRENT_SCHEMA",
    "DATE_BIN",
    "DATE_PART",
    "DATE_TRUNC",
    "DECODE",
    "DEGREES",
    "DIV",
    "ENCODE",
    "EVERY",
    "EXP",
    "EXTRACT",
    "FLOOR",
    "FORMAT",
    "FORMAT_TYPE",
    "GENERATE_SERIES",
    "GEN_RANDOM_UUID",
    "GREATEST",
    "HOST",
    "INITCAP",
    "INT4RANGE",
    "INT8RANGE",
    "ISFINITE",
    "JSONB_AGG",
    "JSONB_ARRAY_ELEMENTS",
    "JSONB_ARRAY_ELEMENTS_TEXT",
    "JSONB_ARRAY_LENGTH",
    "JSONB_BUILD_ARRAY",
    "JSONB_BUILD_OBJECT",
    "JSONB_EACH",
    "JSONB_EACH_TEXT",
    "JSONB_EXTRACT_PATH",
    "JSONB_EXTRACT_PATH_TEXT",
    "JSONB_OBJECT_AGG",
    "JSONB_OBJECT_KEYS",
    "JSONB_PATH_EXISTS",
    "JSONB_PATH_QUERY",
    "JSONB_PRETTY",
    "JSONB_SET",
    "JSONB_STRIP_NULLS",
    "JSONB_TYPEOF",
    "JSON_AGG",
    "JSON_ARRAY_ELEMENTS",
    "JSON_ARRAY_ELEMENTS_TEXT",
    "JSON_ARRAY_LENGTH",
    "JSON_BUILD_ARRAY",
    "JSON_BUILD_OBJECT",
    "JSON_EACH",
    "JSON_EACH_TEXT",
    "JSON_EXTRACT_PATH",
    "JSON_EXTRACT_PATH_TEXT",
    "JSON_OBJECT_AGG",
    "JSON_OBJECT_KEYS",
    "JSON_TYPEOF",
    "JUSTIFY_DAYS",
    "JUSTIFY_HOURS",
    "JUSTIFY_INTERVAL",
    "LEAST",
    "LEFT",
    "LN",
    "LOG",
    "LOWER_INC",
    "LPAD",
    "MAKE_DATE",
    "MAKE_INTERVAL",
    "MAKE_TIME",
    "MAKE_TIMESTAMP",
    "MAKE_TIMESTAMPTZ",
    "MASKLEN",
    "MD5",
    "MOD",
    "NOW",
    "NUMRANGE",
    "OCTET_LENGTH",
    "OVERLAY",
    "PERCENTILE_CONT",
    "PERCENTILE_DISC",
    "PG_COLUMN_SIZE",
    "PG_DATABASE_SIZE",
    "PG_GET_CONSTRAINTDEF",
    "PG_GET_FUNCTIONDEF",
    "PG_GET_INDEXDEF",
    "PG_GET_VIEWDEF",
    "PG_INDEXES_SIZE",
    "PG_RELATION_SIZE",
    "PG_SIZE_PRETTY",
    "PG_TABLE_SIZE",
    "PG_TOTAL_RELATION_SIZE",
    "PG_TYPEOF",
    "PI",
    "PLAINTO_TSQUERY",
    "POSITION",
    "POWER",
    "QUOTE_IDENT",
    "QUOTE_LITERAL",
    "RADIANS",
    "RANDOM",
    "REGEXP_COUNT",
    "REGEXP_LIKE",
    "REGEXP_MATCH",
    "REGEXP_MATCHES",
    "REGEXP_REPLACE",
    "REGEXP_SPLIT_TO_ARRAY",
    "REGEXP_SPLIT_TO_TABLE",
    "REGEXP_SUBSTR",
    "REPEAT",
    "REVERSE",
    "RIGHT",
    "ROW_TO_JSON",
    "RPAD",
    "SCALE",
    "SHA256",
    "SIMILARITY",
    "SIN",
    "SPLIT_PART",
    "SQRT",
    "STARTS_WITH",
    "STATEMENT_TIMESTAMP",
    "STDDEV",
    "STDDEV_POP",
    "STDDEV_SAMP",
    "STRING_AGG",
    "STRING_TO_ARRAY",
    "STRING_TO_TABLE",
    "STRPOS",
    "SUBSTR",
    "SUBSTRING",
    "TAN",
    "TIMEOFDAY",
    "TO_CHAR",
    "TO_DATE",
    "TO_HEX",
    "TO_JSON",
    "TO_JSONB",
    "TO_NUMBER",
    "TO_TIMESTAMP",
    "TO_TSQUERY",
    "TO_TSVECTOR",
    "TRANSACTION_TIMESTAMP",
    "TRANSLATE",
    "TRIM_ARRAY",
    "TRUNC",
    "TSRANGE",
    "TSTZRANGE",
    "TS_HEADLINE",
    "TS_RANK",
    "UNNEST",
    "VARIANCE",
    "VAR_POP",
    "VAR_SAMP",
    "WEBSEARCH_TO_TSQUERY",
    "WIDTH_BUCKET",
];
const SQLITE_FUNCTIONS: &[&str] = &[
    "ACOS",
    "ASIN",
    "ATAN",
    "ATAN2",
    "CEIL",
    "CEILING",
    "CHANGES",
    "CHAR",
    "CONCAT",
    "CONCAT_WS",
    "COS",
    "CURRENT_DATE",
    "DATE",
    "DATETIME",
    "DEGREES",
    "EXP",
    "FLOOR",
    "FORMAT",
    "GROUP_CONCAT",
    "HEX",
    "IF",
    "IFNULL",
    "IIF",
    "INSTR",
    "JSON",
    "JSON_ARRAY",
    "JSON_ARRAY_LENGTH",
    "JSON_EACH",
    "JSON_EXTRACT",
    "JSON_GROUP_ARRAY",
    "JSON_GROUP_OBJECT",
    "JSON_INSERT",
    "JSON_OBJECT",
    "JSON_PATCH",
    "JSON_QUOTE",
    "JSON_REMOVE",
    "JSON_REPLACE",
    "JSON_SET",
    "JSON_TREE",
    "JSON_TYPE",
    "JSON_VALID",
    "JULIANDAY",
    "LAST_INSERT_ROWID",
    "LN",
    "LOG",
    "LOG10",
    "LOG2",
    "LTRIM",
    "MOD",
    "OCTET_LENGTH",
    "PI",
    "POW",
    "POWER",
    "PRINTF",
    "QUOTE",
    "RADIANS",
    "RANDOM",
    "RANDOMBLOB",
    "RTRIM",
    "SIN",
    "SOUNDEX",
    "SQLITE_VERSION",
    "SQRT",
    "STRFTIME",
    "SUBSTR",
    "TAN",
    "TIME",
    "TIMEDIFF",
    "TOTAL",
    "TOTAL_CHANGES",
    "TRUNC",
    "TYPEOF",
    "UNHEX",
    "UNICODE",
    "UNIXEPOCH",
    "ZEROBLOB",
];

const TSQL_FUNCTIONS: &[&str] = &[
    "ACOS",
    "APPROX_COUNT_DISTINCT",
    "APP_NAME",
    "ASCII",
    "ASIN",
    "ATAN",
    "ATN2",
    "BINARY_CHECKSUM",
    "BIT_COUNT",
    "CEILING",
    "CHAR",
    "CHARINDEX",
    "CHECKSUM",
    "CHECKSUM_AGG",
    "CHOOSE",
    "COL_LENGTH",
    "COL_NAME",
    "COMPRESS",
    "CONCAT",
    "CONCAT_WS",
    "CONVERT",
    "COS",
    "COT",
    "COUNT_BIG",
    "CURRENT_TIMESTAMP",
    "DATABASEPROPERTYEX",
    "DATALENGTH",
    "DATEADD",
    "DATEDIFF",
    "DATEDIFF_BIG",
    "DATEFROMPARTS",
    "DATENAME",
    "DATEPART",
    "DATETIME2FROMPARTS",
    "DATETIMEFROMPARTS",
    "DATETIMEOFFSETFROMPARTS",
    "DATETRUNC",
    "DATE_BUCKET",
    "DAY",
    "DB_ID",
    "DB_NAME",
    "DECOMPRESS",
    "DEGREES",
    "DIFFERENCE",
    "EOMONTH",
    "ERROR_LINE",
    "ERROR_MESSAGE",
    "ERROR_NUMBER",
    "ERROR_PROCEDURE",
    "ERROR_SEVERITY",
    "ERROR_STATE",
    "EXP",
    "FLOOR",
    "FORMAT",
    "FORMATMESSAGE",
    "GENERATE_SERIES",
    "GETANSINULL",
    "GETDATE",
    "GETUTCDATE",
    "GREATEST",
    "GROUPING",
    "GROUPING_ID",
    "HASHBYTES",
    "HAS_DBACCESS",
    "HAS_PERMS_BY_NAME",
    "HOST_ID",
    "HOST_NAME",
    "IDENT_CURRENT",
    "IDENT_INCR",
    "IDENT_SEED",
    "IIF",
    "INDEX_COL",
    "ISDATE",
    "ISJSON",
    "ISNULL",
    "ISNUMERIC",
    "IS_MEMBER",
    "IS_SRVROLEMEMBER",
    "JSON_ARRAY",
    "JSON_ARRAYAGG",
    "JSON_MODIFY",
    "JSON_OBJECT",
    "JSON_OBJECTAGG",
    "JSON_PATH_EXISTS",
    "JSON_QUERY",
    "JSON_VALUE",
    "LEAST",
    "LEFT",
    "LEN",
    "LOG",
    "LOG10",
    "MONTH",
    "NCHAR",
    "NEWID",
    "OBJECTPROPERTY",
    "OBJECTPROPERTYEX",
    "OBJECT_DEFINITION",
    "OBJECT_ID",
    "OBJECT_NAME",
    "OBJECT_SCHEMA_NAME",
    "OPENJSON",
    "ORIGINAL_LOGIN",
    "PARSE",
    "PARSENAME",
    "PATINDEX",
    "PERCENTILE_CONT",
    "PERCENTILE_DISC",
    "PI",
    "POWER",
    "QUOTENAME",
    "RADIANS",
    "RAND",
    "REGEXP_COUNT",
    "REGEXP_INSTR",
    "REGEXP_LIKE",
    "REGEXP_REPLACE",
    "REGEXP_SUBSTR",
    "REPLICATE",
    "REVERSE",
    "RIGHT",
    "ROWCOUNT_BIG",
    "SCHEMA_ID",
    "SCHEMA_NAME",
    "SCOPE_IDENTITY",
    "SERVERPROPERTY",
    "SIN",
    "SMALLDATETIMEFROMPARTS",
    "SOUNDEX",
    "SPACE",
    "SQL_VARIANT_PROPERTY",
    "SQRT",
    "SQUARE",
    "STATS_DATE",
    "STDEV",
    "STDEVP",
    "STR",
    "STRING_AGG",
    "STRING_ESCAPE",
    "STRING_SPLIT",
    "STUFF",
    "SUSER_SNAME",
    "SWITCHOFFSET",
    "SYSDATETIME",
    "SYSDATETIMEOFFSET",
    "SYSUTCDATETIME",
    "TAN",
    "TIMEFROMPARTS",
    "TODATETIMEOFFSET",
    "TRANSLATE",
    "TRY_CAST",
    "TRY_CONVERT",
    "TRY_PARSE",
    "TYPE_ID",
    "TYPE_NAME",
    "UNICODE",
    "USER_NAME",
    "VAR",
    "VARP",
    "VECTOR_DISTANCE",
    "VECTOR_NORM",
    "XACT_STATE",
    "YEAR",
];

/// Functions that come with most databases, but not with SQL Server.
const NOT_TSQL: &[&str] = &["LENGTH", "NTH_VALUE"];

/// True if `name` is a function that comes with the database: it changes
/// nothing.
pub(super) fn built_in(name: &str, syntax: SqlSyntax) -> bool {
    let name = name.to_ascii_uppercase();
    functions(syntax).contains(&name.as_str())
}

/// The functions of `syntax`, sorted.
fn functions(syntax: SqlSyntax) -> Vec<&'static str> {
    let own = match syntax {
        SqlSyntax::MySql => MYSQL_FUNCTIONS,
        SqlSyntax::Postgres => POSTGRES_FUNCTIONS,
        SqlSyntax::Sqlite => SQLITE_FUNCTIONS,
        SqlSyntax::TSql => TSQL_FUNCTIONS,
    };
    let mut all: Vec<&str> = COMMON_FUNCTIONS.iter().chain(own).copied().collect();
    if syntax == SqlSyntax::TSql {
        all.retain(|name| !NOT_TSQL.contains(name));
    }
    all.sort_unstable();
    all.dedup();
    all
}

/// What can replace the word that ends at the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestions {
    /// Byte range of the word in the text.
    pub start: usize,
    pub end: usize,
    pub items: Vec<Suggestion>,
}

/// Most suggestions shown.
const LIMIT: usize = 50;

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// `name` as it can be typed in MySQL: plain, or in backticks when it
/// needs them.
#[cfg(test)]
fn identifier(name: &str) -> String {
    identifier_in(name, SqlSyntax::MySql)
}

/// `name` as it can be typed: plain, or quoted (backticks in MySQL, double
/// quotes or brackets elsewhere) when it needs it.
fn identifier_in(name: &str, syntax: SqlSyntax) -> String {
    let plain = !name.is_empty()
        && name.chars().all(is_word_char)
        && !name.starts_with(|c: char| c.is_ascii_digit())
        // Unquoted names are folded to lower case in PostgreSQL.
        && (syntax != SqlSyntax::Postgres || !name.chars().any(char::is_uppercase));
    if syntax == SqlSyntax::TSql {
        // A name can be a word of the language there, such as `user`.
        return if plain && !super::tokens::is_keyword(name, syntax) {
            name.to_owned()
        } else {
            format!("[{}]", name.replace(']', "]]"))
        };
    }
    let quote = if syntax == SqlSyntax::MySql { '`' } else { '"' };
    if plain {
        name.to_owned()
    } else {
        let doubled = format!("{quote}{quote}");
        format!("{quote}{}{quote}", name.replace(quote, &doubled))
    }
}

/// The name `head` ends with and where it starts: plain, in backticks, in
/// double quotes or in brackets.
fn last_name_at(head: &str) -> Option<(String, usize)> {
    if let Some(inner) = head.strip_suffix(']') {
        let start = inner.rfind('[')?;
        return Some((inner[start + 1..].replace("]]", "]"), start));
    }
    for quote in ['`', '"'] {
        let Some(inner) = head.strip_suffix(quote) else {
            continue;
        };
        // Back to the opening quote; doubled quotes are part of the name.
        let chars: Vec<(usize, char)> = inner.char_indices().collect();
        let mut i = chars.len();
        while i > 0 {
            i -= 1;
            if chars[i].1 == quote {
                if i > 0 && chars[i - 1].1 == quote {
                    i -= 1;
                    continue;
                }
                let start = chars[i].0;
                let doubled = format!("{quote}{quote}");
                return Some((
                    inner[start + 1..].replace(&doubled, &quote.to_string()),
                    start,
                ));
            }
        }
        return None;
    }
    let name = head
        .rsplit(|c: char| !is_word_char(c))
        .next()
        .unwrap_or_default();
    Some((name.to_owned(), head.len() - name.len()))
}

/// The name of an identifier token, without its quotes.
fn token_name(text: &str, token: &Token) -> String {
    let raw = &text[token.start..token.end];
    match token.kind {
        TokenKind::QuotedIdentifier => {
            let (open, close) = match raw.chars().next() {
                Some('[') => ('[', ']'),
                Some(c) => (c, c),
                None => return String::new(),
            };
            let inner = raw.strip_prefix(open).unwrap_or(raw);
            let inner = inner.strip_suffix(close).unwrap_or(inner);
            inner.replace(&format!("{close}{close}"), &close.to_string())
        }
        _ => raw.to_owned(),
    }
}

/// A table as a statement names it: `database.table alias`.
struct UsedTable {
    /// The database or schema before the dot.
    space: Option<String>,
    table: String,
    alias: Option<String>,
}

/// The databases or schemas that the statement around `cursor` names before
/// its tables, as in `FROM audit.logs l`, each once.
pub fn spaces_used(text: &str, cursor: usize, syntax: SqlSyntax) -> Vec<String> {
    let mut spaces: Vec<String> = Vec::new();
    for space in statement_tables(text, cursor, syntax)
        .into_iter()
        .filter_map(|used| used.space)
    {
        if !spaces.contains(&space) {
            spaces.push(space);
        }
    }
    spaces
}

/// The tables of the statement around `cursor`, as in `FROM customers c`,
/// `JOIN orders AS o` or `UPDATE items i`, in the order the statement names
/// them.
fn statement_tables(text: &str, cursor: usize, syntax: SqlSyntax) -> Vec<UsedTable> {
    let statements = pieces(text, syntax);
    let range = statement_at(&statements, cursor).map_or(0..text.len(), |s| s.start..s.end);
    let sql = &text[range];
    let tokens: Vec<Token> = tokenize_with(sql, syntax)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .collect();
    let word = |i: usize| tokens.get(i).map(|t| &sql[t.start..t.end]);
    let is_name = |i: usize| {
        tokens
            .get(i)
            .is_some_and(|t| matches!(t.kind, TokenKind::Identifier | TokenKind::QuotedIdentifier))
    };
    let starts_list = |w: &str| {
        ["FROM", "JOIN", "UPDATE", "INTO", "STRAIGHT_JOIN"]
            .iter()
            .any(|k| w.eq_ignore_ascii_case(k))
    };

    let mut found = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if !word(i).is_some_and(starts_list) {
            i += 1;
            continue;
        }
        // A list of tables: `name [AS] alias, name [AS] alias …`.
        i += 1;
        loop {
            if !is_name(i) {
                break;
            }
            let mut space = None;
            let mut table = token_name(sql, &tokens[i]);
            i += 1;
            // `database.table`
            if word(i) == Some(".") && is_name(i + 1) {
                space = Some(table);
                table = token_name(sql, &tokens[i + 1]);
                i += 2;
            }
            // `database.schema.table` of SQL Server: the namespace.
            if syntax == SqlSyntax::TSql && word(i) == Some(".") && is_name(i + 1) {
                let database = space.take().unwrap_or_default();
                space = Some(crate::namespace::join(&database, &table));
                table = token_name(sql, &tokens[i + 1]);
                i += 2;
            }
            if word(i).is_some_and(|w| w.eq_ignore_ascii_case("AS")) {
                i += 1;
            }
            let mut alias = None;
            if is_name(i) {
                alias = Some(token_name(sql, &tokens[i]));
                i += 1;
            }
            found.push(UsedTable {
                space,
                table,
                alias,
            });
            if word(i) != Some(",") {
                break;
            }
            i += 1;
        }
    }
    found
}

/// Suggestions for the word before `cursor` (a byte offset) in MySQL. Without
/// a prefix there are suggestions only after `table.` or when `explicit`
/// (Ctrl+Space).
pub fn suggest(text: &str, cursor: usize, names: &Names, explicit: bool) -> Option<Suggestions> {
    let context = Context {
        names,
        syntax: SqlSyntax::MySql,
        schema: None,
        others: &[],
    };
    suggest_in(text, cursor, &context, explicit)
}

/// The name before the dot that ends `head`, if any: `db` of `db.`.
fn qualifier_of(head: &str) -> Option<(String, usize)> {
    head.strip_suffix('.').and_then(last_name_at)
}

/// Suggestions for the word before `cursor` (a byte offset), as [`suggest`]
/// with what `context` knows.
pub fn suggest_in(
    text: &str,
    cursor: usize,
    context: &Context,
    explicit: bool,
) -> Option<Suggestions> {
    let names = context.names;
    let syntax = context.syntax;
    let cursor = cursor.min(text.len());
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let before = &text[..cursor];
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word_char(*c))
        .last()
        .map_or(cursor, |(i, _)| i);
    let prefix = &text[start..cursor];
    let qualified = qualifier_of(&text[..start]);
    // `a.b.`: what stands before the qualifier, such as a database.
    let outer = qualified
        .as_ref()
        .and_then(|(_, at)| qualifier_of(&text[..*at]))
        .map(|(name, _)| name);
    let qualifier = qualified.map(|(name, _)| name);
    if prefix.is_empty() && qualifier.is_none() && !explicit {
        return None;
    }
    let lower = prefix.to_lowercase();
    let matches = |name: &str| {
        let candidate = name.to_lowercase();
        candidate.starts_with(&lower) && candidate != lower
    };

    let name = |name: &str| identifier_in(name, syntax);
    let suggestion = |label: &str, kind, detail: Option<&str>| Suggestion {
        label: label.to_owned(),
        text: name(label),
        kind,
        detail: detail.map(str::to_owned),
    };
    let other = |q: &str| {
        context
            .others
            .iter()
            .find(|(o, _)| o.eq_ignore_ascii_case(q))
            .map(|(_, n)| *n)
    };
    let in_schema = |outer: Option<&str>, schema: &str| {
        outer
            .filter(|_| syntax == SqlSyntax::TSql)
            .and_then(|database| other(&crate::namespace::join(database, schema)))
    };
    // The names of the database a table of the statement is in.
    let home = |used: &UsedTable| used.space.as_deref().and_then(other).unwrap_or(names);
    let columns_of = |names: &Names, table: &str, items: &mut Vec<Suggestion>| {
        for (_, column) in names
            .columns
            .iter()
            .filter(|(t, _)| t.eq_ignore_ascii_case(table))
        {
            if matches(column) {
                items.push(suggestion(column, Kind::Column, None));
            }
        }
    };

    let mut items: Vec<Suggestion> = Vec::new();
    match qualifier.filter(|q| !q.is_empty()) {
        // `db.schema.` of SQL Server: the tables of that schema.
        Some(schema) if in_schema(outer.as_deref(), &schema).is_some() => {
            let names = in_schema(outer.as_deref(), &schema).expect("checked");
            for table in names.tables.iter().filter(|t| matches(t)) {
                items.push(suggestion(table, Kind::Table, None));
            }
        }
        // `db.table.`: the columns of a table of another database.
        Some(table) if outer.as_deref().and_then(other).is_some() => {
            let names = outer.as_deref().and_then(other).expect("checked");
            columns_of(names, &table, &mut items);
        }
        Some(qualifier) => {
            // `alias.` stands for the table the statement gives that alias,
            // unless a table has the same name; `db.` lists the tables of
            // another database.
            let is_table = names
                .tables
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&qualifier));
            if !is_table {
                if let Some(names) = other(&qualifier) {
                    for table in names.tables.iter().filter(|t| matches(t)) {
                        items.push(suggestion(table, Kind::Table, None));
                    }
                }
            }
            let used = statement_tables(text, cursor, syntax);
            let alias = used.iter().find(|used| {
                (used.alias.as_deref()).is_some_and(|a| a.eq_ignore_ascii_case(&qualifier))
            });
            // `FROM other.logs WHERE logs.`
            let named = used
                .iter()
                .find(|used| used.alias.is_none() && used.table.eq_ignore_ascii_case(&qualifier));
            match alias.filter(|_| !is_table).or(named) {
                Some(used) => columns_of(home(used), &used.table, &mut items),
                None => columns_of(names, &qualifier, &mut items),
            }
        }
        None => {
            // Columns of the tables the statement uses come first.
            let used = statement_tables(text, cursor, syntax);
            let several = used.len() > 1;
            let mut seen: Vec<String> = Vec::new();
            for used in &used {
                for (t, column) in home(used)
                    .columns
                    .iter()
                    .filter(|(t, _)| t.eq_ignore_ascii_case(&used.table))
                {
                    if matches(column) && !seen.iter().any(|s| s.eq_ignore_ascii_case(column)) {
                        seen.push(column.clone());
                        items.push(suggestion(
                            column,
                            Kind::Column,
                            several.then_some(t.as_str()),
                        ));
                    }
                }
            }
            for table in names.tables.iter().filter(|t| matches(t)) {
                let mut item = suggestion(table, Kind::Table, None);
                if let Some(schema) = context.schema {
                    item.text = format!("{}.{}", name(schema), item.text);
                }
                items.push(item);
            }
            let mut columns: Vec<&str> = names
                .columns
                .iter()
                .map(|(_, c)| c.as_str())
                .filter(|c| matches(c) && !seen.iter().any(|s| s.eq_ignore_ascii_case(c)))
                .collect();
            columns.sort_by_key(|c| c.to_lowercase());
            columns.dedup();
            items.extend(
                columns
                    .into_iter()
                    .map(|column| suggestion(column, Kind::Column, None)),
            );
            // Functions and keywords need a prefix; keywords also come when
            // the list was asked for (Ctrl+Space).
            if !prefix.is_empty() {
                items.extend(
                    functions(syntax)
                        .into_iter()
                        .filter(|f| matches(f))
                        .map(|f| Suggestion {
                            label: format!("{f}()"),
                            text: format!("{f}("),
                            kind: Kind::Function,
                            detail: None,
                        }),
                );
            }
            if !prefix.is_empty() || explicit {
                items.extend(
                    keywords(syntax)
                        .iter()
                        .filter(|k| matches(k))
                        .map(|k| Suggestion {
                            label: (*k).to_owned(),
                            text: (*k).to_owned(),
                            kind: Kind::Keyword,
                            detail: None,
                        }),
                );
            }
        }
    }
    items.truncate(LIMIT);
    (!items.is_empty()).then_some(Suggestions {
        start,
        end: cursor,
        items,
    })
}

/// `text` with the suggested word put in; returns the new text and the
/// cursor (a byte offset) after the inserted word.
pub fn apply(text: &str, suggestions: &Suggestions, item: &Suggestion) -> (String, usize) {
    let mut result = String::with_capacity(text.len() + item.text.len());
    result.push_str(&text[..suggestions.start]);
    result.push_str(&item.text);
    let cursor = result.len();
    result.push_str(&text[suggestions.end..]);
    (result, cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        Names::from_columns(vec![
            ("customers".into(), "id".into()),
            ("customers".into(), "city".into()),
            ("order items".into(), "id".into()),
            ("orders".into(), "customer_id".into()),
            ("orders".into(), "total".into()),
        ])
    }

    fn labels(s: &Option<Suggestions>) -> Vec<&str> {
        s.as_ref()
            .map(|s| s.items.iter().map(|i| i.label.as_str()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn names_from_columns() {
        assert_eq!(names().tables, ["customers", "order items", "orders"]);
    }

    #[test]
    fn tables_then_columns_then_keywords() {
        let text = "SELECT * FROM or";
        let s = suggest(text, text.len(), &names(), false);
        assert_eq!(labels(&s), ["order items", "orders", "ORDER"]);
        let s = s.unwrap();
        assert_eq!(&text[s.start..s.end], "or");
        assert_eq!(s.items[0].text, "`order items`");
        let text = "SELECT cust";
        assert_eq!(
            labels(&suggest(text, text.len(), &names(), false)),
            ["customers", "customer_id"]
        );
    }

    #[test]
    fn columns_after_a_table_and_a_dot() {
        let text = "SELECT orders.";
        assert_eq!(
            labels(&suggest(text, text.len(), &names(), false)),
            ["customer_id", "total"]
        );
        let text = "SELECT `Orders`.to";
        assert_eq!(
            labels(&suggest(text, text.len(), &names(), false)),
            ["total"]
        );
    }

    #[test]
    fn columns_after_an_alias_and_a_dot() {
        let cases = [
            ("SELECT c. FROM customers c", 9),
            ("SELECT c. FROM customers AS c", 9),
            ("SELECT c. FROM shop.`customers` `c`", 9),
            ("SELECT o.total, c. FROM orders o JOIN customers c ON 1", 18),
            ("SELECT * FROM orders o, customers c WHERE c.", 44),
            ("UPDATE customers c SET c.", 25),
        ];
        for (text, cursor) in cases {
            assert_eq!(
                labels(&suggest(text, cursor, &names(), false)),
                ["id", "city"],
                "{text}"
            );
        }
        // The alias of another statement does not count.
        let text = "SELECT * FROM orders c;\nSELECT c. FROM customers c";
        assert_eq!(labels(&suggest(text, 33, &names(), false)), ["id", "city"]);
        let text = "SELECT * FROM customers c;\nSELECT c.";
        assert!(suggest(text, text.len(), &names(), false).is_none());
        // A table wins over an alias with the same name.
        let text = "SELECT orders. FROM customers orders";
        assert_eq!(
            labels(&suggest(text, 14, &names(), false)),
            ["customer_id", "total"]
        );
        // A quoted table name with a space.
        let text = "SELECT `order items`.";
        assert_eq!(labels(&suggest(text, text.len(), &names(), false)), ["id"]);
    }

    #[test]
    fn nothing_without_a_prefix_unless_asked() {
        let text = "SELECT ";
        assert!(suggest(text, text.len(), &names(), false).is_none());
        let all = suggest(text, text.len(), &names(), true).unwrap();
        // Tables and distinct columns first, then keywords.
        let kinds: Vec<Kind> = all.items.iter().map(|i| i.kind).collect();
        assert!(kinds[..3 + 4].iter().all(|k| *k != Kind::Keyword));
        assert!(kinds[3 + 4..].iter().all(|k| *k == Kind::Keyword));
        assert!(kinds.len() > 3 + 4);
        // A complete word has nothing left to complete.
        let text = "SELECT total";
        assert!(suggest(text, text.len(), &names(), false).is_none());
    }

    #[test]
    fn cursor_in_the_middle_and_unicode() {
        let text = "SELECT ci FROM łąka";
        let s = suggest(text, 9, &names(), false).unwrap();
        assert_eq!(labels(&Some(s.clone())), ["city"]);
        let (new, cursor) = apply(text, &s, &s.items[0]);
        assert_eq!(new, "SELECT city FROM łąka");
        assert_eq!(&new[..cursor], "SELECT city");
        assert!(
            suggest(text, 17, &names(), false).is_none(),
            "not a char boundary"
        );
    }

    #[test]
    fn identifiers_are_quoted_when_needed() {
        assert_eq!(identifier("orders"), "orders");
        assert_eq!(identifier("zażółć"), "zażółć");
        assert_eq!(identifier("order items"), "`order items`");
        assert_eq!(identifier("1st"), "`1st`");
        assert_eq!(identifier("we`ird"), "`we``ird`");
    }

    #[test]
    fn columns_of_the_statement_come_first() {
        let text = "SELECT i FROM orders o JOIN customers c ON 1";
        let found = suggest(text, 8, &names(), true).unwrap();
        assert_eq!(found.items[0].label, "id");
        assert_eq!(found.items[0].detail.as_deref(), Some("customers"));
        let text = "SELECT t FROM orders";
        let found = suggest(text, 8, &names(), false).unwrap();
        assert_eq!(found.items[0].label, "total");
        assert_eq!(found.items[0].detail, None, "one table needs no name");
    }

    #[test]
    fn columns_of_an_alias_from_another_database() {
        let audit = Names::from_columns(vec![
            ("logs".into(), "level".into()),
            ("orders".into(), "changed_by".into()),
        ]);
        let context = Context {
            names: &names(),
            syntax: SqlSyntax::MySql,
            schema: None,
            others: &[("audit", &audit)],
        };
        let at = |text: &str| {
            let cursor = text.find('|').unwrap();
            let found = suggest_in(&text.replace('|', ""), cursor, &context, false);
            labels(&found).join(" ")
        };
        assert_eq!(at("SELECT l.| FROM audit.logs l"), "level");
        assert_eq!(at("SELECT l.| FROM `audit`.logs AS l"), "level");
        assert_eq!(at("SELECT * FROM audit.logs WHERE logs.|"), "level");
        // A table of the same name in both: the one the statement names.
        assert_eq!(at("SELECT o.| FROM audit.orders o"), "changed_by");
        assert_eq!(at("SELECT o.| FROM orders o"), "customer_id total");
        assert_eq!(at("SELECT orders.| FROM audit.orders"), "changed_by");
        assert_eq!(at("SELECT lev| FROM audit.logs"), "level");
        assert_eq!(
            at("SELECT o.|, a.level FROM orders o JOIN audit.logs a"),
            "customer_id total"
        );
        assert_eq!(
            spaces_used(
                "SELECT 1 FROM x.y; SELECT * FROM audit.logs, a, audit.b JOIN `c d`.e",
                25,
                SqlSyntax::MySql
            ),
            ["audit", "c d"]
        );
    }

    #[test]
    fn functions_of_the_database() {
        let empty = Names::default();
        let context = |syntax| Context {
            names: &empty,
            syntax,
            schema: None,
            others: &[],
        };
        let labels_in = |text: &str, syntax| {
            labels(&suggest_in(text, text.len(), &context(syntax), false))
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert!(
            labels_in("SELECT group_c", SqlSyntax::MySql).contains(&"GROUP_CONCAT()".to_string())
        );
        assert!(
            labels_in("SELECT string_", SqlSyntax::Postgres).contains(&"STRING_AGG()".to_string())
        );
        assert!(
            !labels_in("SELECT string_", SqlSyntax::MySql).contains(&"STRING_AGG()".to_string())
        );
        let found = suggest_in("SELECT coal", 11, &context(SqlSyntax::Sqlite), false).unwrap();
        assert_eq!(found.items[0].text, "COALESCE(");
    }

    #[test]
    fn offered_functions_change_nothing() {
        for (syntax, name) in [
            (SqlSyntax::Postgres, "ltrim"),
            (SqlSyntax::Postgres, "jsonb_array_elements"),
            (SqlSyntax::MySql, "json_length"),
            (SqlSyntax::Sqlite, "unicode"),
        ] {
            assert!(built_in(name, syntax), "{name}");
        }
        for name in [
            "nextval",
            "setval",
            "set_config",
            "pg_advisory_lock",
            "pg_terminate_backend",
            "pg_sleep",
            "lo_unlink",
            "dblink",
            "get_lock",
            "sleep",
            "load_extension",
        ] {
            for syntax in [SqlSyntax::MySql, SqlSyntax::Postgres, SqlSyntax::Sqlite] {
                assert!(!built_in(name, syntax), "{name}");
            }
        }
    }

    #[test]
    fn names_of_postgres_are_quoted_with_double_quotes() {
        let names = Names::from_columns(vec![
            ("Orders".into(), "Total".into()),
            ("Orders".into(), "id".into()),
        ]);
        let context = Context {
            names: &names,
            syntax: SqlSyntax::Postgres,
            schema: None,
            others: &[],
        };
        let text = "SELECT o. FROM \"Orders\" o";
        let found = suggest_in(text, 9, &context, false).unwrap();
        assert_eq!(found.items[0].text, "\"Total\"");
        assert_eq!(found.items[1].text, "id");
        let text = "SELECT \"Orders\".";
        assert_eq!(
            suggest_in(text, text.len(), &context, false)
                .unwrap()
                .items
                .len(),
            2
        );
    }

    #[test]
    fn tables_and_columns_of_another_database() {
        let other = Names::from_columns(vec![
            ("logs".into(), "level".into()),
            ("logs".into(), "message".into()),
        ]);
        let context = Context {
            names: &names(),
            syntax: SqlSyntax::MySql,
            schema: None,
            others: &[("audit", &other)],
        };
        let text = "SELECT * FROM audit.";
        let found = suggest_in(text, text.len(), &context, false).unwrap();
        assert_eq!(labels(&Some(found)), ["logs"]);
        let text = "SELECT audit.logs.m";
        let found = suggest_in(text, text.len(), &context, false).unwrap();
        assert_eq!(labels(&Some(found)), ["message"]);
    }

    #[test]
    fn schemas_of_sql_server() {
        let sales = Names::from_columns(vec![("orders".into(), "total".into())]);
        let own = names();
        let context = Context {
            names: &own,
            syntax: SqlSyntax::TSql,
            schema: Some("shop"),
            others: &[
                ("shop", &own),
                ("db.shop", &own),
                ("db2.sales", &sales),
                ("we]ird", &sales),
            ],
        };
        let after = |text: &str| -> Vec<String> {
            let found = suggest_in(text, text.len(), &context, false);
            labels(&found).into_iter().map(str::to_owned).collect()
        };
        let tables = after("SELECT * FROM shop.");
        assert!(tables.contains(&"customers".to_owned()), "{tables:?}");
        assert_eq!(after("SELECT * FROM db.shop."), tables);
        assert_eq!(after("SELECT * FROM [db2].[sales]."), ["orders"]);
        assert_eq!(after("SELECT * FROM [we]]ird]."), ["orders"]);
        assert_eq!(
            after("SELECT * FROM db2.sales.orders o WHERE o."),
            ["total"]
        );
        // A table of the schema of the tab is written with it.
        let text = "SELECT * FROM cust";
        let found = suggest_in(text, text.len(), &context, false).unwrap();
        assert_eq!(found.items[0].text, "shop.customers");
    }

    #[test]
    fn ctrl_space_without_names_still_lists_keywords() {
        let empty = Names::default();
        let found = suggest("SELECT ", 7, &empty, true).unwrap();
        assert!(found.items.iter().all(|i| i.kind == Kind::Keyword));
        assert!(!found.items.is_empty());
        assert!(suggest("SELECT ", 7, &empty, false).is_none());
    }
}
