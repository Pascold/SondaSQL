//! Import of an SQL script, such as a dump: the file is read in chunks and
//! its statements run one after another over a connection of its own, so
//! files larger than the memory work too.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::sql::split::{Splitter, Statement};
use crate::{Connection, Error};

/// Bytes read from the file at once.
const CHUNK: usize = 1024 * 1024;
/// Most failed statements listed after an import that goes on after
/// errors; the rest are only counted.
pub const MAX_ISSUES: usize = 100;
/// Longest part of a statement shown with its error.
const STATEMENT_PREVIEW: usize = 300;
const PROGRESS_EVERY: Duration = Duration::from_millis(200);
/// A transaction of an import ends after this many statements, bytes or
/// this time, whichever comes first.
const GROUP_STATEMENTS: usize = 500;
const GROUP_BYTES: usize = 16 * 1024 * 1024;
const GROUP_TIME: Duration = Duration::from_secs(1);

/// What an import does besides running the statements.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOptions {
    /// The database the statements run in, unless they choose one with
    /// `USE`; `None` for the session's default.
    #[serde(default)]
    pub database: Option<String>,
    /// The first failed statement ends the import; otherwise it is listed
    /// and the import goes on.
    pub stop_on_error: bool,
    /// A foreign key the server refuses is listed and does not end the
    /// import, whatever `stop_on_error` says.
    #[serde(skip)]
    pub keys_may_fail: bool,
    /// How the script is split; set from the database type.
    #[serde(default)]
    pub syntax: crate::sql::SqlSyntax,
}

/// How far an import is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportProgress {
    /// Bytes of the file read, of `total`.
    pub bytes: u64,
    pub total: u64,
    /// Statements run, failed ones included.
    pub statements: u64,
    pub errors: u64,
    /// Rows a CSV import added; 0 for SQL scripts.
    #[serde(default)]
    pub rows: u64,
}

/// A statement that failed, or why the file could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportIssue {
    /// Line in the file, counted from 1.
    pub line: Option<usize>,
    /// The start of the statement.
    pub statement: Option<String>,
    pub message: String,
}

impl ImportIssue {
    fn failed(message: impl Into<String>) -> Self {
        Self {
            line: None,
            statement: None,
            message: message.into(),
        }
    }
}

/// What a finished import did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    pub statements: u64,
    /// All failed statements; `issues` lists the first [`MAX_ISSUES`].
    pub errors: u64,
    pub issues: Vec<ImportIssue>,
    /// Rows a CSV import added; 0 for SQL scripts.
    #[serde(default)]
    pub rows: u64,
    /// Rows of a CSV file with too few or too many fields.
    #[serde(default)]
    pub uneven: crate::csv_import::UnevenRows,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    Cancelled,
    /// The import stopped here; statements before it stay done.
    Failed(ImportIssue),
}

impl From<std::io::Error> for ImportError {
    fn from(error: std::io::Error) -> Self {
        ImportError::Failed(ImportIssue::failed(error.to_string()))
    }
}

/// The start of a statement, on one line.
pub(crate) fn preview(text: &str) -> String {
    let shown: String = text
        .chars()
        .map(|c| if raw_byte(c).is_some() { '\u{fffd}' } else { c })
        .collect();
    let flat: String = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(STATEMENT_PREVIEW) {
        Some((at, _)) => format!("{}…", &flat[..at]),
        None => flat,
    }
}

/// Bytes that are not UTF-8 (binary data written as it is, as `mysqldump`
/// does without `--hex-blob`) travel through the splitter as characters
/// of the last private use plane, one per byte, and go to the server as
/// the bytes they were. Delimiters, quotes and line ends are ASCII, so the
/// splitter is not misled.
const RAW_BASE: u32 = 0x10_FF00;

fn raw_char(byte: u8) -> char {
    char::from_u32(RAW_BASE + u32::from(byte)).expect("a valid character")
}

fn raw_byte(c: char) -> Option<u8> {
    u32::from(c)
        .checked_sub(RAW_BASE)
        .and_then(|b| u8::try_from(b).ok())
}

