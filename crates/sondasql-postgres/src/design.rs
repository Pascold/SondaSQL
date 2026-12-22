//! Tables of PostgreSQL for the table designer: read from the statements
//! the driver makes for a table (`CREATE TABLE`, foreign keys, indexes and
//! comments) and changed with `ALTER TABLE`. All statements of one change
//! go to the server at once, so they run in one transaction.

use std::collections::BTreeMap;

use sondasql_core::design::{
    renames, ColumnDesign, DefaultValue, ForeignKeyDesign, IndexColumn, IndexDesign, IndexKind,
    TableDesign,
};
use sondasql_core::sql::split::split_with;
use sondasql_core::sql::tokens::{tokenize_with, TokenKind};
use sondasql_core::sql::SqlSyntax;

use crate::sql::{quote_ident, quote_text};

/// The mark of a unique key that is a constraint, not an index.
const CONSTRAINT: &str = "CONSTRAINT";

struct Tokens<'a> {
    text: &'a str,
    list: Vec<(usize, usize, TokenKind)>,
}

impl<'a> Tokens<'a> {
    fn new(text: &'a str) -> Self {
        let list = tokenize_with(text, SqlSyntax::Postgres)
            .into_iter()
            .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
            .map(|t| (t.start, t.end, t.kind))
            .collect();
        Self { text, list }
    }

    fn len(&self) -> usize {
        self.list.len()
    }

    fn text(&self, k: usize) -> &'a str {
        self.list.get(k).map_or("", |(s, e, _)| &self.text[*s..*e])
    }

    fn is(&self, k: usize, word: &str) -> bool {
        self.text(k).eq_ignore_ascii_case(word)
    }

    fn kind(&self, k: usize) -> Option<TokenKind> {
        self.list.get(k).map(|t| t.2)
    }

    fn span(&self, from: usize, to: usize) -> &'a str {
        if from >= to || from >= self.len() {
            return "";
        }
        let end = self.list[(to - 1).min(self.len() - 1)].1;
        self.text.get(self.list[from].0..end).unwrap_or_default()
    }

    fn close(&self, open: usize) -> usize {
        let mut depth = 0;
        let mut k = open;
        while k < self.len() {
            match self.text(k) {
                "(" | "[" => depth += 1,
                ")" | "]" => {
                    depth -= 1;
                    if depth == 0 {
                        return k + 1;
                    }
                }
                _ => {}
            }
            k += 1;
        }
        self.len()
    }

    fn items(&self, from: usize, to: usize) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut start = from;
        let mut k = from;
        while k < to {
            match self.text(k) {
                "(" => {
                    k = self.close(k);
                    continue;
                }
                "," => {
                    out.push((start, k));
                    start = k + 1;
                }
                _ => {}
            }
            k += 1;
        }
        if start < to {
            out.push((start, to));
        }
        out
    }

    /// Index after `a.b` or `a`, and the last name.
    fn qualified(&self, k: usize) -> (usize, Option<String>, String) {
        if self.text(k + 1) == "." {
            (
                k + 3,
                Some(unquote(self.text(k))),
                unquote(self.text(k + 2)),
            )
        } else {
            (k + 1, None, unquote(self.text(k)))
        }
    }

    /// Names in the parentheses at `open`.
    fn names(&self, open: usize) -> (usize, Vec<String>) {
        let end = self.close(open);
        let names = self
            .items(open + 1, end - 1)
            .into_iter()
            .map(|(s, _)| unquote(self.text(s)))
            .collect();
        (end, names)
    }
}

pub(crate) fn unquote(word: &str) -> String {
    if word.len() >= 2 && word.starts_with('"') && word.ends_with('"') {
        word[1..word.len() - 1].replace("\"\"", "\"")
    } else {
        word.to_owned()
    }
}

/// The text of a `'…'` literal, if `text` is one, maybe with a cast.
fn string_value(text: &str) -> Option<String> {
    let tokens = Tokens::new(text);
    if tokens.kind(0) != Some(TokenKind::String) || !tokens.text(0).starts_with('\'') {
        return None;
    }
    let rest = tokens.span(1, tokens.len());
    // A cast to a type name, such as `::character varying`, keeps it a
    // plain value.
    let cast = rest.is_empty()
        || rest.strip_prefix("::").is_some_and(|t| {
            !t.contains("::")
                && t.chars()
                    .all(|c| c.is_alphanumeric() || " _()[],\"".contains(c))
        });
    cast.then(|| {
        let quoted = tokens.text(0);
        // Without its last quote it is an unfinished text.
        let inner = quoted.get(1..quoted.len() - 1).unwrap_or_default();
        inner.replace("''", "'")
    })
}

const COLUMN_WORDS: [&str; 10] = [
    "COLLATE",
    "GENERATED",
    "DEFAULT",
    "NOT",
    "NULL",
    "CONSTRAINT",
    "PRIMARY",
    "UNIQUE",
    "CHECK",
    "REFERENCES",
];

fn column_word(word: &str) -> bool {
    COLUMN_WORDS.iter().any(|w| w.eq_ignore_ascii_case(word))
}

