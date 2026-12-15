//! Tables of SQLite for the table designer: read from the `CREATE TABLE`
//! statement and its `CREATE INDEX` statements, and written back. SQLite
//! changes little in place (renaming a table or a column, adding and
//! dropping columns); anything else rebuilds the table the way the SQLite
//! documentation describes, in one transaction.

use std::collections::BTreeMap;

use sondasql_core::design::{
    renames, ColumnDesign, DefaultValue, DesignProblem, ForeignKeyDesign, IndexColumn, IndexDesign,
    IndexKind, TableDesign,
};
use sondasql_core::sql::split::split_with;
use sondasql_core::sql::tokens::{tokenize_with, TokenKind};
use sondasql_core::sql::SqlSyntax;

use crate::objects::unquote;
use crate::sql::quote_ident;

/// Tokens without whitespace and comments.
struct Tokens<'a> {
    text: &'a str,
    list: Vec<(usize, usize, TokenKind)>,
}

impl<'a> Tokens<'a> {
    fn new(text: &'a str) -> Self {
        let list = tokenize_with(text, SqlSyntax::Sqlite)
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

    /// The text from token `from` to before token `to`, as written.
    fn span(&self, from: usize, to: usize) -> &'a str {
        if from >= to || from >= self.len() {
            return "";
        }
        let start = self.list[from].0;
        let end = self.list[(to - 1).min(self.len() - 1)].1;
        &self.text[start..end]
    }