/// The bytes of a statement, if it holds bytes that are not UTF-8.
fn raw_bytes(text: &str) -> Option<Vec<u8>> {
    if !text.chars().any(|c| raw_byte(c).is_some()) {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len());
    for c in text.chars() {
        match raw_byte(c) {
            Some(byte) => bytes.push(byte),
            None => bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    Some(bytes)
}

/// Text of the bytes read so far; incomplete characters at the end wait
/// for the next chunk.
#[derive(Default)]
struct Decoder {
    pending: Vec<u8>,
    started: bool,
}

impl Decoder {
    fn decode(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut text = String::with_capacity(self.pending.len());
        let mut rest: &[u8] = &self.pending;
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    text.push_str(valid);
                    rest = &[];
                    break;
                }
                Err(error) => {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    text.push_str(std::str::from_utf8(valid).expect("checked"));
                    match error.error_len() {
                        // A character cut by the chunk end waits.
                        None => {
                            rest = after;
                            break;
                        }
                        Some(len) => {
                            text.extend(after[..len].iter().map(|b| raw_char(*b)));
                            rest = &after[len..];
                        }
                    }
                }
            }
        }
        self.pending = rest.to_vec();
        if !std::mem::replace(&mut self.started, true) {
            if let Some(stripped) = text.strip_prefix('\u{feff}') {
                return stripped.to_owned();
            }
        }
        text
    }

    /// Bytes left at the end of the file are not a character.
    fn finish(&mut self) -> String {
        std::mem::take(&mut self.pending)
            .into_iter()
            .map(raw_char)
            .collect()
    }
}

/// Counts the bytes read from the file, also under a decompressor.
struct Counted<R> {
    inner: R,
    read: Arc<AtomicU64>,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// Longer statements no server takes. A file that claims to have one, such
/// as a small one that decompresses to nothing but zeros, must not fill the
/// memory.
pub(crate) const MAX_STATEMENT: usize = 1024 * 1024 * 1024;

/// The error for a statement or row that is too long.
pub(crate) const TOO_LONG: &str = "the file has a statement or row of more than 1 GB";

pub(crate) fn too_long() -> ImportError {
    ImportError::Failed(ImportIssue::failed(TOO_LONG))
}

/// The script to import: a file, compressed with gzip or not, or any
/// reader.
pub struct Source {
    pub(crate) reader: Box<dyn Read + Send>,
    /// Bytes of the file, for the progress.
    pub(crate) total: u64,
    pub(crate) read: Arc<AtomicU64>,
}

impl Source {
    /// Reads `input`, `total` bytes long, as it is.
    pub fn new(input: impl Read + Send + 'static, total: u64) -> Self {
        let read = Arc::new(AtomicU64::new(0));
        Self {
            reader: Box::new(Counted {
                inner: input,
                read: read.clone(),
            }),
            total,
            read,
        }
    }

    /// Opens a file; a gzip file (`dump.sql.gz`) is decompressed while it
    /// is read, whatever its name.
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let file = std::fs::File::open(path)?;
        let total = file.metadata()?.len();
        let read = Arc::new(AtomicU64::new(0));
        let mut buffered = BufReader::new(Counted {
            inner: file,
            read: read.clone(),
        });
        let gzip = buffered.fill_buf()?.starts_with(&[0x1F, 0x8B]);
        let reader: Box<dyn Read + Send> = if gzip {
            Box::new(flate2::bufread::MultiGzDecoder::new(buffered))
        } else {
            Box::new(buffered)
        };
        Ok(Self {
            reader,
            total,
            read,
        })
    }
}

/// Runs the statements of `source` over `connection`. `progress` hears
/// about it now and then; `cancelled` stops it before the next statement
/// (the running one is stopped by the caller).
pub async fn run(
    connection: &mut dyn Connection,
    mut source: Source,
    options: &ImportOptions,
    progress: &mut (dyn FnMut(ImportProgress) + Send),
    cancelled: &AtomicBool,
) -> Result<ImportSummary, ImportError> {
    if let Some(database) = &options.database {
        connection
            .use_database(database)
            .await
            .map_err(|e| ImportError::Failed(ImportIssue::failed(e.to_string())))?;
    }
    // Without it the import is only slower.
    let grouped = connection.begin_import().await.unwrap_or(false);
    let mut import = Import {
        connection,
        options,
        cancelled,
        grouped,
        group: None,
        state: ImportProgress {
            total: source.total,
            ..ImportProgress::default()
        },
        summary: ImportSummary::default(),
    };
    let mut splitter = Splitter::new(options.syntax);
    let mut decoder = Decoder::default();
    let mut buffer = vec![0; CHUNK];
    let mut last_progress = Instant::now();
    progress(import.state.clone());
    loop {
        if cancelled.load(Ordering::SeqCst) {
            import.commit().await?;
            return Err(ImportError::Cancelled);
        }
        let read = source.reader.read(&mut buffer)?;
        if splitter.pending() > MAX_STATEMENT {
            import.commit().await?;
            return Err(too_long());
        }
        let statements = if read == 0 {
            let mut statements = splitter.push(&decoder.finish());
            statements.extend(splitter.finish());
            statements
        } else {
            splitter.push(&decoder.decode(&buffer[..read]))
        };
        import.state.bytes = source.read.load(Ordering::Relaxed).min(import.state.total);
        for statement in statements {
            if let Err(error) = import.execute(statement).await {
                // What ran before stays done.
                import.commit().await?;
                return Err(error);
            }
            if last_progress.elapsed() >= PROGRESS_EVERY {
                last_progress = Instant::now();
                progress(import.state.clone());
            }
        }
        if read == 0 {
            break;
        }
    }
    import.commit().await?;
    let Import {
        state, mut summary, ..
    } = import;
    progress(state.clone());
    summary.statements = state.statements;
    summary.errors = state.errors;
    Ok(summary)
}