fn column(tokens: &Tokens<'_>, from: usize, to: usize) -> ColumnDesign {
    let name = unquote(tokens.text(from));
    let mut column = ColumnDesign {
        original: Some(name.clone()),
        name,
        nullable: true,
        ..ColumnDesign::default()
    };
    let mut k = from + 1;
    let mut words = Vec::new();
    while k < to && !column_word(tokens.text(k)) {
        if tokens.text(k) == "(" && column.length.is_empty() {
            let end = tokens.close(k);
            column.length = tokens.span(k + 1, end - 1).to_owned();
            k = end;
            continue;
        }
        words.push(tokens.text(k).to_owned());
        k += 1;
    }
    column.data_type = words.join(" ").replace(" [ ]", "[]").replace(" []", "[]");
    // Serial is NOT NULL without saying so.
    column.nullable = serial_base(&column).is_none();
    let mut extra = Vec::new();
    while k < to {
        match tokens.text(k).to_ascii_uppercase().as_str() {
            "COLLATE" => {
                column.collation = unquote(tokens.text(k + 1));
                k += 2;
            }
            "GENERATED" => {
                let start = k;
                if tokens.is(k + 1, "ALWAYS") && tokens.is(k + 2, "AS") && tokens.text(k + 3) == "("
                {
                    k = tokens.close(k + 3);
                    if tokens.is(k, "STORED") || tokens.is(k, "VIRTUAL") {
                        k += 1;
                    }
                } else {
                    while k < to && !tokens.is(k, "IDENTITY") {
                        k += 1;
                    }
                    k += 1;
                    if tokens.text(k) == "(" {
                        k = tokens.close(k);
                    }
                    column.auto_increment = true;
                }
                extra.push(tokens.span(start, k).to_owned());
            }
            "DEFAULT" => {
                let start = k + 1;
                k = start;
                while k < to {
                    // `NULL` right after DEFAULT is the value; later it, or
                    // `NOT NULL`, belongs to the column.
                    let null_after = k > start && tokens.is(k, "NULL");
                    if (tokens.is(k, "NOT") && tokens.is(k + 1, "NULL")) || null_after {
                        break;
                    }
                    if tokens.text(k) == "(" {
                        k = tokens.close(k);
                    } else {
                        k += 1;
                    }
                }
                let value = tokens.span(start, k);
                column.default = if value.eq_ignore_ascii_case("NULL") {
                    DefaultValue::Null
                } else if let Some(text) = string_value(value) {
                    DefaultValue::Text(text)
                } else {
                    DefaultValue::Expression(value.to_owned())
                };
            }
            "NOT" => {
                column.nullable = false;
                k += 2;
            }
            "NULL" => {
                column.nullable = true;
                k += 1;
            }
            _ => {
                extra.push(tokens.text(k).to_owned());
                k += 1;
            }
        }
    }
    column.extra = extra.join(" ");
    column
}

/// `name [DESC]` or an expression.
fn index_column(tokens: &Tokens<'_>, from: usize, to: usize) -> IndexColumn {
    let mut end = to;
    let mut descending = false;
    while end > from
        && (tokens.is(end - 1, "DESC")
            || tokens.is(end - 1, "ASC")
            || tokens.is(end - 1, "FIRST")
            || tokens.is(end - 1, "LAST")
            || tokens.is(end - 1, "NULLS"))
    {
        descending |= tokens.is(end - 1, "DESC");
        end -= 1;
    }
    let simple = end == from + 1
        && matches!(
            tokens.kind(from),
            Some(TokenKind::Identifier | TokenKind::QuotedIdentifier | TokenKind::Keyword)
        );
    // A column with an operator class or a collation, such as
    // `embedding vector_l2_ops`: the column in parentheses, then the rest.
    let named = end > from + 1
        && matches!(
            tokens.kind(from),
            Some(TokenKind::Identifier | TokenKind::QuotedIdentifier | TokenKind::Keyword)
        )
        && (from + 1..end).all(|k| {
            matches!(
                tokens.kind(k),
                Some(TokenKind::Identifier | TokenKind::QuotedIdentifier | TokenKind::Keyword)
            ) || tokens.text(k) == "."
        });
    let name = if simple {
        unquote(tokens.text(from))
    } else if named {
        format!("({}) {}", tokens.text(from), tokens.span(from + 1, end))
    } else {
        let text = tokens.span(from, end);
        if text.starts_with('(') && tokens.close(from) == end {
            text.to_owned()
        } else {
            format!("({text})")
        }
    };
    IndexColumn {
        name,
        length: String::new(),
        descending,
    }
}

