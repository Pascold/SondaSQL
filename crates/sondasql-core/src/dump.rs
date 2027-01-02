//! Exports of whole tables and databases. Rows are read a chunk at a time
//! and written at once, so a large database never sits in memory; the
//! export reports its progress and stops when it is cancelled.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::edit::{primary_key, Dialect};
use crate::export::{self, CsvOptions};
use crate::sql::{in_comment, SqlSyntax};
use crate::{Connection, DbObject, ObjectKind, PageQuery, TableStructure, Value};

/// Rows read from the server at once.
const CHUNK: u64 = 1000;

/// What an SQL export writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DumpContent {
    #[default]
    StructureAndData,
    /// `CREATE` statements only.
    Structure,
    /// `INSERT` statements only.
    Data,
}

impl DumpContent {
    pub(crate) fn structure(self) -> bool {
        self != DumpContent::Data
    }

    pub(crate) fn data(self) -> bool {
        self != DumpContent::Structure
    }
}

/// How an SQL export is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DumpOptions {
    pub content: DumpContent,
    /// Tables and views to write; empty means all of them.
    pub objects: Vec<String>,
    /// Write procedures and functions too.
    pub routines: bool,
    /// `DROP … IF EXISTS` before every `CREATE`.
    pub drop_objects: bool,
    /// Start with `CREATE DATABASE IF NOT EXISTS` and `USE`.
    pub create_database: bool,
    /// Write who may do what with the objects, where the database can say
    /// (see [`crate::Driver::dumps_privileges`]).
    pub privileges: bool,
    /// Collations written as others, for a server that does not have them.
    pub collations: BTreeMap<String, String>,
    pub rows_per_insert: usize,
    /// The namespace the objects go to, where a dump names their schema.
    #[serde(skip)]
    pub target: Option<String>,
}

impl Default for DumpOptions {
    fn default() -> Self {
        Self {
            content: DumpContent::StructureAndData,
            objects: Vec::new(),
            routines: true,
            drop_objects: true,
            create_database: false,
            privileges: true,
            collations: BTreeMap::new(),
            rows_per_insert: 100,
            target: None,
        }
    }
}

/// An export of whole objects to a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ExportJob {
    /// Tables, views and routines of a database as an SQL script.
    Sql {
        database: String,
        options: DumpOptions,
    },
    /// Every row of one table or view as CSV.
    Csv {
        database: String,
        table: String,
        options: CsvOptions,
    },
    /// Every row of tables and views as an Excel workbook, each in a sheet of
    /// its own.
    Xlsx {
        database: String,
        tables: Vec<String>,
    },
}

impl ExportJob {
    fn database(&self) -> &str {
        match self {
            ExportJob::Sql { database, .. }
            | ExportJob::Csv { database, .. }
            | ExportJob::Xlsx { database, .. } => database,
        }
    }
}

/// How far an export is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportProgress {
    /// The object being written.
    pub object: String,
    /// Objects finished, of `total`.
    pub done: usize,
    pub total: usize,
    /// Rows written so far.
    pub rows: u64,
}

