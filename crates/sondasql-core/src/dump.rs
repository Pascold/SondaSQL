//! Exports of whole tables and databases. Rows are read a chunk at a time
//! and written at once, so a large database never sits in memory; the
//! export reports its progress and stops when it is cancelled.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::edit::{primary_key, Dialect};
use crate::export::{self, CsvOptions};
use crate::{Connection, DbObject, DumpExtras, ObjectKind, PageQuery, TableStructure, Value};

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
    fn structure(self) -> bool {
        self != DumpContent::Data
    }

    fn data(self) -> bool {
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
    pub rows_per_insert: usize,
}

impl Default for DumpOptions {
    fn default() -> Self {
        Self {
            content: DumpContent::StructureAndData,
            objects: Vec::new(),
            routines: true,
            drop_objects: true,
            create_database: false,
            rows_per_insert: 100,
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
    let (ExportJob::Sql { database, .. } | ExportJob::Csv { database, .. }) = job;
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
    };
    if snapshot.is_ok() {
        if let Err(error) = export.connection.end_snapshot(database).await {
            tracing::debug!("ending the snapshot of an export failed: {error}");
        }
    }
    result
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
        })
    }

    async fn sql(
        &mut self,
        database: &str,
        options: &DumpOptions,
    ) -> Result<ExportSummary, ExportError> {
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
        let tables = of_kind(ObjectKind::Table);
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
        let table_names: Vec<String> = tables.iter().map(|t| t.name.clone()).collect();
        let extras = if options.content.structure() {
            self.connection.dump_extras(database, &table_names).await?
        } else {
            DumpExtras::default()
        };
        let routines: Vec<DbObject> = if options.routines && options.content.structure() {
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
        self.total = types.len() + sequences.len() + tables.len() + views.len() + routines.len();

        let q = |name: &str| self.dialect.quote_identifier(name);
        let content = match options.content {
            DumpContent::StructureAndData => "structure and data",
            DumpContent::Structure => "structure",
            DumpContent::Data => "data",
        };
        let header = format!(
            "-- SondaSQL export of the database {}\n-- Server: {}\n-- Content: {content}\n\n{}",
            q(database),
            self.connection.server_info(),
            self.dialect.dump_prologue()
        );
        self.out.write_all(header.as_bytes())?;
        if options.create_database {
            if let Some(statements) = self.dialect.create_and_use(database) {
                write!(self.out, "\n{statements}")?;
            }
        }

        if !extras.before.is_empty() {
            writeln!(self.out, "\n-- Requirements")?;
            for statement in &extras.before {
                writeln!(self.out, "{statement};")?;
            }
        }
        if options.drop_objects && (!types.is_empty() || !sequences.is_empty()) {
            // Tables go first, as they may use the types and sequences, and
            // types in the reverse order, as later ones may use earlier ones.
            writeln!(self.out)?;
            for table in &tables {
                let drop = self.dialect.drop_if_exists(ObjectKind::Table, &table.name);
                writeln!(self.out, "{drop};")?;
            }
            for object in sequences.iter().chain(types.iter().rev()) {
                let drop = self.dialect.drop_if_exists(object.kind, &object.name);
                writeln!(self.out, "{drop};")?;
            }
        }
        for object in types.iter().chain(&sequences) {
            self.report(&object.name)?;
            let create = self
                .connection
                .create_statement(database, &object.name, object.kind)
                .await?;
            let word = if object.kind == ObjectKind::Type {
                "Type"
            } else {
                "Sequence"
            };
            write!(self.out, "\n-- {word} {}\n", q(&object.name))?;
            writeln!(self.out, "{create};")?;
            self.done += 1;
        }

        let mut deferred: Vec<String> = Vec::new();
        for table in &tables {
            self.report(&table.name)?;
            write!(self.out, "\n-- Table {}\n", q(&table.name))?;
            if options.content.structure() {
                let create = self
                    .connection
                    .create_statement(database, &table.name, ObjectKind::Table)
                    .await?;
                if options.drop_objects {
                    let drop = self.dialect.drop_if_exists(ObjectKind::Table, &table.name);
                    writeln!(self.out, "{drop};")?;
                }
                let (now, later) = self.dialect.defer_in_dump(&create);
                writeln!(self.out, "{now};")?;
                deferred.extend(later);
                for statement in extras.after_table.get(&table.name).into_iter().flatten() {
                    writeln!(self.out, "{statement};")?;
                }
            }
            if options.content.data() {
                self.rows_of(database, &table.name, |out, dialect, rows| {
                    let text =
                        export::inserts(dialect, None, &table.name, rows, options.rows_per_insert);
                    out.write_all(text.as_bytes())
                })
                .await?;
            }
            self.done += 1;
        }
        for view in &views {
            self.report(&view.name)?;
            let create = self
                .connection
                .create_statement(database, &view.name, ObjectKind::View)
                .await?;
            write!(self.out, "\n-- View {}\n", q(&view.name))?;
            if options.drop_objects {
                let drop = self.dialect.drop_if_exists(ObjectKind::View, &view.name);
                writeln!(self.out, "{drop};")?;
            }
            writeln!(self.out, "{create};")?;
            self.done += 1;
        }
        for routine in &routines {
            self.report(&routine.name)?;
            let create = self
                .connection
                .create_statement(database, &routine.name, routine.kind)
                .await?;
            let word = match routine.kind {
                ObjectKind::Procedure => "PROCEDURE",
                ObjectKind::Trigger => "TRIGGER",
                ObjectKind::Event => "EVENT",
                _ => "FUNCTION",
            };
            write!(
                self.out,
                "\n-- {} {}\n",
                word.to_lowercase(),
                self.dialect.routine_label(&routine.name)
            )?;
            if options.drop_objects {
                let drop = self.dialect.drop_if_exists(routine.kind, &routine.name);
                writeln!(self.out, "{drop};")?;
            }
            self.out
                .write_all(self.dialect.routine_in_script(&create).as_bytes())?;
            self.done += 1;
        }
        if !deferred.is_empty() {
            writeln!(self.out, "\n-- Keys and counters")?;
            for statement in &deferred {
                writeln!(self.out, "{statement};")?;
            }
        }
        write!(self.out, "\n{}", self.dialect.dump_epilogue())?;
        self.summary()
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
        self.rows_of(database, table, |out, _, rows| {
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
        if key.is_empty() && self.read_at_once(database, table, &mut write).await? {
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
                && self.read_at_once(database, table, &mut write).await?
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
            .read_table(database, table, CHUNK as usize, &mut take)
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
fn after_last(dialect: &dyn Dialect, rows: &crate::ResultSet, key: &[String]) -> Option<String> {
    let last = rows.rows.last()?;
    let mut parts = Vec::new();
    for name in key {
        let k = rows.columns.iter().position(|c| c.name == *name)?;
        let kind = rows.columns[k].type_name.split('(').next()?.trim();
        let sure = match &last[k] {
            Value::Int(_) | Value::UInt(_) => true,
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
                rows: 2500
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
    fn a_chunk_starts_after_the_last_key() {
        let rows = |columns: &[(&str, &str)], last: Vec<Value>| ResultSet {
            columns: columns
                .iter()
                .map(|(name, kind)| Column {
                    name: (*name).into(),
                    type_name: (*kind).into(),
                    source: None,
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
                rows_per_insert: 100,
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
                rows: 2500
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