fn table_constraint(tokens: &Tokens<'_>, from: usize, to: usize, design: &mut TableDesign) {
    let mut k = from;
    let mut name = String::new();
    if tokens.is(k, "CONSTRAINT") {
        name = unquote(tokens.text(k + 1));
        k += 2;
    }
    let columns = |open: usize| -> Vec<IndexColumn> {
        let end = tokens.close(open);
        tokens
            .items(open + 1, end - 1)
            .into_iter()
            .map(|(s, e)| index_column(tokens, s, e))
            .collect()
    };
    if tokens.is(k, "PRIMARY") {
        design.indexes.insert(
            0,
            IndexDesign {
                original: Some(name),
                kind: IndexKind::Primary,
                name: String::new(),
                columns: columns(k + 2),
                extra: String::new(),
            },
        );
    } else if tokens.is(k, "UNIQUE") {
        design.indexes.push(IndexDesign {
            original: Some(name.clone()),
            kind: IndexKind::Unique,
            name,
            columns: columns(k + 1),
            extra: CONSTRAINT.into(),
        });
    } else {
        design
            .other_definitions
            .push(tokens.span(from, to).to_owned());
    }
}

/// `FOREIGN KEY (a) REFERENCES s.t(b) ON UPDATE … ON DELETE …`, from `k`.
fn foreign_key(tokens: &Tokens<'_>, k: usize, name: String, schema: &str) -> ForeignKeyDesign {
    let (after, columns) = tokens.names(k + 2);
    let (after, ref_schema, ref_table) = tokens.qualified(after + 1);
    let (mut after, ref_columns) = if tokens.text(after) == "(" {
        tokens.names(after)
    } else {
        (after, Vec::new())
    };
    let mut key = ForeignKeyDesign {
        original: Some(name.clone()),
        name,
        columns,
        ref_database: ref_schema.filter(|s| s != schema).unwrap_or_default(),
        ref_table,
        ref_columns,
        ..ForeignKeyDesign::default()
    };
    while after < tokens.len() {
        if tokens.is(after, "ON") {
            let delete = tokens.is(after + 1, "DELETE");
            let mut end = after + 2;
            while end < tokens.len()
                && !tokens.is(end, "ON")
                && !tokens.is(end, "MATCH")
                && !tokens.is(end, "DEFERRABLE")
                && !tokens.is(end, "NOT")
            {
                end += 1;
            }
            let rule = tokens.span(after + 2, end).to_ascii_uppercase();
            if delete {
                key.on_delete = rule;
            } else {
                key.on_update = rule;
            }
            after = end;
        } else {
            after += 1;
        }
    }
    key
}

/// `CREATE [UNIQUE] INDEX n ON s.t [USING m] (cols) …`.
fn index(tokens: &Tokens<'_>) -> Option<IndexDesign> {
    let mut k = 1;
    let unique = tokens.is(k, "UNIQUE");
    if unique {
        k += 1;
    }
    if !tokens.is(k, "INDEX") {
        return None;
    }
    k += 1;
    if tokens.is(k, "IF") {
        k += 3;
    }
    let (k, _, name) = tokens.qualified(k);
    let (mut k, _, _) = tokens.qualified(k + 1);
    let mut method = String::new();
    if tokens.is(k, "USING") {
        if !tokens.is(k + 1, "btree") {
            method = format!("USING {}", tokens.text(k + 1));
        }
        k += 2;
    }
    let end = tokens.close(k);
    let columns = tokens
        .items(k + 1, end - 1)
        .into_iter()
        .map(|(s, e)| index_column(tokens, s, e))
        .collect();
    let rest = tokens.span(end, tokens.len());
    let extra = [method.as_str(), rest]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    Some(IndexDesign {
        original: Some(name.clone()),
        kind: if unique {
            IndexKind::Unique
        } else {
            IndexKind::Index
        },
        name,
        columns,
        extra,
    })
}

/// The table of the statements [`crate::sql::create_table`] writes.
pub(crate) fn parse(create: &str) -> Option<TableDesign> {
    let statements = split_with(create, SqlSyntax::Postgres);
    let first = statements.first()?;
    let tokens = Tokens::new(&first.text);
    if !tokens.is(0, "CREATE") || !tokens.is(1, "TABLE") {
        return None;
    }
    let mut k = 2;
    if tokens.is(k, "IF") {
        k += 3;
    }
    let (k, schema, name) = tokens.qualified(k);
    let schema = schema.unwrap_or_default();
    if tokens.text(k) != "(" {
        return None;
    }
    let end = tokens.close(k);
    let mut design = TableDesign {
        name,
        ..TableDesign::default()
    };
    for (from, to) in tokens.items(k + 1, end - 1) {
        let first = tokens.text(from);
        let constraint = [
            "CONSTRAINT",
            "PRIMARY",
            "UNIQUE",
            "CHECK",
            "EXCLUDE",
            "FOREIGN",
        ]
        .iter()
        .any(|w| w.eq_ignore_ascii_case(first))
            && tokens.kind(from) == Some(TokenKind::Keyword);
        if constraint {
            table_constraint(&tokens, from, to, &mut design);
        } else {
            design.columns.push(column(&tokens, from, to));
        }
    }
    design.options.other = tokens.span(end, tokens.len()).to_owned();
    for statement in &statements[1..] {
        let tokens = Tokens::new(&statement.text);
        if tokens.is(0, "ALTER") && tokens.is(1, "TABLE") {
            let (k, _, _) = tokens.qualified(2);
            if tokens.is(k, "ADD") && tokens.is(k + 1, "CONSTRAINT") && tokens.is(k + 3, "FOREIGN")
            {
                let name = unquote(tokens.text(k + 2));
                design
                    .foreign_keys
                    .push(foreign_key(&tokens, k + 3, name, &schema));
            }
        } else if tokens.is(0, "CREATE") {
            if let Some(index) = index(&tokens) {
                design.indexes.push(index);
            }
        } else if tokens.is(0, "COMMENT") && tokens.is(1, "ON") {
            let comment = string_value(tokens.text(tokens.len() - 1)).unwrap_or_default();
            if tokens.is(2, "TABLE") {
                design.options.comment = comment;
            } else if tokens.is(2, "COLUMN") {
                // `s.t.c`: the last name is the column.
                let mut k = 3;
                while tokens.text(k + 1) == "." {
                    k += 2;
                }
                let name = unquote(tokens.text(k));
                if let Some(column) = design.columns.iter_mut().find(|c| c.name == name) {
                    column.comment = comment;
                }
            }
        }
    }
    Some(design)
}

