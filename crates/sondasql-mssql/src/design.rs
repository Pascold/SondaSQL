//! Tables of SQL Server for the table designer: read from the statements
//! the driver makes for a table and changed with `ALTER TABLE`. All
//! statements of one change go to the server as one batch, in one
//! transaction.

use std::collections::BTreeMap;

use sondasql_core::design::{
    renames, ColumnDesign, DefaultValue, DesignProblem, ForeignKeyDesign, IndexColumn, IndexDesign,
    IndexKind, TableDesign,
};
use sondasql_core::sql::tokens::TokenKind;
use sondasql_core::sql::tsql;

use crate::ddl::{describe, foreign_key, KeyDef};
use crate::sql::{qualified, quote, text_literal};
use crate::words::{string_value, unquote, Words};

/// The mark of a unique key that is a constraint, not an index.
const CONSTRAINT: &str = "CONSTRAINT";
/// The type the designer shows for a computed column.
const COMPUTED: &str = "computed";

/// How a batch that is undone as a whole starts. The driver turns the
/// setting off again if the batch fails.
pub(crate) const ALL_OR_NOTHING: &str = "SET XACT_ABORT ON; -- all or nothing\n";

const COLUMN_WORDS: [&str; 14] = [
    "COLLATE",
    "GENERATED",
    "DEFAULT",
    "NOT",
    "NULL",
    "CONSTRAINT",
    "IDENTITY",
    "SPARSE",
    "ROWGUIDCOL",
    "MASKED",
    "FILESTREAM",
    "COLUMN_SET",
    "PRIMARY",
    "CHECK",
];

fn column(words: &Words<'_>, from: usize, to: usize) -> ColumnDesign {
    let name = unquote(words.text(from));
    let mut column = ColumnDesign {
        original: Some(name.clone()),
        name,
        nullable: true,
        ..ColumnDesign::default()
    };
    if words.is(from + 1, "AS") {
        column.data_type = COMPUTED.into();
        column.extra = words.span(from + 1, to).to_owned();
        column.nullable = !column.extra.ends_with("NOT NULL");
        return column;
    }
    let mut k = from + 1;
    while k < to && !words.any(k, &COLUMN_WORDS) {
        if words.text(k) == "(" {
            let end = words.close(k);
            column.length = words.span(k + 1, end - 1).to_owned();
            k = end;
        } else {
            column.data_type.push_str(words.text(k));
            k += 1;
        }
    }
    let mut extra = Vec::new();
    while k < to {
        let word = words.text(k).to_ascii_uppercase();
        match word.as_str() {
            "COLLATE" => {
                column.collation = words.text(k + 1).to_owned();
                k += 2;
            }
            "IDENTITY" => {
                column.auto_increment = true;
                let end = if words.text(k + 1) == "(" {
                    words.close(k + 1)
                } else {
                    k + 1
                };
                extra.push(words.span(k, end).to_owned());
                k = end;
            }
            // The name of the default: it stays when the value changes.
            "CONSTRAINT" => k += 2,
            "DEFAULT" => {
                let value = default_value(words.span(k + 1, to));
                column.default = value;
                k = to;
            }
            "NOT" => {
                column.nullable = false;
                k += 2;
            }
            "NULL" => k += 1,
            _ => {
                let start = k;
                k += 1;
                while k < to && !words.any(k, &COLUMN_WORDS) {
                    k = if words.text(k) == "(" {
                        words.close(k)
                    } else {
                        k + 1
                    };
                }
                extra.push(words.span(start, k).to_owned());
            }
        }
    }
    column.extra = extra.join(" ");
    column
}

/// A default as the designer shows it. The server keeps it in parentheses:
/// `(N'new')`, `((0))`, `(getdate())`.
fn default_value(text: &str) -> DefaultValue {
    let mut text = text.trim();
    while text.starts_with('(') && crate::sql::closes_at_end(text) {
        if let Some(value) = string_value(text) {
            return DefaultValue::Text(value);
        }
        text = text[1..text.len() - 1].trim();
    }
    if text.eq_ignore_ascii_case("NULL") {
        DefaultValue::Null
    } else if let Some(value) = string_value(text) {
        DefaultValue::Text(value)
    } else {
        DefaultValue::Expression(text.to_owned())
    }
}

fn index_columns(words: &Words<'_>, open: usize) -> (usize, Vec<IndexColumn>) {
    let end = words.close(open);
    let columns = words
        .items(open + 1, end.saturating_sub(1))
        .into_iter()
        .map(|(s, e)| IndexColumn {
            name: unquote(words.text(s)),
            length: String::new(),
            descending: e > s + 1 && words.is(e - 1, "DESC"),
        })
        .collect();
    (end, columns)
}

fn joined(parts: &[&str]) -> String {
    let parts: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    parts.join(" ")
}

