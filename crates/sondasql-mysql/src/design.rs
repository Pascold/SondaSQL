//! The table designer for MariaDB and MySQL: a table read from `SHOW CREATE
//! TABLE`, and the `CREATE TABLE` or `ALTER TABLE` statements that make it.

use std::collections::BTreeMap;

use sondasql_core::design::{
    renames, ColumnDesign, DefaultValue, ForeignKeyDesign, IndexColumn, IndexDesign, IndexKind,
    TableDesign, TableOptions,
};
use sondasql_core::edit::roomy;
use sondasql_core::sql::tokens::{tokenize, Token, TokenKind};
use sondasql_core::table_guess::ColumnKind;

use crate::sql::quote_ident;

/// Bytes the columns of a row may take together; long texts are kept
/// elsewhere. A character may take four, and other columns need some too.
const ROW_BYTES: usize = 48_000;

/// Types for the columns of a new table.
pub(crate) fn types_for(kinds: &[ColumnKind]) -> Vec<(String, String)> {
    let bytes = |limit: usize| -> usize {
        let lengths = kinds.iter().filter_map(|kind| match kind {
            ColumnKind::Text { chars } if *chars <= limit => Some(roomy(*chars) * 4 + 2),
            _ => None,
        });
        lengths.sum()
    };
    // The longest texts kept in the row; the others leave it.
    let mut limit = 1000;
    while limit > 0 && bytes(limit) > ROW_BYTES {
        limit /= 2;
    }
    let of = |kind: &ColumnKind| match *kind {
        ColumnKind::Integer { big: false } => ("int", String::new()),
        ColumnKind::Integer { big: true } => ("bigint", String::new()),
        ColumnKind::Decimal { whole, places } => {
            ("decimal", format!("{},{places}", whole + places))
        }
        ColumnKind::Float => ("double", String::new()),
        ColumnKind::Date => ("date", String::new()),
        ColumnKind::DateTime { parts: 0 } => ("datetime", String::new()),
        ColumnKind::DateTime { parts } => ("datetime", parts.to_string()),
        ColumnKind::Time { parts: 0 } => ("time", String::new()),
        ColumnKind::Time { parts } => ("time", parts.to_string()),
        ColumnKind::Text { chars } if chars <= limit => ("varchar", roomy(chars).to_string()),
        ColumnKind::Text { chars } if chars <= 16_000 => ("text", String::new()),
        ColumnKind::Text { chars } if chars <= 4_000_000 => ("mediumtext", String::new()),
        ColumnKind::Text { .. } => ("longtext", String::new()),
    };
    let types = kinds.iter().map(of);
    types
        .map(|(name, length)| (name.to_owned(), length))
        .collect()
}

/// Data types offered in the designer.
pub(crate) const DATA_TYPES: &[&str] = &[
    "tinyint",
    "smallint",
    "mediumint",
    "int",
    "bigint",
    "decimal",
    "float",
    "double",
    "bit",
    "char",
    "varchar",
    "tinytext",
    "text",
    "mediumtext",
    "longtext",
    "binary",
    "varbinary",
    "tinyblob",
    "blob",
    "mediumblob",
    "longblob",
    "enum",
    "set",
    "date",
    "time",
    "datetime",
    "timestamp",
    "year",
    "json",
    "geometry",
    "point",
    "linestring",
    "polygon",
    "uuid",
    "inet4",
    "inet6",
];

// ---- Reading ----

/// The tokens of a statement without whitespace.
pub(crate) struct Tokens<'a> {
    text: &'a str,
    list: Vec<Token>,
}

impl<'a> Tokens<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        let list = tokenize(text)
            .into_iter()
            .filter(|t| t.kind != TokenKind::Whitespace)
            .collect();
        Self { text, list }
    }

    pub(crate) fn len(&self) -> usize {
        self.list.len()
    }

    /// Where token `i` starts in the text; the end of the text after the
    /// last token.
    pub(crate) fn start(&self, i: usize) -> usize {
        self.list.get(i).map_or(self.text.len(), |t| t.start)
    }

    pub(crate) fn text(&self, i: usize) -> &'a str {
        self.list.get(i).map_or("", |t| &self.text[t.start..t.end])
    }

    pub(crate) fn upper(&self, i: usize) -> String {
        self.text(i).to_ascii_uppercase()
    }

    pub(crate) fn kind(&self, i: usize) -> Option<TokenKind> {
        self.list.get(i).map(|t| t.kind)
    }

    /// The text from token `from` to the end of token `to - 1`.
    pub(crate) fn raw(&self, from: usize, to: usize) -> &'a str {
        if from >= to || to > self.list.len() {
            return "";
        }
        &self.text[self.list[from].start..self.list[to - 1].end]
    }

    /// The index after the `)` that closes the `(` at `open`.
    pub(crate) fn group_end(&self, open: usize) -> usize {
        let mut depth = 0usize;
        for i in open..self.list.len() {
            match self.text(i) {
                "(" => depth += 1,
                ")" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return i + 1;
                    }
                }
                _ => {}
            }
        }
        self.list.len()
    }

    /// Ranges of the parts between `from` and `to` split at commas outside
    /// parentheses.
    pub(crate) fn split_commas(&self, from: usize, to: usize) -> Vec<(usize, usize)> {
        let mut parts = Vec::new();
        let mut start = from;
        let mut i = from;
        while i < to {
            match self.text(i) {
                "(" => {
                    i = self.group_end(i);
                    continue;
                }
                "," => {
                    parts.push((start, i));
                    start = i + 1;
                }
                _ => {}
            }
            i += 1;
        }
        if start < to {
            parts.push((start, to));
        }
        parts
    }

    /// Token `i` adjoins the next one, as an introducer and its string
    /// (`_binary'…'`, `b'01'`).
    fn adjoins_next(&self, i: usize) -> bool {
        match (self.list.get(i), self.list.get(i + 1)) {
            (Some(a), Some(b)) => a.end == b.start,
            _ => false,
        }
    }
}