/// Statements that ran in the open transaction of an import. They are kept
/// until it commits: if the server rolls it back, they run again one by one.
struct Group {
    /// Each with whether it failed, and was reported.
    statements: Vec<(Statement, bool)>,
    bytes: usize,
    started: Instant,
}

struct Import<'a> {
    connection: &'a mut dyn Connection,
    options: &'a ImportOptions,
    cancelled: &'a AtomicBool,
    /// Statements that change rows run in transactions of many.
    grouped: bool,
    group: Option<Group>,
    state: ImportProgress,
    summary: ImportSummary,
}

impl Import<'_> {
    /// Runs the next statement of the file, in the transaction of those
    /// before it where that changes nothing: only statements that change
    /// rows, and not in a transaction of the script itself.
    async fn execute(&mut self, statement: Statement) -> Result<(), ImportError> {
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(ImportError::Cancelled);
        }
        let changes_rows = matches!(
            crate::sql::run::first_word(&statement.text).as_str(),
            "INSERT" | "REPLACE" | "UPDATE" | "DELETE"
        );
        if !changes_rows {
            self.commit().await?;
        }
        self.state.statements += 1;
        if self.group.is_none()
            && self.grouped
            && changes_rows
            && self.connection.autocommit()
            && self.connection.transaction().is_none()
            && self.connection.execute("BEGIN", 0).await.is_ok()
        {
            self.group = Some(Group {
                statements: Vec::new(),
                bytes: 0,
                started: Instant::now(),
            });
        }
        let result = self.send(&statement).await;
        if self.group.is_none() {
            return match result {
                Ok(()) => Ok(()),
                Err(error) => self.failed(&statement, &error),
            };
        }
        // The transaction went with the error, such as a deadlock, and what
        // ran in it too: it runs again, now with a commit for each.
        let lost = match &result {
            Ok(()) => false,
            Err(Error::Connect { .. }) => true,
            Err(_) => self.connection.transaction().is_none(),
        };
        if result.is_err() && self.cancelled.load(Ordering::SeqCst) {
            // SQLite undoes the whole transaction with a cancelled write;
            // what ran before it stays done.
            if lost {
                self.run_again().await?;
            }
            return Err(ImportError::Cancelled);
        }
        let reported = match result {
            Err(error) if !lost => {
                // Added below even if the import stops here.
                Some(self.failed(&statement, &error))
            }
            _ => None,
        };
        let group = self.group.as_mut().expect("checked above");
        group.bytes += statement.text.len();
        group.statements.push((statement, reported.is_some()));
        if lost {
            return self.run_again().await;
        }
        let full = group.statements.len() >= GROUP_STATEMENTS
            || group.bytes >= GROUP_BYTES
            || group.started.elapsed() >= GROUP_TIME;
        if let Some(Err(error)) = reported {
            return Err(error);
        }
        if full {
            self.commit().await?;
        }
        Ok(())
    }

    async fn send(&mut self, statement: &Statement) -> Result<(), Error> {
        match raw_bytes(&statement.text) {
            Some(bytes) => self.connection.execute_bytes(&bytes, 0).await,
            None => self.connection.execute(&statement.text, 0).await,
        }
        .map(drop)
    }

    /// Commits the open transaction of the import, if there is one.
    async fn commit(&mut self) -> Result<(), ImportError> {
        if self.group.is_none() {
            return Ok(());
        }
        match self.connection.execute("COMMIT", 0).await {
            Ok(_) => {
                self.group = None;
                Ok(())
            }
            // Such as a foreign key that is checked at the commit.
            Err(error) => {
                tracing::debug!("a transaction of the import did not commit: {error}");
                self.run_again().await
            }
        }
    }

    /// Runs the statements of the transaction again, each by itself, so
    /// the one at fault is found and the others stay done.
    async fn run_again(&mut self) -> Result<(), ImportError> {
        let Some(group) = self.group.take() else {
            return Ok(());
        };
        if self.connection.transaction().is_some() {
            if let Err(error) = self.connection.execute("ROLLBACK", 0).await {
                tracing::debug!("rolling back a part of the import failed: {error}");
            }
        }
        for (statement, reported) in group.statements {
            if reported {
                continue;
            }
            if let Err(error) = self.send(&statement).await {
                self.failed(&statement, &error)?;
            }
        }
        Ok(())
    }

    /// Notes a failed statement; an error if the import ends with it.
    fn failed(&mut self, statement: &Statement, error: &Error) -> Result<(), ImportError> {
        // The server's error for a cancelled statement is no failure.
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(ImportError::Cancelled);
        }
        self.state.errors += 1;
        let issue = ImportIssue {
            line: Some(statement.line + 1),
            statement: Some(preview(&statement.text)),
            message: error.to_string(),
        };
        let key = self.options.keys_may_fail
            && statement.text.starts_with("ALTER TABLE")
            && statement.text.contains(" FOREIGN KEY ");
        if self.options.stop_on_error && !key {
            return Err(ImportError::Failed(issue));
        }
        if self.summary.issues.len() < MAX_ISSUES {
            self.summary.issues.push(issue);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_are_one_short_line() {
        assert_eq!(
            preview("INSERT INTO t\n  VALUES (1)"),
            "INSERT INTO t VALUES (1)"
        );
        let long = format!("SELECT '{}'", "ż".repeat(400));
        let shown = preview(&long);
        assert_eq!(shown.chars().count(), STATEMENT_PREVIEW + 1);
        assert!(shown.ends_with('…'));
    }

    #[test]
    fn characters_cut_by_a_chunk_wait_for_the_next() {
        let mut decoder = Decoder::default();
        let bytes = "\u{feff}SELECT 'ż';".as_bytes();
        // "ż" is two bytes; cut between them.
        let cut = bytes.iter().position(|b| *b == 0xC5).unwrap() + 1;
        assert_eq!(decoder.decode(&bytes[..cut]), "SELECT '");
        assert_eq!(decoder.decode(&bytes[cut..]), "ż';");
        assert_eq!(decoder.finish(), "");
    }

    #[test]
    fn bytes_that_are_not_utf8_go_to_the_server_unchanged() {
        let script: &[u8] = b"INSERT INTO t VALUES ('\xFF\xFE\\'x;', 'z\xC3\xB3');\nSELECT 1;\n";
        let mut decoder = Decoder::default();
        // Cut inside the raw bytes and inside "ó".
        let mut text = decoder.decode(&script[..24]);
        text.push_str(&decoder.decode(&script[24..script.len() - 14]));
        text.push_str(&decoder.decode(&script[script.len() - 14..]));
        text.push_str(&decoder.finish());
        let statements = crate::sql::split::split(&text);
        assert_eq!(statements.len(), 2);
        assert_eq!(
            raw_bytes(&statements[0].text).unwrap(),
            &script[..script.len() - 12]
        );
        assert_eq!(raw_bytes(&statements[1].text), None);
        assert_eq!(
            preview(&statements[0].text),
            "INSERT INTO t VALUES ('\u{fffd}\u{fffd}\\'x;', 'zó')"
        );
        // A file that ends inside a character keeps its bytes.
        let mut decoder = Decoder::default();
        assert_eq!(decoder.decode(b"x\xC3"), "x");
        assert_eq!(raw_bytes(&decoder.finish()).unwrap(), b"\xC3");
    }

    #[test]
    fn gzip_files_are_decompressed_and_progress_counts_the_file() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("sondasql-gz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dump.sql.gz");
        let script = "SELECT 1;\n".repeat(1000);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(script.as_bytes()).unwrap();
        std::fs::write(&path, encoder.finish().unwrap()).unwrap();
        let mut source = Source::open(&path).unwrap();
        let mut text = String::new();
        source.reader.read_to_string(&mut text).unwrap();
        assert_eq!(text, script);
        assert_eq!(source.read.load(Ordering::Relaxed), source.total);
        assert!(source.total < script.len() as u64);

        let plain = dir.join("dump.sql");
        std::fs::write(&plain, &script).unwrap();
        let mut source = Source::open(&plain).unwrap();
        let mut text = String::new();
        source.reader.read_to_string(&mut text).unwrap();
        assert_eq!(text, script);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