fn constraint(words: &Words<'_>, from: usize, to: usize, design: &mut TableDesign) {
    let (mut k, mut name) = (from, String::new());
    if words.is(k, CONSTRAINT) {
        name = unquote(words.text(k + 1));
        k += 2;
    }
    let primary = words.is(k, "PRIMARY");
    if !primary && !words.is(k, "UNIQUE") {
        design
            .other_definitions
            .push(words.span(from, to).to_owned());
        return;
    }
    k += if primary { 2 } else { 1 };
    let start = k;
    while k < to && words.text(k) != "(" {
        k += 1;
    }
    let usual = if primary { "CLUSTERED" } else { "NONCLUSTERED" };
    let method = Some(words.span(start, k)).filter(|m| !m.eq_ignore_ascii_case(usual));
    let (end, columns) = index_columns(words, k);
    let rest = joined(&[method.unwrap_or_default(), words.span(end, to)]);
    if primary {
        let index = IndexDesign {
            original: Some(name),
            kind: IndexKind::Primary,
            name: String::new(),
            columns,
            extra: rest,
        };
        design.indexes.insert(0, index);
    } else {
        design.indexes.push(IndexDesign {
            original: Some(name.clone()),
            kind: IndexKind::Unique,
            name,
            columns,
            extra: joined(&[CONSTRAINT, &rest]),
        });
    }
}

/// `CREATE … INDEX n ON s.t (…) …`; `Err` for one without columns, which
/// belongs to the table as a whole.
fn index(words: &Words<'_>) -> Option<Result<IndexDesign, String>> {
    let at = (1..8).find(|k| words.is(*k, "INDEX"))?;
    let unique = words.is(1, "UNIQUE");
    let start = if unique { 2 } else { 1 };
    let method = words.span(start, at).to_ascii_uppercase();
    let (k, _, name) = words.name(at + 1);
    let (k, _, _) = words.name(k + 1);
    if words.text(k) != "(" {
        return Some(Err(joined(&[
            &method,
            "INDEX",
            &quote(&name),
            words.span(k, words.len()),
        ])));
    }
    let (end, columns) = index_columns(words, k);
    let usual = method.is_empty() || method == "NONCLUSTERED";
    Some(Ok(IndexDesign {
        original: Some(name.clone()),
        kind: match (unique, method.as_str()) {
            (true, _) => IndexKind::Unique,
            (_, "SPATIAL") => IndexKind::Spatial,
            _ => IndexKind::Index,
        },
        name,
        columns,
        extra: joined(&[
            if usual { "" } else { &method },
            words.span(end, words.len()),
        ]),
    }))
}

fn key(words: &Words<'_>, k: usize, name: String, schema: &str) -> ForeignKeyDesign {
    let (k, columns) = words.names(k + 2);
    let (k, ref_schema, ref_table) = words.name(k + 1);
    let (mut k, ref_columns) = if words.text(k) == "(" {
        words.names(k)
    } else {
        (k, Vec::new())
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
    while k < words.len() {
        if words.is(k, "ON") {
            let end = if words.is(k + 2, "CASCADE") {
                k + 3
            } else {
                k + 4
            };
            let rule = words.span(k + 2, end).to_ascii_uppercase();
            if words.is(k + 1, "DELETE") {
                key.on_delete = rule;
            } else {
                key.on_update = rule;
            }
            k = end;
        } else {
            k += 1;
        }
    }
    key
}

/// The table of the statements [`crate::ddl::TableDef::create`] writes.
pub(crate) fn parse(create: &str) -> Option<TableDesign> {
    let statements = tsql::statements(create);
    let words = Words::new(statements.first()?);
    if !words.is(0, "CREATE") || !words.is(1, "TABLE") {
        return None;
    }
    let (k, schema, name) = words.name(2);
    let schema = schema.unwrap_or_default();
    if words.text(k) != "(" {
        return None;
    }
    let end = words.close(k);
    let mut design = TableDesign {
        name,
        ..TableDesign::default()
    };
    for (from, to) in words.items(k + 1, end - 1) {
        let part = words.any(
            from,
            &[
                "CONSTRAINT",
                "PRIMARY",
                "UNIQUE",
                "CHECK",
                "FOREIGN",
                "PERIOD",
            ],
        ) && words.kind(from) != Some(TokenKind::QuotedIdentifier);
        if part {
            constraint(&words, from, to, &mut design);
        } else {
            design.columns.push(column(&words, from, to));
        }
    }
    let mut other: Vec<String> = vec![words.span(end, words.len()).to_owned()];
    for statement in &statements[1..] {
        let words = Words::new(statement);
        if words.is(0, "CREATE") {
            match index(&words) {
                Some(Ok(index)) => design.indexes.push(index),
                Some(Err(whole)) => other.push(whole),
                None => {}
            }
        } else if words.is(0, "ALTER") && words.is(1, "TABLE") {
            let (mut k, _, _) = words.name(2);
            if words.is(k, "WITH") {
                k += 2;
            }
            if !words.is(k, "ADD") {
                continue;
            }
            k += 1;
            let start = k;
            let mut name = String::new();
            if words.is(k, CONSTRAINT) {
                name = unquote(words.text(k + 1));
                k += 2;
            }
            if words.is(k, "FOREIGN") {
                design.foreign_keys.push(key(&words, k, name, &schema));
            } else {
                design
                    .other_definitions
                    .push(words.span(start, words.len()).to_owned());
            }
        } else if words.is(0, "EXEC") && words.is(3, "sp_addextendedproperty") {
            let arguments: Vec<String> = words
                .items(4, words.len())
                .into_iter()
                .map(|(s, e)| string_value(words.span(s, e)).unwrap_or_default())
                .collect();
            let text = arguments.get(1).cloned().unwrap_or_default();
            match arguments.get(7) {
                None => design.options.comment = text,
                Some(name) => {
                    if let Some(column) = design.columns.iter_mut().find(|c| &c.name == name) {
                        column.comment = text;
                    }
                }
            }
        }
    }
    other.retain(|o| !o.is_empty());
    design.options.other = other.join("\n");
    Some(design)
}

/// A copy of a table under another name. Names of constraints are those of
/// the whole schema, so the copy gets its own; it has no foreign keys and
/// no history.
pub(crate) fn renamed_copy(mut design: TableDesign, name: &str) -> TableDesign {
    design.name = name.to_owned();
    design.foreign_keys.clear();
    for index in &mut design.indexes {
        if index.kind == IndexKind::Primary || is_constraint(index) {
            index.name.clear();
            index.original = None;
        }
    }
    design
        .other_definitions
        .retain(|d| !d.starts_with("PERIOD"));
    for definition in &mut design.other_definitions {
        let words = Words::new(definition);
        if words.is(0, CONSTRAINT) {
            *definition = words.span(2, words.len()).to_owned();
        }
    }
    let versioned = design.options.other.contains("SYSTEM_VERSIONING");
    for column in &mut design.columns {
        if let Some(at) = column.extra.find("GENERATED ALWAYS") {
            column.extra.truncate(at);
        }
    }
    if versioned {
        design.options.other = design
            .options
            .other
            .lines()
            .filter(|l| !l.contains("SYSTEM_VERSIONING"))
            .collect::<Vec<_>>()
            .join("\n");
    }
    design
}

fn type_sql(column: &ColumnDesign) -> String {
    let (name, length) = (column.data_type.trim(), column.length.trim());
    if length.is_empty() {
        name.to_owned()
    } else {
        format!("{name}({length})")
    }
}

fn default_sql(default: &DefaultValue) -> Option<String> {
    match default {
        DefaultValue::None => None,
        DefaultValue::Null => Some("NULL".into()),
        DefaultValue::Text(text) => Some(text_literal(text)),
        DefaultValue::Expression(e) => Some(crate::ddl::in_parentheses(e)),
    }
}

fn is_computed(column: &ColumnDesign) -> bool {
    column.extra.trim_start().starts_with("AS ")
}

/// The words of `extra` but those of the identity.
fn identity(column: &ColumnDesign) -> (String, String) {
    let words = Words::new(&column.extra);
    let at = (0..words.len()).find(|k| words.is(*k, "IDENTITY"));
    match at {
        Some(k) => {
            let end = if words.text(k + 1) == "(" {
                words.close(k + 1)
            } else {
                k + 1
            };
            let rest = joined(&[words.span(0, k), words.span(end, words.len())]);
            (words.span(k, end).to_owned(), rest)
        }
        None => ("IDENTITY(1,1)".into(), column.extra.trim().to_owned()),
    }
}

/// Type, collation, options and NULL, as `ALTER COLUMN` takes them too.
fn core_sql(column: &ColumnDesign) -> String {
    let mut out = type_sql(column);
    if !column.collation.trim().is_empty() {
        out.push_str(&format!(" COLLATE {}", column.collation.trim()));
    }
    out
}

fn null_sql(column: &ColumnDesign) -> &'static str {
    if column.nullable {
        " NULL"
    } else {
        " NOT NULL"
    }
}