/// A name without backticks, or without the double quotes of `ANSI_QUOTES`.
pub(crate) fn unquote_ident(text: &str) -> String {
    for quote in ['`', '"'] {
        if let Some(inner) = text.strip_prefix(quote).and_then(|t| t.strip_suffix(quote)) {
            return inner.replace(&format!("{quote}{quote}"), &quote.to_string());
        }
    }
    text.to_owned()
}

/// A string literal's value.
pub(crate) fn unquote_string(text: &str) -> String {
    let Some(quote) = text.chars().next().filter(|c| *c == '\'' || *c == '"') else {
        return text.to_owned();
    };
    let inner = &text[1..text.len().saturating_sub(1).max(1)];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == quote && chars.peek() == Some(&quote) {
            chars.next();
            out.push(quote);
        } else if c == '\\' {
            match chars.next() {
                Some('0') => out.push('\0'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('b') => out.push('\u{8}'),
                Some('Z') => out.push('\u{1a}'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// An expression at `i`: a group, a word with its arguments, a signed
/// number or an introduced string. Returns its text and the next index.
fn expression(t: &Tokens, i: usize) -> (String, usize) {
    if t.text(i) == "(" {
        let end = t.group_end(i);
        return (t.raw(i, end).to_owned(), end);
    }
    if matches!(t.text(i), "-" | "+") {
        return (t.raw(i, i + 2).to_owned(), i + 2);
    }
    if t.adjoins_next(i) && t.kind(i + 1) == Some(TokenKind::String) {
        return (t.raw(i, i + 2).to_owned(), i + 2);
    }
    if t.text(i + 1) == "(" && matches!(t.kind(i), Some(TokenKind::Identifier | TokenKind::Keyword))
    {
        let end = t.group_end(i + 1);
        return (t.raw(i, end).to_owned(), end);
    }
    (t.text(i).to_owned(), i + 1)
}

fn column(t: &Tokens, from: usize, to: usize) -> ColumnDesign {
    let name = unquote_ident(t.text(from));
    let mut c = ColumnDesign {
        original: Some(name.clone()),
        name,
        data_type: t.text(from + 1).to_ascii_lowercase(),
        nullable: true,
        ..ColumnDesign::default()
    };
    let mut i = from + 2;
    if t.text(i) == "(" && i < to {
        let end = t.group_end(i);
        c.length = t.raw(i + 1, end - 1).to_owned();
        i = end;
    }
    let mut extra: Vec<String> = Vec::new();
    while i < to {
        match t.upper(i).as_str() {
            "UNSIGNED" => c.unsigned = true,
            "SIGNED" => {}
            "ZEROFILL" => c.zerofill = true,
            "CHARACTER" if t.upper(i + 1) == "SET" => {
                c.charset = t.text(i + 2).to_owned();
                i += 2;
            }
            "CHARSET" => {
                c.charset = t.text(i + 1).to_owned();
                i += 1;
            }
            "COLLATE" => {
                c.collation = t.text(i + 1).to_owned();
                i += 1;
            }
            "NOT" if t.upper(i + 1) == "NULL" => {
                c.nullable = false;
                i += 1;
            }
            "NULL" => c.nullable = true,
            "DEFAULT" => {
                let at = i + 1;
                c.default = if t.upper(at) == "NULL" {
                    i = at;
                    DefaultValue::Null
                } else if t.kind(at) == Some(TokenKind::String) {
                    i = at;
                    DefaultValue::Text(unquote_string(t.text(at)))
                } else {
                    let (text, next) = expression(t, at);
                    i = next - 1;
                    DefaultValue::Expression(text)
                };
            }
            "AUTO_INCREMENT" => c.auto_increment = true,
            "ON" if t.upper(i + 1) == "UPDATE" => {
                let (text, next) = expression(t, i + 2);
                c.on_update = text;
                i = next - 1;
            }
            "COMMENT" => {
                c.comment = unquote_string(t.text(i + 1));
                i += 1;
            }
            _ => {
                if t.text(i) == "(" {
                    let end = t.group_end(i);
                    extra.push(t.raw(i, end).to_owned());
                    i = end;
                    continue;
                }
                extra.push(t.text(i).to_owned());
            }
        }
        i += 1;
    }
    c.extra = extra.join(" ");
    c
}

fn index_columns(t: &Tokens, open: usize) -> (Vec<IndexColumn>, usize) {
    let end = t.group_end(open);
    let columns = t
        .split_commas(open + 1, end - 1)
        .into_iter()
        .map(|(a, b)| {
            if t.text(a) == "(" {
                let group = t.group_end(a);
                return IndexColumn {
                    name: t.raw(a, group).to_owned(),
                    length: String::new(),
                    descending: t.upper(group) == "DESC",
                };
            }
            let mut column = IndexColumn {
                name: unquote_ident(t.text(a)),
                ..IndexColumn::default()
            };
            let mut i = a + 1;
            if t.text(i) == "(" && i < b {
                let group = t.group_end(i);
                column.length = t.raw(i + 1, group - 1).to_owned();
                i = group;
            }
            column.descending = i < b && t.upper(i) == "DESC";
            column
        })
        .collect();
    (columns, end)
}

fn index(t: &Tokens, from: usize, to: usize) -> IndexDesign {
    let first = t.upper(from);
    let (kind, mut i) = match first.as_str() {
        "PRIMARY" => (IndexKind::Primary, from + 2),
        "UNIQUE" => (IndexKind::Unique, from + 1),
        "FULLTEXT" => (IndexKind::Fulltext, from + 1),
        "SPATIAL" => (IndexKind::Spatial, from + 1),
        _ => (IndexKind::Index, from),
    };
    if kind != IndexKind::Primary && matches!(t.upper(i).as_str(), "KEY" | "INDEX") {
        i += 1;
    }
    let mut name = String::new();
    if t.text(i) != "(" {
        name = unquote_ident(t.text(i));
        i += 1;
    }
    let (columns, after) = index_columns(t, i);
    IndexDesign {
        original: Some(if kind == IndexKind::Primary {
            "PRIMARY".to_owned()
        } else {
            name.clone()
        }),
        kind,
        name,
        columns,
        extra: t.raw(after, to).to_owned(),
    }
}

fn name_list(t: &Tokens, open: usize) -> (Vec<String>, usize) {
    let end = t.group_end(open);
    let names = t
        .split_commas(open + 1, end - 1)
        .into_iter()
        .map(|(a, _)| unquote_ident(t.text(a)))
        .collect();
    (names, end)
}

/// `RESTRICT`, `CASCADE`, `SET NULL`, `NO ACTION` or `SET DEFAULT` at `i`.
fn action(t: &Tokens, i: usize) -> (String, usize) {
    match t.upper(i).as_str() {
        "SET" | "NO" => (format!("{} {}", t.upper(i), t.upper(i + 1)), i + 2),
        word => (word.to_owned(), i + 1),
    }
}

fn foreign_key(t: &Tokens, name: String, from: usize, to: usize) -> ForeignKeyDesign {
    // `FOREIGN KEY (…) REFERENCES [db.]table (…) [ON DELETE …] [ON UPDATE …]`
    let mut key = ForeignKeyDesign {
        original: Some(name.clone()),
        name,
        ..ForeignKeyDesign::default()
    };
    let mut i = from + 2;
    let (columns, next) = name_list(t, i);
    key.columns = columns;
    i = next + 1;
    if t.text(i + 1) == "." {
        key.ref_database = unquote_ident(t.text(i));
        i += 2;
    }
    key.ref_table = unquote_ident(t.text(i));
    let (ref_columns, next) = name_list(t, i + 1);
    key.ref_columns = ref_columns;
    i = next;
    while i < to {
        if t.upper(i) == "ON" {
            let which = t.upper(i + 1);
            let (rule, next) = action(t, i + 2);
            if which == "DELETE" {
                key.on_delete = rule;
            } else {
                key.on_update = rule;
            }
            i = next;
        } else {
            i += 1;
        }
    }
    key
}

fn options(t: &Tokens, from: usize) -> TableOptions {
    let mut options = TableOptions::default();
    let mut other: Vec<String> = Vec::new();
    let mut i = from;
    while i < t.list.len() {
        if t.kind(i) == Some(TokenKind::Comment) {
            other.push(t.text(i).to_owned());
            i += 1;
            continue;
        }
        let start = i;
        let mut key = Vec::new();
        while i < t.list.len()
            && t.text(i) != "="
            && matches!(t.kind(i), Some(TokenKind::Keyword | TokenKind::Identifier))
        {
            key.push(t.upper(i));
            i += 1;
        }
        if t.text(i) != "=" {
            // `PARTITION BY …` and anything else: kept as written.
            other.push(t.raw(start, t.list.len()).to_owned());
            break;
        }
        let value = t.text(i + 1);
        i += 2;
        match key.join(" ").as_str() {
            "ENGINE" | "TYPE" => options.engine = value.to_owned(),
            "DEFAULT CHARSET" | "CHARSET" | "DEFAULT CHARACTER SET" | "CHARACTER SET" => {
                options.charset = value.to_owned()
            }
            "COLLATE" | "DEFAULT COLLATE" => options.collation = value.to_owned(),
            "COMMENT" => options.comment = unquote_string(value),
            // The next value of a counter is no part of the design.
            "AUTO_INCREMENT" => {}
            _ => other.push(t.raw(start, i).to_owned()),
        }
    }
    options.other = other.join(" ");
    options
}

/// A table from its `CREATE TABLE` statement as `SHOW CREATE TABLE`
/// writes it.
pub(crate) fn parse(create: &str) -> Option<TableDesign> {
    let t = Tokens::new(create);
    let mut i = 0;
    if t.upper(i) != "CREATE" {
        return None;
    }
    while i < t.list.len() && t.upper(i) != "TABLE" {
        i += 1;
    }
    i += 1;
    if t.upper(i) == "IF" {
        i += 3;
    }
    let mut name = unquote_ident(t.text(i));
    i += 1;
    if t.text(i) == "." {
        name = unquote_ident(t.text(i + 1));
        i += 2;
    }
    if t.text(i) != "(" {
        return None;
    }
    let end = t.group_end(i);
    let mut design = TableDesign {
        name,
        ..TableDesign::default()
    };
    for (a, b) in t.split_commas(i + 1, end - 1) {
        let first = t.upper(a);
        match first.as_str() {
            "PRIMARY" | "UNIQUE" | "KEY" | "INDEX" | "FULLTEXT" | "SPATIAL" => {
                design.indexes.push(index(&t, a, b))
            }
            "CONSTRAINT" if t.upper(a + 2) == "FOREIGN" => {
                let name = unquote_ident(t.text(a + 1));
                design.foreign_keys.push(foreign_key(&t, name, a + 2, b));
            }
            "FOREIGN" => design
                .foreign_keys
                .push(foreign_key(&t, String::new(), a, b)),
            _ if matches!(
                t.kind(a),
                Some(TokenKind::QuotedIdentifier | TokenKind::Identifier)
            ) =>
            {
                design.columns.push(column(&t, a, b))
            }
            _ => design.other_definitions.push(t.raw(a, b).to_owned()),
        }
    }
    design.options = options(&t, end);
    Some(design)
}

// ---- Writing ----

/// A string literal that means the same in every SQL mode but
/// `NO_BACKSLASH_ESCAPES` (as `SHOW CREATE TABLE` writes them).
pub(crate) fn quote_text(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "''"))
}

/// The definition of a column as in `CREATE TABLE`.
pub(crate) fn column_definition(c: &ColumnDesign) -> String {
    let mut s = format!("{} {}", quote_ident(c.name.trim()), c.data_type.trim());
    if !c.length.trim().is_empty() {
        s.push_str(&format!("({})", c.length.trim()));
    }
    if c.unsigned {
        s.push_str(" unsigned");
    }
    if c.zerofill {
        s.push_str(" zerofill");
    }
    if !c.charset.trim().is_empty() {
        s.push_str(&format!(" CHARACTER SET {}", c.charset.trim()));
    }
    if !c.collation.trim().is_empty() {
        s.push_str(&format!(" COLLATE {}", c.collation.trim()));
    }
    let extra = c.extra.trim();
    let generated = {
        let upper = extra.to_ascii_uppercase();
        upper.starts_with("GENERATED") || upper.starts_with("AS ") || upper.starts_with("AS(")
    };
    if generated {
        s.push(' ');
        s.push_str(extra);
    }
    // MariaDB takes neither NULL nor a default after a generated column.
    if !generated {
        s.push_str(if c.nullable { " NULL" } else { " NOT NULL" });
    } else if !c.nullable {
        s.push_str(" NOT NULL");
    }
    match &c.default {
        _ if generated => {}
        DefaultValue::None => {}
        DefaultValue::Null => s.push_str(" DEFAULT NULL"),
        DefaultValue::Text(text) => {
            s.push_str(" DEFAULT ");
            s.push_str(&quote_text(text));
        }
        DefaultValue::Expression(expr) => {
            s.push_str(" DEFAULT ");
            s.push_str(expr.trim());
        }
    }
    if c.auto_increment {
        s.push_str(" AUTO_INCREMENT");
    }
    if !c.on_update.trim().is_empty() {
        s.push_str(&format!(" ON UPDATE {}", c.on_update.trim()));
    }
    if !generated && !extra.is_empty() {
        s.push(' ');
        s.push_str(extra);
    }
    if !c.comment.is_empty() {
        s.push_str(&format!(" COMMENT {}", quote_text(&c.comment)));
    }
    s
}

fn index_definition(index: &IndexDesign) -> String {
    let columns = index
        .columns
        .iter()
        .map(|c| {
            let mut s = if c.name.starts_with('(') {
                c.name.clone()
            } else {
                quote_ident(c.name.trim())
            };
            if !c.length.trim().is_empty() {
                s.push_str(&format!("({})", c.length.trim()));
            }
            if c.descending {
                s.push_str(" DESC");
            }
            s
        })
        .collect::<Vec<_>>()
        .join(",");
    let named = |word: &str| {
        let name = index.name.trim();
        if name.is_empty() {
            format!("{word} ({columns})")
        } else {
            format!("{word} {} ({columns})", quote_ident(name))
        }
    };
    let mut s = match index.kind {
        IndexKind::Primary => format!("PRIMARY KEY ({columns})"),
        IndexKind::Unique => named("UNIQUE KEY"),
        IndexKind::Index => named("KEY"),
        IndexKind::Fulltext => named("FULLTEXT KEY"),
        IndexKind::Spatial => named("SPATIAL KEY"),
    };
    if !index.extra.trim().is_empty() {
        s.push(' ');
        s.push_str(index.extra.trim());
    }
    s
}

fn foreign_key_definition(key: &ForeignKeyDesign) -> String {
    let list = |names: &[String]| {
        names
            .iter()
            .map(|n| quote_ident(n.trim()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut s = String::new();
    if !key.name.trim().is_empty() {
        s.push_str(&format!("CONSTRAINT {} ", quote_ident(key.name.trim())));
    }
    s.push_str(&format!("FOREIGN KEY ({}) REFERENCES ", list(&key.columns)));
    if !key.ref_database.trim().is_empty() {
        s.push_str(&format!("{}.", quote_ident(key.ref_database.trim())));
    }
    s.push_str(&format!(
        "{} ({})",
        quote_ident(key.ref_table.trim()),
        list(&key.ref_columns)
    ));
    if !key.on_delete.trim().is_empty() {
        s.push_str(&format!(" ON DELETE {}", key.on_delete.trim()));
    }
    if !key.on_update.trim().is_empty() {
        s.push_str(&format!(" ON UPDATE {}", key.on_update.trim()));
    }
    s
}

fn table_name(database: &str, name: &str) -> String {
    format!("{}.{}", quote_ident(database), quote_ident(name.trim()))
}

fn charset_options(options: &TableOptions) -> Vec<String> {
    let mut out = Vec::new();
    if !options.charset.trim().is_empty() {
        out.push(format!("DEFAULT CHARSET={}", options.charset.trim()));
    }
    if !options.collation.trim().is_empty() {
        out.push(format!("COLLATE={}", options.collation.trim()));
    }
    out
}

fn create(database: &str, design: &TableDesign) -> String {
    let mut parts: Vec<String> = design.columns.iter().map(column_definition).collect();
    parts.extend(design.indexes.iter().map(index_definition));
    parts.extend(design.foreign_keys.iter().map(foreign_key_definition));
    parts.extend(design.other_definitions.iter().cloned());
    let mut options = Vec::new();
    if !design.options.engine.trim().is_empty() {
        options.push(format!("ENGINE={}", design.options.engine.trim()));
    }
    options.extend(charset_options(&design.options));
    if !design.options.comment.is_empty() {
        options.push(format!("COMMENT={}", quote_text(&design.options.comment)));
    }
    if !design.options.other.trim().is_empty() {
        options.push(design.options.other.trim().to_owned());
    }
    let mut s = format!(
        "CREATE TABLE {} (\n  {}\n)",
        table_name(database, &design.name),
        parts.join(",\n  ")
    );
    if !options.is_empty() {
        s.push(' ');
        s.push_str(&options.join(" "));
    }
    s
}

/// `ALTER TABLE t` with its clauses, one per line.
fn alter(table: &str, clauses: &[String]) -> Option<String> {
    (!clauses.is_empty()).then(|| format!("ALTER TABLE {table}\n  {}", clauses.join(",\n  ")))
}

/// The names of `columns` after the renames.
fn renamed(columns: &[String], renames: &BTreeMap<String, String>) -> Vec<String> {
    columns
        .iter()
        .map(|c| renames.get(c).cloned().unwrap_or_else(|| c.clone()))
        .collect()
}

fn changes(database: &str, original: &TableDesign, design: &TableDesign) -> Vec<String> {
    let table = table_name(database, &original.name);
    let renames = renames(design);
    let mut statements = Vec::new();

    // Foreign keys that go or change are dropped first, so their indexes
    // and columns can change.
    let mut drop_keys = Vec::new();
    let mut add_keys = Vec::new();
    for old in &original.foreign_keys {
        let mut mapped = old.clone();
        mapped.columns = renamed(&old.columns, &renames);
        match design
            .foreign_keys
            .iter()
            .find(|k| k.original.as_deref() == Some(old.name.as_str()))
        {
            Some(new) if foreign_key_definition(new) == foreign_key_definition(&mapped) => {}
            _ => drop_keys.push(format!("DROP FOREIGN KEY {}", quote_ident(&old.name))),
        }
    }
    for new in &design.foreign_keys {
        let unchanged = new.original.as_ref().is_some_and(|name| {
            original.foreign_keys.iter().any(|old| {
                let mut mapped = old.clone();
                mapped.columns = renamed(&old.columns, &renames);
                &old.name == name && foreign_key_definition(&mapped) == foreign_key_definition(new)
            })
        });
        if !unchanged {
            add_keys.push(format!("ADD {}", foreign_key_definition(new)));
        }
    }
    statements.extend(alter(&table, &drop_keys));

    let mut clauses = Vec::new();
    // Indexes that go or change.
    let index_key = |index: &IndexDesign| index.original.clone();
    let mut add_indexes = Vec::new();
    for old in &original.indexes {
        let mut mapped = old.clone();
        for column in &mut mapped.columns {
            if let Some(new_name) = renames.get(&column.name) {
                column.name = new_name.clone();
            }
        }
        let kept = design
            .indexes
            .iter()
            .find(|i| index_key(i) == old.original && i.original.is_some());
        match kept {
            Some(new) if index_definition(new) == index_definition(&mapped) => {}
            _ => clauses.push(if old.kind == IndexKind::Primary {
                "DROP PRIMARY KEY".to_owned()
            } else {
                format!("DROP INDEX {}", quote_ident(&old.name))
            }),
        }
    }
    for new in &design.indexes {
        let unchanged = new.original.is_some()
            && original.indexes.iter().any(|old| {
                let mut mapped = old.clone();
                for column in &mut mapped.columns {
                    if let Some(new_name) = renames.get(&column.name) {
                        column.name = new_name.clone();
                    }
                }
                old.original == new.original && index_definition(&mapped) == index_definition(new)
            });
        if !unchanged {
            add_indexes.push(format!("ADD {}", index_definition(new)));
        }
    }

    // Columns that go.
    for old in &original.columns {
        if !design
            .columns
            .iter()
            .any(|c| c.original.as_deref() == Some(old.name.as_str()))
        {
            clauses.push(format!("DROP COLUMN {}", quote_ident(&old.name)));
        }
    }
    // The order of the kept columns, before and after.
    let kept_before: Vec<String> = original
        .columns
        .iter()
        .filter_map(|old| {
            design
                .columns
                .iter()
                .find(|c| c.original.as_deref() == Some(old.name.as_str()))
                .map(|c| c.name.clone())
        })
        .collect();
    let kept_after: Vec<String> = design
        .columns
        .iter()
        .filter(|c| c.original.is_some())
        .map(|c| c.name.clone())
        .collect();
    let moved_columns = moved(&kept_before, &kept_after);
    for (k, column) in design.columns.iter().enumerate() {
        let position = match k.checked_sub(1) {
            None => " FIRST".to_owned(),
            Some(prev) => format!(" AFTER {}", quote_ident(design.columns[prev].name.trim())),
        };
        match &column.original {
            None => clauses.push(format!(
                "ADD COLUMN {}{position}",
                column_definition(column)
            )),
            Some(old_name) => {
                let Some(old) = original.columns.iter().find(|c| &c.name == old_name) else {
                    continue;
                };
                let moved = moved_columns.contains(&column.name);
                let changed = column_definition(old) != column_definition(column);
                if changed || moved {
                    clauses.push(format!(
                        "CHANGE COLUMN {} {}{}",
                        quote_ident(old_name),
                        column_definition(column),
                        if moved { position.as_str() } else { "" }
                    ));
                }
            }
        }
    }
    clauses.extend(add_indexes);

    // Options.
    let (old, new) = (&original.options, &design.options);
    if new.engine.trim() != old.engine.trim() && !new.engine.trim().is_empty() {
        clauses.push(format!("ENGINE={}", new.engine.trim()));
    }
    if (new.charset.trim(), new.collation.trim()) != (old.charset.trim(), old.collation.trim()) {
        let charset = charset_options(new);
        if !charset.is_empty() {
            clauses.push(charset.join(" "));
        }
    }
    if new.comment != old.comment {
        clauses.push(format!("COMMENT={}", quote_text(&new.comment)));
    }
    statements.extend(alter(&table, &clauses));
    statements.extend(alter(&table, &add_keys));

    if design.name.trim() != original.name {
        statements.push(format!(
            "RENAME TABLE {} TO {}",
            table,
            table_name(database, &design.name)
        ));
    }
    statements
}

/// The kept columns that have to move so `before` becomes `after`: all but
/// the longest run that keeps its order, so one moved column moves alone.
fn moved(before: &[String], after: &[String]) -> std::collections::BTreeSet<String> {
    let places: Vec<usize> = after
        .iter()
        .map(|name| before.iter().position(|b| b == name).unwrap_or(0))
        .collect();
    // Longest increasing subsequence, quadratic: tables have few columns.
    let n = places.len();
    let mut length = vec![1usize; n];
    let mut previous = vec![usize::MAX; n];
    for i in 0..n {
        for j in 0..i {
            if places[j] < places[i] && length[j] + 1 > length[i] {
                length[i] = length[j] + 1;
                previous[i] = j;
            }
        }
    }
    let mut keep = std::collections::BTreeSet::new();
    if let Some(mut i) = (0..n).max_by_key(|&i| (length[i], std::cmp::Reverse(i))) {
        loop {
            keep.insert(i);
            if previous[i] == usize::MAX {
                break;
            }
            i = previous[i];
        }
    }
    (0..n)
        .filter(|i| !keep.contains(i))
        .map(|i| after[i].clone())
        .collect()
}

/// `CREATE TABLE` for a new table, or what changes `original` into
/// `design`.
pub(crate) fn statements(
    database: &str,
    original: Option<&TableDesign>,
    design: &TableDesign,
) -> Vec<String> {
    match original {
        None => vec![create(database, design)],
        Some(original) => changes(database, original, design),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MYSQL: &str = "CREATE TABLE `sd_child` (
  `id` bigint NOT NULL AUTO_INCREMENT,
  `parent_id` int unsigned DEFAULT NULL,
  `name` varchar(50) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL DEFAULT 'it''s \\\\ x',
  `price` decimal(10,2) NOT NULL DEFAULT '0.00',
  `kind` enum('a','b''c') DEFAULT 'a',
  `note` text,
  `created` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
  `total` int GENERATED ALWAYS AS ((`price` * 2)) VIRTUAL,
  `data` varbinary(8) DEFAULT NULL COMMENT 'raw ''bytes''',
  PRIMARY KEY (`id`),
  KEY `idx_name` (`name`(10),`price` DESC),
  KEY `fk_parent` (`parent_id`),
  FULLTEXT KEY `ft_note` (`note`),
  CONSTRAINT `fk_parent` FOREIGN KEY (`parent_id`) REFERENCES `sd_parent` (`id`) ON DELETE SET NULL ON UPDATE CASCADE,
  CONSTRAINT `chk_price` CHECK ((`price` >= 0))
) ENGINE=InnoDB AUTO_INCREMENT=7 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci COMMENT='Children'";

    const MARIADB_CREATED: &str =
        "  `created` timestamp NOT NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),";

    #[test]
    fn a_wide_table_fits_in_a_row() {
        let names = |kinds: &[ColumnKind]| -> Vec<String> {
            let types = types_for(kinds).into_iter();
            types
                .map(|(name, length)| format!("{name} {length}"))
                .collect()
        };
        let text = |chars| ColumnKind::Text { chars };
        let moment = ColumnKind::DateTime { parts: 3 };
        assert_eq!(
            names(&[text(0), text(60), text(1001), text(20_000), moment]),
            [
                "varchar 50",
                "varchar 100",
                "text ",
                "mediumtext ",
                "datetime 3"
            ]
        );
        // 60 columns of 255 characters are more than a row can hold.
        let mut wide = vec![text(200); 60];
        wide.push(text(10));
        let types = names(&wide);
        assert_eq!(types[0], "text ");
        assert_eq!(types[60], "varchar 50");
    }

    #[test]
    fn a_broken_statement_is_no_panic() {
        parse("CREATE TABLE t(a INT, UNIQUE))x");
        parse("CREATE TABLE t(a INT) RE ON FERENCES p(q), UNIQUE))");
    }

    #[test]
    fn a_table_is_read() {
        let design = parse(MYSQL).unwrap();
        assert_eq!(design.name, "sd_child");
        let names: Vec<&str> = design.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "id",
                "parent_id",
                "name",
                "price",
                "kind",
                "note",
                "created",
                "total",
                "data"
            ]
        );
        let id = &design.columns[0];
        assert_eq!(
            (id.data_type.as_str(), id.nullable, id.auto_increment),
            ("bigint", false, true)
        );
        let parent = &design.columns[1];
        assert!(parent.unsigned && parent.nullable);
        assert_eq!(parent.default, DefaultValue::Null);
        let name = &design.columns[2];
        assert_eq!(name.length, "50");
        assert_eq!(name.collation, "utf8mb4_bin");
        assert_eq!(name.charset, "utf8mb4");
        assert_eq!(name.default, DefaultValue::Text("it's \\ x".into()));
        assert_eq!(design.columns[3].default, DefaultValue::Text("0.00".into()));
        assert_eq!(design.columns[4].length, "'a','b''c'");
        assert_eq!(design.columns[5].default, DefaultValue::None);
        let created = &design.columns[6];
        assert_eq!(
            created.default,
            DefaultValue::Expression("CURRENT_TIMESTAMP".into())
        );
        assert_eq!(created.on_update, "CURRENT_TIMESTAMP");
        assert_eq!(
            design.columns[7].extra,
            "GENERATED ALWAYS AS ((`price` * 2)) VIRTUAL"
        );
        assert_eq!(design.columns[8].comment, "raw 'bytes'");

        assert_eq!(design.indexes.len(), 4);
        assert_eq!(design.indexes[0].kind, IndexKind::Primary);
        assert_eq!(design.indexes[0].original.as_deref(), Some("PRIMARY"));
        let by_name = &design.indexes[1];
        assert_eq!(by_name.columns[0].length, "10");
        assert!(by_name.columns[1].descending);
        assert_eq!(design.indexes[3].kind, IndexKind::Fulltext);

        let key = &design.foreign_keys[0];
        assert_eq!(key.name, "fk_parent");
        assert_eq!(key.ref_table, "sd_parent");
        assert_eq!(
            (key.on_delete.as_str(), key.on_update.as_str()),
            ("SET NULL", "CASCADE")
        );
        assert_eq!(
            design.other_definitions,
            ["CONSTRAINT `chk_price` CHECK ((`price` >= 0))"]
        );
        let options = &design.options;
        assert_eq!(options.engine, "InnoDB");
        assert_eq!(options.charset, "utf8mb4");
        assert_eq!(options.collation, "utf8mb4_0900_ai_ci");
        assert_eq!(options.comment, "Children");
        assert_eq!(options.other, "");
    }

    #[test]
    fn mariadb_expressions() {
        let create = format!(
            "CREATE TABLE `t` (\n{MARIADB_CREATED}\n  `n` int(11) DEFAULT -1\n) ENGINE=InnoDB"
        );
        let design = parse(&create).unwrap();
        assert_eq!(
            design.columns[0].default,
            DefaultValue::Expression("current_timestamp()".into())
        );
        assert_eq!(design.columns[0].on_update, "current_timestamp()");
        assert_eq!(
            design.columns[1].default,
            DefaultValue::Expression("-1".into())
        );
        assert_eq!(design.columns[1].length, "11");
    }

    #[test]
    fn definitions_are_written_back() {
        let design = parse(MYSQL).unwrap();
        assert_eq!(
            column_definition(&design.columns[2]),
            "`name` varchar(50) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL DEFAULT 'it''s \\\\ x'"
        );
        assert_eq!(
            column_definition(&design.columns[7]),
            "`total` int GENERATED ALWAYS AS ((`price` * 2)) VIRTUAL"
        );
        assert_eq!(
            index_definition(&design.indexes[1]),
            "KEY `idx_name` (`name`(10),`price` DESC)"
        );
        let create = create("shop", &design);
        assert!(create.starts_with(
            "CREATE TABLE `shop`.`sd_child` (\n  `id` bigint NOT NULL AUTO_INCREMENT,"
        ));
        assert!(create.ends_with(
            "CONSTRAINT `chk_price` CHECK ((`price` >= 0))\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci COMMENT='Children'"
        ));
        // Read again, the same table comes out.
        assert_eq!(parse(&create).unwrap(), design);
    }

    #[test]
    fn nothing_changed_writes_nothing() {
        let design = parse(MYSQL).unwrap();
        assert!(statements("shop", Some(&design), &design).is_empty());
    }

    #[test]
    fn changes_become_alter_statements() {
        let original = parse(MYSQL).unwrap();
        let mut design = original.clone();
        // Rename a column the index and the key use, change a type, move
        // a column, add and drop columns, an index and a foreign key.
        design.columns[1].name = "owner_id".into();
        design.columns[3].length = "12,2".into();
        let note = design.columns.remove(5);
        design.columns.insert(1, note);
        design.columns.retain(|c| c.name != "data");
        design.columns.push(ColumnDesign {
            name: "slug".into(),
            data_type: "varchar".into(),
            length: "80".into(),
            nullable: false,
            default: DefaultValue::Text(String::new()),
            ..ColumnDesign::default()
        });
        for index in &mut design.indexes {
            for column in &mut index.columns {
                if column.name == "parent_id" {
                    column.name = "owner_id".into();
                }
            }
        }
        design.indexes.retain(|i| i.name != "ft_note");
        design.indexes.push(IndexDesign {
            kind: IndexKind::Unique,
            name: "uq_slug".into(),
            columns: vec![IndexColumn {
                name: "slug".into(),
                ..IndexColumn::default()
            }],
            ..IndexDesign::default()
        });
        design.foreign_keys[0].columns = vec!["owner_id".into()];
        design.foreign_keys[0].on_delete = "CASCADE".into();
        design.options.comment = "Kids".into();
        design.name = "sd_kids".into();

        let sql = statements("shop", Some(&original), &design);
        assert_eq!(
            sql,
            [
                "ALTER TABLE `shop`.`sd_child`\n  DROP FOREIGN KEY `fk_parent`",
                "ALTER TABLE `shop`.`sd_child`\n  \
                 DROP INDEX `ft_note`,\n  \
                 DROP COLUMN `data`,\n  \
                 CHANGE COLUMN `note` `note` text NULL AFTER `id`,\n  \
                 CHANGE COLUMN `parent_id` `owner_id` int unsigned NULL DEFAULT NULL,\n  \
                 CHANGE COLUMN `price` `price` decimal(12,2) NOT NULL DEFAULT '0.00',\n  \
                 ADD COLUMN `slug` varchar(80) NOT NULL DEFAULT '' AFTER `total`,\n  \
                 ADD UNIQUE KEY `uq_slug` (`slug`),\n  \
                 COMMENT='Kids'",
                "ALTER TABLE `shop`.`sd_child`\n  \
                 ADD CONSTRAINT `fk_parent` FOREIGN KEY (`owner_id`) REFERENCES `sd_parent` (`id`) ON DELETE CASCADE ON UPDATE CASCADE",
                "RENAME TABLE `shop`.`sd_child` TO `shop`.`sd_kids`",
            ]
        );
    }

    #[test]
    fn a_new_table() {
        let design = TableDesign {
            name: "t".into(),
            columns: vec![ColumnDesign {
                name: "id".into(),
                data_type: "int".into(),
                auto_increment: true,
                ..ColumnDesign::default()
            }],
            indexes: vec![IndexDesign {
                kind: IndexKind::Primary,
                columns: vec![IndexColumn {
                    name: "id".into(),
                    ..IndexColumn::default()
                }],
                ..IndexDesign::default()
            }],
            ..TableDesign::default()
        };
        assert_eq!(
            statements("db", None, &design),
            ["CREATE TABLE `db`.`t` (\n  `id` int NOT NULL AUTO_INCREMENT,\n  PRIMARY KEY (`id`)\n)"]
        );
    }
}
