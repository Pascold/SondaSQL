//! Copies tables from one connection to another without a file between: an
//! export of the source runs as an import of the target at the same time.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use serde::{Deserialize, Serialize};

use crate::dump::{self, DumpContent, DumpOptions, ExportError, ExportJob, ExportProgress};
use crate::edit::Dialect;
use crate::import::{self, ImportError, ImportIssue, ImportOptions};
use crate::sql::SqlSyntax;
use crate::{Connection, Error, ObjectKind, QueryOutcome, Value};

/// Pieces of the script that wait for the target. The source stops reading
/// at more, so a slow target needs no memory.
const WAITING: usize = 4;
const PIECE: usize = 256 * 1024;

/// What is copied, and how.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyJob {
    pub database: String,
    /// The database of the target connection.
    pub to_database: String,
    pub content: DumpContent,
    /// Tables and views; empty means all of them.
    pub objects: Vec<String>,
    /// Procedures, functions, triggers and events too.
    pub routines: bool,
    /// Drops what the target has under the same names. Without it, a copy
    /// with the structure does not start if there is anything.
    pub replace: bool,
    /// Collations that the target does not have, and what is used instead.
    /// A copy that needs others does not start; it says which ones (see
    /// [`CopyError::Collations`]).
    #[serde(default)]
    pub collations: BTreeMap<String, String>,
}

/// A collation that the target does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollationChange {
    pub from: String,
    /// The most similar one that the target has.
    pub to: String,
    /// The tables, views and routines that use it.
    pub objects: Vec<String>,
}

/// What a finished copy did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopySummary {
    pub objects: usize,
    pub rows: u64,
    /// Foreign keys the target refused, such as one to a table it does not
    /// have. Everything else is there.
    pub issues: Vec<ImportIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyError {
    Cancelled,
    /// Nothing was written: the target does not have these collations, and
    /// the job does not say to use others.
    Collations(Vec<CollationChange>),
    /// The copy stopped here; the tables before it stay.
    Failed(ImportIssue),
}

impl CopyError {
    pub(crate) fn because(message: impl Into<String>) -> Self {
        Self::Failed(ImportIssue {
            line: None,
            statement: None,
            message: message.into(),
        })
    }
}

impl From<crate::Error> for CopyError {
    fn from(error: crate::Error) -> Self {
        Self::because(error.to_string())
    }
}

enum Piece {
    Bytes(Vec<u8>),
    /// The script is complete. Without it the source broke off, and what
    /// the target has of the last statement must not run.
    End,
}

struct PipeWriter(mpsc::SyncSender<Piece>);