fn column_sql(column: &ColumnDesign) -> String {
    let name = quote(column.name.trim());
    if is_computed(column) {
        return format!("{name} {}", column.extra.trim());
    }
    let (identity, rest) = identity(column);
    let mut out = format!("{name} {}", core_sql(column));
    if !rest.is_empty() {
        out.push_str(&format!(" {rest}"));
    }
    if column.auto_increment {
        out.push_str(&format!(" {identity}"));
    }
    out.push_str(null_sql(column));
    if !column.auto_increment {
        if let Some(default) = default_sql(&column.default) {
            out.push_str(&format!(" DEFAULT {default}"));
        }
    }
    out
}

fn is_constraint(index: &IndexDesign) -> bool {
    index.kind == IndexKind::Primary || index.extra.starts_with(CONSTRAINT)
}

fn column_list(columns: &[IndexColumn]) -> String {
    columns
        .iter()
        .map(|c| {
            let down = if c.descending { " DESC" } else { "" };
            format!("{}{down}", quote(&c.name))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The words before the columns, and what follows them, of an index.
fn method(extra: &str) -> (String, String) {
    let words = Words::new(extra);
    let mut k = 0;
    while words.any(
        k,
        &[
            "CLUSTERED",
            "NONCLUSTERED",
            "COLUMNSTORE",
            "PRIMARY",
            "XML",
            "SPATIAL",
            "HASH",
        ],
    ) {
        k += 1;
    }
    (
        words.span(0, k).to_owned(),
        words.span(k, words.len()).to_owned(),
    )
}

fn constraint_sql(index: &IndexDesign) -> String {
    let (word, extra, name) = if index.kind == IndexKind::Primary {
        let name = index.original.clone().unwrap_or_default();
        ("PRIMARY KEY", index.extra.as_str(), name)
    } else {
        let extra = index.extra.trim_start_matches(CONSTRAINT);
        ("UNIQUE", extra, index.name.trim().to_owned())
    };
    let (method, rest) = method(extra);
    let name = if name.is_empty() {
        String::new()
    } else {
        format!("CONSTRAINT {} ", quote(&name))
    };
    joined(&[
        &format!("{name}{word}"),
        &method,
        &format!("({})", column_list(&index.columns)),
        &rest,
    ])
}

fn index_sql(target: &str, index: &IndexDesign) -> String {
    let (method, rest) = method(&index.extra);
    let method = match index.kind {
        IndexKind::Spatial if method.is_empty() => "SPATIAL".to_owned(),
        _ => method,
    };
    joined(&[
        "CREATE",
        if index.kind == IndexKind::Unique {
            "UNIQUE"
        } else {
            ""
        },
        &method,
        "INDEX",
        &quote(index.name.trim()),
        "ON",
        target,
        &format!("({})", column_list(&index.columns)),
        &rest,
    ])
}

fn add_index(target: &str, index: &IndexDesign) -> String {
    if is_constraint(index) {
        format!("ALTER TABLE {target} ADD {}", constraint_sql(index))
    } else {
        index_sql(target, index)
    }
}

fn drop_index(target: &str, index: &IndexDesign) -> String {
    let name = quote(index.original.as_deref().unwrap_or(&index.name));
    if is_constraint(index) {
        format!("ALTER TABLE {target} DROP CONSTRAINT {name}")
    } else {
        format!("DROP INDEX {name} ON {target}")
    }
}

fn add_key(target: &str, schema: &str, key: &ForeignKeyDesign) -> String {
    let name = key.name.trim();
    let name = if name.is_empty() {
        String::new()
    } else {
        format!("CONSTRAINT {} ", quote(name))
    };
    let of = key.ref_database.trim();
    let definition = KeyDef {
        columns: key.columns.clone(),
        ref_schema: if of.is_empty() { schema } else { of }.to_owned(),
        ref_table: key.ref_table.trim().to_owned(),
        ref_columns: key.ref_columns.clone(),
        on_update: key.on_update.replace("RESTRICT", ""),
        on_delete: key.on_delete.replace("RESTRICT", ""),
        ..KeyDef::default()
    };
    format!(
        "ALTER TABLE {target} ADD {name}{}",
        foreign_key(&definition)
    )
}

/// Sets, changes or removes a description.
fn comment(schema: &str, table: &str, column: Option<&str>, text: &str) -> String {
    let minor = column.map_or_else(
        || "0".to_owned(),
        |c| {
            format!(
                "COLUMNPROPERTY(OBJECT_ID({}), {}, 'ColumnId')",
                text_literal(&qualified(schema, table)),
                text_literal(c)
            )
        },
    );
    let exists = format!(
        "IF EXISTS (SELECT 1 FROM sys.extended_properties WHERE class = 1 AND name = N'MS_Description' \
         AND major_id = OBJECT_ID({}) AND minor_id = {minor})",
        text_literal(&qualified(schema, table))
    );
    let add = describe(schema, table, column, text);
    if text.is_empty() {
        let drop = add.replacen("sp_addextendedproperty", "sp_dropextendedproperty", 1);
        let drop = drop.replacen(&format!(", {}", text_literal(text)), "", 1);
        return format!("{exists} {drop}");
    }
    let update = add.replacen("sp_addextendedproperty", "sp_updateextendedproperty", 1);
    format!("{exists} {update} ELSE {add}")
}

/// One batch that is undone as a whole when a part of it fails.
fn together(statements: Vec<String>) -> Vec<String> {
    match statements.len() {
        0 | 1 => statements,
        _ => vec![format!(
            "{ALL_OR_NOTHING}BEGIN TRANSACTION;\n{};\nCOMMIT;\nSET XACT_ABORT OFF",
            statements.join(";\n")
        )],
    }
}

/// Changes of a default, whose constraint is found by its column: the
/// server may have named it.
struct Defaults {
    count: usize,
}

impl Defaults {
    /// Drops the default of `column`; the name stays in a variable.
    fn drop(&mut self, out: &mut Vec<String>, target: &str, column: &str) -> usize {
        self.count += 1;
        let n = self.count;
        let object = text_literal(target);
        out.push(format!(
            "DECLARE @default{n} sysname, @drop{n} nvarchar(max), @named{n} bit;\n\
             SELECT @default{n} = name, @named{n} = ~is_system_named FROM sys.default_constraints \
             WHERE parent_object_id = OBJECT_ID({object}) \
             AND parent_column_id = COLUMNPROPERTY(OBJECT_ID({object}), {}, 'ColumnId');\n\
             SET @drop{n} = N'ALTER TABLE {} DROP CONSTRAINT ' + QUOTENAME(@default{n});\n\
             IF @default{n} IS NOT NULL EXEC (@drop{n})",
            text_literal(column),
            target.replace('\'', "''")
        ));
        n
    }

    /// Adds a default, under the name of the one that was dropped as `n`.
    fn add(out: &mut Vec<String>, target: &str, column: &str, value: &str, n: Option<usize>) {
        let plain = format!("DEFAULT {value} FOR {}", quote(column));
        out.push(match n {
            None => format!("ALTER TABLE {target} ADD {plain}"),
            Some(n) => format!(
                "SET @drop{n} = N'ALTER TABLE {} ADD ' + CASE WHEN @named{n} = 1 \
                 THEN N'CONSTRAINT ' + QUOTENAME(@default{n}) + N' ' ELSE N'' END + {};\nEXEC (@drop{n})",
                target.replace('\'', "''"),
                text_literal(&plain)
            ),
        });
    }
}

/// True if values and indexes stay as they are: the same type of varying
/// length, not shorter.
fn only_longer(old: &ColumnDesign, new: &ColumnDesign) -> bool {
    let varying = ["varchar", "nvarchar", "varbinary"];
    let size = |c: &ColumnDesign| c.length.trim().parse::<u32>().ok();
    old.data_type == new.data_type
        && old.collation == new.collation
        && varying.contains(&old.data_type.as_str())
        && matches!((size(old), size(new)), (Some(a), Some(b)) if a <= b)
}

/// What SQL Server cannot change in a table.
pub(crate) fn problems(original: &TableDesign, design: &TableDesign) -> Vec<DesignProblem> {
    let before = |column: &ColumnDesign| {
        let name = column.original.as_ref()?;
        original.columns.iter().find(|c| &c.name == name)
    };
    design
        .columns
        .iter()
        .filter(|c| before(c).is_some_and(|old| old.auto_increment != c.auto_increment))
        .map(|c| DesignProblem::new("design.problem_identity", &[("name", c.name.trim())]))
        .collect()
}

pub(crate) fn statements(
    schema: &str,
    original: Option<&TableDesign>,
    design: &TableDesign,
) -> Vec<String> {
    let name = design.name.trim();
    let target = qualified(schema, name);
    let Some(original) = original else {
        return create(schema, design, &target);
    };
    let mut out = Vec::new();
    if original.name != name {
        out.push(format!(
            "EXEC sys.sp_rename {}, {}, N'OBJECT'",
            text_literal(&qualified(schema, &original.name)),
            text_literal(name)
        ));
    }
    let renamed: BTreeMap<String, String> = renames(design);
    let new_name = |c: &String| renamed.get(c).cloned().unwrap_or_else(|| c.clone());
    let old_of = |column: &ColumnDesign| {
        let name = column.original.as_ref()?;
        original.columns.iter().find(|c| &c.name == name)
    };
    let altered = |column: &ColumnDesign, old: &ColumnDesign| {
        !is_computed(column)
            && (core_sql(column) != core_sql(old) || column.nullable != old.nullable)
    };
    // Columns whose change their indexes and keys keep from happening.
    let blocked: Vec<String> = design
        .columns
        .iter()
        .filter(|c| old_of(c).is_some_and(|old| altered(c, old) && !only_longer(old, c)))
        .map(|c| c.name.trim().to_owned())
        .collect();

    // The server looks for the columns of an old table before it runs any of
    // the batch, so what uses a new or renamed one is a batch of its own.
    let new_names = !renamed.is_empty() || design.columns.iter().any(|c| old_of(c).is_none());
    let later = |statement: String| {
        if new_names {
            format!("EXEC ({})", text_literal(&statement))
        } else {
            statement
        }
    };

    // What goes away first, then what changes, then what is new.
    let moved_key = |key: &ForeignKeyDesign| ForeignKeyDesign {
        columns: key.columns.iter().map(&new_name).collect(),
        ref_columns: if key.ref_database.is_empty() && key.ref_table == original.name {
            key.ref_columns.iter().map(&new_name).collect()
        } else {
            key.ref_columns.clone()
        },
        ref_table: if key.ref_database.is_empty() && key.ref_table == original.name {
            name.to_owned()
        } else {
            key.ref_table.clone()
        },
        ..key.clone()
    };
    let no_action = |rule: &str| matches!(rule.trim(), "" | "NO ACTION" | "RESTRICT");
    let same_rule = |a: &str, b: &str| a.trim() == b.trim() || (no_action(a) && no_action(b));
    let same_key = |a: &ForeignKeyDesign, b: &ForeignKeyDesign| {
        same_rule(&a.on_update, &b.on_update)
            && same_rule(&a.on_delete, &b.on_delete)
            && ForeignKeyDesign {
                on_update: b.on_update.clone(),
                on_delete: b.on_delete.clone(),
                original: b.original.clone(),
                ..a.clone()
            } == *b
    };
    let key_stays = |old: &ForeignKeyDesign, new: &ForeignKeyDesign| {
        same_key(&moved_key(old), new) && !new.columns.iter().any(|c| blocked.contains(c))
    };
    for key in &original.foreign_keys {
        if !design.foreign_keys.iter().any(|k| key_stays(key, k)) {
            out.push(format!(
                "ALTER TABLE {target} DROP CONSTRAINT {}",
                quote(key.original.as_deref().unwrap_or(&key.name))
            ));
        }
    }
    let moved_index = |index: &IndexDesign| IndexDesign {
        columns: index
            .columns
            .iter()
            .map(|c| IndexColumn {
                name: new_name(&c.name),
                ..c.clone()
            })
            .collect(),
        extra: renamed_words(&index.extra, &renamed),
        ..index.clone()
    };
    let index_stays = |old: &IndexDesign, new: &IndexDesign| {
        let moved = moved_index(old);
        let same = IndexDesign {
            extra: new.extra.clone(),
            // Whether it is there already says nothing of what it is.
            original: new.original.clone(),
            ..moved.clone()
        } == *new
            && (moved.extra == new.extra || old.extra == new.extra);
        let words = Words::new(&moved.extra);
        // A column in the filter cannot get another name.
        let filter = (0..words.len()).any(|k| words.is(k, "WHERE"));
        if filter && moved.extra != old.extra {
            return false;
        }
        let touched = new.columns.iter().any(|c| blocked.contains(&c.name))
            || (0..words.len()).any(|k| blocked.contains(&unquote(words.text(k))));
        same && !touched
    };
    for index in &original.indexes {
        if !design.indexes.iter().any(|i| index_stays(index, i)) {
            out.push(drop_index(&target, index));
        }
    }
    // A constraint keeps its columns from getting another name or type, so it
    // is made again.
    let touched_check = |definition: &String| {
        let moved = renamed_words(definition, &renamed);
        let words = Words::new(&moved);
        moved != *definition || (0..words.len()).any(|k| blocked.contains(&unquote(words.text(k))))
    };
    for definition in &original.other_definitions {
        if !design.other_definitions.contains(definition) || touched_check(definition) {
            let words = Words::new(definition);
            if words.is(0, CONSTRAINT) {
                out.push(format!(
                    "ALTER TABLE {target} DROP CONSTRAINT {}",
                    words.text(1)
                ));
            }
        }
    }
    let mut defaults = Defaults { count: 0 };
    // Computed columns go before those they are computed from.
    let (computed, plain): (Vec<_>, Vec<_>) = original.columns.iter().partition(|c| is_computed(c));
    for column in computed.into_iter().chain(plain) {
        let gone = !design
            .columns
            .iter()
            .any(|c| c.original.as_ref() == Some(&column.name));
        if gone {
            if column.default != DefaultValue::None {
                defaults.drop(&mut out, &target, &column.name);
            }
            out.push(format!(
                "ALTER TABLE {target} DROP COLUMN {}",
                quote(&column.name)
            ));
        }
    }
    for (old, new) in &renamed {
        out.push(format!(
            "EXEC sys.sp_rename {}, {}, N'COLUMN'",
            text_literal(&format!("{target}.{}", quote(old))),
            text_literal(new)
        ));
    }
    for column in &design.columns {
        let name_now = column.name.trim();
        let Some(old) = old_of(column) else {
            let add = format!("ALTER TABLE {target} ADD {}", column_sql(column));
            out.push(if is_computed(column) { later(add) } else { add });
            if !column.comment.trim().is_empty() {
                out.push(comment(schema, name, Some(name_now), column.comment.trim()));
            }
            continue;
        };
        if !is_computed(column) && !column.auto_increment {
            let alter = altered(column, old);
            let changed = column.default != old.default;
            let free = changed || (alter && !only_longer(old, column));
            let dropped = (free && old.default != DefaultValue::None)
                .then(|| defaults.drop(&mut out, &target, name_now));
            if alter {
                out.push(format!(
                    "ALTER TABLE {target} ALTER COLUMN {} {}{}",
                    quote(name_now),
                    core_sql(column),
                    null_sql(column)
                ));
            }
            if let Some(value) = default_sql(&column.default).filter(|_| free) {
                Defaults::add(&mut out, &target, name_now, &value, dropped);
                if dropped.is_none() {
                    let add = out.pop().unwrap_or_default();
                    out.push(later(add));
                }
            }
        } else if altered(column, old) {
            out.push(format!(
                "ALTER TABLE {target} ALTER COLUMN {} {}{}",
                quote(name_now),
                core_sql(column),
                null_sql(column)
            ));
        }
        if column.comment.trim() != old.comment.trim() {
            out.push(comment(schema, name, Some(name_now), column.comment.trim()));
        }
    }
    for definition in &design.other_definitions {
        if !original.other_definitions.contains(definition) || touched_check(definition) {
            out.push(later(format!(
                "ALTER TABLE {target} ADD {}",
                renamed_words(definition, &renamed)
            )));
        }
    }
    for index in &design.indexes {
        let old = original.indexes.iter().find(|o| index_stays(o, index));
        if old.is_none() {
            // Included columns and filters can name a column by its old name.
            let index = IndexDesign {
                extra: renamed_words(&index.extra, &renamed),
                ..index.clone()
            };
            out.push(later(add_index(&target, &index)));
        }
    }
    for key in &design.foreign_keys {
        if !original.foreign_keys.iter().any(|o| key_stays(o, key)) {
            out.push(later(add_key(&target, schema, key)));
        }
    }
    if design.options.comment.trim() != original.options.comment.trim() {
        out.push(comment(schema, name, None, design.options.comment.trim()));
    }
    together(out)
}

/// `text` with the quoted names in it changed.
fn renamed_words(text: &str, renamed: &BTreeMap<String, String>) -> String {
    if renamed.is_empty() {
        return text.to_owned();
    }
    let words = Words::new(text);
    let (mut out, mut from) = (String::new(), 0);
    for k in 0..words.len() {
        if words.kind(k) == Some(TokenKind::QuotedIdentifier) {
            if let Some(new) = renamed.get(&unquote(words.text(k))) {
                out.push_str(&text[from..words.start(k)]);
                out.push_str(&quote(new));
                from = words.end(k);
            }
        }
    }
    out.push_str(&text[from..]);
    out
}

fn create(schema: &str, design: &TableDesign, target: &str) -> Vec<String> {
    let name = design.name.trim();
    let mut parts: Vec<String> = design.columns.iter().map(column_sql).collect();
    for index in design.indexes.iter().filter(|i| is_constraint(i)) {
        parts.push(constraint_sql(index));
    }
    parts.extend(design.other_definitions.iter().cloned());
    let (whole, options): (Vec<&str>, Vec<&str>) = design
        .options
        .other
        .lines()
        .partition(|l| l.contains(" INDEX ["));
    let options = if options.is_empty() {
        String::new()
    } else {
        format!("\n{}", options.join("\n"))
    };
    let mut out = vec![format!(
        "CREATE TABLE {target} (\n  {}\n){options}",
        parts.join(",\n  ")
    )];
    for index in whole {
        // Its options follow the name of the table.
        let words = Words::new(index);
        let at = (0..words.len())
            .find(|k| words.is(*k, "INDEX"))
            .unwrap_or_default()
            + 2;
        out.push(joined(&[
            "CREATE",
            words.span(0, at),
            "ON",
            target,
            words.span(at, words.len()),
        ]));
    }
    for index in design.indexes.iter().filter(|i| !is_constraint(i)) {
        out.push(index_sql(target, index));
    }
    for key in &design.foreign_keys {
        out.push(add_key(target, schema, key));
    }
    if !design.options.comment.trim().is_empty() {
        out.push(describe(schema, name, None, design.options.comment.trim()));
    }
    for column in design
        .columns
        .iter()
        .filter(|c| !c.comment.trim().is_empty())
    {
        out.push(describe(
            schema,
            name,
            Some(column.name.trim()),
            column.comment.trim(),
        ));
    }
    together(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CREATE: &str = "CREATE TABLE [dbo].[t] (\n  [id] int IDENTITY(10,5) NOT NULL,\n  \
        [a;b] nvarchar(50) COLLATE Polish_CI_AS NULL CONSTRAINT [DF_a] DEFAULT (N'it''s'),\n  \
        [n] decimal(10,2) NOT NULL DEFAULT ((0)),\n  \
        [d] datetime2(7) SPARSE NULL DEFAULT (getdate()),\n  \
        [twice] AS ([n]*(2)) PERSISTED NOT NULL,\n  \
        CONSTRAINT [PK_t] PRIMARY KEY CLUSTERED ([id]),\n  \
        CONSTRAINT [UQ_t] UNIQUE NONCLUSTERED ([n] DESC, [id]),\n  \
        CONSTRAINT [CK_t] CHECK ([n]>(0))\n)\nWITH (DATA_COMPRESSION = PAGE);\n\
        CREATE UNIQUE NONCLUSTERED INDEX [ix] ON [dbo].[t] ([d]) INCLUDE ([n]) WHERE ([d] IS NOT NULL);\n\
        EXEC sys.sp_addextendedproperty N'MS_Description', N'about; t', N'SCHEMA', N'dbo', N'TABLE', N't';\n\
        EXEC sys.sp_addextendedproperty N'MS_Description', N'column', N'SCHEMA', N'dbo', N'TABLE', N't', N'COLUMN', N'a;b';\n\
        ALTER TABLE [dbo].[t] ADD CONSTRAINT [FK_t] FOREIGN KEY ([id]) REFERENCES [other].[u] ([x]) ON DELETE SET NULL ON UPDATE CASCADE";

    #[test]
    fn a_table_is_read() {
        let design = parse(CREATE).unwrap();
        assert_eq!(design.name, "t");
        assert_eq!(design.options.comment, "about; t");
        assert_eq!(design.options.other, "WITH (DATA_COMPRESSION = PAGE)");
        let names: Vec<&str> = design.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "a;b", "n", "d", "twice"]);
        let id = &design.columns[0];
        assert!(id.auto_increment && !id.nullable);
        assert_eq!(id.extra, "IDENTITY(10,5)");
        let text = &design.columns[1];
        assert_eq!(text.default, DefaultValue::Text("it's".into()));
        assert_eq!(
            (text.length.as_str(), text.collation.as_str()),
            ("50", "Polish_CI_AS")
        );
        assert_eq!(text.comment, "column");
        assert_eq!(
            design.columns[2].default,
            DefaultValue::Expression("0".into())
        );
        assert_eq!(
            design.columns[3].default,
            DefaultValue::Expression("getdate()".into())
        );
        assert_eq!(design.columns[3].extra, "SPARSE");
        assert_eq!(design.columns[4].extra, "AS ([n]*(2)) PERSISTED NOT NULL");
        let kinds: Vec<IndexKind> = design.indexes.iter().map(|i| i.kind).collect();
        assert_eq!(
            kinds,
            [IndexKind::Primary, IndexKind::Unique, IndexKind::Unique]
        );
        assert_eq!(design.indexes[1].extra, "CONSTRAINT");
        assert!(design.indexes[1].columns[0].descending);
        assert_eq!(
            design.indexes[2].extra,
            "INCLUDE ([n]) WHERE ([d] IS NOT NULL)"
        );
        let key = &design.foreign_keys[0];
        assert_eq!(key.ref_database, "other");
        assert_eq!(
            (key.on_delete.as_str(), key.on_update.as_str()),
            ("SET NULL", "CASCADE")
        );
        assert_eq!(
            design.other_definitions,
            ["CONSTRAINT [CK_t] CHECK ([n]>(0))"]
        );
    }

    #[test]
    fn what_is_written_reads_the_same() {
        let design = parse(CREATE).unwrap();
        let sql = statements("dbo", None, &design).join("");
        let inner = sql
            .split_once("BEGIN TRANSACTION;\n")
            .unwrap()
            .1
            .split_once(";\nCOMMIT")
            .unwrap()
            .0;
        assert_eq!(parse(inner).unwrap(), design);
        assert!(statements("dbo", Some(&design), &design).is_empty());
    }

    fn change(edit: impl Fn(&mut TableDesign)) -> String {
        let original = parse(CREATE).unwrap();
        let mut design = original.clone();
        edit(&mut design);
        statements("dbo", Some(&original), &design).join("\n")
    }

    #[test]
    fn a_longer_text_is_one_statement() {
        assert_eq!(
            change(|d| d.columns[1].length = "80".into()),
            "ALTER TABLE [dbo].[t] ALTER COLUMN [a;b] nvarchar(80) COLLATE Polish_CI_AS NULL"
        );
    }

    #[test]
    fn a_new_type_moves_what_is_in_its_way() {
        let sql = change(|d| d.columns[2].length = "18,4".into());
        let order = [
            "SET XACT_ABORT ON;",
            "ALTER TABLE [dbo].[t] DROP CONSTRAINT [UQ_t]",
            "DROP INDEX [ix] ON [dbo].[t]",
            "sys.default_constraints",
            "ALTER COLUMN [n] decimal(18,4) NOT NULL",
            "N'DEFAULT (0) FOR [n]'",
            "ADD CONSTRAINT [UQ_t] UNIQUE ([n] DESC, [id])",
            "CREATE UNIQUE INDEX [ix] ON [dbo].[t] ([d]) INCLUDE ([n])",
            "COMMIT",
        ];
        let mut at = 0;
        for part in order {
            let found = sql[at..].find(part);
            assert!(found.is_some(), "{part} in {sql}");
            at += found.unwrap();
        }
        assert!(!sql.contains("FK_t"), "{sql}");
    }

    /// Nothing but the name changes where neither a filter nor a check
    /// names the column.
    #[test]
    fn a_rename_is_one_statement() {
        let sql = change(|d| d.columns[1].name = "c".into());
        assert_eq!(
            sql,
            "EXEC sys.sp_rename N'[dbo].[t].[a;b]', N'c', N'COLUMN'"
        );
    }

    /// The server does not rename a column that a check or the index with
    /// a filter uses: they go before it and come back after it.
    #[test]
    fn a_rename_makes_checks_and_filtered_indexes_again() {
        let sql = change(|d| {
            d.columns[2].name = "amount".into();
            for index in &mut d.indexes {
                for column in &mut index.columns {
                    if column.name == "n" {
                        column.name = "amount".into();
                    }
                }
            }
        });
        assert_eq!(
            sql,
            "SET XACT_ABORT ON; -- all or nothing\nBEGIN TRANSACTION;\n\
             DROP INDEX [ix] ON [dbo].[t];\n\
             ALTER TABLE [dbo].[t] DROP CONSTRAINT [CK_t];\n\
             EXEC sys.sp_rename N'[dbo].[t].[n]', N'amount', N'COLUMN';\n\
             EXEC (N'ALTER TABLE [dbo].[t] ADD CONSTRAINT [CK_t] CHECK ([amount]>(0))');\n\
             EXEC (N'CREATE UNIQUE INDEX [ix] ON [dbo].[t] ([d]) INCLUDE ([amount]) WHERE ([d] IS NOT NULL)');\n\
             COMMIT;\nSET XACT_ABORT OFF"
        );
    }

    #[test]
    fn an_index_compared_before_it_exists_stays() {
        let full = parse(CREATE).unwrap();
        let mut bare = full.clone();
        for index in &mut bare.indexes {
            index.original = None;
        }
        assert_eq!(statements("dbo", Some(&bare), &full), Vec::<String>::new());
    }

    #[test]
    fn a_column_goes_with_its_default() {
        let sql = change(|d| {
            d.columns.remove(1);
        });
        assert!(sql.contains("sys.default_constraints"), "{sql}");
        assert!(sql.contains("DROP COLUMN [a;b]"), "{sql}");
    }

    #[test]
    fn comments_come_and_go() {
        let sql = change(|d| d.options.comment.clear());
        assert!(sql.ends_with(
            "EXEC sys.sp_dropextendedproperty N'MS_Description', N'SCHEMA', N'dbo', N'TABLE', N't'"
        ), "{sql}");
        let sql = change(|d| d.columns[0].comment = "key".into());
        assert!(
            sql.contains("sp_updateextendedproperty") && sql.contains("sp_addextendedproperty")
        );
    }

    #[test]
    fn an_identity_cannot_be_given_later() {
        let original = parse(CREATE).unwrap();
        let mut design = original.clone();
        design.columns[2].auto_increment = true;
        assert_eq!(
            problems(&original, &design)[0].key,
            "design.problem_identity"
        );
        assert!(problems(&original, &original).is_empty());
    }

    #[test]
    fn a_copy_has_names_of_its_own() {
        let copy = renamed_copy(parse(CREATE).unwrap(), "t2");
        let sql = statements("dbo", None, &copy).join("");
        for name in ["PK_t", "UQ_t", "CK_t", "FK_t"] {
            assert!(!sql.contains(name), "{name} in {sql}");
        }
        assert!(sql.contains("PRIMARY KEY ([id])"), "{sql}");
    }
}