/// What a finished export wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSummary {
    pub objects: usize,
    pub rows: u64,
    /// Texts cut because a cell of Excel cannot hold them.
    #[serde(default)]
    pub cut: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExportError {
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

impl From<std::io::Error> for ExportError {
    fn from(error: std::io::Error) -> Self {
        ExportError::Failed(error.to_string())
    }
}

impl From<crate::Error> for ExportError {
    fn from(error: crate::Error) -> Self {
        ExportError::Failed(error.to_string())
    }
}

/// Runs `job` over `connection`, writing to `out`. `progress` hears about
/// every object and chunk; once `cancelled` is set the export stops.
pub async fn run(
    connection: &mut dyn Connection,
    dialect: &dyn Dialect,
    job: &ExportJob,
    out: &mut (dyn Write + Send),
    progress: &mut (dyn FnMut(ExportProgress) + Send),
    cancelled: &AtomicBool,
) -> Result<ExportSummary, ExportError> {
    let mut export = Export {
        connection,
        dialect,
        out,
        progress,
        cancelled,
        done: 0,
        total: 0,
        rows: 0,
    };
    // Everything is read as it is now, so rows of one table fit those of
    // another when people work in the database meanwhile.
    let database = job.database();
    let snapshot = export.connection.begin_snapshot(database).await;
    if let Err(error) = &snapshot {
        tracing::warn!("the export reads without a snapshot: {error}");
    }
    let result = match job {
        ExportJob::Sql { database, options } => export.sql(database, options).await,
        ExportJob::Csv {
            database,
            table,
            options,
        } => export.csv(database, table, options).await,
        ExportJob::Xlsx { database, tables } => export.xlsx(database, tables).await,
    };
    if snapshot.is_ok() {
        if let Err(error) = export.connection.end_snapshot(database).await {
            tracing::debug!("ending the snapshot of an export failed: {error}");
        }
    }
    result
}

/// A view, routine, trigger or event and its `CREATE` statement.
struct CodeObject {
    object: DbObject,
    create: String,
    /// The names the server looks up when it runs `create`.
    uses: BTreeSet<String>,
}

/// The views and routines of a dump. Each is written after the ones it
/// uses.
#[derive(Default)]
struct Code {
    objects: Vec<CodeObject>,
    written: Vec<bool>,
}

impl Code {
    fn add(&mut self, object: &DbObject, create: String, syntax: SqlSyntax) {
        // The body of a routine is only looked at when it runs.
        let checked = match object.kind {
            _ if syntax == SqlSyntax::TSql => create.as_str(),
            ObjectKind::View => create.as_str(),
            _ => create.split("\nAS ").next().unwrap_or_default(),
        };
        self.objects.push(CodeObject {
            object: object.clone(),
            uses: names_in(checked, syntax),
            create,
        });
        self.written.push(false);
    }

    /// What `create` needs first and is not written yet, in order.
    fn needed(&mut self, create: &str, syntax: SqlSyntax) -> Vec<usize> {
        if self.objects.is_empty() {
            return Vec::new();
        }
        let mut order = Vec::new();
        if syntax == SqlSyntax::TSql {
            self.called(create, &mut order);
        } else {
            self.collect(&names_in(create, syntax), &mut order);
        }
        order
    }

    /// The functions `create` calls, each after those it calls itself. A
    /// table of SQL Server needs nothing else, and what reads tables has to
    /// wait for them.
    fn called(&mut self, create: &str, order: &mut Vec<usize>) {
        let names = calls_in(create);
        for at in 0..self.objects.len() {
            let object = &self.objects[at].object;
            if object.kind == ObjectKind::Function
                && names.contains(&object.name)
                && !std::mem::replace(&mut self.written[at], true)
            {
                let create = self.objects[at].create.clone();
                self.called(&create, order);
                order.push(at);
            }
        }
    }

    /// Everything not written yet, in order.
    fn rest(&mut self) -> Vec<usize> {
        let mut order = Vec::new();
        for at in 0..self.objects.len() {
            self.visit(at, &mut order);
        }
        order
    }

    fn collect(&mut self, uses: &BTreeSet<String>, order: &mut Vec<usize>) {
        for at in 0..self.objects.len() {
            // Routines of PostgreSQL are named with their arguments.
            let object = &self.objects[at].object;
            let name = match object.kind {
                ObjectKind::View => object.name.as_str(),
                _ => object.name.split('(').next().unwrap_or_default(),
            };
            if uses.contains(name) {
                self.visit(at, order);
            }
        }
    }

    fn visit(&mut self, at: usize, order: &mut Vec<usize>) {
        // Marked before what it uses, so a circle ends.
        if std::mem::replace(&mut self.written[at], true) {
            return;
        }
        let uses = std::mem::take(&mut self.objects[at].uses);
        self.collect(&uses, order);
        order.push(at);
    }
}

/// Adds the partitions of the chosen `tables`, which hold their rows, and
/// puts every partitioned table before its partitions.
fn with_parts(tables: &mut Vec<DbObject>, all: &[DbObject], parts: &[(String, String)]) {
    if parts.is_empty() {
        return;
    }
    fn depth(name: &str, parts: &[(String, String)], left: usize) -> usize {
        parts
            .iter()
            .filter(|(_, part)| part == name && left > 0)
            .map(|(whole, _)| 1 + depth(whole, parts, left - 1))
            .max()
            .unwrap_or(0)
    }
    let mut at = 0;
    while at < tables.len() {
        let name = tables[at].name.clone();
        for (_, part) in parts.iter().filter(|(whole, _)| *whole == name) {
            let known = tables.iter().any(|t| t.name == *part);
            if let Some(object) = all.iter().find(|o| !known && o.name == *part) {
                tables.push(object.clone());
            }
        }
        at += 1;
    }
    tables.sort_by_cached_key(|t| depth(&t.name, parts, parts.len()));
}

/// The statement `create` with other `collations`. Only their names change,
/// not texts, comments or quoted names that look like them.
fn with_collations(
    create: String,
    collations: &BTreeMap<String, String>,
    syntax: SqlSyntax,
) -> String {
    use crate::sql::tokens::{tokenize_with, TokenKind};
    if collations.is_empty() {
        return create;
    }
    let mut changed = String::with_capacity(create.len());
    let mut named = false;
    for token in tokenize_with(&create, syntax) {
        let text = &create[token.start..token.end];
        // With quotes it is a collation only after COLLATE.
        let name = match token.kind {
            TokenKind::Identifier => text,
            TokenKind::QuotedIdentifier | TokenKind::String if named => unquoted(text),
            _ => "",
        };
        let other = collations.iter().find(|c| c.0.eq_ignore_ascii_case(name));
        changed.push_str(other.map_or(text, |(_, to)| to));
        named = collation_follows(named, token.kind, text);
    }
    changed
}

fn unquoted(name: &str) -> &str {
    name.get(1..name.len().saturating_sub(1)).unwrap_or(name)
}

/// True if after this token, or still after it, comes the name of a
/// collation: `COLLATE x` and `COLLATE = x`.
fn collation_follows(now: bool, kind: crate::sql::tokens::TokenKind, text: &str) -> bool {
    use crate::sql::tokens::TokenKind;
    match kind {
        TokenKind::Whitespace | TokenKind::Comment => now,
        TokenKind::Operator => now && text == "=",
        TokenKind::Keyword | TokenKind::Identifier => text.eq_ignore_ascii_case("collate"),
        _ => false,
    }
}

/// The collations that `code` names after `COLLATE`, in lower case.
pub(crate) fn collations_in(code: &str, syntax: SqlSyntax) -> BTreeSet<String> {
    use crate::sql::tokens::{tokenize_with, TokenKind};
    let mut found = BTreeSet::new();
    let mut named = false;
    for token in tokenize_with(code, syntax) {
        let text = &code[token.start..token.end];
        if named {
            match token.kind {
                TokenKind::Identifier => found.insert(text.to_lowercase()),
                TokenKind::QuotedIdentifier | TokenKind::String => {
                    found.insert(unquoted(text).to_lowercase())
                }
                _ => false,
            };
        }
        named = collation_follows(named, token.kind, text);
    }
    found
}

/// The names of the functions T-SQL calls: always `schema.name(`.
fn calls_in(sql: &str) -> BTreeSet<String> {
    use crate::sql::tokens::{tokenize_with, TokenKind};
    let code: Vec<(TokenKind, &str)> = tokenize_with(sql, SqlSyntax::TSql)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|t| (t.kind, &sql[t.start..t.end]))
        .collect();
    code.windows(3)
        .filter(|w| w[0].1 == "." && w[2].1 == "(")
        .map(|w| bare_name(w[1].0, w[1].1))
        .collect()
}

/// A name of T-SQL without its brackets or quotes.
fn bare_name(kind: crate::sql::tokens::TokenKind, text: &str) -> String {
    if kind != crate::sql::tokens::TokenKind::QuotedIdentifier {
        return text.to_owned();
    }
    let inner = unquoted(text);
    if text.starts_with('[') {
        inner.replace("]]", "]")
    } else {
        inner.replace("\"\"", "\"")
    }
}

