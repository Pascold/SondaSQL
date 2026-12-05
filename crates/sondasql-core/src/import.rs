//! Import of an SQL script, such as a dump: the file is read in chunks and
//! its statements run one after another over a connection of its own, so
//! files larger than the memory work too.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::sql::split::{Splitter, Statement};
use crate::Connection;

/// Bytes read from the file at once.
const CHUNK: usize = 1024 * 1024;
/// Most failed statements listed after an import that goes on after
/// errors; the rest are only counted.
pub const MAX_ISSUES: usize = 100;
/// Longest part of a statement shown with its error.
const STATEMENT_PREVIEW: usize = 300;
const PROGRESS_EVERY: Duration = Duration::from_millis(200);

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
fn preview(text: &str) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(STATEMENT_PREVIEW) {
        Some((at, _)) => format!("{}…", &flat[..at]),
        None => flat,
    }
}

/// Text of the bytes read so far; incomplete characters at the end wait
/// for the next chunk.
struct Decoder {
    pending: Vec<u8>,
    first: bool,
}

impl Decoder {
    fn decode(&mut self, bytes: &[u8], line: usize) -> Result<String, ImportError> {
        self.pending.extend_from_slice(bytes);
        let valid = match std::str::from_utf8(&self.pending) {
            Ok(_) => self.pending.len(),
            // Up to 3 bytes of a character cut by the chunk end.
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            Err(error) => {
                let before = &self.pending[..error.valid_up_to()];
                let line = line + before.iter().filter(|b| **b == b'\n').count() + 1;
                return Err(ImportError::Failed(ImportIssue {
                    line: Some(line),
                    statement: None,
                    message: "the file is not UTF-8 text here; binary data must be written as hex"
                        .into(),
                }));
            }
        };
        let rest = self.pending.split_off(valid);
        let mut text =
            String::from_utf8(std::mem::replace(&mut self.pending, rest)).expect("checked above");
        if std::mem::take(&mut self.first) {
            if let Some(stripped) = text.strip_prefix('\u{feff}') {
                text = stripped.to_owned();
            }
        }
        Ok(text)
    }
}

/// Runs the statements of `input` (`total` bytes) over `connection`.
/// `progress` hears about it now and then; `cancelled` stops it before the
/// next statement (the running one is stopped by the caller).
pub async fn run(
    connection: &mut dyn Connection,
    mut input: impl Read,
    total: u64,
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
    let mut state = ImportProgress {
        total,
        ..ImportProgress::default()
    };
    let mut summary = ImportSummary::default();
    let mut splitter = Splitter::default();
    let mut decoder = Decoder {
        pending: Vec::new(),
        first: true,
    };
    let mut buffer = vec![0; CHUNK];
    let mut lines_read = 0;
    let mut last_progress = Instant::now();
    progress(state.clone());
    loop {
        let read = input.read(&mut buffer)?;
        let statements = if read == 0 {
            if !decoder.pending.is_empty() {
                return Err(ImportError::Failed(ImportIssue {
                    line: Some(lines_read + 1),
                    statement: None,
                    message: "the file ends inside a character; it is not UTF-8 text".into(),
                }));
            }
            splitter.finish()
        } else {
            state.bytes += read as u64;
            let text = decoder.decode(&buffer[..read], lines_read)?;
            lines_read += text.matches('\n').count();
            splitter.push(&text)
        };
        for statement in statements {
            if cancelled.load(Ordering::SeqCst) {
                return Err(ImportError::Cancelled);
            }
            execute(
                connection,
                &statement,
                options,
                &mut state,
                &mut summary,
                cancelled,
            )
            .await?;
            if last_progress.elapsed() >= PROGRESS_EVERY {
                last_progress = Instant::now();
                progress(state.clone());
            }
        }
        if read == 0 {
            break;
        }
    }
    progress(state.clone());
    summary.statements = state.statements;
    summary.errors = state.errors;
    Ok(summary)
}

async fn execute(
    connection: &mut dyn Connection,
    statement: &Statement,
    options: &ImportOptions,
    state: &mut ImportProgress,
    summary: &mut ImportSummary,
    cancelled: &AtomicBool,
) -> Result<(), ImportError> {
    state.statements += 1;
    let Err(error) = connection.execute(&statement.text, 0).await else {
        return Ok(());
    };
    // The server's error for a cancelled statement is no failure.
    if cancelled.load(Ordering::SeqCst) {
        return Err(ImportError::Cancelled);
    }
    state.errors += 1;
    let issue = ImportIssue {
        line: Some(statement.line + 1),
        statement: Some(preview(&statement.text)),
        message: error.to_string(),
    };
    if options.stop_on_error {
        return Err(ImportError::Failed(issue));
    }
    if summary.issues.len() < MAX_ISSUES {
        summary.issues.push(issue);
    }
    Ok(())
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
        let mut decoder = Decoder {
            pending: Vec::new(),
            first: true,
        };
        let bytes = "\u{feff}SELECT 'ż';".as_bytes();
        // "ż" is two bytes; cut between them.
        let cut = bytes.iter().position(|b| *b == 0xC5).unwrap() + 1;
        let first = decoder.decode(&bytes[..cut], 0).unwrap();
        assert_eq!(first, "SELECT '");
        assert_eq!(decoder.decode(&bytes[cut..], 0).unwrap(), "ż';");
    }

    #[test]
    fn binary_bytes_name_their_line() {
        let mut decoder = Decoder {
            pending: Vec::new(),
            first: true,
        };
        let error = decoder
            .decode(b"SELECT 1;\nSELECT '\xFF\xFE';", 4)
            .unwrap_err();
        let ImportError::Failed(issue) = error else {
            panic!("{error:?}");
        };
        assert_eq!(issue.line, Some(6));
    }
}