impl Write for PipeWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .send(Piece::Bytes(bytes.to_vec()))
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct PipeReader {
    pieces: mpsc::Receiver<Piece>,
    piece: Vec<u8>,
    at: usize,
    ended: bool,
    /// Set when the source broke off.
    broken: Arc<AtomicBool>,
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.piece.len() && !self.ended {
            match self.pieces.recv() {
                Ok(Piece::Bytes(bytes)) => (self.piece, self.at) = (bytes, 0),
                Ok(Piece::End) => self.ended = true,
                Err(_) => {
                    self.broken.store(true, Ordering::SeqCst);
                    return Err(std::io::ErrorKind::BrokenPipe.into());
                }
            }
        }
        let count = out.len().min(self.piece.len() - self.at);
        out[..count].copy_from_slice(&self.piece[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

/// True if both paths are one file.
pub(crate) fn same_file(a: &str, b: &str) -> bool {
    let real = |path: &str| {
        let path = Path::new(path.trim());
        path.canonicalize().unwrap_or_else(|_| path.to_owned())
    };
    real(a) == real(b)
}

/// True if both connections reach the same server (in PostgreSQL the same
/// database), whatever address they use: a lock one takes is seen by the
/// other.
async fn same_place(
    source: &mut dyn Connection,
    target: &mut dyn Connection,
    dialect: &dyn Dialect,
) -> Result<bool, CopyError> {
    use std::hash::{BuildHasher, Hasher};
    let key = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
        >> 1;
    let Some((take, ask)) = dialect.lock_probe(key) else {
        return Ok(false);
    };
    source.execute(&take, 1).await?;
    let answer = target.execute(&ask, 1).await?;
    match answer.first() {
        Some(QueryOutcome::Rows { rows, .. }) => match rows.rows.first().and_then(|r| r.first()) {
            Some(Value::Int(n)) => Ok(*n != 0),
            Some(Value::UInt(n)) => Ok(*n != 0),
            other => Err(CopyError::because(format!("{ask}: {other:?}"))),
        },
        other => Err(CopyError::because(format!("{ask}: {other:?}"))),
    }
}

/// The first of `names`, and how many there are.
fn listed(names: &[String]) -> String {
    const SHOWN: usize = 8;
    match names.get(..SHOWN) {
        Some(first) if names.len() > SHOWN => format!("{}… ({})", first.join(", "), names.len()),
        _ => names.join(", "),
    }
}

/// True if the target has `collation`.
async fn has_collation(
    target: &mut dyn Connection,
    dialect: &dyn Dialect,
    collation: &str,
) -> Result<bool, CopyError> {
    let probe = dialect.collation_probe(collation);
    match target.execute(&probe, 1).await {
        Ok(_) => Ok(true),
        Err(Error::Server { .. }) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// The first two columns of the rows about what `job` copies: a name, and 1
/// in the third column for what is copied with the routines.
fn copied_rows(answer: &[QueryOutcome], job: &CopyJob, names: &[String]) -> Vec<(String, String)> {
    let Some(QueryOutcome::Rows { rows, .. }) = answer.first() else {
        return Vec::new();
    };
    rows.rows
        .iter()
        .filter_map(|row| match row.as_slice() {
            [name, value, routine, ..] => {
                let name = name.to_text();
                let copied = if routine.to_text() == "1" {
                    job.routines
                } else {
                    names.contains(&name)
                };
                copied.then(|| (name, value.to_text()))
            }
            _ => None,
        })
        .collect()
}

/// Refuses tables with a collation that the target does not have, as an
/// older server may, unless `job` says what to use instead: their
/// `CREATE TABLE` would fail after the old table was dropped.
async fn known_collations(
    source: &mut dyn Connection,
    target: &mut dyn Connection,
    dialect: &dyn Dialect,
    job: &CopyJob,
    names: &[String],
) -> Result<(), CopyError> {
    let Some(query) = dialect.collations_used(&job.database) else {
        return Ok(());
    };
    let mut used: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut add = |collation: String, name: &str| {
        let users = used.entry(collation).or_default();
        if !users.iter().any(|user| user == name) {
            users.push(name.to_owned());
        }
    };
    let answer = source.execute(&query, usize::MAX).await?;
    for (name, collation) in copied_rows(&answer, job, names) {
        add(collation, &name);
    }
    for query in dialect.code_with_collations(&job.database) {
        let answer = match source.execute(&query, usize::MAX).await {
            Ok(answer) => answer,
            // Such as an older server without check constraints.
            Err(Error::Server { message, .. }) => {
                tracing::debug!("looking for collations failed: {message}");
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        for (name, code) in copied_rows(&answer, job, names) {
            for collation in dump::collations_in(&code, dialect.syntax()) {
                add(collation, &name);
            }
        }
    }
    let mut changes = Vec::new();
    for (from, mut objects) in used {
        objects.sort_unstable();
        if has_collation(target, dialect, &from).await? {
            continue;
        }
        let mut similar = None;
        for other in dialect.similar_collations(&from) {
            if has_collation(target, dialect, &other).await? {
                similar = Some(other);
                break;
            }
        }
        let Some(to) = similar else {
            return Err(CopyError::because(unknown_collation(&from, &objects)));
        };
        changes.push(CollationChange { from, to, objects });
    }
    // What was agreed to is what the copy does.
    let agreed = |change: &CollationChange| job.collations.get(&change.from) == Some(&change.to);
    if changes.iter().all(agreed) {
        Ok(())
    } else {
        Err(CopyError::Collations(changes))
    }
}

pub(crate) fn unknown_collation(collation: &str, objects: &[String]) -> String {
    format!(
        "the target does not know the collation {collation} of {}",
        listed(objects)
    )
}

/// Looks before anything is written: a copy never goes onto itself, and
/// replaces only what it was told to.
async fn check(
    source: &mut dyn Connection,
    target: &mut dyn Connection,
    dialect: &dyn Dialect,
    job: &CopyJob,
) -> Result<(), CopyError> {
    let exact = dialect.syntax() == SqlSyntax::Postgres;
    let same = |a: &str, b: &str| {
        if exact {
            a == b
        } else {
            a.eq_ignore_ascii_case(b)
        }
    };
    source.use_database(&job.database).await?;
    target.use_database(&job.to_database).await?;
    let place = |database: &str| dialect.qualify(database, "t");
    if same_place(source, target, dialect).await?
        && same(&place(&job.database), &place(&job.to_database))
    {
        return Err(CopyError::because(
            "the tables would be copied onto themselves",
        ));
    }
    let structure = job.content.structure();
    let wanted =
        |kind: ObjectKind| kind == ObjectKind::Table || (structure && kind == ObjectKind::View);
    let mut names: Vec<String> = source
        .list_objects(&job.database)
        .await?
        .into_iter()
        .filter(|o| wanted(o.kind))
        .map(|o| o.name)
        .collect();
    if !job.objects.is_empty() {
        names.retain(|n| job.objects.contains(n));
    }
    if names.is_empty() {
        return Err(CopyError::because("there is nothing to copy"));
    }
    if structure {
        known_collations(source, target, dialect, job, &names).await?;
    }
    let there = target.list_objects(&job.to_database).await?;
    let has = |name: &String| {
        there
            .iter()
            .any(|o| matches!(o.kind, ObjectKind::Table | ObjectKind::View) && same(&o.name, name))
    };
    let (found, missing): (Vec<String>, Vec<String>) = names.into_iter().partition(has);
    if structure && !job.replace && !found.is_empty() {
        return Err(CopyError::because(format!(
            "the target already has {}",
            listed(&found)
        )));
    }
    if !structure && !missing.is_empty() {
        return Err(CopyError::because(format!(
            "the target does not have {}",
            listed(&missing)
        )));
    }
    Ok(())
}

/// Copies the tables of `job`. Must run in a Tokio runtime: each side gets
/// a thread, as they wait for each other.
pub async fn run(
    mut source: Box<dyn Connection>,
    mut target: Box<dyn Connection>,
    dialect: &'static dyn Dialect,
    job: CopyJob,
    mut progress: impl FnMut(ExportProgress) + Send + 'static,
    cancelled: Arc<AtomicBool>,
) -> Result<CopySummary, CopyError> {
    if let Err(error) = check(source.as_mut(), target.as_mut(), dialect, &job).await {
        return Err(if cancelled.load(Ordering::SeqCst) {
            CopyError::Cancelled
        } else {
            error
        });
    }
    let export = ExportJob::Sql {
        database: job.database,
        options: DumpOptions {
            content: job.content,
            objects: job.objects,
            routines: job.routines,
            drop_objects: job.replace,
            create_database: false,
            // Roles of another server are other people.
            privileges: false,
            collations: job.collations,
            rows_per_insert: DumpOptions::default().rows_per_insert,
            target: dialect.dump_names_schema().then(|| job.to_database.clone()),
        },
    };
    let options = ImportOptions {
        database: Some(job.to_database),
        stop_on_error: true,
        keys_may_fail: true,
        syntax: dialect.syntax(),
    };
    let (sender, pieces) = mpsc::sync_channel(WAITING);
    let broken = Arc::new(AtomicBool::new(false));
    let reader = PipeReader {
        pieces,
        piece: Vec::new(),
        at: 0,
        ended: false,
        broken: broken.clone(),
    };
    let runtime = tokio::runtime::Handle::current();
    let writes = {
        let (runtime, cancelled) = (runtime.clone(), cancelled.clone());
        tokio::task::spawn_blocking(move || {
            runtime.block_on(async move {
                let mut out = std::io::BufWriter::with_capacity(PIECE, PipeWriter(sender.clone()));
                let result = dump::run(
                    source.as_mut(),
                    dialect,
                    &export,
                    &mut out,
                    &mut progress,
                    &cancelled,
                )
                .await;
                // Nothing of a failed export is left to be sent.
                let (_, _) = out.into_parts();
                if result.is_ok() {
                    let _ = sender.send(Piece::End);
                }
                drop(sender);
                if let Err(error) = source.close().await {
                    tracing::debug!("closing the source of a copy failed: {error}");
                }
                result
            })
        })
    };
    let reads = tokio::task::spawn_blocking(move || {
        runtime.block_on(async move {
            let result = import::run(
                target.as_mut(),
                import::Source::new(reader, 0),
                &options,
                &mut |_| {},
                &cancelled,
            )
            .await;
            if let Err(error) = target.close().await {
                tracing::debug!("closing the target of a copy failed: {error}");
            }
            result
        })
    });
    let stopped = |e: tokio::task::JoinError| CopyError::because(e.to_string());
    let (written, read) = tokio::join!(writes, reads);
    match (written.map_err(stopped)?, read.map_err(stopped)?) {
        (Err(ExportError::Cancelled), _) | (_, Err(ImportError::Cancelled)) => {
            Err(CopyError::Cancelled)
        }
        (Ok(done), Ok(ran)) => Ok(CopySummary {
            objects: done.objects,
            rows: done.rows,
            issues: ran.issues.into_iter().map(without_line).collect(),
        }),
        // The side that failed first says why; the other only lost it.
        (_, Err(ImportError::Failed(issue))) if !broken.load(Ordering::SeqCst) => {
            Err(CopyError::Failed(without_line(issue)))
        }
        (Err(error), _) => Err(CopyError::because(error.to_string())),
        (Ok(_), Err(ImportError::Failed(issue))) => Err(CopyError::Failed(without_line(issue))),
    }
}

/// The lines are of a script nobody sees.
fn without_line(issue: ImportIssue) -> ImportIssue {
    ImportIssue {
        line: None,
        ..issue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_that_breaks_off_is_an_error() {
        let reader = |end: bool| {
            let (sender, pieces) = mpsc::sync_channel(WAITING);
            let mut out = PipeWriter(sender.clone());
            out.write_all(b"SELECT 1; SEL").unwrap();
            out.write_all(b"ECT 2").unwrap();
            if end {
                sender.send(Piece::End).unwrap();
            }
            PipeReader {
                pieces,
                piece: Vec::new(),
                at: 0,
                ended: false,
                broken: Arc::default(),
            }
        };
        let mut text = String::new();
        reader(true).read_to_string(&mut text).unwrap();
        assert_eq!(text, "SELECT 1; SELECT 2");
        let mut broken = reader(false);
        assert!(broken.read_to_string(&mut String::new()).is_err());
        assert!(broken.broken.load(Ordering::SeqCst));
    }

    #[test]
    fn one_file_by_two_paths() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.db");
        std::fs::write(&file, "").unwrap();
        let around = folder.path().join(".").join("a.db");
        assert!(same_file(file.to_str().unwrap(), around.to_str().unwrap()));
        assert!(!same_file(file.to_str().unwrap(), "b.db"));
    }
}