/// The T-SQL `text` with what it names in the schema `from` in `to`: the
/// `names` that are there, and the schema where a statement of a dump takes
/// it as a text.
fn with_schema(text: &str, from: &str, to: &str, names: &BTreeSet<String>) -> String {
    use crate::sql::tokens::{tokenize_with, TokenKind};
    if from == to {
        return text.to_owned();
    }
    let bracket = |name: &str| format!("[{}]", name.replace(']', "]]"));
    let tokens = tokenize_with(text, SqlSyntax::TSql);
    let code: Vec<(TokenKind, &str, usize)> = tokens
        .iter()
        .enumerate()
        .filter(|(_, t)| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|(at, t)| (t.kind, &text[t.start..t.end], at))
        .collect();
    let word = |k: usize, word: &str| code.get(k).is_some_and(|c| c.1.eq_ignore_ascii_case(word));
    let is_name = |kind: TokenKind| {
        matches!(
            kind,
            TokenKind::Identifier | TokenKind::QuotedIdentifier | TokenKind::Keyword
        )
    };
    let mut changed: BTreeMap<usize, String> = BTreeMap::new();
    for (k, (kind, part, at)) in code.iter().enumerate() {
        let before = |back: usize, text: &str| k >= back && word(k - back, text);
        if is_name(*kind) && bare_name(*kind, part).eq_ignore_ascii_case(from) {
            let after = code.get(k + 2).filter(|_| word(k + 1, "."));
            let named = after.is_some_and(|c| {
                is_name(c.0)
                    && names
                        .iter()
                        .any(|n| n.eq_ignore_ascii_case(&bare_name(c.0, c.1)))
            });
            // `db.schema.name` and `ON SCHEMA::name`.
            let whole = !before(1, ".") || before(3, ".");
            if named && whole || before(1, ":") && before(3, "SCHEMA") {
                changed.insert(*at, bracket(to));
            }
        } else if *kind == TokenKind::String {
            let value = part.strip_prefix(['N', 'n']).unwrap_or(part);
            let value = unquoted(value).replace("''", "'");
            let taken = before(1, "(")
                && ["OBJECT_ID", "CHECKIDENT", "EXEC"]
                    .iter()
                    .any(|w| before(2, w));
            let schema = before(1, "(") && before(2, "SCHEMA_ID")
                || before(1, ",") && before(2, "N'SCHEMA'");
            let new = if schema && value.eq_ignore_ascii_case(from) {
                to.to_owned()
            } else if taken {
                with_schema(&value, from, to, names).replace(
                    &format!("CREATE SCHEMA {}", bracket(from)),
                    &format!("CREATE SCHEMA {}", bracket(to)),
                )
            } else {
                continue;
            };
            changed.insert(*at, format!("N'{}'", new.replace('\'', "''")));
        }
    }
    let mut out = String::with_capacity(text.len());
    for (at, token) in tokens.iter().enumerate() {
        match changed.get(&at) {
            Some(new) => out.push_str(new),
            None => out.push_str(&text[token.start..token.end]),
        }
    }
    out
}

/// The names in `sql`, without their quotes.
fn names_in(sql: &str, syntax: SqlSyntax) -> BTreeSet<String> {
    use crate::sql::tokens::{tokenize_with, TokenKind};
    tokenize_with(sql, syntax)
        .into_iter()
        .filter_map(|t| {
            let text = &sql[t.start..t.end];
            match t.kind {
                TokenKind::Identifier | TokenKind::Keyword => Some(text.to_owned()),
                TokenKind::QuotedIdentifier => {
                    // Of brackets the closing one is doubled.
                    let quote = &text[text.len() - 1..];
                    let inner = text.get(1..text.len().saturating_sub(1))?;
                    Some(inner.replace(&quote.repeat(2), quote))
                }
                _ => None,
            }
        })
        .collect()
}

struct Export<'a> {
    connection: &'a mut dyn Connection,
    dialect: &'a dyn Dialect,
    out: &'a mut (dyn Write + Send),
    progress: &'a mut (dyn FnMut(ExportProgress) + Send),
    cancelled: &'a AtomicBool,
    done: usize,
    total: usize,
    rows: u64,
}