    /// Index after the parenthesis that closes the one at `open`.
    fn close(&self, open: usize) -> usize {
        let mut depth = 0;
        let mut k = open;
        while k < self.len() {
            match self.text(k) {
                "(" => depth += 1,
                ")" => {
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

    /// Top-level pieces between `from` and `to`, split at commas.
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

    /// Index after a name that may be `schema.name`, and the name.
    fn qualified(&self, k: usize) -> (usize, String) {
        if self.text(k + 1) == "." {
            (k + 3, unquote(self.text(k + 2)))
        } else {
            (k + 1, unquote(self.text(k)))
        }
    }

    /// Names in parentheses at `open`: `("a", b DESC)`.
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

/// Words that start a column constraint, ending the type name.
const CONSTRAINT_WORDS: [&str; 11] = [
    "CONSTRAINT",
    "PRIMARY",
    "NOT",
    "NULL",
    "UNIQUE",
    "CHECK",
    "DEFAULT",
    "COLLATE",
    "REFERENCES",
    "GENERATED",
    "AS",
];

fn is_constraint_word(word: &str) -> bool {
    CONSTRAINT_WORDS
        .iter()
        .any(|w| w.eq_ignore_ascii_case(word))
}

/// `ON DELETE …`, `ON UPDATE …`, `MATCH …` and `DEFERRABLE …` after
/// `REFERENCES t (cols)`; returns the index after them.
fn key_actions(tokens: &Tokens<'_>, mut k: usize, to: usize, key: &mut ForeignKeyDesign) -> usize {
    while k < to {
        if tokens.is(k, "ON") && (tokens.is(k + 1, "DELETE") || tokens.is(k + 1, "UPDATE")) {
            let delete = tokens.is(k + 1, "DELETE");
            let mut end = k + 2;
            while end < to
                && !tokens.is(end, "ON")
                && !tokens.is(end, "MATCH")
                && !is_constraint_word(tokens.text(end))
                && !tokens.is(end, "DEFERRABLE")
                && !tokens.is(end, "NOT")
            {
                end += 1;
            }
            let action = tokens.span(k + 2, end).to_ascii_uppercase();
            if delete {
                key.on_delete = action;
            } else {
                key.on_update = action;
            }
            k = end;
        } else if tokens.is(k, "MATCH") {
            k += 2;
        } else if tokens.is(k, "DEFERRABLE")
            || (tokens.is(k, "NOT") && tokens.is(k + 1, "DEFERRABLE"))
        {
            // Kept out of the design; SQLite checks keys at the end of each
            // statement by default.
            k += if tokens.is(k, "NOT") { 2 } else { 1 };
            if tokens.is(k, "INITIALLY") {
                k += 2;
            }
        } else {
            break;
        }
    }
    k
}

/// One column definition.
fn column(tokens: &Tokens<'_>, from: usize, to: usize, design: &mut TableDesign) -> ColumnDesign {
    let name = unquote(tokens.text(from));
    let mut column = ColumnDesign {
        original: Some(name.clone()),
        name: name.clone(),
        nullable: true,
        ..ColumnDesign::default()
    };
    let mut k = from + 1;
    let mut type_words = Vec::new();
    while k < to && !is_constraint_word(tokens.text(k)) && tokens.text(k) != "(" {
        type_words.push(unquote(tokens.text(k)).to_ascii_lowercase());
        k += 1;
    }
    column.data_type = type_words.join(" ");
    if tokens.text(k) == "(" && !is_constraint_word(tokens.text(k)) {
        let end = tokens.close(k);
        column.length = tokens.span(k + 1, end - 1).to_owned();
        k = end;
    }
    let mut extra = Vec::new();
    let mut constraint: Option<String> = None;
    while k < to {
        let word = tokens.text(k).to_ascii_uppercase();
        match word.as_str() {
            "CONSTRAINT" => {
                constraint = Some(unquote(tokens.text(k + 1)));
                k += 2;
                continue;
            }
            "PRIMARY" => {
                k += 2;
                let mut descending = false;
                if tokens.is(k, "ASC") || tokens.is(k, "DESC") {
                    descending = tokens.is(k, "DESC");
                    k += 1;
                }
                if tokens.is(k, "ON") && tokens.is(k + 1, "CONFLICT") {
                    k += 3;
                }
                if tokens.is(k, "AUTOINCREMENT") {
                    column.auto_increment = true;
                    k += 1;
                }
                design.indexes.insert(
                    0,
                    IndexDesign {
                        original: Some("PRIMARY".into()),
                        kind: IndexKind::Primary,
                        name: String::new(),
                        columns: vec![IndexColumn {
                            name: name.clone(),
                            length: String::new(),
                            descending,
                        }],
                        extra: String::new(),
                    },
                );
            }
            "NOT" => {
                column.nullable = false;
                k += 2;
                if tokens.is(k, "ON") && tokens.is(k + 1, "CONFLICT") {
                    k += 3;
                }
            }
            "NULL" => {
                column.nullable = true;
                k += 1;
            }
            "UNIQUE" => {
                k += 1;
                if tokens.is(k, "ON") && tokens.is(k + 1, "CONFLICT") {
                    k += 3;
                }
                design.indexes.push(IndexDesign {
                    original: Some(String::new()),
                    kind: IndexKind::Unique,
                    name: String::new(),
                    columns: vec![IndexColumn {
                        name: name.clone(),
                        ..IndexColumn::default()
                    }],
                    extra: String::new(),
                });
            }
            "DEFAULT" => {
                k += 1;
                let start = k;
                if tokens.text(k) == "(" {
                    k = tokens.close(k);
                } else if tokens.text(k) == "-" || tokens.text(k) == "+" {
                    k += 2;
                } else {
                    k += 1;
                }
                let value = tokens.span(start, k);
                column.default = if value.eq_ignore_ascii_case("NULL") {
                    DefaultValue::Null
                } else if tokens.kind(start) == Some(TokenKind::String) {
                    DefaultValue::Text(unquote(value))
                } else {
                    DefaultValue::Expression(value.to_owned())
                };
            }
            "COLLATE" => {
                column.collation = unquote(tokens.text(k + 1));
                k += 2;
            }
            "REFERENCES" => {
                let (after, table) = tokens.qualified(k + 1);
                let (after, ref_columns) = if tokens.text(after) == "(" {
                    tokens.names(after)
                } else {
                    (after, Vec::new())
                };
                let mut key = ForeignKeyDesign {
                    original: Some(constraint.clone().unwrap_or_default()),
                    name: constraint.take().unwrap_or_default(),
                    columns: vec![name.clone()],
                    ref_table: table,
                    ref_columns,
                    ..ForeignKeyDesign::default()
                };
                k = key_actions(tokens, after, to, &mut key);
                design.foreign_keys.push(key);
            }
            "CHECK" | "GENERATED" | "AS" => {
                let start = k;
                while k < to && tokens.text(k) != "(" {
                    k += 1;
                }
                k = tokens.close(k);
                if tokens.is(k, "STORED") || tokens.is(k, "VIRTUAL") {
                    k += 1;
                }
                let prefix = constraint
                    .take()
                    .map(|c| format!("CONSTRAINT {} ", quote_ident(&c)))
                    .unwrap_or_default();
                extra.push(format!("{prefix}{}", tokens.span(start, k)));
            }
            _ => {
                extra.push(tokens.text(k).to_owned());
                k += 1;
            }
        }
        constraint = None;
    }
    column.extra = extra.join(" ");
    column
}

/// One table constraint.
fn table_constraint(tokens: &Tokens<'_>, from: usize, to: usize, design: &mut TableDesign) {
    let mut k = from;
    let mut name = String::new();
    if tokens.is(k, "CONSTRAINT") {
        name = unquote(tokens.text(k + 1));
        k += 2;
    }
    let index_columns = |open: usize| -> Vec<IndexColumn> {
        let end = tokens.close(open);
        tokens
            .items(open + 1, end - 1)
            .into_iter()
            .map(|(s, e)| index_column(tokens, s, e))
            .collect()
    };
    if tokens.is(k, "PRIMARY") {
        let columns = index_columns(k + 2);
        if columns.len() == 1 {
            if let Some(column) = design
                .columns
                .iter_mut()
                .find(|c| c.name == columns[0].name)
            {
                // `PRIMARY KEY (id AUTOINCREMENT)` does not exist; nothing to do.
                let _ = column;
            }
        }
        design.indexes.insert(
            0,
            IndexDesign {
                original: Some("PRIMARY".into()),
                kind: IndexKind::Primary,
                name: String::new(),
                columns,
                extra: String::new(),
            },
        );
    } else if tokens.is(k, "UNIQUE") {
        design.indexes.push(IndexDesign {
            original: Some(String::new()),
            kind: IndexKind::Unique,
            name: String::new(),
            columns: index_columns(k + 1),
            extra: String::new(),
        });
    } else if tokens.is(k, "FOREIGN") {
        let (after, columns) = tokens.names(k + 2);
        let (after, table) = tokens.qualified(after + 1);
        let (after, ref_columns) = if tokens.text(after) == "(" {
            tokens.names(after)
        } else {
            (after, Vec::new())
        };
        let mut key = ForeignKeyDesign {
            original: Some(name.clone()),
            name,
            columns,
            ref_table: table,
            ref_columns,
            ..ForeignKeyDesign::default()
        };
        key_actions(tokens, after, to, &mut key);
        design.foreign_keys.push(key);
    } else {
        design
            .other_definitions
            .push(tokens.span(from, to).to_owned());
    }
}

/// `name [COLLATE x] [ASC|DESC]`, or an expression.
fn index_column(tokens: &Tokens<'_>, from: usize, to: usize) -> IndexColumn {
    let mut end = to;
    let mut descending = false;
    if tokens.is(end - 1, "DESC") || tokens.is(end - 1, "ASC") {
        descending = tokens.is(end - 1, "DESC");
        end -= 1;
    }
    let simple = end == from + 1
        && matches!(
            tokens.kind(from),
            Some(TokenKind::Identifier | TokenKind::QuotedIdentifier | TokenKind::Keyword)
        );
    let name = if simple {
        unquote(tokens.text(from))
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

/// `CREATE [UNIQUE] INDEX …` of the table.
fn index(statement: &str) -> Option<IndexDesign> {
    let tokens = Tokens::new(statement);
    let mut k = 1;
    let unique = tokens.is(k, "UNIQUE");
    if unique {
        k += 1;
    }
    if !tokens.is(0, "CREATE") || !tokens.is(k, "INDEX") {
        return None;
    }
    k += 1;
    if tokens.is(k, "IF") {
        k += 3;
    }
    let (k, name) = tokens.qualified(k);
    let (k, _) = tokens.qualified(k + 1);
    let end = tokens.close(k);
    let columns = tokens
        .items(k + 1, end - 1)
        .into_iter()
        .map(|(s, e)| index_column(&tokens, s, e))
        .collect();
    let extra = tokens.span(end, tokens.len()).to_owned();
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

/// The table of a `CREATE TABLE` statement with its `CREATE INDEX`
/// statements after it.
pub(crate) fn parse(create: &str) -> Option<TableDesign> {
    let statements = split_with(create, SqlSyntax::Sqlite);
    let table = statements.first()?;
    let tokens = Tokens::new(&table.text);
    let mut k = 1;
    if tokens.is(k, "TEMP") || tokens.is(k, "TEMPORARY") {
        k += 1;
    }
    if !tokens.is(0, "CREATE") || !tokens.is(k, "TABLE") {
        return None;
    }
    k += 1;
    if tokens.is(k, "IF") {
        k += 3;
    }
    let (k, name) = tokens.qualified(k);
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
        let constraint = ["CONSTRAINT", "PRIMARY", "UNIQUE", "CHECK", "FOREIGN"]
            .iter()
            .any(|w| w.eq_ignore_ascii_case(first))
            && tokens.kind(from) == Some(TokenKind::Keyword);
        if constraint {
            table_constraint(&tokens, from, to, &mut design);
        } else {
            let column = column(&tokens, from, to, &mut design);
            design.columns.push(column);
        }
    }
    design.options.other = tokens.span(end, tokens.len()).to_owned();
    for statement in &statements[1..] {
        if let Some(index) = index(&statement.text) {
            design.indexes.push(index);
        }
    }
    Some(design)
}

/// Names of the foreign keys of a `CREATE TABLE` statement in their
/// order; `None` for keys without a name.
pub(crate) fn foreign_key_names(create: &str) -> Vec<Option<String>> {
    parse(create)
        .map(|design| {
            design
                .foreign_keys
                .into_iter()
                .map(|k| Some(k.name).filter(|n| !n.is_empty()))
                .collect()
        })
        .unwrap_or_default()
}

fn is_integer(column: &ColumnDesign) -> bool {
    column.data_type.trim().eq_ignore_ascii_case("integer")
}

fn default_sql(default: &DefaultValue) -> Option<String> {
    match default {
        DefaultValue::None => None,
        DefaultValue::Null => Some("NULL".into()),
        DefaultValue::Text(text) => Some(format!("'{}'", text.replace('\'', "''"))),
        DefaultValue::Expression(expression) => {
            let e = expression.trim();
            let plain = e.starts_with('(')
                || e.parse::<f64>().is_ok()
                || [
                    "CURRENT_TIME",
                    "CURRENT_DATE",
                    "CURRENT_TIMESTAMP",
                    "TRUE",
                    "FALSE",
                    "NULL",
                ]
                .iter()
                .any(|w| w.eq_ignore_ascii_case(e));
            Some(if plain {
                e.to_owned()
            } else {
                format!("({e})")
            })
        }
    }
}

/// The primary key written on its column: one `INTEGER` column, as
/// `AUTOINCREMENT` and the row id alias need.
fn inline_primary(design: &TableDesign) -> Option<String> {
    let primary = design
        .indexes
        .iter()
        .find(|i| i.kind == IndexKind::Primary)?;
    let [column] = primary.columns.as_slice() else {
        return None;
    };
    let found = design.columns.iter().find(|c| c.name == column.name)?;
    (is_integer(found) && !column.descending).then(|| found.name.clone())
}

fn column_sql(column: &ColumnDesign, primary: bool) -> String {
    let mut out = quote_ident(column.name.trim());
    let data_type = column.data_type.trim();
    if !data_type.is_empty() {
        out.push(' ');
        out.push_str(&data_type.to_ascii_uppercase());
        if !column.length.trim().is_empty() {
            out.push_str(&format!("({})", column.length.trim()));
        }
    }
    if primary {
        out.push_str(" PRIMARY KEY");
        if column.auto_increment {
            out.push_str(" AUTOINCREMENT");
        }
    }
    if !column.nullable {
        out.push_str(" NOT NULL");
    }
    if let Some(default) = default_sql(&column.default) {
        out.push_str(&format!(" DEFAULT {default}"));
    }
    if !column.collation.trim().is_empty() {
        out.push_str(&format!(" COLLATE {}", column.collation.trim()));
    }
    if !column.extra.trim().is_empty() {
        out.push(' ');
        out.push_str(column.extra.trim());
    }
    out
}

fn index_columns_sql(columns: &[IndexColumn]) -> String {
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

/// Unique keys without a name are written in the table; named indexes are
/// statements of their own.
fn in_table(index: &IndexDesign) -> bool {
    index.kind == IndexKind::Primary
        || (index.kind == IndexKind::Unique && index.name.trim().is_empty())
}

/// `CREATE TABLE <target> (…)`.
fn create_table(target: &str, design: &TableDesign) -> String {
    let inline = inline_primary(design);
    let mut parts: Vec<String> = design
        .columns
        .iter()
        .map(|c| column_sql(c, inline.as_deref() == Some(c.name.as_str())))
        .collect();
    for index in design.indexes.iter().filter(|i| in_table(i)) {
        let columns = index_columns_sql(&index.columns);
        match index.kind {
            IndexKind::Primary if inline.is_some() => {}
            IndexKind::Primary => parts.push(format!("PRIMARY KEY ({columns})")),
            _ => parts.push(format!("UNIQUE ({columns})")),
        }
    }
    for key in &design.foreign_keys {
        let name = key.name.trim();
        let prefix = if name.is_empty() {
            String::new()
        } else {
            format!("CONSTRAINT {} ", quote_ident(name))
        };
        let list = |names: &[String]| {
            names
                .iter()
                .map(|n| quote_ident(n))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut sql = format!(
            "{prefix}FOREIGN KEY ({}) REFERENCES {} ({})",
            list(&key.columns),
            quote_ident(key.ref_table.trim()),
            list(&key.ref_columns)
        );
        if !key.on_delete.trim().is_empty() {
            sql.push_str(&format!(" ON DELETE {}", key.on_delete.trim()));
        }
        if !key.on_update.trim().is_empty() {
            sql.push_str(&format!(" ON UPDATE {}", key.on_update.trim()));
        }
        parts.push(sql);
    }
    parts.extend(design.other_definitions.iter().cloned());
    let mut sql = format!("CREATE TABLE {target} (\n  {}\n)", parts.join(",\n  "));
    if !design.options.other.trim().is_empty() {
        sql.push(' ');
        sql.push_str(design.options.other.trim());
    }
    sql
}

fn create_index(database: &str, table: &str, index: &IndexDesign) -> String {
    let unique = if index.kind == IndexKind::Unique {
        "UNIQUE "
    } else {
        ""
    };
    let mut sql = format!(
        "CREATE {unique}INDEX {}.{} ON {} ({})",
        quote_ident(database),
        quote_ident(index.name.trim()),
        quote_ident(table),
        index_columns_sql(&index.columns)
    );
    if !index.extra.trim().is_empty() {
        sql.push(' ');
        sql.push_str(index.extra.trim());
    }
    sql
}

/// What decides whether a table must be rebuilt: everything but the names
/// of its columns, compared after the renames.
fn shape(design: &TableDesign, renamed: &BTreeMap<String, String>) -> String {
    let name = |n: &str| renamed.get(n).cloned().unwrap_or_else(|| n.to_owned());
    let mut copy = design.clone();
    copy.name.clear();
    for column in &mut copy.columns {
        column.original = None;
        column.name = name(&column.name);
    }
    copy.indexes.retain(in_table);
    for index in &mut copy.indexes {
        index.original = None;
        for column in &mut index.columns {
            column.name = name(&column.name);
        }
    }
    for key in &mut copy.foreign_keys {
        key.original = None;
        for column in &mut key.columns {
            *column = name(column);
        }
    }
    create_table("", &copy)
}

/// A new column `ALTER TABLE … ADD COLUMN` can make.
fn addable(column: &ColumnDesign, design: &TableDesign) -> bool {
    let keyed = design
        .indexes
        .iter()
        .filter(|i| in_table(i))
        .any(|i| i.columns.iter().any(|c| c.name == column.name))
        || design
            .foreign_keys
            .iter()
            .any(|k| k.columns.contains(&column.name));
    let default = default_sql(&column.default);
    let constant = default
        .as_deref()
        .is_none_or(|d| !d.starts_with('(') && !d.to_ascii_uppercase().starts_with("CURRENT_"));
    let has_value = !matches!(column.default, DefaultValue::None | DefaultValue::Null);
    !keyed
        && constant
        && (column.nullable || has_value)
        && !column.extra.to_ascii_uppercase().contains("STORED")
}

/// The statements that make `design` in `database`, or change `original`
/// into it.
/// How a design differs from the table as it was.
struct Changes<'a> {
    renamed: BTreeMap<String, String>,
    kept: Vec<&'a ColumnDesign>,
    added: Vec<&'a ColumnDesign>,
    dropped: Vec<&'a ColumnDesign>,
    /// SQLite can make the change with `ALTER TABLE`; otherwise the table
    /// is rebuilt.
    in_place: bool,
}

impl<'a> Changes<'a> {
    fn of(original: &'a TableDesign, design: &'a TableDesign) -> Self {
        let renamed = renames(design);
        let kept: Vec<&ColumnDesign> = design
            .columns
            .iter()
            .filter(|c| c.original.is_some())
            .collect();
        let added: Vec<&ColumnDesign> = design
            .columns
            .iter()
            .filter(|c| c.original.is_none())
            .collect();
        let dropped: Vec<&ColumnDesign> = original
            .columns
            .iter()
            .filter(|o| !kept.iter().any(|c| c.original.as_ref() == Some(&o.name)))
            .collect();
        // Old and new without the added and dropped columns must match.
        let mut before = original.clone();
        before
            .columns
            .retain(|c| !dropped.iter().any(|d| d.name == c.name));
        let mut after = design.clone();
        after.columns.retain(|c| c.original.is_some());
        let in_place = shape(&before, &renamed) == shape(&after, &BTreeMap::new())
            && added.iter().all(|c| addable(c, design))
            && design
                .columns
                .iter()
                .position(|c| c.original.is_none())
                .is_none_or(|first| design.columns[first..].iter().all(|c| c.original.is_none()))
            && dropped.iter().all(|d| {
                !before
                    .indexes
                    .iter()
                    .filter(|i| in_table(i))
                    .any(|i| i.columns.iter().any(|c| c.name == d.name))
                    && !original
                        .foreign_keys
                        .iter()
                        .any(|k| k.columns.contains(&d.name))
            });
        Self {
            renamed,
            kept,
            added,
            dropped,
            in_place,
        }
    }
}

/// The name of a trigger from its `CREATE TRIGGER` statement.
fn trigger_name(tokens: &Tokens<'_>) -> String {
    let Some(mut k) = (0..tokens.len()).find(|&k| tokens.is(k, "TRIGGER")) else {
        return String::new();
    };
    k += 1;
    if tokens.is(k, "IF") {
        k += 3;
    }
    if tokens.text(k + 1) == "." {
        k += 2;
    }
    unquote(tokens.text(k))
}

/// Whether `tokens` name `column`, alone or as `new.column` and the like.
fn names_column(tokens: &Tokens<'_>, column: &str) -> bool {
    (0..tokens.len()).any(|k| {
        let text = tokens.text(k);
        let name = match tokens.kind(k) {
            Some(TokenKind::Identifier | TokenKind::Keyword | TokenKind::QuotedIdentifier) => true,
            // "name" and [name]; 'text' is a value.
            Some(TokenKind::String) => text.starts_with(['"', '[']),
            _ => false,
        };
        name && unquote(text).eq_ignore_ascii_case(column)
    })
}

/// What keeps a change from being saved: triggers of the table that use a
/// dropped column (SQLite refuses to drop it, or makes the trigger again
/// unchanged after a rebuild, where it fails on the next change of a row),
/// and triggers that use a renamed column of a table that is rebuilt.
pub(crate) fn problems(original: &TableDesign, design: &TableDesign) -> Vec<DesignProblem> {
    let changes = Changes::of(original, design);
    let mut out = Vec::new();
    for trigger in &original.triggers {
        let tokens = Tokens::new(trigger);
        let name = trigger_name(&tokens);
        for column in &changes.dropped {
            if names_column(&tokens, &column.name) {
                out.push(DesignProblem::new(
                    "design.problem_trigger_dropped",
                    &[("trigger", &name), ("column", &column.name)],
                ));
            }
        }
        if !changes.in_place {
            for old in changes.renamed.keys() {
                if names_column(&tokens, old) {
                    out.push(DesignProblem::new(
                        "design.problem_trigger_renamed",
                        &[("trigger", &name), ("column", old)],
                    ));
                }
            }
        }
    }
    out
}

pub(crate) fn statements(
    database: &str,
    original: Option<&TableDesign>,
    design: &TableDesign,
) -> Vec<String> {
    let database = if database.is_empty() {
        "main"
    } else {
        database
    };
    let name = design.name.trim();
    let target = format!("{}.{}", quote_ident(database), quote_ident(name));
    let named = |d: &TableDesign| -> Vec<IndexDesign> {
        d.indexes.iter().filter(|i| !in_table(i)).cloned().collect()
    };
    let Some(original) = original else {
        let mut out = vec![create_table(&target, design)];
        out.extend(
            named(design)
                .iter()
                .map(|i| create_index(database, name, i)),
        );
        return out;
    };

    let Changes {
        renamed,
        kept,
        added,
        dropped,
        in_place,
    } = Changes::of(original, design);

    let old_indexes = named(original);
    let new_indexes = named(design);
    // Indexes that are gone or changed; the others stay as they are.
    let changed = |index: &IndexDesign| {
        !old_indexes.iter().any(|o| {
            o.original == index.original
                && o.name == index.name
                && o.kind == index.kind
                && o.columns == index.columns
                && o.extra == index.extra
        })
    };

    if in_place {
        let mut out = Vec::new();
        let mut table = original.name.clone();
        if original.name != name {
            out.push(format!(
                "ALTER TABLE {}.{} RENAME TO {}",
                quote_ident(database),
                quote_ident(&original.name),
                quote_ident(name)
            ));
            table = name.to_owned();
        }
        let current = format!("{}.{}", quote_ident(database), quote_ident(&table));
        for (old, new) in &renamed {
            out.push(format!(
                "ALTER TABLE {current} RENAME COLUMN {} TO {}",
                quote_ident(old),
                quote_ident(new)
            ));
        }
        for index in &old_indexes {
            let still = new_indexes.iter().any(|n| {
                n.original == index.original
                    && n.name == index.name
                    && n.kind == index.kind
                    && n.columns == index.columns
                    && n.extra == index.extra
            });
            if !still {
                out.push(format!(
                    "DROP INDEX {}.{}",
                    quote_ident(database),
                    quote_ident(index.original.as_deref().unwrap_or(&index.name))
                ));
            }
        }
        for column in &dropped {
            out.push(format!(
                "ALTER TABLE {current} DROP COLUMN {}",
                quote_ident(&column.name)
            ));
        }
        for column in &added {
            out.push(format!(
                "ALTER TABLE {current} ADD COLUMN {}",
                column_sql(column, false)
            ));
        }
        for index in new_indexes.iter().filter(|i| changed(i)) {
            out.push(create_index(database, name, index));
        }
        return out;
    }

    // Rebuilt: a new table, the rows copied, the old one dropped and the new
    // one renamed, then the indexes and triggers (dropped with the old
    // table) made again; all or nothing. A new name comes last, so SQLite
    // changes the triggers and the keys of other tables with it.
    let temporary = format!("sondasql_new_{name}");
    let staging = format!("{}.{}", quote_ident(database), quote_ident(&temporary));
    let mut script = vec![
        "PRAGMA foreign_keys = OFF".to_owned(),
        "BEGIN".to_owned(),
        create_table(&staging, design),
    ];
    if !kept.is_empty() {
        let into: Vec<String> = kept.iter().map(|c| quote_ident(c.name.trim())).collect();
        let from: Vec<String> = kept
            .iter()
            .map(|c| quote_ident(c.original.as_deref().unwrap_or(&c.name)))
            .collect();
        script.push(format!(
            "INSERT INTO {staging} ({}) SELECT {} FROM {}.{}",
            into.join(", "),
            from.join(", "),
            quote_ident(database),
            quote_ident(&original.name)
        ));
    }
    script.push(format!(
        "DROP TABLE {}.{}",
        quote_ident(database),
        quote_ident(&original.name)
    ));
    // Views on the table name it while it is gone; the legacy rename does
    // not check them.
    script.push("PRAGMA legacy_alter_table = ON".to_owned());
    script.push(format!(
        "ALTER TABLE {staging} RENAME TO {}",
        quote_ident(&original.name)
    ));
    script.push("PRAGMA legacy_alter_table = OFF".to_owned());
    script.extend(
        new_indexes
            .iter()
            .map(|i| create_index(database, &original.name, i)),
    );
    script.extend(
        original
            .triggers
            .iter()
            .map(|t| t.trim().trim_end_matches(';').to_owned())
            .filter(|t| !t.is_empty()),
    );
    if original.name != name {
        script.push(format!(
            "ALTER TABLE {}.{} RENAME TO {}",
            quote_ident(database),
            quote_ident(&original.name),
            quote_ident(name)
        ));
    }
    script.push("COMMIT".to_owned());
    script.push("PRAGMA foreign_keys = ON".to_owned());
    let _ = target;
    vec![format!("{};", script.join(";\n"))]
}

#[cfg(test)]
mod tests {
    use super::*;

    const CREATE: &str = "CREATE TABLE \"orders\" (\n  id INTEGER PRIMARY KEY AUTOINCREMENT,\n  \
        customer INTEGER NOT NULL REFERENCES customers (id) ON DELETE CASCADE,\n  \
        code TEXT COLLATE NOCASE UNIQUE,\n  total NUMERIC(10,2) DEFAULT 0 CHECK (total >= 0),\n  \
        note TEXT DEFAULT 'none',\n  made TEXT DEFAULT CURRENT_TIMESTAMP,\n  \
        CONSTRAINT fk_ref FOREIGN KEY (note) REFERENCES notes (text)\n) STRICT;\n\
        CREATE INDEX \"orders_made\" ON \"orders\" (made DESC, lower(note)) WHERE made IS NOT NULL";

    #[test]
    fn tables_are_read() {
        let design = parse(CREATE).unwrap();
        assert_eq!(design.name, "orders");
        let names: Vec<_> = design.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "customer", "code", "total", "note", "made"]);
        assert!(design.columns[0].auto_increment);
        assert!(!design.columns[1].nullable);
        assert_eq!(design.columns[2].collation, "NOCASE");
        assert_eq!(design.columns[3].data_type, "numeric");
        assert_eq!(design.columns[3].length, "10,2");
        assert_eq!(
            design.columns[3].default,
            DefaultValue::Expression("0".into())
        );
        assert_eq!(design.columns[3].extra, "CHECK (total >= 0)");
        assert_eq!(design.columns[4].default, DefaultValue::Text("none".into()));
        assert_eq!(
            design.columns[5].default,
            DefaultValue::Expression("CURRENT_TIMESTAMP".into())
        );
        assert_eq!(design.options.other, "STRICT");
        let kinds: Vec<_> = design
            .indexes
            .iter()
            .map(|i| (i.kind, i.name.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                (IndexKind::Primary, ""),
                (IndexKind::Unique, ""),
                (IndexKind::Index, "orders_made"),
            ]
        );
        assert_eq!(design.indexes[2].columns[1].name, "(lower(note))");
        assert!(design.indexes[2].columns[0].descending);
        assert_eq!(design.indexes[2].extra, "WHERE made IS NOT NULL");
        assert_eq!(design.foreign_keys.len(), 2);
        assert_eq!(design.foreign_keys[0].on_delete, "CASCADE");
        assert_eq!(design.foreign_keys[1].name, "fk_ref");
        assert_eq!(foreign_key_names(CREATE), [None, Some("fk_ref".to_owned())]);
    }

    #[test]
    fn small_changes_stay_in_place() {
        let original = parse(CREATE).unwrap();
        let mut design = original.clone();
        design.name = "sales".into();
        design.columns[4].name = "remark".into();
        design.foreign_keys[1].columns = vec!["remark".into()];
        design.columns.push(ColumnDesign {
            name: "paid".into(),
            data_type: "integer".into(),
            nullable: false,
            default: DefaultValue::Expression("0".into()),
            ..ColumnDesign::default()
        });
        design.indexes[2].columns.pop();
        let out = statements("main", Some(&original), &design);
        assert_eq!(
            out,
            [
                "ALTER TABLE \"main\".\"orders\" RENAME TO \"sales\"",
                "ALTER TABLE \"main\".\"sales\" RENAME COLUMN \"note\" TO \"remark\"",
                "DROP INDEX \"main\".\"orders_made\"",
                "ALTER TABLE \"main\".\"sales\" ADD COLUMN \"paid\" INTEGER NOT NULL DEFAULT 0",
                "CREATE INDEX \"main\".\"orders_made\" ON \"sales\" (\"made\" DESC) WHERE made IS NOT NULL",
            ]
        );
    }

    #[test]
    fn other_changes_rebuild_the_table() {
        let original = parse(CREATE).unwrap();
        let mut design = original.clone();
        design.columns[1].nullable = true;
        design.columns.remove(5);
        let out = statements("main", Some(&original), &design);
        assert_eq!(out.len(), 1);
        let script = &out[0];
        assert!(script.starts_with("PRAGMA foreign_keys = OFF;\nBEGIN;\nCREATE TABLE \"main\".\"sondasql_new_orders\" (\n  \"id\" INTEGER PRIMARY KEY AUTOINCREMENT,\n  \"customer\" INTEGER REFERENCES") || script.contains("\"customer\" INTEGER,"), "{script}");
        assert!(script.contains("INSERT INTO \"main\".\"sondasql_new_orders\" (\"id\", \"customer\", \"code\", \"total\", \"note\") SELECT \"id\", \"customer\", \"code\", \"total\", \"note\" FROM \"main\".\"orders\""), "{script}");
        assert!(script.contains("DROP TABLE \"main\".\"orders\";\nPRAGMA legacy_alter_table = ON;\nALTER TABLE \"main\".\"sondasql_new_orders\" RENAME TO \"orders\""));
        assert!(script.ends_with("COMMIT;\nPRAGMA foreign_keys = ON;"));
        // The new table reads back as the design.
        let made = script
            .split(";\n")
            .nth(2)
            .unwrap()
            .replace("\"sondasql_new_orders\"", "\"orders\"");
        let back = parse(&made.replace("\"main\".", "")).unwrap();
        assert_eq!(back.columns.len(), 5);
        assert!(back.columns[1].nullable);
        assert_eq!(back.foreign_keys.len(), 2);
    }

    #[test]
    fn new_tables() {
        let design = parse(CREATE).unwrap();
        let out = statements("main", None, &design);
        assert_eq!(out.len(), 2);
        assert!(out[0].starts_with(
            "CREATE TABLE \"main\".\"orders\" (\n  \"id\" INTEGER PRIMARY KEY AUTOINCREMENT,"
        ));
        assert!(out[0].contains("UNIQUE (\"code\")"));
        assert!(out[0].ends_with(") STRICT"));
        assert!(out[1].starts_with("CREATE INDEX \"main\".\"orders_made\""));
    }
}