/// A type with its length where PostgreSQL wants it: `varchar(20)`,
/// `timestamp(3) with time zone`, `numeric(10,2)[]`.
fn type_sql(column: &ColumnDesign) -> String {
    let data_type = column.data_type.trim();
    let length = column.length.trim();
    if length.is_empty() {
        return data_type.to_owned();
    }
    let (base, array) = match data_type.strip_suffix("[]") {
        Some(base) => (base, "[]"),
        None => (data_type, ""),
    };
    let lower = base.to_ascii_lowercase();
    if lower.starts_with("timestamp ") || lower.starts_with("time ") {
        let (first, rest) = base.split_once(' ').unwrap_or((base, ""));
        format!("{first}({length}) {rest}{array}")
    } else {
        format!("{base}({length}){array}")
    }
}

/// The integer type a serial type stands for: only a new column can be
/// `serial`, which makes its sequence, its default and NOT NULL.
fn serial_base(column: &ColumnDesign) -> Option<&'static str> {
    match column.data_type.trim().to_ascii_lowercase().as_str() {
        "serial" | "serial4" => Some("integer"),
        "bigserial" | "serial8" => Some("bigint"),
        "smallserial" | "serial2" => Some("smallint"),
        _ => None,
    }
}

/// The statement that sets the counter of a serial or identity column past
/// its highest value.
fn count_on(table: &str, column: &str) -> String {
    format!(
        "SELECT setval(pg_get_serial_sequence({}, {}), coalesce(max({}), 0) + 1, false) FROM {table}",
        quote_text(table),
        quote_text(column),
        quote_ident(column)
    )
}

fn default_sql(default: &DefaultValue) -> Option<String> {
    match default {
        DefaultValue::None => None,
        DefaultValue::Null => Some("NULL".into()),
        DefaultValue::Text(text) => Some(quote_text(text)),
        DefaultValue::Expression(e) => Some(e.trim().to_owned()),
    }
}

fn identity(column: &ColumnDesign) -> Option<String> {
    if !column.auto_increment {
        return None;
    }
    Some(
        column
            .extra
            .split_inclusive("IDENTITY")
            .next()
            .filter(|e| e.contains("IDENTITY"))
            .map_or("GENERATED BY DEFAULT AS IDENTITY", str::trim)
            .to_owned(),
    )
}

fn column_sql(column: &ColumnDesign) -> String {
    let mut out = format!("{} {}", quote_ident(column.name.trim()), type_sql(column));
    if !column.collation.trim().is_empty() {
        out.push_str(&format!(
            " COLLATE {}",
            quote_ident(column.collation.trim())
        ));
    }
    if let Some(identity) = identity(column) {
        out.push(' ');
        out.push_str(&identity);
    } else if column.extra.trim_start().starts_with("GENERATED") {
        out.push(' ');
        out.push_str(column.extra.trim());
    } else if let Some(default) = default_sql(&column.default) {
        out.push_str(&format!(" DEFAULT {default}"));
    }
    if !column.nullable {
        out.push_str(" NOT NULL");
    }
    out
}