impl Export<'_> {
    fn report(&mut self, object: &str) -> Result<(), ExportError> {
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(ExportError::Cancelled);
        }
        (self.progress)(ExportProgress {
            object: object.to_owned(),
            done: self.done,
            total: self.total,
            rows: self.rows,
        });
        Ok(())
    }

    fn summary(&mut self) -> Result<ExportSummary, ExportError> {
        self.out.flush()?;
        Ok(ExportSummary {
            objects: self.done,
            rows: self.rows,
            cut: 0,
        })
    }

    async fn sql(
        &mut self,
        database: &str,
        options: &DumpOptions,
    ) -> Result<ExportSummary, ExportError> {
        let end = self.dialect.statement_end();
        let target = options.target.as_deref().unwrap_or(database);
        // Names of this database stand alone, so that the dump loads into
        // another one.
        self.connection.use_database(database).await?;
        for sql in self.dialect.dump_session() {
            self.connection.execute(sql, 0).await?;
        }
        let objects = self.connection.list_objects(database).await?;
        let chosen =
            |o: &&DbObject| options.objects.is_empty() || options.objects.contains(&o.name);
        let of_kind = |kind: ObjectKind| -> Vec<DbObject> {
            objects
                .iter()
                .filter(|o| o.kind == kind)
                .filter(chosen)
                .cloned()
                .collect()
        };
        let mut extras = self.connection.dump_extras(database).await?;
        let names: BTreeSet<String> = objects.iter().map(|o| o.name.clone()).collect();
        let schemas = (
            crate::namespace::split(database).1.unwrap_or_default(),
            crate::namespace::split(target).1.unwrap_or_default(),
        );
        let elsewhere = options.target.is_some() && schemas.0 != schemas.1;
        let moved = |sql: String| {
            if elsewhere {
                with_schema(&sql, &schemas.0, &schemas.1, &names)
            } else {
                sql
            }
        };
        if elsewhere {
            let move_all = |list: &mut Vec<String>| {
                for statement in list {
                    *statement = moved(std::mem::take(statement));
                }
            };
            move_all(&mut extras.before);
            extras.after_table.values_mut().for_each(move_all);
            extras.counters.values_mut().for_each(move_all);
            for list in [
                &mut extras.at_end,
                &mut extras.protection,
                &mut extras.privileges,
            ] {
                for (_, statement) in list {
                    *statement = moved(std::mem::take(statement));
                }
            }
        }
        let mut tables = of_kind(ObjectKind::Table);
        tables.retain(|t| !extras.skip.contains(&t.name));
        with_parts(&mut tables, &objects, &extras.parts);
        let views = if options.content.structure() {
            of_kind(ObjectKind::View)
        } else {
            Vec::new()
        };
        // Types and sequences the tables may use come before them: enums
        // and ranges before domains, which come before composite types.
        let mut types = if options.content.structure() {
            of_kind(ObjectKind::Type)
        } else {
            Vec::new()
        };
        let rank = |detail: &str| match detail {
            "enum" | "range" => 0,
            "domain" => 1,
            _ => 2,
        };
        types.sort_by_key(|t| rank(&t.detail));
        let sequences = if options.content.structure() {
            of_kind(ObjectKind::Sequence)
        } else {
            Vec::new()
        };
        let mut routines: Vec<DbObject> = if options.routines && options.content.structure() {
            objects
                .iter()
                .filter(|o| {
                    matches!(
                        o.kind,
                        ObjectKind::Procedure
                            | ObjectKind::Function
                            | ObjectKind::Trigger
                            | ObjectKind::Event
                    )
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        routines.sort_by_key(|r| match r.kind {
            ObjectKind::Trigger => {
                let place = extras.triggers.iter().position(|t| *t == r.name);
                (1, place.unwrap_or(usize::MAX))
            }
            ObjectKind::Event => (2, 0),
            // Aggregates are made of functions.
            _ => (0, usize::from(r.detail == crate::DETAIL_AGGREGATE)),
        });
        self.total = types.len() + sequences.len() + tables.len() + views.len() + routines.len();

        let q = |name: &str| self.dialect.quote_identifier(name);
        let content = match options.content {
            DumpContent::StructureAndData => "structure and data",
            DumpContent::Structure => "structure",
            DumpContent::Data => "data",
        };
        let header = format!(
            "-- SondaSQL export of the database {}\n-- Server: {}\n-- Content: {content}\n\n{}",
            in_comment(&q(database)),
            in_comment(&self.connection.server_info().to_string()),
            self.dialect.dump_prologue()
        );
        self.out.write_all(header.as_bytes())?;
        if options.create_database {
            if let Some(statements) = self.dialect.create_and_use(database) {
                write!(self.out, "\n{statements}")?;
            }
        }

        if options.content.structure() && !extras.before.is_empty() {
            writeln!(self.out, "\n-- Requirements")?;
            for statement in &extras.before {
                writeln!(self.out, "{statement}{end}")?;
            }
        }
        let functions = || {
            routines
                .iter()
                .filter(|r| matches!(r.kind, ObjectKind::Function | ObjectKind::Procedure))
        };
        let early = self.dialect.tables_use_functions() && functions().next().is_some();
        if options.drop_objects && (!types.is_empty() || !sequences.is_empty() || early) {
            // Tables go first, as they may use the functions, types and
            // sequences, and types in the reverse order, as later ones may
            // use earlier ones.
            writeln!(self.out)?;
            let first = tables.iter().chain(views.iter().filter(|_| early));
            // The aggregates, which come last, go before their functions.
            let then = functions().rev().filter(|_| early);
            for object in first
                .chain(then)
                .chain(&sequences)
                .chain(types.iter().rev())
            {
                let drop = self.dialect.drop_in_dump(target, object.kind, &object.name);
                writeln!(self.out, "{drop}{end}")?;
            }
        }
        for object in types.iter().chain(&sequences) {
            self.report(&object.name)?;
            let create = self
                .connection
                .dump_statement(database, &object.name, object.kind)
                .await?;
            let create = moved(create);
            let word = if object.kind == ObjectKind::Type {
                "Type"
            } else {
                "Sequence"
            };
            write!(self.out, "\n-- {word} {}\n", in_comment(&q(&object.name)))?;
            writeln!(self.out, "{create}{end}")?;
            self.done += 1;
        }

        let mut code = Code::default();
        for object in functions().chain(&views) {
            let create = self
                .connection
                .dump_statement(database, &object.name, object.kind)
                .await?;
            let syntax = self.dialect.syntax();
            let create = moved(with_collations(create, &options.collations, syntax));
            code.add(object, create, syntax);
        }

        let mut deferred: Vec<String> = Vec::new();
        for table in &tables {
            self.report(&table.name)?;
            let create = if options.content.structure() {
                self.connection
                    .dump_statement(database, &table.name, ObjectKind::Table)
                    .await?
            } else {
                String::new()
            };
            let create = with_collations(create, &options.collations, self.dialect.syntax());
            let create = moved(create);
            if self.dialect.tables_use_functions() {
                for at in code.needed(&create, self.dialect.syntax()) {
                    self.write_code(
                        &code.objects[at],
                        target,
                        options.drop_objects,
                        &extras.settings,
                    )?;
                }
            }
            write!(self.out, "\n-- Table {}\n", in_comment(&q(&table.name)))?;
            if options.content.structure() {
                if options.drop_objects {
                    let drop = self
                        .dialect
                        .drop_in_dump(target, ObjectKind::Table, &table.name);
                    writeln!(self.out, "{drop}{end}")?;
                }
                let (now, later) = self.dialect.defer_in_dump(&create);
                writeln!(self.out, "{now}{end}")?;
                deferred.extend(later);
                for statement in extras.after_table.get(&table.name).into_iter().flatten() {
                    writeln!(self.out, "{statement}{end}")?;
                }
            }
            if options.content.data() {
                let all = self.connection.table_columns(database, &table.name).await?;
                let columns: Vec<String> = all
                    .iter()
                    .filter(|c| !c.is_generated())
                    .map(|c| c.name.clone())
                    .collect();
                let identity = self
                    .dialect
                    .identity_insert(target, &table.name, &all, &columns);
                let named = self.dialect.dump_names_schema().then_some(target);
                let most = options.rows_per_insert.min(self.dialect.rows_per_insert());
                let mut started = false;
                self.rows_of(
                    database,
                    &table.name,
                    Some(columns),
                    |out, dialect, rows| {
                        let text = export::inserts(dialect, named, &table.name, rows, most);
                        if let Some((on, _)) = identity.as_ref().filter(|_| !started) {
                            if !text.is_empty() {
                                writeln!(out, "{on}{end}")?;
                                started = true;
                            }
                        }
                        out.write_all(text.as_bytes())?;
                        // A batch of SQL Server ends with the chunk.
                        if end != ";" && !text.is_empty() {
                            writeln!(out, "{}", end.trim_start())?;
                        }
                        Ok(())
                    },
                )
                .await?;
                if let Some((_, off)) = identity.as_ref().filter(|_| started) {
                    writeln!(self.out, "{off}{end}")?;
                }
            }
            self.done += 1;
        }
        write!(self.out, "\n{}", self.dialect.dump_code_prologue())?;
        for at in code.rest() {
            self.report(&code.objects[at].object.name)?;
            self.write_code(
                &code.objects[at],
                target,
                options.drop_objects,
                &extras.settings,
            )?;
        }
        for routine in routines
            .iter()
            .filter(|r| matches!(r.kind, ObjectKind::Trigger | ObjectKind::Event))
        {
            self.report(&routine.name)?;
            let create = self
                .connection
                .dump_statement(database, &routine.name, routine.kind)
                .await?;
            let object = CodeObject {
                object: routine.clone(),
                create: moved(with_collations(
                    create,
                    &options.collations,
                    self.dialect.syntax(),
                )),
                uses: BTreeSet::new(),
            };
            self.write_code(&object, target, options.drop_objects, &extras.settings)?;
        }
        if options.content.structure() {
            let written = |name: &String| tables.iter().any(|t| t.name == *name);
            let at_end = extras
                .at_end
                .into_iter()
                .filter(|(needs, _)| needs.iter().all(written))
                .map(|(_, statement)| statement);
            deferred.splice(0..0, at_end);
        }
        if options.content.data() {
            let counters = tables.iter().filter_map(|t| extras.counters.get(&t.name));
            deferred.extend(counters.flatten().cloned());
        }
        if !deferred.is_empty() {
            writeln!(self.out, "\n-- Keys and counters")?;
            for statement in &deferred {
                writeln!(self.out, "{statement}{end}")?;
            }
        }
        if options.content.structure() {
            let written: BTreeSet<&str> = [&types, &sequences, &tables, &views, &routines]
                .into_iter()
                .flatten()
                .map(|o| o.name.as_str())
                .collect();
            let whole = options.objects.is_empty();
            let privileges = if options.privileges {
                extras.privileges
            } else {
                Vec::new()
            };
            for (title, statements) in [
                ("Row security and triggers that are off", extras.protection),
                ("Privileges, of the roles that exist", privileges),
            ] {
                let mut title = Some(title);
                for (needs, statement) in statements {
                    let fits = if needs.is_empty() {
                        whole
                    } else {
                        needs.iter().all(|n| written.contains(n.as_str()))
                    };
                    if fits {
                        if let Some(title) = title.take() {
                            writeln!(self.out, "\n-- {title}")?;
                        }
                        writeln!(self.out, "{statement}{end}")?;
                    }
                }
            }
        }
        write!(self.out, "\n{}", self.dialect.dump_epilogue())?;
        self.summary()
    }

    /// Writes a view, routine, trigger or event.
    fn write_code(
        &mut self,
        code: &CodeObject,
        target: &str,
        drop_objects: bool,
        settings: &[crate::CodeSettings],
    ) -> Result<(), ExportError> {
        let end = self.dialect.statement_end();
        let CodeObject { object, create, .. } = code;
        let view = object.kind == ObjectKind::View;
        let word = match object.kind {
            ObjectKind::View => "View",
            ObjectKind::Procedure => "procedure",
            ObjectKind::Trigger => "trigger",
            ObjectKind::Event => "event",
            _ if object.detail == crate::DETAIL_AGGREGATE => "aggregate",
            _ => "function",
        };
        let label = if view {
            self.dialect.quote_identifier(&object.name)
        } else {
            self.dialect.routine_label(&object.name)
        };
        write!(self.out, "\n-- {word} {}\n", in_comment(&label))?;
        if drop_objects {
            let drop = self.dialect.drop_in_dump(target, object.kind, &object.name);
            writeln!(self.out, "{drop}{end}")?;
        }
        if view {
            writeln!(self.out, "{create}{end}")?;
        } else {
            let settings = settings
                .iter()
                .find(|s| s.kind == object.kind && s.name == object.name);
            if let Some(settings) = settings {
                writeln!(self.out, "{}{end}", settings.before)?;
            }
            let text = self.dialect.routine_in_script(create);
            self.out.write_all(text.as_bytes())?;
            if let Some(settings) = settings {
                writeln!(self.out, "{}{end}", settings.after)?;
            }
        }
        self.done += 1;
        Ok(())
    }

    async fn csv(
        &mut self,
        database: &str,
        table: &str,
        options: &CsvOptions,
    ) -> Result<ExportSummary, ExportError> {
        self.total = 1;
        self.report(table)?;
        let mut first = true;
        self.rows_of(database, table, None, |out, _, rows| {
            // The header and the byte order mark come once, at the start.
            let chunk = CsvOptions {
                header: options.header && first,
                bom: options.bom && first,
                ..options.clone()
            };
            first = false;
            out.write_all(export::csv(rows, &chunk).as_bytes())
        })
        .await?;
        self.done = 1;
        self.summary()
    }

    async fn xlsx(
        &mut self,
        database: &str,
        tables: &[String],
    ) -> Result<ExportSummary, ExportError> {
        self.total = tables.len();
        let first = tables.first().map_or("", String::as_str);
        let mut book = crate::xlsx::Workbook::new(first);
        for (at, table) in tables.iter().enumerate() {
            self.report(table)?;
            if at > 0 {
                book.next_table(&mut self.out, table)?;
            }
            self.rows_of(database, table, None, |mut out, _, rows| {
                book.add(&mut out, rows)
            })
            .await?;
            self.done += 1;
        }
        let cut = book.finish(&mut self.out)?;
        Ok(ExportSummary {
            cut,
            ..self.summary()?
        })
    }

    /// Reads every row of `table` a chunk at a time, in the order of its
    /// primary key when it has one, and hands each chunk to `write`. A
    /// chunk starts after the last key of the one before, so the last is
    /// as quick as the first. Without a usable key one statement reads the
    /// table; where that is not possible, the server has to count the rows
    /// before each chunk.
    async fn rows_of(
        &mut self,
        database: &str,
        table: &str,
        columns: Option<Vec<String>>,
        mut write: impl FnMut(&mut (dyn Write + Send), &dyn Dialect, &crate::ResultSet) -> std::io::Result<()>
            + Send,
    ) -> Result<(), ExportError> {
        let indexes = self
            .connection
            .table_indexes(database, table)
            .await
            .unwrap_or_default();
        let structure = TableStructure {
            indexes,
            ..TableStructure::default()
        };
        let key = primary_key(&structure).unwrap_or_default();
        if key.is_empty()
            && self
                .read_at_once(database, table, columns.as_deref(), &mut write)
                .await?
        {
            return Ok(());
        }
        let mut read = 0;
        let mut after = None;
        loop {
            let query = PageQuery {
                database: database.to_owned(),
                table: table.to_owned(),
                filter: after.clone(),
                order: None,
                key: key.clone(),
                dump: columns.clone(),
                offset: if after.is_some() { 0 } else { read },
                limit: CHUNK,
            };
            let page = match self.connection.select_page(&query).await {
                Ok(page) => page,
                // A query stopped by a cancel fails; that is the cancel.
                Err(_) if self.cancelled.load(Ordering::SeqCst) => {
                    return Err(ExportError::Cancelled)
                }
                Err(error) => return Err(error.into()),
            };
            let next = after_last(self.dialect, &page.rows, &key);
            // Nothing is written yet.
            if read == 0
                && page.has_more
                && next.is_none()
                && self
                    .read_at_once(database, table, columns.as_deref(), &mut write)
                    .await?
            {
                return Ok(());
            }
            write(&mut *self.out, self.dialect, &page.rows)?;
            self.rows += page.rows.rows.len() as u64;
            self.report(table)?;
            if !page.has_more {
                return Ok(());
            }
            read += page.rows.rows.len() as u64;
            after = next;
        }
    }

    /// Reads `table` with one statement; false if the connection cannot.
    async fn read_at_once(
        &mut self,
        database: &str,
        table: &str,
        columns: Option<&[String]>,
        write: &mut (impl FnMut(
            &mut (dyn Write + Send),
            &dyn Dialect,
            &crate::ResultSet,
        ) -> std::io::Result<()>
                  + Send),
    ) -> Result<bool, ExportError> {
        let Self {
            connection,
            dialect,
            out,
            progress,
            cancelled,
            done,
            total,
            rows: count,
        } = self;
        let mut failure = None;
        let mut take = |rows: crate::ResultSet| {
            if cancelled.load(Ordering::SeqCst) {
                failure = Some(ExportError::Cancelled);
                return false;
            }
            if let Err(error) = write(&mut **out, *dialect, &rows) {
                failure = Some(error.into());
                return false;
            }
            *count += rows.rows.len() as u64;
            progress(ExportProgress {
                object: table.to_owned(),
                done: *done,
                total: *total,
                rows: *count,
            });
            true
        };
        let read = connection
            .read_table(database, table, columns, CHUNK as usize, &mut take)
            .await;
        match (failure, read) {
            (Some(failure), _) => Err(failure),
            (None, Ok(read)) => Ok(read),
            // A query stopped by a cancel fails; that is the cancel.
            (None, Err(_)) if cancelled.load(Ordering::SeqCst) => Err(ExportError::Cancelled),
            (None, Err(error)) => Err(error.into()),
        }
    }
}

/// The condition for the rows after the last of `rows`, sorted by `key`.
/// `None` where comparing is not sure to follow the order: only whole
/// numbers and plain texts are (a `FLOAT` is not shown exactly, and MySQL
/// sorts an `ENUM` by number but compares it as text).
pub(crate) fn after_last(
    dialect: &dyn Dialect,
    rows: &crate::ResultSet,
    key: &[String],
) -> Option<String> {
    let last = rows.rows.last()?;
    let mut parts = Vec::new();
    for name in key {
        let k = rows.columns.iter().position(|c| c.name == *name)?;
        let kind = rows.columns[k].type_name.split('(').next()?.trim();
        let sure = match &last[k] {
            Value::Int(_) | Value::UInt(_) => true,
            // Of SQL Server a `varchar` may be sorted by other rules than it
            // is compared with a text of Unicode.
            Value::Text(_) if dialect.syntax() == SqlSyntax::TSql => {
                ["NVARCHAR", "NCHAR", "UNIQUEIDENTIFIER"].contains(&kind)
            }
            Value::Text(_) => ["VARCHAR", "CHAR", "BPCHAR", "TEXT", "UUID"]
                .iter()
                .any(|t| kind.eq_ignore_ascii_case(t)),
            _ => false,
        };
        if !sure {
            return None;
        }
        parts.push((dialect.quote_identifier(name), dialect.literal(&last[k])));
    }
    // `a >= 1 AND (a > 1 OR (a = 1 AND (b > 2)))`: the first part lets the
    // server start in the index.
    let (first, value) = parts.first()?;
    let start = format!("{first} >= {value} AND ");
    let mut condition = String::new();
    for (k, (column, value)) in parts.iter().enumerate().rev() {
        condition = if k == parts.len() - 1 {
            format!("{column} > {value}")
        } else {
            format!("({column} > {value} OR ({column} = {value} AND {condition}))")
        };
    }
    Some(if parts.len() == 1 {
        condition
    } else {
        start + &condition
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::{
        BoxFuture, Column, ColumnInfo, Error, ForeignKeyInfo, IndexInfo, Page, Product,
        QueryOutcome, ResultSet, ServerInfo, Value,
    };

    /// A database with tables `a` (2500 rows, key `id`) and `b` (no
    /// rows), the view `v` and the procedure `p`.
    struct Fake {
        info: ServerInfo,
        queries: Mutex<Vec<PageQuery>>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                info: ServerInfo {
                    product: Product::MariaDb,
                    version: "11.4".into(),
                    version_string: "11.4".into(),
                    tls: false,
                },
                queries: Mutex::new(Vec::new()),
            }
        }
    }

    struct Plain;

    impl Dialect for Plain {
        fn quote_identifier(&self, name: &str) -> String {
            format!("`{name}`")
        }

        fn literal(&self, value: &Value) -> String {
            value.to_text()
        }

        fn dump_prologue(&self) -> String {
            "PROLOGUE;\n".into()
        }

        fn routine_in_script(&self, create: &str) -> String {
            format!("DELIMITER ;;\n{create} ;;\nDELIMITER ;\n")
        }
    }

    impl Connection for Fake {
        fn server_info(&self) -> &ServerInfo {
            &self.info
        }

        fn list_databases(&mut self) -> BoxFuture<'_, Result<Vec<String>, Error>> {
            Box::pin(async { Ok(vec!["db".into()]) })
        }

        fn list_objects<'a>(
            &'a mut self,
            _: &'a str,
        ) -> BoxFuture<'a, Result<Vec<DbObject>, Error>> {
            let object = |name: &str, kind| DbObject {
                name: name.into(),
                kind,
                ..DbObject::default()
            };
            Box::pin(async move {
                Ok(vec![
                    object("a", ObjectKind::Table),
                    object("b", ObjectKind::Table),
                    object("v", ObjectKind::View),
                    object("p", ObjectKind::Procedure),
                ])
            })
        }

        fn select_page<'a>(
            &'a mut self,
            query: &'a PageQuery,
        ) -> BoxFuture<'a, Result<Page, Error>> {
            self.queries.lock().unwrap().push(query.clone());
            let total = if query.table == "a" { 2500 } else { 0 };
            let after = query.filter.as_deref().map_or(0, |filter| {
                let last: u64 = filter.rsplit(' ').next().unwrap().parse().unwrap();
                last + 1
            });
            let from = (after + query.offset).min(total);
            let to = (from + query.limit).min(total);
            Box::pin(async move {
                Ok(Page {
                    rows: ResultSet {
                        columns: vec![Column {
                            name: "id".into(),
                            type_name: "INT".into(),
                            source: None,
                            read_only: false,
                        }],
                        rows: (from..to).map(|i| vec![Value::UInt(i)]).collect(),
                    },
                    has_more: to < total,
                })
            })
        }

        fn connection_id(&self) -> u64 {
            1
        }

        fn use_database<'a>(&'a mut self, _: &'a str) -> BoxFuture<'a, Result<(), Error>> {
            Box::pin(async { Ok(()) })
        }

        fn execute<'a>(
            &'a mut self,
            _: &'a str,
            _: usize,
        ) -> BoxFuture<'a, Result<Vec<QueryOutcome>, Error>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn database_columns<'a>(
            &'a mut self,
            _: &'a str,
        ) -> BoxFuture<'a, Result<Vec<(String, String)>, Error>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn table_columns<'a>(
            &'a mut self,
            _: &'a str,
            _: &'a str,
        ) -> BoxFuture<'a, Result<Vec<ColumnInfo>, Error>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn table_indexes<'a>(
            &'a mut self,
            _: &'a str,
            table: &'a str,
        ) -> BoxFuture<'a, Result<Vec<IndexInfo>, Error>> {
            let indexes = if table == "a" {
                vec![IndexInfo {
                    name: "PRIMARY".into(),
                    primary: true,
                    unique: true,
                    method: "BTREE".into(),
                    columns: vec!["id".into()],
                }]
            } else {
                Vec::new()
            };
            Box::pin(async move { Ok(indexes) })
        }

        fn table_foreign_keys<'a>(
            &'a mut self,
            _: &'a str,
            _: &'a str,
        ) -> BoxFuture<'a, Result<Vec<ForeignKeyInfo>, Error>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn create_statement<'a>(
            &'a mut self,
            _: &'a str,
            name: &'a str,
            kind: ObjectKind,
        ) -> BoxFuture<'a, Result<String, Error>> {
            let text = format!("CREATE {kind:?} `{name}`");
            Box::pin(async move { Ok(text) })
        }

        fn close(self: Box<Self>) -> BoxFuture<'static, Result<(), Error>> {
            Box::pin(async { Ok(()) })
        }
    }

    fn export(
        job: ExportJob,
        cancel_after: Option<usize>,
    ) -> (
        Result<ExportSummary, ExportError>,
        String,
        Vec<ExportProgress>,
        Fake,
    ) {
        let mut fake = Fake::new();
        let mut out = Vec::new();
        let mut seen = Vec::new();
        let cancelled = AtomicBool::new(false);
        let result = {
            let mut progress = |p: ExportProgress| {
                seen.push(p);
                if cancel_after.is_some_and(|n| seen.len() >= n) {
                    cancelled.store(true, Ordering::SeqCst);
                }
            };
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            runtime.block_on(run(
                &mut fake,
                &Plain,
                &job,
                &mut out,
                &mut progress,
                &cancelled,
            ))
        };
        (result, String::from_utf8(out).unwrap(), seen, fake)
    }

    #[test]
    fn whole_database_with_structure_and_data() {
        let job = ExportJob::Sql {
            database: "db".into(),
            options: DumpOptions {
                rows_per_insert: 1000,
                ..DumpOptions::default()
            },
        };
        let (result, text, progress, fake) = export(job, None);
        assert_eq!(
            result.unwrap(),
            ExportSummary {
                objects: 4,
                rows: 2500,
                cut: 0
            }
        );
        assert!(text.starts_with("-- SondaSQL export of the database `db`"));
        assert!(text.contains("PROLOGUE;\n"));
        assert!(text.contains("DROP TABLE IF EXISTS `a`;\nCREATE Table `a`;\n"));
        assert_eq!(
            text.matches("INSERT INTO `a`").count(),
            3,
            "1000 rows per statement"
        );
        assert!(text.contains("DROP VIEW IF EXISTS `v`;\nCREATE View `v`;"));
        assert!(
            text.contains("DROP PROCEDURE IF EXISTS `p`;\nDELIMITER ;;\nCREATE Procedure `p` ;;")
        );
        // Views come after every table they may read.
        assert!(text.find("CREATE Table `b`").unwrap() < text.find("CREATE View `v`").unwrap());
        // Rows are read a chunk at a time, in the order of the key.
        let queries = fake.queries.lock().unwrap();
        let starts: Vec<Option<&str>> = queries
            .iter()
            .filter(|q| q.table == "a")
            .map(|q| q.filter.as_deref())
            .collect();
        assert_eq!(starts, [None, Some("`id` > 999"), Some("`id` > 1999")]);
        assert!(queries.iter().all(|q| q.offset == 0));
        assert_eq!(queries[0].key, ["id"]);
        assert!(queries.iter().any(|q| q.table == "b" && q.key.is_empty()));
        assert_eq!(progress.last().unwrap().rows, 2500);
    }

    #[test]
    fn collations_named_in_code() {
        let code = "select `a` collate utf8mb4_X_ci, 'collate no_ci' /* collate no_ci */ \
                    from t where collate_a = 1 and b COLLATE `y_ci` = c Collate /**/ 'z_ci' \
                    -- collate = no_ci\n and d collate = w_ci";
        let found = collations_in(code, SqlSyntax::MySql);
        assert_eq!(
            found.iter().map(String::as_str).collect::<Vec<_>>(),
            ["utf8mb4_x_ci", "w_ci", "y_ci", "z_ci"]
        );
        let others = BTreeMap::from([("y_ci".to_owned(), "v_ci".to_owned())]);
        assert_eq!(
            with_collations(
                "a COLLATE `y_ci`, 'y_ci', `y_ci`".into(),
                &others,
                SqlSyntax::MySql
            ),
            "a COLLATE v_ci, 'y_ci', `y_ci`"
        );
    }

    #[test]
    fn collations_change_only_as_names() {
        let new = "utf8mb4_uca1400_ai_ci";
        let collations = BTreeMap::from([(new.to_owned(), "utf8mb4_unicode_520_ci".to_owned())]);
        let create = |collation: &str| {
            format!(
                "CREATE TABLE `{new}` (a TEXT COLLATE {collation} DEFAULT '{new}' /* {new} */) \
                 COLLATE={collation} COMMENT='ą {new}'"
            )
        };
        let syntax = SqlSyntax::default();
        assert_eq!(
            with_collations(create(new), &collations, syntax),
            create("utf8mb4_unicode_520_ci")
        );
        assert_eq!(
            with_collations(create(new), &BTreeMap::new(), syntax),
            create(new)
        );
    }

    #[test]
    fn a_name_never_ends_a_comment() {
        let job = ExportJob::Sql {
            database: "db\nDROP TABLE a;\r\n-- ".into(),
            options: DumpOptions::default(),
        };
        let (result, text, _, _) = export(job, None);
        result.unwrap();
        let header = &text[..text.find("PROLOGUE").unwrap()];
        assert!(
            header.lines().all(|l| l.is_empty() || l.starts_with("--")),
            "{header}"
        );
    }

    #[test]
    fn code_comes_after_what_it_uses() {
        let mut code = Code::default();
        let object = |name: &str, kind| DbObject {
            name: name.into(),
            kind,
            ..DbObject::default()
        };
        for (name, kind, create) in [
            (
                "a",
                ObjectKind::View,
                "CREATE VIEW a AS SELECT * FROM \"B\"",
            ),
            (
                "f(int)",
                ObjectKind::Function,
                "CREATE FUNCTION f(x int)\nAS 'SELECT a'",
            ),
            ("B", ObjectKind::View, "CREATE VIEW \"B\" AS SELECT g()"),
            (
                "g()",
                ObjectKind::Function,
                "CREATE FUNCTION g() RETURNS SETOF a\nAS ''",
            ),
        ] {
            code.add(&object(name, kind), create.into(), SqlSyntax::Postgres);
        }
        let needed = code.needed("CREATE TABLE t (c int DEFAULT f(1))", SqlSyntax::Postgres);
        assert_eq!(needed, [1]);
        // `a`, `B` and `g` use each other in a circle; each comes once.
        assert_eq!(code.rest(), [3, 2, 0]);
        assert!(code.rest().is_empty());
    }

    #[test]
    fn partitions_go_with_their_table() {
        let table = |name: &str| DbObject {
            name: name.into(),
            kind: ObjectKind::Table,
            ..DbObject::default()
        };
        let all = ["a_part", "deep", "other", "whole"].map(table);
        let parts = [
            ("whole".to_owned(), "a_part".to_owned()),
            ("a_part".to_owned(), "deep".to_owned()),
        ];
        let names = |mut chosen: Vec<DbObject>| {
            with_parts(&mut chosen, &all, &parts);
            chosen.into_iter().map(|t| t.name).collect::<Vec<_>>()
        };
        assert_eq!(names(vec![table("whole")]), ["whole", "a_part", "deep"]);
        assert_eq!(names(vec![table("deep")]), ["deep"]);
        assert_eq!(names(all.to_vec()), ["other", "whole", "a_part", "deep"]);
    }

    #[test]
    fn a_chunk_starts_after_the_last_key() {
        let rows = |columns: &[(&str, &str)], last: Vec<Value>| ResultSet {
            columns: columns
                .iter()
                .map(|(name, kind)| Column {
                    name: (*name).into(),
                    type_name: (*kind).into(),
                    source: None,
                    read_only: false,
                })
                .collect(),
            rows: vec![last],
        };
        let key = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        let three = rows(
            &[
                ("n", "INT"),
                ("a", "INT"),
                ("b", "INT UNSIGNED"),
                ("c", "INT"),
            ],
            vec![Value::Int(9), Value::Int(1), Value::UInt(2), Value::Int(3)],
        );
        assert_eq!(
            after_last(&Plain, &three, &key(&["a", "b", "c"])).unwrap(),
            "`a` >= 1 AND (`a` > 1 OR (`a` = 1 AND (`b` > 2 OR (`b` = 2 AND `c` > 3))))"
        );
        assert_eq!(after_last(&Plain, &three, &[]), None);
        assert_eq!(after_last(&Plain, &three, &key(&["gone"])), None);
        let text = |kind| rows(&[("k", kind)], vec![Value::Text("x".into())]);
        assert!(after_last(&Plain, &text("varchar(20)"), &key(&["k"])).is_some());
        for kind in ["ENUM", "TIMESTAMP", ""] {
            assert_eq!(
                after_last(&Plain, &text(kind), &key(&["k"])),
                None,
                "{kind}"
            );
        }
        for value in [Value::Null, Value::Float(0.1)] {
            let row = rows(&[("k", "FLOAT")], vec![value]);
            assert_eq!(after_last(&Plain, &row, &key(&["k"])), None);
        }
    }

    #[test]
    fn structure_only_and_chosen_tables() {
        let job = ExportJob::Sql {
            database: "db".into(),
            options: DumpOptions {
                content: DumpContent::Structure,
                objects: vec!["b".into()],
                routines: false,
                drop_objects: false,
                create_database: true,
                privileges: true,
                collations: BTreeMap::new(),
                rows_per_insert: 100,
                target: None,
            },
        };
        let (result, text, _, fake) = export(job, None);
        assert_eq!(result.unwrap().objects, 1);
        assert!(text.contains("CREATE DATABASE IF NOT EXISTS `db`;\nUSE `db`;"));
        assert!(text.contains("CREATE Table `b`;"));
        assert!(!text.contains("`a`"));
        assert!(!text.contains("DROP"));
        assert!(!text.contains("INSERT"));
        assert!(!text.contains("Procedure"));
        assert!(fake.queries.lock().unwrap().is_empty(), "no rows read");
    }

    #[test]
    fn data_only_has_no_create_statements() {
        let job = ExportJob::Sql {
            database: "db".into(),
            options: DumpOptions {
                content: DumpContent::Data,
                ..DumpOptions::default()
            },
        };
        let (result, text, _, _) = export(job, None);
        assert_eq!(
            result.unwrap(),
            ExportSummary {
                objects: 2,
                rows: 2500,
                cut: 0
            }
        );
        assert!(!text.contains("CREATE"));
        assert!(!text.contains("DROP"));
        assert!(text.contains("INSERT INTO `a`"));
    }

    #[test]
    fn a_whole_table_as_csv() {
        let job = ExportJob::Csv {
            database: "db".into(),
            table: "a".into(),
            options: CsvOptions {
                bom: true,
                guard_formulas: true,
                ..CsvOptions::default()
            },
        };
        let (result, text, _, _) = export(job, None);
        assert_eq!(result.unwrap().rows, 2500);
        assert_eq!(text.matches('\u{feff}').count(), 1, "one byte order mark");
        assert_eq!(text.matches("id\r\n").count(), 1, "one header");
        assert_eq!(text.lines().count(), 2501);
    }

    #[test]
    fn cancelling_stops_the_export() {
        let job = ExportJob::Sql {
            database: "db".into(),
            options: DumpOptions::default(),
        };
        let (result, _, _, fake) = export(job, Some(2));
        assert_eq!(result.unwrap_err(), ExportError::Cancelled);
        assert!(fake.queries.lock().unwrap().len() < 3);
    }

    #[test]
    fn jobs_as_json() {
        let job: ExportJob = serde_json::from_str(
            r#"{"kind":"sql","database":"db","options":{"content":"structure","objects":["a"]}}"#,
        )
        .unwrap();
        let ExportJob::Sql { options, .. } = job else {
            panic!("an SQL job");
        };
        assert_eq!(options.content, DumpContent::Structure);
        assert!(options.routines, "defaults for the rest");
    }
}