fn index_columns(columns: &[IndexColumn]) -> String {
    columns
        .iter()
        .map(|c| {
            let name = if c.name.starts_with('(') {
                c.name.clone()
            } else {
                quote_ident(&c.name)
            };
            if c.descending {
                format!("{name} DESC")
            } else {
                name
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn names(list: &[String]) -> String {
    list.iter()
        .map(|n| quote_ident(n))
        .collect::<Vec<_>>()
        .join(", ")
}

fn is_constraint(index: &IndexDesign) -> bool {
    index.kind == IndexKind::Primary || index.extra == CONSTRAINT
}

fn create_index(schema: &str, table: &str, index: &IndexDesign) -> String {
    let unique = if index.kind == IndexKind::Unique {
        "UNIQUE "
    } else {
        ""
    };
    let extra = index.extra.trim();
    let (method, rest) = match extra.strip_prefix("USING ") {
        Some(after) => {
            let (method, rest) = after.split_once(' ').unwrap_or((after, ""));
            (format!(" USING {method}"), rest.trim())
        }
        None => (String::new(), extra),
    };
    let mut sql = format!(
        "CREATE {unique}INDEX {} ON {}.{}{method} ({})",
        quote_ident(index.name.trim()),
        quote_ident(schema),
        quote_ident(table),
        index_columns(&index.columns)
    );
    if !rest.is_empty() {
        sql.push(' ');
        sql.push_str(rest);
    }
    sql
}

fn foreign_key_sql(schema: &str, key: &ForeignKeyDesign) -> String {
    let ref_schema = if key.ref_database.trim().is_empty() {
        schema
    } else {
        key.ref_database.trim()
    };
    let name = key.name.trim();
    let mut sql = if name.is_empty() {
        String::new()
    } else {
        format!("CONSTRAINT {} ", quote_ident(name))
    };
    sql.push_str(&format!(
        "FOREIGN KEY ({}) REFERENCES {}.{} ({})",
        names(&key.columns),
        quote_ident(ref_schema),
        quote_ident(key.ref_table.trim()),
        names(&key.ref_columns)
    ));
    if !key.on_update.trim().is_empty() && key.on_update.trim() != "NO ACTION" {
        sql.push_str(&format!(" ON UPDATE {}", key.on_update.trim()));
    }
    if !key.on_delete.trim().is_empty() && key.on_delete.trim() != "NO ACTION" {
        sql.push_str(&format!(" ON DELETE {}", key.on_delete.trim()));
    }
    sql
}

fn unique_sql(index: &IndexDesign) -> String {
    let name = index.name.trim();
    let prefix = if name.is_empty() {
        String::new()
    } else {
        format!("CONSTRAINT {} ", quote_ident(name))
    };
    match index.kind {
        IndexKind::Primary => format!("{prefix}PRIMARY KEY ({})", index_columns(&index.columns)),
        _ => format!("{prefix}UNIQUE ({})", index_columns(&index.columns)),
    }
}

/// The name of a `CONSTRAINT "n" …` definition.
fn definition_name(definition: &str) -> Option<String> {
    let tokens = Tokens::new(definition);
    tokens.is(0, "CONSTRAINT").then(|| unquote(tokens.text(1)))
}

/// The statements, sent as one so they run in one transaction.
fn together(statements: Vec<String>) -> Vec<String> {
    if statements.is_empty() {
        statements
    } else {
        vec![statements.join(";\n")]
    }
}

pub(crate) fn statements(
    schema: &str,
    original: Option<&TableDesign>,
    design: &TableDesign,
) -> Vec<String> {
    let name = design.name.trim();
    let target = format!("{}.{}", quote_ident(schema), quote_ident(name));
    let Some(original) = original else {
        let mut parts: Vec<String> = design.columns.iter().map(column_sql).collect();
        for index in design.indexes.iter().filter(|i| is_constraint(i)) {
            parts.push(unique_sql(index));
        }
        parts.extend(design.other_definitions.iter().cloned());
        let mut out = vec![format!(
            "CREATE TABLE {target} (\n  {}\n)",
            parts.join(",\n  ")
        )];
        for key in &design.foreign_keys {
            out.push(format!(
                "ALTER TABLE {target} ADD {}",
                foreign_key_sql(schema, key)
            ));
        }
        for index in design.indexes.iter().filter(|i| !is_constraint(i)) {
            out.push(create_index(schema, name, index));
        }
        if !design.options.comment.trim().is_empty() {
            out.push(format!(
                "COMMENT ON TABLE {target} IS {}",
                quote_text(design.options.comment.trim())
            ));
        }
        for column in design
            .columns
            .iter()
            .filter(|c| !c.comment.trim().is_empty())
        {
            out.push(format!(
                "COMMENT ON COLUMN {target}.{} IS {}",
                quote_ident(column.name.trim()),
                quote_text(column.comment.trim())
            ));
        }
        return together(out);
    };

    let mut out = Vec::new();
    let mut table = format!("{}.{}", quote_ident(schema), quote_ident(&original.name));
    if original.name != name {
        out.push(format!(
            "ALTER TABLE {table} RENAME TO {}",
            quote_ident(name)
        ));
        table = target.clone();
    }
    let renamed: BTreeMap<String, String> = renames(design);
    for (old, new) in &renamed {
        out.push(format!(
            "ALTER TABLE {table} RENAME COLUMN {} TO {}",
            quote_ident(old),
            quote_ident(new)
        ));
    }
    // What goes away first, then what changes, then what is new.
    let same_key = |a: &ForeignKeyDesign, b: &ForeignKeyDesign| {
        a.name == b.name
            && a.columns == b.columns
            && a.ref_table == b.ref_table
            && a.ref_columns == b.ref_columns
            && a.ref_database == b.ref_database
            && a.on_update == b.on_update
            && a.on_delete == b.on_delete
    };
    let rename_columns = |columns: &[String]| -> Vec<String> {
        columns
            .iter()
            .map(|c| renamed.get(c).cloned().unwrap_or_else(|| c.clone()))
            .collect()
    };
    let moved_key = |key: &ForeignKeyDesign| ForeignKeyDesign {
        columns: rename_columns(&key.columns),
        ..key.clone()
    };
    for key in &original.foreign_keys {
        let kept = design
            .foreign_keys
            .iter()
            .any(|k| k.original == key.original && same_key(&moved_key(key), k));
        if !kept {
            out.push(format!(
                "ALTER TABLE {table} DROP CONSTRAINT {}",
                quote_ident(key.original.as_deref().unwrap_or(&key.name))
            ));
        }
    }
    let moved_index = |index: &IndexDesign| IndexDesign {
        columns: index
            .columns
            .iter()
            .map(|c| IndexColumn {
                name: renamed
                    .get(&c.name)
                    .cloned()
                    .unwrap_or_else(|| c.name.clone()),
                ..c.clone()
            })
            .collect(),
        ..index.clone()
    };
    let same_index = |a: &IndexDesign, b: &IndexDesign| {
        a.original == b.original
            && a.kind == b.kind
            && a.name == b.name
            && a.columns == b.columns
            && a.extra == b.extra
    };
    for index in &original.indexes {
        let kept = design
            .indexes
            .iter()
            .any(|i| same_index(&moved_index(index), i));
        if kept {
            continue;
        }
        let old_name = index.original.as_deref().unwrap_or(&index.name);
        if is_constraint(index) {
            out.push(format!(
                "ALTER TABLE {table} DROP CONSTRAINT {}",
                quote_ident(old_name)
            ));
        } else {
            out.push(format!(
                "DROP INDEX {}.{}",
                quote_ident(schema),
                quote_ident(old_name)
            ));
        }
    }
    for definition in &original.other_definitions {
        if !design.other_definitions.contains(definition) {
            if let Some(constraint) = definition_name(definition) {
                out.push(format!(
                    "ALTER TABLE {table} DROP CONSTRAINT {}",
                    quote_ident(&constraint)
                ));
            }
        }
    }
    for column in &original.columns {
        if !design
            .columns
            .iter()
            .any(|c| c.original.as_ref() == Some(&column.name))
        {
            out.push(format!(
                "ALTER TABLE {table} DROP COLUMN {}",
                quote_ident(&column.name)
            ));
        }
    }
    for column in &design.columns {
        let Some(old) = column
            .original
            .as_ref()
            .and_then(|o| original.columns.iter().find(|c| &c.name == o))
        else {
            out.push(format!(
                "ALTER TABLE {table} ADD COLUMN {}",
                column_sql(column)
            ));
            if !column.comment.trim().is_empty() {
                out.push(format!(
                    "COMMENT ON COLUMN {table}.{} IS {}",
                    quote_ident(column.name.trim()),
                    quote_text(column.comment.trim())
                ));
            }
            continue;
        };
        let c = quote_ident(column.name.trim());
        let (serial, was_serial) = (serial_base(column), serial_base(old));
        let new_type = serial.map_or_else(|| type_sql(column), str::to_owned);
        let old_type = was_serial.map_or_else(|| type_sql(old), str::to_owned);
        if was_serial.is_some() && serial.is_none() {
            // Its sequence goes with it.
            let change = format!(
                "DECLARE s text := pg_get_serial_sequence({}, {}); BEGIN \
                 ALTER TABLE {table} ALTER COLUMN {c} DROP DEFAULT; EXECUTE 'DROP SEQUENCE ' || s; END",
                quote_text(&table),
                quote_text(column.name.trim())
            );
            out.push(format!("DO {}", quote_text(&change)));
        }
        if new_type != old_type || column.collation != old.collation {
            let collation = if column.collation.trim().is_empty() {
                String::new()
            } else {
                format!(" COLLATE {}", quote_ident(column.collation.trim()))
            };
            out.push(format!(
                "ALTER TABLE {table} ALTER COLUMN {c} TYPE {new_type}{collation} USING {c}::{new_type}"
            ));
            if serial.is_some() && was_serial.is_some() {
                // The counter would still end at the limit of the old type.
                let change = format!(
                    "BEGIN EXECUTE 'ALTER SEQUENCE ' || pg_get_serial_sequence({}, {}) || ' AS {new_type}'; END",
                    quote_text(&table),
                    quote_text(column.name.trim())
                );
                out.push(format!("DO {}", quote_text(&change)));
            }
        }
        if serial.is_some() && was_serial.is_none() {
            if old.auto_increment {
                out.push(format!(
                    "ALTER TABLE {table} ALTER COLUMN {c} DROP IDENTITY IF EXISTS"
                ));
            }
            let sequence = format!(
                "{}.{}",
                quote_ident(schema),
                quote_ident(&format!("{}_{}_seq", name, column.name.trim()))
            );
            out.push(format!(
                "CREATE SEQUENCE {sequence} AS {new_type} OWNED BY {table}.{c}"
            ));
            out.push(count_on(&table, column.name.trim()));
            out.push(format!(
                "ALTER TABLE {table} ALTER COLUMN {c} SET DEFAULT nextval({}::regclass)",
                quote_text(&sequence)
            ));
        }
        if serial.is_none() && column.auto_increment != old.auto_increment {
            out.push(if column.auto_increment {
                format!(
                    "ALTER TABLE {table} ALTER COLUMN {c} ADD {}",
                    identity(column).unwrap_or_default()
                ) + &format!(";\n{}", count_on(&table, column.name.trim()))
            } else {
                format!("ALTER TABLE {table} ALTER COLUMN {c} DROP IDENTITY IF EXISTS")
            });
        }
        if column.default != old.default && !column.auto_increment && serial.is_none() {
            out.push(match default_sql(&column.default) {
                Some(default) => {
                    format!("ALTER TABLE {table} ALTER COLUMN {c} SET DEFAULT {default}")
                }
                None => format!("ALTER TABLE {table} ALTER COLUMN {c} DROP DEFAULT"),
            });
        }
        let nullable = column.nullable && serial.is_none();
        if nullable != old.nullable {
            out.push(format!(
                "ALTER TABLE {table} ALTER COLUMN {c} {} NOT NULL",
                if nullable { "DROP" } else { "SET" }
            ));
        }
        if column.comment.trim() != old.comment.trim() {
            let comment = if column.comment.trim().is_empty() {
                "NULL".to_owned()
            } else {
                quote_text(column.comment.trim())
            };
            out.push(format!("COMMENT ON COLUMN {table}.{c} IS {comment}"));
        }
    }
    for definition in &design.other_definitions {
        if !original.other_definitions.contains(definition) {
            out.push(format!("ALTER TABLE {table} ADD {definition}"));
        }
    }
    for index in &design.indexes {
        let kept = original
            .indexes
            .iter()
            .any(|o| same_index(&moved_index(o), index));
        if kept {
            continue;
        }
        if is_constraint(index) {
            out.push(format!("ALTER TABLE {table} ADD {}", unique_sql(index)));
        } else {
            out.push(create_index(schema, name, index));
        }
    }
    for key in &design.foreign_keys {
        let kept = original
            .foreign_keys
            .iter()
            .any(|o| o.original == key.original && same_key(&moved_key(o), key));
        if !kept {
            out.push(format!(
                "ALTER TABLE {table} ADD {}",
                foreign_key_sql(schema, key)
            ));
        }
    }
    if design.options.comment.trim() != original.options.comment.trim() {
        let comment = if design.options.comment.trim().is_empty() {
            "NULL".to_owned()
        } else {
            quote_text(design.options.comment.trim())
        };
        out.push(format!("COMMENT ON TABLE {table} IS {comment}"));
    }
    together(out)
}

/// The table at once, and after the rows its foreign keys and the counters
/// of its serial and identity columns set past the highest value.
pub(crate) fn defer_in_dump(create: &str) -> (String, Vec<String>) {
    let statements = split_with(create, SqlSyntax::Postgres);
    let mut now = Vec::new();
    let mut later = Vec::new();
    for statement in &statements {
        let foreign =
            statement.text.starts_with("ALTER TABLE") && statement.text.contains(" FOREIGN KEY ");
        if foreign {
            later.push(statement.text.clone());
        } else {
            now.push(statement.text.clone());
        }
    }
    if let Some(design) = parse(create) {
        let first = Tokens::new(&statements[0].text);
        let (_, schema, _) = first.qualified(2);
        let table = match schema {
            Some(schema) => format!("{}.{}", quote_ident(&schema), quote_ident(&design.name)),
            None => quote_ident(&design.name),
        };
        for column in &design.columns {
            if column.auto_increment || serial_base(column).is_some() {
                later.push(count_on(&table, &column.name));
            }
        }
    }
    (now.join(";\n"), later)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CREATE: &str = "CREATE TABLE \"sales\".\"orders\" (\n  \
        \"id\" integer GENERATED ALWAYS AS IDENTITY NOT NULL,\n  \
        \"code\" character varying(20) COLLATE \"C\" DEFAULT 'x'::character varying NOT NULL,\n  \
        \"made\" timestamp(3) with time zone DEFAULT now(),\n  \
        \"tags\" text[],\n  \"total\" numeric(10,2) DEFAULT 0,\n  \"n\" serial,\n  \
        \"twice\" integer GENERATED ALWAYS AS ((total * 2)) STORED,\n  \
        CONSTRAINT \"orders_pkey\" PRIMARY KEY (id),\n  CONSTRAINT \"orders_code_key\" UNIQUE (code),\n  \
        CONSTRAINT \"positive\" CHECK (total >= 0::numeric)\n);\n\
        ALTER TABLE \"sales\".\"orders\" ADD CONSTRAINT \"orders_customer\" FOREIGN KEY (code) REFERENCES public.customers(code) ON UPDATE CASCADE ON DELETE SET NULL;\n\
        CREATE INDEX orders_made ON sales.orders USING btree (made DESC) WHERE made IS NOT NULL;\n\
        CREATE INDEX orders_tags ON sales.orders USING gin (tags);\n\
        COMMENT ON TABLE \"sales\".\"orders\" IS 'All orders';\n\
        COMMENT ON COLUMN \"sales\".\"orders\".\"code\" IS 'Order''s code'";

    #[test]
    fn a_cut_statement_is_no_panic() {
        for end in 0..=CREATE.len() {
            parse(&CREATE[..end]);
        }
    }

    #[test]
    fn tables_are_read() {
        let design = parse(CREATE).unwrap();
        assert_eq!(design.name, "orders");
        let c = &design.columns;
        assert!(c[0].auto_increment && !c[0].nullable);
        assert_eq!(
            (c[1].data_type.as_str(), c[1].length.as_str()),
            ("character varying", "20")
        );
        assert_eq!(c[1].collation, "C");
        assert_eq!(c[1].default, DefaultValue::Text("x".into()));
        assert_eq!(c[1].comment, "Order's code");
        assert_eq!(
            (c[2].data_type.as_str(), c[2].length.as_str()),
            ("timestamp with time zone", "3")
        );
        assert_eq!(type_sql(&c[2]), "timestamp(3) with time zone");
        assert_eq!(c[2].default, DefaultValue::Expression("now()".into()));
        assert_eq!(c[3].data_type, "text[]");
        assert_eq!(c[5].data_type, "serial");
        assert!(c[6]
            .extra
            .starts_with("GENERATED ALWAYS AS ((total * 2)) STORED"));
        assert_eq!(design.indexes[0].kind, IndexKind::Primary);
        assert_eq!(design.indexes[0].original.as_deref(), Some("orders_pkey"));
        assert_eq!(design.indexes[1].extra, CONSTRAINT);
        assert_eq!(design.indexes[2].extra, "WHERE made IS NOT NULL");
        assert!(design.indexes[2].columns[0].descending);
        assert_eq!(design.indexes[3].extra, "USING gin");
        assert_eq!(
            design.other_definitions,
            ["CONSTRAINT \"positive\" CHECK (total >= 0::numeric)"]
        );
        let key = &design.foreign_keys[0];
        assert_eq!(
            (key.ref_database.as_str(), key.ref_table.as_str()),
            ("public", "customers")
        );
        assert_eq!(
            (key.on_update.as_str(), key.on_delete.as_str()),
            ("CASCADE", "SET NULL")
        );
        assert_eq!(design.options.comment, "All orders");
    }

    #[test]
    fn changes_are_alter_statements_in_one_piece() {
        let original = parse(CREATE).unwrap();
        let mut design = original.clone();
        design.columns[4].name = "amount".into();
        design.columns[4].length = "12,2".into();
        design.columns[1].nullable = true;
        design.columns[1].default = DefaultValue::None;
        design.columns.remove(3);
        design.columns.push(ColumnDesign {
            name: "paid".into(),
            data_type: "boolean".into(),
            nullable: false,
            default: DefaultValue::Expression("false".into()),
            ..ColumnDesign::default()
        });
        design.indexes.remove(3);
        design.foreign_keys[0].on_delete = "CASCADE".into();
        design.options.comment = String::new();
        let out = statements("sales", Some(&original), &design);
        assert_eq!(out.len(), 1);
        let lines: Vec<&str> = out[0].split(";\n").collect();
        assert_eq!(
            lines,
            [
                "ALTER TABLE \"sales\".\"orders\" RENAME COLUMN \"total\" TO \"amount\"",
                "ALTER TABLE \"sales\".\"orders\" DROP CONSTRAINT \"orders_customer\"",
                "DROP INDEX \"sales\".\"orders_tags\"",
                "ALTER TABLE \"sales\".\"orders\" DROP COLUMN \"tags\"",
                "ALTER TABLE \"sales\".\"orders\" ALTER COLUMN \"code\" DROP DEFAULT",
                "ALTER TABLE \"sales\".\"orders\" ALTER COLUMN \"code\" DROP NOT NULL",
                "ALTER TABLE \"sales\".\"orders\" ALTER COLUMN \"amount\" TYPE numeric(12,2) USING \"amount\"::numeric(12,2)",
                "ALTER TABLE \"sales\".\"orders\" ADD COLUMN \"paid\" boolean DEFAULT false NOT NULL",
                "ALTER TABLE \"sales\".\"orders\" ADD CONSTRAINT \"orders_customer\" FOREIGN KEY (\"code\") REFERENCES \"public\".\"customers\" (\"code\") ON UPDATE CASCADE ON DELETE CASCADE",
                "COMMENT ON TABLE \"sales\".\"orders\" IS NULL",
            ]
        );
    }

    #[test]
    fn dumps_add_keys_and_counters_last() {
        let (now, later) = defer_in_dump(CREATE);
        assert!(!now.contains("FOREIGN KEY"));
        assert!(now.contains("CREATE INDEX orders_tags"));
        assert!(later[0].contains("FOREIGN KEY"));
        assert_eq!(
            later[1],
            "SELECT setval(pg_get_serial_sequence('\"sales\".\"orders\"', 'id'), coalesce(max(\"id\"), 0) + 1, false) FROM \"sales\".\"orders\""
        );
        assert!(later[2].contains("'n'"));
    }
}
