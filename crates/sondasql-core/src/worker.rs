//! Background work: a tokio runtime on its own thread. The user interface
//! sends [`Command`]s and gets [`Event`]s through a sink it chooses, so it
//! never waits for a server or the password store.
//!
//! Every open connection is a task of its own with a queue: its requests
//! run one after another, and a slow connection never holds up another.
//! Cancelling does not wait in that queue: it stops the running statement
//! from a second, short connection.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc as tokio_mpsc;
use tokio::task::JoinSet;

use crate::copy::{self, CollationChange, CopyError, CopyJob, CopySummary};
use crate::csv_import::{self, CsvImport};
use crate::data_compare::{self, CompareJob, DataComparison};
use crate::diagram::Diagram;
use crate::drivers::Drivers;
use crate::dump::{self, ExportError, ExportJob, ExportProgress, ExportSummary};
use crate::edit::EditCheck;
use crate::import::{self, ImportError, ImportIssue, ImportOptions, ImportProgress, ImportSummary};
use crate::secrets::SecretStore;
use crate::ssh::{HostKey, Tunnel};
use crate::{
    BoxFuture, ConnectParams, Connection, DbObject, ObjectKind, Page, PageQuery, QueryOutcome,
    Schema, ServerInfo, TableStructure,
};

/// Identifies a request so its answer can be matched, and an answer to an
/// outdated request ignored.
pub type RequestId = u64;

/// Identifies an open connection.
pub type ConnId = u64;

#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Command {
    /// Connect, read the server version and disconnect.
    TestConnection {
        request: RequestId,
        driver: String,
        params: ConnectParams,
    },
    /// Reads the key of an SSH server, to ask the user whether to trust
    /// it; nobody logs in.
    SshHostKey {
        request: RequestId,
        host: String,
        port: u16,
    },
    LoadPassword {
        session: String,
    },
    /// `None` removes the saved password.
    StorePassword {
        session: String,
        password: Option<String>,
    },
    /// Opens a connection that stays open until [`Command::Disconnect`].
    Connect {
        conn: ConnId,
        driver: String,
        params: ConnectParams,
    },
    Disconnect {
        conn: ConnId,
    },
    /// Closes every connection and stops the worker. Sent when the
    /// [`Worker`] is dropped, never by the user interface.
    #[serde(skip)]
    Shutdown,
    ListDatabases {
        conn: ConnId,
        request: RequestId,
    },
    ListObjects {
        conn: ConnId,
        request: RequestId,
        database: String,
    },
    /// Schemas of `database`, for drivers whose databases have them.
    ListSchemas {
        conn: ConnId,
        request: RequestId,
        database: String,
    },
    /// One page of a table, see [`PageQuery`].
    SelectPage {
        conn: ConnId,
        request: RequestId,
        query: PageQuery,
    },
    /// Runs statements one after another, in `database` if given; stops at
    /// the first error.
    Execute {
        conn: ConnId,
        request: RequestId,
        database: Option<String>,
        statements: Vec<String>,
        max_rows: usize,
        /// Statements the user wrote: in manual commit mode the first that
        /// changes something starts a transaction. Statements of the
        /// tools (designer, tree) run as they are.
        #[serde(default)]
        user: bool,
    },
    /// Manual commit mode on or off: statements of the user run in a
    /// transaction that stays open until [`Command::EndTransaction`].
    /// Switching it off leaves an open transaction open.
    SetManualCommit {
        conn: ConnId,
        manual: bool,
    },
    /// Commits or rolls back the open transaction of the connection.
    EndTransaction {
        conn: ConnId,
        request: RequestId,
        commit: bool,
    },
    /// Columns, indexes, foreign keys and the `CREATE` statement of an
    /// object, as far as its kind has them.
    LoadStructure {
        conn: ConnId,
        request: RequestId,
        database: String,
        name: String,
        kind: ObjectKind,
    },
    /// The tables of `database` and the foreign keys between them.
    LoadDiagram {
        conn: ConnId,
        request: RequestId,
        database: String,
    },
    /// Tables and columns of `database`, for completing names.
    LoadCompletions {
        conn: ConnId,
        request: RequestId,
        database: String,
    },
    /// Runs the statements of edited rows in one transaction, in
    /// `database` (the one of the table: in PostgreSQL the statements name
    /// only its schema). Each must change exactly one row, or everything is
    /// rolled back.
    ApplyEdits {
        conn: ConnId,
        request: RequestId,
        #[serde(default)]
        database: Option<String>,
        statements: Vec<String>,
        /// What the changed cells must still hold, see [`EditCheck`].
        #[serde(default)]
        checks: Vec<EditCheck>,
    },
    /// Stops the statement the connection runs and skips the rest of the
    /// running [`Command::Execute`]. With `request` it stops only that
    /// command, or skips it if it still waits: another one that runs now,
    /// such as the query of another tab, goes on.
    Cancel {
        conn: ConnId,
        #[serde(default)]
        request: Option<RequestId>,
    },
    /// Writes whole tables or a database to the file `path`, over a
    /// connection of its own, so the connection `conn` stays free.
    Export {
        conn: ConnId,
        request: RequestId,
        job: ExportJob,
        path: PathBuf,
    },
    /// Copies tables of the connection `conn` to a database of the
    /// connection `to`, which has the same driver, over connections of its
    /// own. Progress comes as for [`Command::Export`], and
    /// [`Command::CancelExport`] stops it.
    Copy {
        conn: ConnId,
        request: RequestId,
        to: ConnId,
        job: CopyJob,
    },
    /// Compares the rows of a table of the connection `conn` with one of the
    /// connection `to`, over connections of its own. With `path` every
    /// statement goes to that file. [`Command::CancelExport`] stops it.
    CompareData {
        conn: ConnId,
        request: RequestId,
        to: ConnId,
        job: CompareJob,
        path: Option<PathBuf>,
    },
    /// Stops the export `request`; the file it began is removed.
    CancelExport {
        request: RequestId,
    },
    /// Runs the statements of the SQL file `path`, such as a dump, over a
    /// connection of its own.
    Import {
        conn: ConnId,
        request: RequestId,
        path: PathBuf,
        options: ImportOptions,
    },
    /// Adds the rows of the CSV file `path` to a table over a connection
    /// of its own; progress and the end come as for [`Command::Import`].
    ImportCsv {
        conn: ConnId,
        request: RequestId,
        path: PathBuf,
        import: CsvImport,
    },
    /// Stops the import `request` at the running statement; the statements
    /// before it stay done.
    CancelImport {
        request: RequestId,
    },
}

/// Results are `{"Ok": …}` or `{"Err": "message"}` in JSON.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Event {
    ConnectionTested {
        request: RequestId,
        result: Result<ServerInfo, String>,
    },
    SshHostKey {
        request: RequestId,
        result: Result<HostKey, String>,
    },
    PasswordLoaded {
        session: String,
        result: Result<Option<String>, String>,
    },
    PasswordStored {
        session: String,
        result: Result<(), String>,
    },
    Connected {
        conn: ConnId,
        result: Result<ServerInfo, String>,
    },
    Databases {
        conn: ConnId,
        request: RequestId,
        result: Result<Vec<String>, String>,
    },
    Objects {
        conn: ConnId,
        request: RequestId,
        database: String,
        result: Result<Vec<DbObject>, String>,
    },
    Schemas {
        conn: ConnId,
        request: RequestId,
        database: String,
        result: Result<Vec<Schema>, String>,
    },
    Page {
        conn: ConnId,
        request: RequestId,
        /// The page and how long the server took.
        result: Result<(Page, Duration), String>,
    },
    /// One statement of an [`Command::Execute`] finished.
    Statement {
        conn: ConnId,
        request: RequestId,
        index: usize,
        result: Result<(Vec<QueryOutcome>, Duration), String>,
    },
    /// The connection was found broken (after sleep, a restart of the
    /// server or a dropped network) and was opened again.
    Reconnected {
        conn: ConnId,
    },
    /// Statement `index` ran longer than the query timeout of the session
    /// and was cancelled; its error follows.
    StatementTimedOut {
        conn: ConnId,
        request: RequestId,
        index: usize,
        seconds: u32,
    },
    /// The transaction of the connection opened, changed or closed:
    /// `changes` counts the statements that changed something in it.
    Transaction {
        conn: ConnId,
        open: bool,
        changes: u32,
    },
    /// The server closed a transaction with changes by itself: MySQL
    /// commits before a `CREATE` or `ALTER`, a deadlock rolls back.
    TransactionClosed {
        conn: ConnId,
        committed: bool,
    },
    /// The session stopped or started to commit every statement by itself
    /// (`SET autocommit`).
    Autocommit {
        conn: ConnId,
        on: bool,
    },
    /// The connection broke while a transaction was open: the server rolled
    /// it back. Statements that were to run in it did not run.
    TransactionLost {
        conn: ConnId,
    },
    /// A [`Command::EndTransaction`] is over.
    TransactionEnded {
        conn: ConnId,
        request: RequestId,
        commit: bool,
        result: Result<(), String>,
    },
    /// An [`Command::Execute`] is over.
    Executed {
        conn: ConnId,
        request: RequestId,
        cancelled: bool,
    },
    Structure {
        conn: ConnId,
        request: RequestId,
        result: Result<TableStructure, String>,
    },
    Diagram {
        conn: ConnId,
        request: RequestId,
        result: Result<Diagram, String>,
    },
    Completions {
        conn: ConnId,
        request: RequestId,
        database: String,
        /// (table, column) pairs.
        result: Result<Vec<(String, String)>, String>,
    },
    EditsApplied {
        conn: ConnId,
        request: RequestId,
        /// How many statements ran.
        result: Result<usize, EditError>,
    },
    CancelFailed {
        conn: ConnId,
        error: String,
    },
    /// An [`Command::Export`] moved on.
    ExportProgress {
        request: RequestId,
        progress: ExportProgress,
    },
    /// An [`Command::Export`] is over; after a failure or a cancel there
    /// is no file.
    Exported {
        request: RequestId,
        result: Result<ExportSummary, String>,
        cancelled: bool,
    },
    /// A [`Command::CompareData`] is over.
    DataCompared {
        request: RequestId,
        result: Result<DataComparison, String>,
        cancelled: bool,
    },
    /// A [`Command::Copy`] is over; what was copied before a failure or a
    /// cancel stays.
    Copied {
        request: RequestId,
        result: Result<CopySummary, ImportIssue>,
        cancelled: bool,
        /// The copy did not start: the target needs these other collations,
        /// and the job did not say so.
        collations: Vec<CollationChange>,
    },
    /// An [`Command::Import`] moved on.
    ImportProgress {
        request: RequestId,
        progress: ImportProgress,
    },
    /// An [`Command::Import`] is over. A failure names the statement it
    /// stopped at.
    Imported {
        request: RequestId,
        result: Result<ImportSummary, ImportIssue>,
        cancelled: bool,
    },
}

impl Event {
    /// The event with the messages of the worker and the drivers in
    /// `language`; errors of the server stay as the server wrote them.
    pub fn localized(mut self, language: crate::config::Language) -> Self {
        let tell = |text: &mut String| *text = crate::i18n::message(language, text);
        macro_rules! error_of {
            ($result:expr) => {
                if let Err(error) = $result {
                    tell(error);
                }
            };
        }
        match &mut self {
            Self::ConnectionTested { result, .. } => error_of!(result),
            Self::SshHostKey { result, .. } => error_of!(result),
            Self::PasswordLoaded { result, .. } => error_of!(result),
            Self::PasswordStored { result, .. } => error_of!(result),
            Self::Connected { result, .. } => error_of!(result),
            Self::Databases { result, .. } => error_of!(result),
            Self::Objects { result, .. } => error_of!(result),
            Self::Schemas { result, .. } => error_of!(result),
            Self::Page { result, .. } => error_of!(result),
            Self::Statement { result, .. } => error_of!(result),
            Self::Structure { result, .. } => error_of!(result),
            Self::Diagram { result, .. } => error_of!(result),
            Self::Completions { result, .. } => error_of!(result),
            Self::Exported { result, .. } => error_of!(result),
            Self::DataCompared { result, .. } => error_of!(result),
            Self::TransactionEnded { result, .. } => error_of!(result),
            Self::CancelFailed { error, .. } => tell(error),
            Self::EditsApplied { result, .. } => match result {
                Err(EditError::Statement { message, .. } | EditError::Other(message)) => {
                    tell(message);
                }
                Err(EditError::RowCount { .. } | EditError::Changed { .. }) | Ok(_) => {}
            },
            Self::Imported { result, .. } => {
                if let Err(issue) = result {
                    tell(&mut issue.message);
                }
            }
            Self::Copied { result, .. } => {
                if let Err(issue) = result {
                    tell(&mut issue.message);
                }
            }
            Self::Reconnected { .. }
            | Self::StatementTimedOut { .. }
            | Self::Transaction { .. }
            | Self::TransactionClosed { .. }
            | Self::TransactionLost { .. }
            | Self::Autocommit { .. }
            | Self::Executed { .. }
            | Self::ExportProgress { .. }
            | Self::ImportProgress { .. } => {}
        }
        self
    }
}

/// Why saving edits failed; everything was rolled back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum EditError {
    /// The server refused a statement (`index` counts from 0).
    Statement { index: usize, message: String },
    /// A statement changed another number of rows than one, for example
    /// because someone else changed or deleted the row meanwhile.
    RowCount { index: usize, rows: u64 },
    /// Someone else changed `column` of the row since it was loaded; it is
    /// `now` (`None` for NULL).
    Changed {
        index: usize,
        column: String,
        now: Option<String>,
    },
    /// Starting, committing or the connection itself failed.
    Other(String),
}

/// Work for one open connection.
#[derive(Debug)]
enum ConnCommand {
    ListDatabases {
        request: RequestId,
    },
    ListObjects {
        request: RequestId,
        database: String,
    },
    ListSchemas {
        request: RequestId,
        database: String,
    },
    SelectPage {
        request: RequestId,
        query: PageQuery,
    },
    LoadStructure {
        request: RequestId,
        database: String,
        name: String,
        kind: ObjectKind,
    },
    LoadDiagram {
        request: RequestId,
        database: String,
    },
    LoadCompletions {
        request: RequestId,
        database: String,
    },
    ApplyEdits {
        request: RequestId,
        database: Option<String>,
        statements: Vec<String>,
        checks: Vec<EditCheck>,
    },
    Execute {
        request: RequestId,
        database: Option<String>,
        statements: Vec<String>,
        max_rows: usize,
        user: bool,
    },
    EndTransaction {
        request: RequestId,
        commit: bool,
    },
}

impl ConnCommand {
    /// Name for the log.
    fn name(&self) -> &'static str {
        match self {
            Self::ListDatabases { .. } => "list databases",
            Self::ListObjects { .. } => "list objects",
            Self::ListSchemas { .. } => "list schemas",
            Self::SelectPage { .. } => "select page",
            Self::LoadStructure { .. } => "load structure",
            Self::LoadDiagram { .. } => "load diagram",
            Self::LoadCompletions { .. } => "load completions",
            Self::ApplyEdits { .. } => "apply edits",
            Self::Execute { .. } => "execute",
            Self::EndTransaction { .. } => "end transaction",
        }
    }

    fn request(&self) -> RequestId {
        match self {
            Self::ListDatabases { request }
            | Self::ListObjects { request, .. }
            | Self::ListSchemas { request, .. }
            | Self::SelectPage { request, .. }
            | Self::LoadStructure { request, .. }
            | Self::LoadDiagram { request, .. }
            | Self::LoadCompletions { request, .. }
            | Self::ApplyEdits { request, .. }
            | Self::Execute { request, .. }
            | Self::EndTransaction { request, .. } => *request,
        }
    }

    /// The command only reads, so it can run again on a new connection
    /// when the old one turns out broken: the lists, structures and pages,
    /// and a single statement that reads.
    fn retryable(&self, syntax: crate::sql::SqlSyntax) -> bool {
        match self {
            Self::Execute { statements, .. } => {
                statements.len() == 1 && crate::sql::run::reads_only(&statements[0], syntax)
            }
            Self::ApplyEdits { .. } | Self::EndTransaction { .. } => false,
            _ => true,
        }
    }

    /// The command was to run in the transaction of the connection.
    fn needs_transaction(&self) -> bool {
        match self {
            Self::Execute { user, .. } => *user,
            Self::ApplyEdits { .. } | Self::EndTransaction { .. } => true,
            _ => false,
        }
    }

    /// How long the server may take. Reading the server's lists must be
    /// quick; what the user runs may take as long as it takes and is
    /// stopped with a cancel instead.
    fn limit(&self) -> Option<Duration> {
        match self {
            Self::ListDatabases { .. }
            | Self::ListObjects { .. }
            | Self::ListSchemas { .. }
            | Self::LoadStructure { .. }
            | Self::LoadDiagram { .. }
            | Self::LoadCompletions { .. } => Some(METADATA_LIMIT),
            Self::SelectPage { .. }
            | Self::ApplyEdits { .. }
            | Self::Execute { .. }
            | Self::EndTransaction { .. } => None,
        }
    }

    /// The events that end this command with `error`, so the user
    /// interface never waits for an answer that does not come.
    fn failed(&self, conn: ConnId, error: &str, cancelled: bool) -> Vec<Event> {
        let error = error.to_owned();
        match self {
            Self::ListDatabases { request } => vec![Event::Databases {
                conn,
                request: *request,
                result: Err(error),
            }],
            Self::ListSchemas { request, database } => vec![Event::Schemas {
                conn,
                request: *request,
                database: database.clone(),
                result: Err(error),
            }],
            Self::ListObjects { request, database } => vec![Event::Objects {
                conn,
                request: *request,
                database: database.clone(),
                result: Err(error),
            }],
            Self::SelectPage { request, .. } => vec![Event::Page {
                conn,
                request: *request,
                result: Err(error),
            }],
            Self::LoadStructure { request, .. } => vec![Event::Structure {
                conn,
                request: *request,
                result: Err(error),
            }],
            Self::LoadDiagram { request, .. } => vec![Event::Diagram {
                conn,
                request: *request,
                result: Err(error),
            }],
            Self::LoadCompletions { request, database } => vec![Event::Completions {
                conn,
                request: *request,
                database: database.clone(),
                result: Err(error),
            }],
            Self::ApplyEdits { request, .. } => vec![Event::EditsApplied {
                conn,
                request: *request,
                result: Err(EditError::Other(error)),
            }],
            Self::EndTransaction { request, commit } => vec![Event::TransactionEnded {
                conn,
                request: *request,
                commit: *commit,
                result: Err(error),
            }],
            Self::Execute { request, .. } if cancelled => vec![Event::Executed {
                conn,
                request: *request,
                cancelled: true,
            }],
            Self::Execute { request, .. } => vec![
                Event::Statement {
                    conn,
                    request: *request,
                    index: 0,
                    result: Err(error),
                },
                Event::Executed {
                    conn,
                    request: *request,
                    cancelled: false,
                },
            ],
        }
    }
}

/// What the dispatcher keeps of an open connection.
struct ConnHandle {
    queue: tokio_mpsc::UnboundedSender<ConnCommand>,
    driver: String,
    route: Arc<Route>,
    link: Arc<Link>,
}

/// State shared by the dispatcher and the task of one connection.
#[derive(Default)]
struct Link {
    /// Server-side id, known once connected (0 before).
    server_id: AtomicU64,
    /// Set by a cancel; the connection skips the remaining statements.
    cancelled: AtomicBool,
    /// Number of the command the connection runs (0 when idle).
    busy: AtomicU64,
    /// The request of that command, for a cancel meant only for it.
    running: std::sync::Mutex<Option<RequestId>>,
    /// Commands that wait in the queue, with the answer each gets when it is
    /// cancelled there. One that is gone from here does not run.
    waiting: std::sync::Mutex<Vec<(RequestId, Vec<Event>)>>,
    /// The last request that was cancelled while it ran.
    stopped: std::sync::Mutex<Option<RequestId>>,
    /// Cancels on their way to the server. The next command waits for
    /// them: a cancel that arrives late would stop it instead.
    cancels: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// Receives the number of a command to give up: a cancel that did not
    /// stop it in time. The connection is then opened anew, as nobody
    /// knows what it still waits for.
    abort: tokio::sync::watch::Sender<u64>,
    /// Only statements that read run, see [`ConnectParams::read_only`].
    read_only: bool,
    /// How its statements are read.
    syntax: crate::sql::SqlSyntax,
    /// How long the connection may stay idle before it is checked.
    keepalive: Option<Duration>,
    /// Where the statements it runs are written down.
    log: Option<crate::log::QueryLog>,
    /// The query timeout of the session, in seconds (0 for none). The
    /// server stops statements itself where it can; the connection
    /// cancels those it does not stop a moment later.
    query_timeout: u32,
    /// Sends a cancel for the server-side id of the connection.
    stopper: Option<Stopper>,
    /// Manual commit mode, see [`Command::SetManualCommit`].
    manual: AtomicBool,
    /// Statements that changed something in the open transaction.
    changes: std::sync::atomic::AtomicU32,
}

/// Starts a cancel of the statement running on a server-side connection.
type Stopper = Arc<dyn Fn(u64) -> tokio::task::JoinHandle<()> + Send + Sync>;

/// How long after the query timeout the connection cancels a statement
/// the server did not stop.
const TIMEOUT_GRACE: Duration = if cfg!(test) {
    Duration::from_millis(200)
} else {
    Duration::from_secs(2)
};

/// Hands events to the sink of the user interface.
#[derive(Clone)]
struct Emitter(Arc<dyn Fn(Event) + Send + Sync>);

impl Emitter {
    fn emit(&self, event: Event) {
        (self.0)(event);
    }
}

pub struct Worker {
    commands: tokio_mpsc::UnboundedSender<Command>,
    /// Only for [`Worker::start_polled`].
    events: Option<mpsc::Receiver<Event>>,
    /// Signals that the runtime thread has closed the connections.
    stopped: mpsc::Receiver<()>,
}

impl Worker {
    /// Starts the runtime thread. `sink` gets every event, on a thread of
    /// the runtime; it must not block (send it on, for example as an event
    /// of the web view).
    pub fn start(
        drivers: Drivers,
        secrets: Arc<dyn SecretStore>,
        sink: impl Fn(Event) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::spawn(drivers, secrets, Emitter(Arc::new(sink)), None)
    }

    /// Starts the runtime thread for a user interface that collects the
    /// events itself with [`Worker::events`]. `wake` is called after every
    /// event, for example to redraw the user interface.
    pub fn start_polled(
        drivers: Drivers,
        secrets: Arc<dyn SecretStore>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let (event_tx, event_rx) = mpsc::channel();
        let emitter = Emitter(Arc::new(move |event| {
            if event_tx.send(event).is_ok() {
                wake();
            }
        }));
        Self::spawn(drivers, secrets, emitter, Some(event_rx))
    }

    fn spawn(
        drivers: Drivers,
        secrets: Arc<dyn SecretStore>,
        emitter: Emitter,
        events: Option<mpsc::Receiver<Event>>,
    ) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("sondasql-worker")
            .enable_all()
            .build()?;
        let (command_tx, command_rx) = tokio_mpsc::unbounded_channel::<Command>();
        let (stopped_tx, stopped_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("sondasql-runtime".into())
            .spawn(move || {
                runtime.block_on(dispatch(command_rx, emitter, drivers, secrets));
                let _ = stopped_tx.send(());
            })?;
        Ok(Self {
            commands: command_tx,
            events,
            stopped: stopped_rx,
        })
    }

    pub fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            tracing::error!("the worker has stopped");
        }
    }

    /// Events that arrived since the last call; always empty for a worker
    /// started with [`Worker::start`].
    pub fn events(&self) -> impl Iterator<Item = Event> + '_ {
        self.events.iter().flat_map(mpsc::Receiver::try_iter)
    }

    #[cfg(test)]
    fn wait(&self) -> Event {
        self.events
            .as_ref()
            .expect("a polled worker")
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("no event from the worker")
    }
}

impl Drop for Worker {
    /// Closes the connections properly, so the server does not log them
    /// as aborted when the app quits.
    fn drop(&mut self) {
        if self.commands.send(Command::Shutdown).is_ok() {
            let _ = self
                .stopped
                .recv_timeout(SHUTDOWN_WAIT + Duration::from_secs(1));
        }
    }
}

const NOT_CONNECTED: &str = "the connection is closed";
/// Why a read-only session refuses a statement.
const READ_ONLY: &str = "the session is read-only: only statements that read can run";

/// How long the exit waits for the connections to close.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

/// How long reading databases, objects, structure and names may take.
const METADATA_LIMIT: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(30)
};

/// How long a command may go on after a cancel before it is given up.
const CANCEL_GRACE: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(5)
};

/// A connection idle this long is checked before its next command, so a
/// connection that broke meanwhile (sleep, a restart of the server) is
/// opened again instead of failing the command.
const IDLE_CHECK: Duration = if cfg!(test) {
    Duration::from_secs(1)
} else {
    Duration::from_secs(60)
};

/// How long that check may take.
const CHECK_LIMIT: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(5)
};

/// The start of the message of [`crate::Error::Connect`]: the connection
/// broke.
const BROKEN: &str = "cannot connect to ";

/// True if `event` reports that the connection broke.
fn reports_broken(event: &Event) -> bool {
    let error = match event {
        Event::Statement { result: Err(e), .. }
        | Event::Page { result: Err(e), .. }
        | Event::Structure { result: Err(e), .. }
        | Event::Diagram { result: Err(e), .. }
        | Event::Completions { result: Err(e), .. }
        | Event::Databases { result: Err(e), .. }
        | Event::Schemas { result: Err(e), .. }
        | Event::Objects { result: Err(e), .. } => e,
        _ => return false,
    };
    error.starts_with(BROKEN)
}

/// How long the next command waits for a cancel on its way to the server.
const CANCEL_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(15)
};

/// How often the log notes that a command is still waiting.
const SLOW_NOTE: Duration = Duration::from_secs(10);
/// How long a ping of an idle connection may take.
const PING_LIMIT: Duration = Duration::from_secs(15);

/// Why a command that was cancelled before it ran has no answer.
const CANCELLED: &str = "cancelled";

const TIMED_OUT: &str = "the server did not answer in time; the connection was opened again";

const GIVEN_UP: &str = "cancelled; the connection was opened again";

/// Hands every command to a task. Connections keep a queue each; when the
/// UI goes away, the loop ends and the runtime closes everything.
async fn dispatch(
    mut commands: tokio_mpsc::UnboundedReceiver<Command>,
    emitter: Emitter,
    drivers: Drivers,
    secrets: Arc<dyn SecretStore>,
) {
    let mut connections: HashMap<ConnId, ConnHandle> = HashMap::new();
    let mut tasks = JoinSet::new();
    let exports: Jobs = Arc::default();
    while let Some(command) = commands.recv().await {
        while tasks.try_join_next().is_some() {}
        match command {
            Command::Shutdown => break,
            Command::Connect {
                conn,
                driver,
                params,
            } => {
                let (queue, work) = tokio_mpsc::unbounded_channel();
                let route = Route::new(params);
                let handle = ConnHandle {
                    queue,
                    driver: driver.clone(),
                    route: route.clone(),
                    link: Arc::new(Link {
                        read_only: route.params.read_only,
                        syntax: drivers
                            .find(&driver)
                            .map_or_else(Default::default, |d| d.dialect().syntax()),
                        keepalive: (route.params.setup.keepalive > 0)
                            .then(|| Duration::from_secs(u64::from(route.params.setup.keepalive))),
                        log: route.params.setup.log.clone(),
                        query_timeout: route.params.setup.query_timeout,
                        manual: AtomicBool::new(route.params.setup.manual_commit),
                        stopper: Some({
                            let (drivers, driver, route, emitter) = (
                                drivers.clone(),
                                driver.clone(),
                                route.clone(),
                                emitter.clone(),
                            );
                            Arc::new(move |server_id| {
                                tokio::spawn(cancel(
                                    drivers.clone(),
                                    conn,
                                    driver.clone(),
                                    route.clone(),
                                    server_id,
                                    emitter.clone(),
                                ))
                            })
                        }),
                        ..Link::default()
                    }),
                };
                let drivers = drivers.clone();
                let opening = move || -> BoxFuture<'static, Result<Box<dyn Connection>, String>> {
                    let (drivers, driver, route) = (drivers.clone(), driver.clone(), route.clone());
                    Box::pin(async move { connect(&drivers, &driver, &route).await })
                };
                let task =
                    run_connection(conn, opening, work, handle.link.clone(), emitter.clone());
                connections.insert(conn, handle);
                tasks.spawn(task);
            }
            Command::Disconnect { conn } => {
                // Dropping the queue ends the task, which then disconnects.
                connections.remove(&conn);
            }
            Command::ListDatabases { conn, request } => {
                if !queue(&connections, conn, ConnCommand::ListDatabases { request }) {
                    emitter.emit(Event::Databases {
                        conn,
                        request,
                        result: Err(NOT_CONNECTED.into()),
                    });
                }
            }
            Command::ListSchemas {
                conn,
                request,
                database,
            } => {
                let work = ConnCommand::ListSchemas {
                    request,
                    database: database.clone(),
                };
                if !queue(&connections, conn, work) {
                    emitter.emit(Event::Schemas {
                        conn,
                        request,
                        database,
                        result: Err(NOT_CONNECTED.into()),
                    });
                }
            }
            Command::ListObjects {
                conn,
                request,
                database,
            } => {
                let work = ConnCommand::ListObjects {
                    request,
                    database: database.clone(),
                };
                if !queue(&connections, conn, work) {
                    emitter.emit(Event::Objects {
                        conn,
                        request,
                        database,
                        result: Err(NOT_CONNECTED.into()),
                    });
                }
            }
            Command::SelectPage {
                conn,
                request,
                query,
            } => {
                if !queue(
                    &connections,
                    conn,
                    ConnCommand::SelectPage { request, query },
                ) {
                    emitter.emit(Event::Page {
                        conn,
                        request,
                        result: Err(NOT_CONNECTED.into()),
                    });
                }
            }
            Command::Execute {
                conn,
                request,
                database,
                statements,
                max_rows,
                user,
            } => {
                if let Some(handle) = connections.get(&conn) {
                    handle.link.cancelled.store(false, Ordering::SeqCst);
                }
                let work = ConnCommand::Execute {
                    request,
                    database,
                    statements,
                    max_rows,
                    user,
                };
                if !queue(&connections, conn, work) {
                    emitter.emit(Event::Statement {
                        conn,
                        request,
                        index: 0,
                        result: Err(NOT_CONNECTED.into()),
                    });
                    emitter.emit(Event::Executed {
                        conn,
                        request,
                        cancelled: false,
                    });
                }
            }
            Command::LoadStructure {
                conn,
                request,
                database,
                name,
                kind,
            } => {
                let work = ConnCommand::LoadStructure {
                    request,
                    database,
                    name,
                    kind,
                };
                if !queue(&connections, conn, work) {
                    emitter.emit(Event::Structure {
                        conn,
                        request,
                        result: Err(NOT_CONNECTED.into()),
                    });
                }
            }
            Command::LoadDiagram {
                conn,
                request,
                database,
            } => {
                let work = ConnCommand::LoadDiagram { request, database };
                if !queue(&connections, conn, work) {
                    emitter.emit(Event::Diagram {
                        conn,
                        request,
                        result: Err(NOT_CONNECTED.into()),
                    });
                }
            }
            Command::LoadCompletions {
                conn,
                request,
                database,
            } => {
                let work = ConnCommand::LoadCompletions {
                    request,
                    database: database.clone(),
                };
                if !queue(&connections, conn, work) {
                    emitter.emit(Event::Completions {
                        conn,
                        request,
                        database,
                        result: Err(NOT_CONNECTED.into()),
                    });
                }
            }
            Command::ApplyEdits {
                conn,
                request,
                database,
                statements,
                checks,
            } => {
                if !queue(
                    &connections,
                    conn,
                    ConnCommand::ApplyEdits {
                        request,
                        database,
                        statements,
                        checks,
                    },
                ) {
                    emitter.emit(Event::EditsApplied {
                        conn,
                        request,
                        result: Err(EditError::Other(NOT_CONNECTED.into())),
                    });
                }
            }
            Command::SetManualCommit { conn, manual } => {
                if let Some(handle) = connections.get(&conn) {
                    handle.link.manual.store(manual, Ordering::SeqCst);
                }
            }
            Command::EndTransaction {
                conn,
                request,
                commit,
            } => {
                if !queue(
                    &connections,
                    conn,
                    ConnCommand::EndTransaction { request, commit },
                ) {
                    emitter.emit(Event::TransactionEnded {
                        conn,
                        request,
                        commit,
                        result: Err(NOT_CONNECTED.into()),
                    });
                }
            }
            Command::Cancel { conn, request } => {
                if let Some(handle) = connections.get(&conn) {
                    let link = &handle.link;
                    match request {
                        None => link.cancelled.store(true, Ordering::SeqCst),
                        Some(request) => {
                            // One that still waits is answered now, not when
                            // its turn comes. The queue says what runs before
                            // it takes a command from here, so none is missed.
                            if let Some(events) = link.take_waiting(request) {
                                for event in events {
                                    emitter.emit(event);
                                }
                                continue;
                            }
                            if *lock(&link.running) != Some(request) {
                                continue;
                            }
                            *lock(&link.stopped) = Some(request);
                        }
                    }
                    let server_id = link.server_id.load(Ordering::SeqCst);
                    if server_id != 0 {
                        let task = tokio::spawn(cancel(
                            drivers.clone(),
                            conn,
                            handle.driver.clone(),
                            handle.route.clone(),
                            server_id,
                            emitter.clone(),
                        ));
                        let mut cancels = lock(&link.cancels);
                        cancels.retain(|task| !task.is_finished());
                        cancels.push(task);
                    }
                    // A command that does not end after the cancel (it
                    // may wait for an answer that never comes) is given up.
                    let busy = link.busy.load(Ordering::SeqCst);
                    if busy != 0 {
                        let link = link.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(CANCEL_GRACE).await;
                            if link.busy.load(Ordering::SeqCst) == busy {
                                tracing::warn!(conn, "the command goes on after the cancel");
                                link.abort.send_replace(busy);
                            }
                        });
                    }
                }
            }
            Command::Export {
                conn,
                request,
                job,
                path,
            } => match connections.get(&conn) {
                Some(handle) => {
                    let running = Arc::new(RunningJob {
                        driver: handle.driver.clone(),
                        route: handle.route.clone(),
                        cancelled: Arc::default(),
                        server_id: AtomicU64::new(0),
                        target: None,
                    });
                    lock(&exports).insert(request, running.clone());
                    tasks.spawn(export(
                        drivers.clone(),
                        request,
                        job,
                        path,
                        running,
                        exports.clone(),
                        emitter.clone(),
                    ));
                }
                None => emitter.emit(Event::Exported {
                    request,
                    result: Err(NOT_CONNECTED.into()),
                    cancelled: false,
                }),
            },
            Command::Copy {
                conn,
                request,
                to,
                job,
            } => match (connections.get(&conn), connections.get(&to)) {
                (Some(source), Some(target)) => {
                    let running = two_sides(source, target);
                    lock(&exports).insert(request, running.clone());
                    tasks.spawn(copy_tables(
                        drivers.clone(),
                        request,
                        job,
                        running,
                        exports.clone(),
                        emitter.clone(),
                    ));
                }
                _ => emitter.emit(Event::Copied {
                    request,
                    result: Err(ImportIssue {
                        line: None,
                        statement: None,
                        message: NOT_CONNECTED.into(),
                    }),
                    cancelled: false,
                    collations: Vec::new(),
                }),
            },
            Command::CompareData {
                conn,
                request,
                to,
                job,
                path,
            } => match (connections.get(&conn), connections.get(&to)) {
                (Some(source), Some(target)) => {
                    let running = two_sides(source, target);
                    lock(&exports).insert(request, running.clone());
                    tasks.spawn(compare_data(
                        drivers.clone(),
                        request,
                        job,
                        path,
                        running,
                        exports.clone(),
                        emitter.clone(),
                    ));
                }
                _ => emitter.emit(Event::DataCompared {
                    request,
                    result: Err(NOT_CONNECTED.into()),
                    cancelled: false,
                }),
            },
            Command::CancelExport { request } | Command::CancelImport { request } => {
                let job = lock(&exports).get(&request).cloned();
                let target = job.as_ref().and_then(|job| job.target.clone());
                for running in job.into_iter().chain(target) {
                    running.cancelled.store(true, Ordering::SeqCst);
                    let server_id = running.server_id.load(Ordering::SeqCst);
                    if server_id != 0 {
                        let drivers = drivers.clone();
                        tokio::spawn(async move {
                            if let Some(driver) = drivers.find(&running.driver) {
                                let result = match running.route.params().await {
                                    Ok(params) => driver
                                        .cancel(&params, server_id)
                                        .await
                                        .map_err(|e| e.to_string()),
                                    Err(error) => Err(error),
                                };
                                if let Err(error) = result {
                                    tracing::warn!("cancelling job {request} failed: {error}");
                                }
                            }
                        });
                    }
                }
            }
            Command::Import {
                conn,
                request,
                path,
                options,
            } => start_import(
                &connections,
                conn,
                request,
                path,
                ImportJob::Sql(options),
                &drivers,
                &exports,
                &mut tasks,
                &emitter,
            ),
            Command::ImportCsv {
                conn,
                request,
                path,
                import,
            } => start_import(
                &connections,
                conn,
                request,
                path,
                ImportJob::Csv(import),
                &drivers,
                &exports,
                &mut tasks,
                &emitter,
            ),
            other => {
                let emitter = emitter.clone();
                let drivers = drivers.clone();
                let secrets = secrets.clone();
                tokio::spawn(async move {
                    if let Some(event) = handle(other, &drivers, secrets).await {
                        emitter.emit(event);
                    }
                });
            }
        }
    }
    // Dropping the queues ends the connection tasks, which close their
    // connections; a statement still running is not waited for long.
    connections.clear();
    let all_closed = async { while tasks.join_next().await.is_some() {} };
    if tokio::time::timeout(SHUTDOWN_WAIT, all_closed)
        .await
        .is_err()
    {
        tracing::warn!("connections still busy at exit are cut off");
    }
}

fn queue(connections: &HashMap<ConnId, ConnHandle>, conn: ConnId, work: ConnCommand) -> bool {
    connections.get(&conn).is_some_and(|handle| {
        let answer = work.failed(conn, CANCELLED, true);
        lock(&handle.link.waiting).push((work.request(), answer));
        handle.queue.send(work).is_ok()
    })
}

impl Link {
    /// Takes a command out of those that wait, with its answer for a cancel.
    fn take_waiting(&self, request: RequestId) -> Option<Vec<Event>> {
        let mut waiting = lock(&self.waiting);
        let at = waiting.iter().position(|(r, _)| *r == request)?;
        Some(waiting.remove(at).1)
    }
}

async fn cancel(
    drivers: Drivers,
    conn: ConnId,
    driver: String,
    route: Arc<Route>,
    server_id: u64,
    emitter: Emitter,
) {
    let result = match drivers.find(&driver) {
        Some(driver) => match route.params().await {
            Ok(params) => driver
                .cancel(&params, server_id)
                .await
                .map_err(|e| e.to_string()),
            Err(error) => Err(error),
        },
        None => Err(format!("unknown database type {driver}")),
    };
    if let Err(error) = result {
        tracing::warn!("cancelling on connection {conn} failed: {error}");
        emitter.emit(Event::CancelFailed { conn, error });
    }
}

/// One open connection: opens it, then works through its queue until the
/// queue is dropped. A command that times out or is given up after a
/// cancel ends with an error, and the connection is opened anew.
async fn run_connection(
    conn: ConnId,
    opening: impl Fn() -> BoxFuture<'static, Result<Box<dyn Connection>, String>>,
    mut queue: tokio_mpsc::UnboundedReceiver<ConnCommand>,
    link: Arc<Link>,
    emitter: Emitter,
) {
    let mut connection = match opening().await {
        Ok(connection) => Some(connection),
        Err(error) => {
            emitter.emit(Event::Connected {
                conn,
                result: Err(error),
            });
            return;
        }
    };
    if let Some(connection) = &connection {
        link.server_id
            .store(connection.connection_id(), Ordering::SeqCst);
        emitter.emit(Event::Connected {
            conn,
            result: Ok(connection.server_info().clone()),
        });
    }
    let mut abort = link.abort.subscribe();
    let mut number = 0;
    let mut last_used = Instant::now();
    // A transaction is open, and what the user interface was told of it.
    let mut in_transaction = false;
    let mut shown = (false, 0);
    let mut autocommit = true;
    // The last command reported a broken connection.
    let broken = Arc::new(AtomicBool::new(false));
    let watched = {
        let (emitter, broken) = (emitter.clone(), broken.clone());
        Emitter(Arc::new(move |event| {
            if reports_broken(&event) {
                broken.store(true, Ordering::SeqCst);
            }
            emitter.emit(event);
        }))
    };
    loop {
        *lock(&link.running) = None;
        // An idle connection is checked now and then, so servers and
        // firewalls do not close it; one that does not answer is opened
        // again with the next work.
        let work = match (link.keepalive, connection.as_mut()) {
            (Some(every), Some(open)) => tokio::select! {
                work = queue.recv() => work,
                () = tokio::time::sleep(every) => {
                    let alive = tokio::time::timeout(PING_LIMIT, open.execute("SELECT 1", 1)).await;
                    if !matches!(alive, Ok(Ok(_))) {
                        tracing::info!(conn, "the connection did not answer a ping; it opens again when needed");
                        lose(conn, &link, &emitter, &mut in_transaction);
                        report(conn, &link, &emitter, in_transaction, &mut shown);
                        connection = None;
                    }
                    continue;
                }
            },
            _ => queue.recv().await,
        };
        let Some(work) = work else { break };
        *lock(&link.running) = Some(work.request());
        if link.take_waiting(work.request()).is_none() {
            // Cancelled and answered while it waited.
            continue;
        }
        number += 1;
        let name = work.name();
        // A connection idle for a while, or one that broke with the last
        // command, is checked first and opened again if it does not answer.
        let suspect = broken.swap(false, Ordering::SeqCst) || last_used.elapsed() >= IDLE_CHECK;
        // The transaction was lost just now: what was to run in it does not.
        let mut lost = false;
        if let (true, Some(open)) = (suspect, connection.as_mut()) {
            let alive = tokio::time::timeout(CHECK_LIMIT, open.execute("SELECT 1", 1)).await;
            if !matches!(alive, Ok(Ok(_))) {
                tracing::info!(conn, "the connection did not answer; it opens again");
                lost = lose(conn, &link, &emitter, &mut in_transaction);
                link.server_id.store(0, Ordering::SeqCst);
                drop(connection.take());
                connection = reopen(conn, &opening, &link).await;
                if connection.is_some() {
                    emitter.emit(Event::Reconnected { conn });
                }
            }
        }
        if connection.is_none() {
            connection = reopen(conn, &opening, &link).await;
            if connection.is_some() {
                emitter.emit(Event::Reconnected { conn });
            }
        }
        if connection.is_none() {
            for event in work.failed(conn, NOT_CONNECTED, false) {
                emitter.emit(event);
            }
            report(conn, &link, &emitter, in_transaction, &mut shown);
            continue;
        }
        if lost && work.needs_transaction() {
            for event in work.failed(conn, TRANSACTION_LOST, false) {
                emitter.emit(event);
            }
            report(conn, &link, &emitter, in_transaction, &mut shown);
            continue;
        }
        // A cancel still on its way would stop this command instead of
        // the one it was for (MySQL and MariaDB kill whatever runs).
        let cancels = std::mem::take(&mut *lock(&link.cancels));
        for task in cancels {
            if tokio::time::timeout(CANCEL_WAIT, task).await.is_err() {
                tracing::warn!(conn, "a cancel did not end in time");
            }
        }
        tracing::debug!(conn, command = name, "started");
        let started = Instant::now();
        link.busy.store(number, Ordering::SeqCst);
        // A command that only reads is held back while it runs: if the
        // connection turns out broken, it runs once more on a new one, and
        // the failed try is never shown.
        // Not in a transaction, though: on a new connection the statement
        // would not see the changes of the transaction the server rolled back.
        let retryable = work.retryable(link.syntax)
            && !(in_transaction && matches!(work, ConnCommand::Execute { .. }));
        let held: Arc<std::sync::Mutex<Vec<Event>>> = Arc::default();
        let holding = {
            let held = held.clone();
            Emitter(Arc::new(move |event| lock(&held).push(event)))
        };
        let mut first = true;
        let stop = loop {
            let Some(open) = connection.as_mut() else {
                for event in work.failed(conn, NOT_CONNECTED, false) {
                    emitter.emit(event);
                }
                break None;
            };
            let held_back = retryable && first;
            let target = if held_back { &holding } else { &watched };
            let stop = {
                let running = perform(conn, open.as_mut(), &work, &link, target);
                tokio::pin!(running);
                let deadline = work
                    .limit()
                    .map(|limit| tokio::time::Instant::now() + limit);
                let mut notes =
                    tokio::time::interval_at(tokio::time::Instant::now() + SLOW_NOTE, SLOW_NOTE);
                loop {
                    tokio::select! {
                        () = &mut running => break None,
                        _ = notes.tick() => tracing::warn!(
                            conn,
                            command = name,
                            seconds = started.elapsed().as_secs(),
                            "still waiting for the server"
                        ),
                        Ok(_) = abort.wait_for(|given_up| *given_up == number) => break Some(GIVEN_UP),
                        () = sleep_until(deadline) => break Some(TIMED_OUT),
                    }
                }
            };
            if !held_back {
                break stop;
            }
            first = false;
            let events = std::mem::take(&mut *lock(&held));
            if stop.is_none() && events.iter().any(reports_broken) {
                tracing::info!(
                    conn,
                    command = name,
                    "the connection broke; the command runs again"
                );
                lose(conn, &link, &emitter, &mut in_transaction);
                link.server_id.store(0, Ordering::SeqCst);
                drop(connection.take());
                connection = reopen(conn, &opening, &link).await;
                if connection.is_some() {
                    emitter.emit(Event::Reconnected { conn });
                    continue;
                }
            }
            for event in events {
                watched.emit(event);
            }
            break stop;
        };
        link.busy.store(0, Ordering::SeqCst);
        last_used = Instant::now();
        match stop {
            None => tracing::debug!(
                conn,
                command = name,
                millis = started.elapsed().as_millis() as u64,
                "done"
            ),
            Some(reason) => {
                tracing::warn!(
                    conn,
                    command = name,
                    seconds = started.elapsed().as_secs(),
                    "{reason}"
                );
                for event in work.failed(conn, reason, reason == GIVEN_UP) {
                    emitter.emit(event);
                }
                // Nobody knows what the old connection still waits for;
                // dropping it closes its socket.
                lose(conn, &link, &emitter, &mut in_transaction);
                link.server_id.store(0, Ordering::SeqCst);
                drop(connection.take());
                connection = reopen(conn, &opening, &link).await;
            }
        }
        match connection.as_ref() {
            // A broken connection ended the transaction: the user is told now,
            // not with the next command.
            Some(_) if in_transaction && broken.load(Ordering::SeqCst) => {
                tracing::info!(conn, "the connection broke in a transaction");
                lose(conn, &link, &emitter, &mut in_transaction);
                link.server_id.store(0, Ordering::SeqCst);
                drop(connection.take());
            }
            Some(open) => {
                in_transaction = open.transaction().is_some();
                if open.autocommit() != autocommit {
                    autocommit = open.autocommit();
                    emitter.emit(Event::Autocommit {
                        conn,
                        on: autocommit,
                    });
                }
            }
            None => {}
        }
        report(conn, &link, &emitter, in_transaction, &mut shown);
    }
    if let Some(connection) = connection {
        if let Err(error) = connection.close().await {
            tracing::debug!("closing connection {conn} failed: {error}");
        }
    }
}

/// Why a command that was to run in a lost transaction did not run.
const TRANSACTION_LOST: &str =
    "the connection broke and the server rolled back the open transaction; nothing ran";

/// The connection with an open transaction is given up: the server rolls
/// the transaction back. Returns whether one was open.
fn lose(conn: ConnId, link: &Link, emitter: &Emitter, in_transaction: &mut bool) -> bool {
    link.changes.store(0, Ordering::SeqCst);
    if !std::mem::take(in_transaction) {
        return false;
    }
    tracing::warn!(conn, "the open transaction is lost");
    emitter.emit(Event::TransactionLost { conn });
    true
}

/// Tells the user interface of the transaction when it changed.
fn report(
    conn: ConnId,
    link: &Link,
    emitter: &Emitter,
    in_transaction: bool,
    shown: &mut (bool, u32),
) {
    if !in_transaction {
        link.changes.store(0, Ordering::SeqCst);
    }
    let now = (in_transaction, link.changes.load(Ordering::SeqCst));
    if now != *shown {
        *shown = now;
        emitter.emit(Event::Transaction {
            conn,
            open: now.0,
            changes: now.1,
        });
    }
}

/// Waits until `deadline`, or forever without one.
async fn sleep_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Opens the connection again after a command was given up.
async fn reopen(
    conn: ConnId,
    opening: &impl Fn() -> BoxFuture<'static, Result<Box<dyn Connection>, String>>,
    link: &Link,
) -> Option<Box<dyn Connection>> {
    match tokio::time::timeout(METADATA_LIMIT, opening()).await {
        Ok(Ok(connection)) => {
            tracing::info!(conn, "connection opened again");
            link.server_id
                .store(connection.connection_id(), Ordering::SeqCst);
            Some(connection)
        }
        Ok(Err(error)) => {
            tracing::warn!(conn, "opening the connection again failed: {error}");
            None
        }
        Err(_) => {
            tracing::warn!(conn, "opening the connection again timed out");
            None
        }
    }
}

/// Runs one command and sends its answer.
async fn perform(
    conn: ConnId,
    connection: &mut dyn Connection,
    work: &ConnCommand,
    link: &Arc<Link>,
    emitter: &Emitter,
) {
    match work {
        ConnCommand::ListDatabases { request } => emitter.emit(Event::Databases {
            conn,
            request: *request,
            result: connection.list_databases().await.map_err(|e| e.to_string()),
        }),
        ConnCommand::ListSchemas { request, database } => {
            let result = connection
                .list_schemas(database)
                .await
                .map_err(|e| e.to_string());
            emitter.emit(Event::Schemas {
                conn,
                request: *request,
                database: database.clone(),
                result,
            });
        }
        ConnCommand::ListObjects { request, database } => {
            let result = connection
                .list_objects(database)
                .await
                .map_err(|e| e.to_string());
            emitter.emit(Event::Objects {
                conn,
                request: *request,
                database: database.clone(),
                result,
            });
        }
        ConnCommand::SelectPage { request, query } => {
            let mut query = query.clone();
            if query.key.is_empty() {
                query.key = page_key(connection, &query).await;
            }
            let started = Instant::now();
            // The cancel may have stopped reading the key instead.
            let result = if *lock(&link.stopped) == Some(*request) {
                Err(CANCELLED.to_owned())
            } else {
                connection
                    .select_page(&query)
                    .await
                    .map(|page| (page, started.elapsed()))
                    .map_err(|e| e.to_string())
            };
            emitter.emit(Event::Page {
                conn,
                request: *request,
                result,
            });
        }
        ConnCommand::LoadCompletions { request, database } => {
            let result = connection
                .database_columns(database)
                .await
                .map_err(|e| e.to_string());
            emitter.emit(Event::Completions {
                conn,
                request: *request,
                database: database.clone(),
                result,
            });
        }
        ConnCommand::ApplyEdits {
            request,
            database,
            statements,
            checks,
        } => {
            let result = if link.read_only {
                Err(EditError::Other(READ_ONLY.into()))
            } else if let Some(Err(error)) = match database {
                Some(database) => Some(connection.use_database(database).await),
                None => None,
            } {
                Err(EditError::Other(error.to_string()))
            } else {
                if let Some(log) = &link.log {
                    for sql in statements {
                        log.write(sql, link.syntax);
                    }
                }
                apply_edits(connection, statements, checks, link).await
            };
            emitter.emit(Event::EditsApplied {
                conn,
                request: *request,
                result,
            });
        }
        ConnCommand::LoadStructure {
            request,
            database,
            name,
            kind,
        } => {
            let result = load_structure(connection, database, name, *kind)
                .await
                .map_err(|e| e.to_string());
            emitter.emit(Event::Structure {
                conn,
                request: *request,
                result,
            });
        }
        ConnCommand::LoadDiagram { request, database } => {
            let result = connection
                .database_tables(database)
                .await
                .map(|tables| Diagram::new(database, tables))
                .map_err(|e| e.to_string());
            emitter.emit(Event::Diagram {
                conn,
                request: *request,
                result,
            });
        }
        ConnCommand::EndTransaction { request, commit } => {
            let result = match connection.transaction() {
                // Nothing to end: the server may have ended it already.
                None => Ok(()),
                Some(_) => {
                    let sql = if *commit { "COMMIT" } else { "ROLLBACK" };
                    if let Some(log) = &link.log {
                        log.write(sql, link.syntax);
                    }
                    end_transaction(connection, sql).await
                }
            };
            emitter.emit(Event::TransactionEnded {
                conn,
                request: *request,
                commit: *commit,
                result,
            });
        }
        ConnCommand::Execute {
            request,
            database,
            statements,
            max_rows,
            user,
        } => {
            let run = Run {
                conn,
                request: *request,
                cancelled: &link.cancelled,
                read_only: link.read_only,
                user: *user,
                log: link.log.as_ref(),
                emitter,
                link,
            };
            run.execute(connection, database.as_deref(), statements, *max_rows)
                .await;
        }
    }
}

/// How deep transactions of SQL Server can be in each other.
const MAX_NESTED: usize = 32;

/// Ends the open transaction with `sql`. In SQL Server a `COMMIT` ends only
/// the innermost `BEGIN TRANSACTION`, so it goes on until the transaction is
/// gone.
async fn end_transaction(connection: &mut dyn Connection, sql: &str) -> Result<(), String> {
    let open = connection.transaction();
    for _ in 0..MAX_NESTED {
        connection
            .execute(sql, 0)
            .await
            .map_err(|e| e.to_string())?;
        if open.is_none() || connection.transaction() != open {
            break;
        }
    }
    Ok(())
}

/// The primary key the pages of `query` are sorted by; none for a view, a
/// table without one, or where it cannot be read.
async fn page_key(connection: &mut dyn Connection, query: &PageQuery) -> Vec<String> {
    match connection
        .table_indexes(&query.database, &query.table)
        .await
    {
        Ok(indexes) => crate::edit::primary_key(&TableStructure {
            indexes,
            ..TableStructure::default()
        })
        .unwrap_or_default(),
        Err(error) => {
            tracing::debug!("the key of {} could not be read: {error}", query.table);
            Vec::new()
        }
    }
}

/// The savepoint edits run after in an open transaction.
const EDITS: &str = "sondasql_edits";

/// Runs `statements` in a transaction; each must change exactly one row.
/// In manual commit mode, without autocommit or with a transaction open, they join it after
/// a savepoint instead: a failure rolls back to it, and a success stays
/// in the transaction until it is committed.
async fn apply_edits(
    connection: &mut dyn Connection,
    statements: &[String],
    checks: &[EditCheck],
    link: &Link,
) -> Result<usize, EditError> {
    let other = |e: crate::Error| EditError::Other(e.to_string());
    let joined = link.manual.load(Ordering::SeqCst)
        || !connection.autocommit()
        || connection.transaction().is_some();
    if joined {
        let begun = connection.transaction().is_none();
        if begun {
            connection.execute("BEGIN", 0).await.map_err(other)?;
        }
        let before = connection.transaction();
        connection
            .execute(&format!("SAVEPOINT {EDITS}"), 0)
            .await
            .map_err(other)?;
        let failure = edit_rows(connection, statements, checks).await;
        if let (true, Some(failure)) = (begun, &failure) {
            // Nothing else is in the transaction: it does not stay open.
            if let Err(error) = connection.execute("ROLLBACK", 0).await {
                tracing::error!("rolling back the edits failed: {error}");
            }
            return Err(failure.clone());
        }
        let end = match failure {
            None => format!("RELEASE SAVEPOINT {EDITS}"),
            Some(_) => format!("ROLLBACK TO SAVEPOINT {EDITS}"),
        };
        if let Err(error) = connection.execute(&end, 0).await {
            tracing::error!("ending the savepoint of the edits failed: {error}");
            return Err(failure.unwrap_or_else(|| other(error)));
        }
        if let Some(failure) = failure {
            if connection
                .execute(&format!("RELEASE SAVEPOINT {EDITS}"), 0)
                .await
                .is_err()
            {
                tracing::warn!("releasing the savepoint of failed edits failed");
            }
            return Err(failure);
        }
        if connection.transaction() == before {
            let rows = u32::try_from(statements.len()).unwrap_or(u32::MAX);
            link.changes.fetch_add(rows, Ordering::SeqCst);
        }
        return Ok(statements.len());
    }
    connection.execute("BEGIN", 0).await.map_err(other)?;
    if let Some(failure) = edit_rows(connection, statements, checks).await {
        if let Err(error) = connection.execute("ROLLBACK", 0).await {
            tracing::error!("rolling back the edits failed: {error}");
        }
        return Err(failure);
    }
    connection.execute("COMMIT", 0).await.map_err(other)?;
    Ok(statements.len())
}

/// Reads the cells of `check` again; the failure if they are not what they
/// were. A row that is gone is left to its statement, which changes none.
async fn edit_check(connection: &mut dyn Connection, check: &EditCheck) -> Option<EditError> {
    let index = check.index;
    let mut outcomes = match connection.execute(&check.sql, 2).await {
        Ok(outcomes) => outcomes,
        Err(error) => {
            return Some(EditError::Statement {
                index,
                message: error.to_string(),
            })
        }
    };
    outcomes.retain(|o| matches!(o, QueryOutcome::Rows { .. }));
    let Some(QueryOutcome::Rows { mut rows, .. }) = outcomes.pop() else {
        return None;
    };
    let row = rows.rows.pop()?;
    let changed = row
        .iter()
        .zip(&check.values)
        .position(|(now, was)| !crate::edit::same(now, was))?;
    Some(EditError::Changed {
        index,
        column: rows.columns.get(changed)?.name.clone(),
        now: (!row[changed].is_null()).then(|| row[changed].to_cell_text(SHOWN_CHARS)),
    })
}

/// How much of a changed value an error shows.
const SHOWN_CHARS: usize = 80;

/// Runs the statements of edits, after their checks; the failure of the
/// first that did not change exactly one row.
async fn edit_rows(
    connection: &mut dyn Connection,
    statements: &[String],
    checks: &[EditCheck],
) -> Option<EditError> {
    for check in checks {
        let failure = edit_check(connection, check).await;
        if failure.is_some() {
            return failure;
        }
    }
    for (index, sql) in statements.iter().enumerate() {
        let failure = match connection.execute(sql, 0).await {
            // A trigger can say something, or even send rows.
            Ok(outcomes) => match outcomes
                .into_iter()
                .filter(|o| matches!(o, QueryOutcome::Affected { .. }))
                .collect::<Vec<_>>()
                .as_slice()
            {
                [QueryOutcome::Affected { rows: 1, .. }] => None,
                [QueryOutcome::Affected { rows, .. }] => {
                    Some(EditError::RowCount { index, rows: *rows })
                }
                _ => Some(EditError::RowCount { index, rows: 0 }),
            },
            Err(error) => Some(EditError::Statement {
                index,
                message: error.to_string(),
            }),
        };
        if failure.is_some() {
            return failure;
        }
    }
    None
}

/// What the Structure tab shows of an object: tables have everything,
/// views columns and the statement, routines only the statement.
async fn load_structure(
    connection: &mut dyn Connection,
    database: &str,
    name: &str,
    kind: ObjectKind,
) -> Result<TableStructure, crate::Error> {
    let mut structure = TableStructure::default();
    if matches!(kind, ObjectKind::Table | ObjectKind::View) {
        structure.columns = connection.table_columns(database, name).await?;
    }
    if kind == ObjectKind::Table {
        structure.indexes = connection.table_indexes(database, name).await?;
        structure.foreign_keys = connection.table_foreign_keys(database, name).await?;
        structure.triggers = connection.table_triggers(database, name).await?;
        // Without them the structure is still whole; a server may not let
        // the user read the other tables.
        structure.referenced_by = match connection.table_references(database, name).await {
            Ok(keys) => keys,
            Err(error) => {
                tracing::warn!(%error, "the references of a table could not be read");
                Vec::new()
            }
        };
    }
    structure.create_statement = connection.create_statement(database, name, kind).await?;
    Ok(structure)
}

/// One [`ConnCommand::Execute`] in progress.
struct Run<'a> {
    conn: ConnId,
    request: RequestId,
    cancelled: &'a AtomicBool,
    read_only: bool,
    /// The statements are the user's, see [`Command::Execute`].
    user: bool,
    log: Option<&'a crate::log::QueryLog>,
    emitter: &'a Emitter,
    link: &'a Arc<Link>,
}

impl Run<'_> {
    /// The run was cancelled, by its request or with whatever runs.
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst) || *lock(&self.link.stopped) == Some(self.request)
    }

    async fn execute(
        &self,
        connection: &mut dyn Connection,
        database: Option<&str>,
        statements: &[String],
        max_rows: usize,
    ) {
        let mut stopped = false;
        if let Some(database) = database {
            if let Err(error) = connection.use_database(database).await {
                self.statement(0, Err(error.to_string()));
                stopped = true;
            }
        }
        for (index, sql) in statements.iter().enumerate() {
            if stopped || self.is_cancelled() {
                break;
            }
            let started = Instant::now();
            let syntax = self.link.syntax;
            let control = crate::sql::run::transaction_control_in(sql, syntax);
            let writes = !crate::sql::run::reads_only(sql, syntax);
            let begins = control.is_some() || crate::sql::run::begins_transaction(sql, syntax);
            let result = if self.read_only && writes {
                Err(READ_ONLY.to_owned())
            } else if let Err(error) = self.begin(connection, begins, writes).await {
                Err(error)
            } else {
                if let Some(log) = self.log {
                    log.write(sql, syntax);
                }
                let before = connection.transaction();
                let running = connection.execute(sql, max_rows);
                let outcome = match self.link.query_timeout {
                    0 => running.await,
                    seconds => {
                        tokio::pin!(running);
                        let limit = Duration::from_secs(u64::from(seconds)) + TIMEOUT_GRACE;
                        tokio::select! {
                            outcome = &mut running => outcome,
                            () = tokio::time::sleep(limit) => {
                                self.time_out(index, seconds);
                                running.await
                            }
                        }
                    }
                };
                self.follow(
                    before,
                    connection.transaction(),
                    control,
                    writes && outcome.is_ok(),
                    outcome.is_ok(),
                );
                if outcome.is_err() && !self.is_cancelled() {
                    // What a batch gave before its error is not lost.
                    let partial = connection.take_partial();
                    if !partial.is_empty() {
                        self.statement(index, Ok((partial, started.elapsed())));
                    }
                }
                outcome
                    .map(|outcomes| (outcomes, started.elapsed()))
                    .map_err(|e| e.to_string())
            };
            // The server ends a statement stopped by a cancel with an error
            // (1317 "Query execution was interrupted"). That is the cancel
            // the user asked for, not a mistake in the statement, so it is
            // reported only as the cancel of the whole run.
            if result.is_err() && self.is_cancelled() {
                break;
            }
            stopped = result.is_err();
            self.statement(index, result);
        }
        self.emitter.emit(Event::Executed {
            conn: self.conn,
            request: self.request,
            cancelled: self.is_cancelled(),
        });
    }

    /// In manual commit mode a statement of the user that changes something
    /// starts a transaction first, unless one is open.
    async fn begin(
        &self,
        connection: &mut dyn Connection,
        begins: bool,
        writes: bool,
    ) -> Result<(), String> {
        let starts = self.user
            && writes
            && !begins
            && self.link.manual.load(Ordering::SeqCst)
            && connection.transaction().is_none();
        if !starts {
            return Ok(());
        }
        if let Some(log) = self.log {
            log.write("BEGIN", self.link.syntax);
        }
        connection
            .execute("BEGIN", 0)
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    }

    /// Counts a statement that `changed` something in the transaction,
    /// which was `before` and is `after` it ran, and tells when the server
    /// closed a transaction with changes by itself.
    fn follow(
        &self,
        before: Option<u64>,
        after: Option<u64>,
        control: Option<crate::sql::run::TransactionControl>,
        changed: bool,
        ok: bool,
    ) {
        let changes = &self.link.changes;
        let had = changes.load(Ordering::SeqCst) > 0;
        if before.is_some() && before != after {
            if had && control.is_none() {
                self.emitter.emit(Event::TransactionClosed {
                    conn: self.conn,
                    committed: ok,
                });
            } else if had && after.is_some() {
                // MySQL commits a transaction when another begins.
                self.emitter.emit(Event::TransactionClosed {
                    conn: self.conn,
                    committed: true,
                });
            }
            changes.store(0, Ordering::SeqCst);
        }
        if after.is_some() && changed && control.is_none() {
            changes.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// The statement ran past the query timeout: it is cancelled like a
    /// cancel of the user would, and given up if it does not end then.
    fn time_out(&self, index: usize, seconds: u32) {
        tracing::warn!(
            conn = self.conn,
            seconds,
            "a statement ran past the query timeout"
        );
        self.emitter.emit(Event::StatementTimedOut {
            conn: self.conn,
            request: self.request,
            index,
            seconds,
        });
        let link = self.link;
        let server_id = link.server_id.load(Ordering::SeqCst);
        if let (Some(stopper), true) = (&link.stopper, server_id != 0) {
            let task = stopper(server_id);
            let mut cancels = lock(&link.cancels);
            cancels.retain(|task| !task.is_finished());
            cancels.push(task);
        }
        let busy = link.busy.load(Ordering::SeqCst);
        if busy != 0 {
            let link = link.clone();
            tokio::spawn(async move {
                tokio::time::sleep(CANCEL_GRACE).await;
                if link.busy.load(Ordering::SeqCst) == busy {
                    tracing::warn!("a statement goes on after the cancel of its timeout");
                    link.abort.send_replace(busy);
                }
            });
        }
    }

    fn statement(&self, index: usize, result: Result<(Vec<QueryOutcome>, Duration), String>) {
        self.emitter.emit(Event::Statement {
            conn: self.conn,
            request: self.request,
            index,
            result,
        });
    }
}

/// Commands that need no open connection. Connection commands are
/// dispatched to their queue and never reach this function.
async fn handle(
    command: Command,
    drivers: &Drivers,
    secrets: Arc<dyn SecretStore>,
) -> Option<Event> {
    let event = match command {
        Command::TestConnection {
            request,
            driver,
            params,
        } => Event::ConnectionTested {
            request,
            result: test_connection(drivers, &driver, &params).await,
        },
        Command::SshHostKey {
            request,
            host,
            port,
        } => Event::SshHostKey {
            request,
            result: crate::ssh::host_key(&host, port).await,
        },
        Command::LoadPassword { session } => {
            let id = session.clone();
            let result = blocking(move || secrets.get(&id)).await;
            Event::PasswordLoaded { session, result }
        }
        Command::StorePassword { session, password } => {
            let id = session.clone();
            let result = blocking(move || match password {
                Some(password) => secrets.set(&id, &password),
                None => secrets.delete(&id),
            })
            .await;
            Event::PasswordStored { session, result }
        }
        Command::Connect { .. }
        | Command::Disconnect { .. }
        | Command::Shutdown
        | Command::ListDatabases { .. }
        | Command::ListObjects { .. }
        | Command::ListSchemas { .. }
        | Command::SelectPage { .. }
        | Command::Execute { .. }
        | Command::LoadStructure { .. }
        | Command::LoadDiagram { .. }
        | Command::ApplyEdits { .. }
        | Command::LoadCompletions { .. }
        | Command::Cancel { .. }
        | Command::SetManualCommit { .. }
        | Command::EndTransaction { .. }
        | Command::Export { .. }
        | Command::Copy { .. }
        | Command::CompareData { .. }
        | Command::CancelExport { .. }
        | Command::Import { .. }
        | Command::ImportCsv { .. }
        | Command::CancelImport { .. } => return None,
    };
    Some(event)
}

/// Where the connections of one session go: straight to the server, or
/// through an SSH tunnel. The tunnel opens with the first connection and
/// serves the others too (cancels, exports, imports); it closes when the
/// last of them lets go of the route, and opens anew if it broke.
struct Route {
    params: ConnectParams,
    tunnel: tokio::sync::Mutex<Option<Tunnel>>,
}

impl Route {
    fn new(params: ConnectParams) -> Arc<Self> {
        Arc::new(Self {
            params,
            tunnel: tokio::sync::Mutex::new(None),
        })
    }

    /// The parameters a driver connects with.
    async fn params(&self) -> Result<ConnectParams, String> {
        let Some(ssh) = &self.params.ssh else {
            return Ok(self.params.clone());
        };
        let mut tunnel = self.tunnel.lock().await;
        if tunnel.as_ref().is_none_or(Tunnel::is_closed) {
            // A broken tunnel is closed before the new one opens.
            *tunnel = None;
            *tunnel = Some(Tunnel::open(ssh, &self.params.host, self.params.port).await?);
        }
        let port = tunnel.as_ref().map_or(0, Tunnel::port);
        Ok(ConnectParams {
            host: "127.0.0.1".into(),
            port,
            ssh: None,
            tls_host: Some(self.params.host.trim().to_owned()),
            ..self.params.clone()
        })
    }
}

async fn connect(
    drivers: &Drivers,
    driver: &str,
    route: &Route,
) -> Result<Box<dyn Connection>, String> {
    let driver = drivers
        .find(driver)
        .ok_or_else(|| format!("unknown database type {driver}"))?;
    let params = route.params().await?;
    let mut connection = driver.connect(&params).await.map_err(|e| e.to_string())?;
    let script = params.setup.startup_script.trim();
    if !script.is_empty() {
        startup_script(connection.as_mut(), driver.dialect(), script)
            .await
            .map_err(|e| format!("{script}: {e}"))?;
    }
    Ok(connection)
}

/// Runs the statements of the file `path` on a new connection.
async fn startup_script(
    connection: &mut dyn Connection,
    dialect: &dyn crate::edit::Dialect,
    path: &str,
) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    for statement in crate::sql::split::split_with(&text, dialect.syntax()) {
        connection
            .execute(&statement.text, 0)
            .await
            .map_err(|e| format!("line {}: {e}", statement.line + 1))?;
    }
    Ok(())
}

async fn test_connection(
    drivers: &Drivers,
    driver: &str,
    params: &ConnectParams,
) -> Result<ServerInfo, String> {
    let route = Route::new(params.clone());
    let connection = connect(drivers, driver, &route).await?;
    let info = connection.server_info().clone();
    if let Err(error) = connection.close().await {
        tracing::debug!("closing the test connection failed: {error}");
    }
    Ok(info)
}

/// An export in progress, for cancelling it.
struct RunningJob {
    driver: String,
    route: Arc<Route>,
    cancelled: Arc<AtomicBool>,
    /// Server-side id of the export's own connection (0 before).
    server_id: AtomicU64,
    /// The other side of a copy.
    target: Option<Arc<RunningJob>>,
}

type Jobs = Arc<std::sync::Mutex<HashMap<RequestId, Arc<RunningJob>>>>;

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// One export: its own connection, the file, progress events, and the
/// file removed again if the export does not finish.
async fn export(
    drivers: Drivers,
    request: RequestId,
    job: ExportJob,
    path: PathBuf,
    running: Arc<RunningJob>,
    exports: Jobs,
    emitter: Emitter,
) {
    let failed = |e: std::io::Error| ExportError::Failed(format!("{}: {e}", path.display()));
    // A file that is there already stays until the new one is complete.
    let part = crate::config::temporary_beside(&path);
    let result = async {
        let mut connection = connect(&drivers, &running.driver, &running.route)
            .await
            .map_err(ExportError::Failed)?;
        running
            .server_id
            .store(connection.connection_id(), Ordering::SeqCst);
        let dialect = drivers
            .find(&running.driver)
            .map(|driver| driver.dialect())
            .ok_or_else(|| {
                ExportError::Failed(format!("unknown database type {}", running.driver))
            })?;
        let file = crate::private::create_like(&part, &path).map_err(failed)?;
        let mut out = std::io::BufWriter::new(file);
        let mut progress = |progress| emitter.emit(Event::ExportProgress { request, progress });
        let result = dump::run(
            connection.as_mut(),
            dialect,
            &job,
            &mut out,
            &mut progress,
            &running.cancelled,
        )
        .await;
        if let Err(error) = connection.close().await {
            tracing::debug!("closing the export connection failed: {error}");
        }
        let summary = result?;
        let file = out.into_inner().map_err(|e| failed(e.into_error()))?;
        file.sync_all().map_err(failed)?;
        drop(file);
        std::fs::rename(&part, &path).map_err(failed)?;
        Ok(summary)
    }
    .await;
    if result.is_err() {
        // Half a file would look like a whole one.
        let _ = std::fs::remove_file(&part);
    }
    lock(&exports).remove(&request);
    emitter.emit(Event::Exported {
        request,
        cancelled: matches!(result, Err(ExportError::Cancelled)),
        result: result.map_err(|e| e.to_string()),
    });
}

/// A job with connections of its own like `source` and `target`.
fn two_sides(source: &ConnHandle, target: &ConnHandle) -> Arc<RunningJob> {
    let cancelled: Arc<AtomicBool> = Arc::default();
    let side = |handle: &ConnHandle, target| {
        Arc::new(RunningJob {
            driver: handle.driver.clone(),
            route: handle.route.clone(),
            cancelled: cancelled.clone(),
            server_id: AtomicU64::new(0),
            target,
        })
    };
    side(source, Some(side(target, None)))
}

/// Opens the connections of both sides of `running`: the one read from,
/// then the other.
async fn open_sides(
    drivers: &Drivers,
    running: &RunningJob,
) -> Result<(Box<dyn Connection>, Box<dyn Connection>), String> {
    let mut sides = Vec::new();
    let target = running.target.as_ref().expect("a job with two sides");
    for side in [running, target] {
        let connection = connect(drivers, &side.driver, &side.route).await?;
        side.server_id
            .store(connection.connection_id(), Ordering::SeqCst);
        sides.push(connection);
    }
    let (to, from) = (sides.pop(), sides.pop());
    Ok((from.expect("opened"), to.expect("opened")))
}

/// One comparison of the rows of two tables.
async fn compare_data(
    drivers: Drivers,
    request: RequestId,
    job: CompareJob,
    path: Option<PathBuf>,
    running: Arc<RunningJob>,
    exports: Jobs,
    emitter: Emitter,
) {
    let part = path.as_deref().map(crate::config::temporary_beside);
    let result = async {
        let target = running.target.as_ref().expect("a comparison has two sides");
        if running.driver != target.driver {
            return Err("both connections need the same type of database".into());
        }
        let driver = drivers
            .find(&running.driver)
            .ok_or_else(|| format!("unknown database type {}", running.driver))?;
        let mut file = match (&path, &part) {
            (Some(path), Some(part)) => {
                let file = crate::private::create_like(part, path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                Some(std::io::BufWriter::new(file))
            }
            _ => None,
        };
        let (mut from, mut to) = open_sides(&drivers, &running).await?;
        let mut progress = |progress| emitter.emit(Event::ExportProgress { request, progress });
        let result = data_compare::run(
            from.as_mut(),
            to.as_mut(),
            driver.dialect(),
            &job,
            file.as_mut().map(|f| f as &mut (dyn std::io::Write + Send)),
            &mut progress,
            &running.cancelled,
        )
        .await;
        for side in [from, to] {
            if let Err(error) = side.close().await {
                tracing::debug!("closing a connection of the comparison failed: {error}");
            }
        }
        let comparison = result?;
        if let (Some(file), Some(path), Some(part)) = (file, &path, &part) {
            let failed = |e: std::io::Error| format!("{}: {e}", path.display());
            let file = file.into_inner().map_err(|e| failed(e.into_error()))?;
            file.sync_all().map_err(failed)?;
            drop(file);
            std::fs::rename(part, path).map_err(failed)?;
        }
        Ok(comparison)
    }
    .await;
    if let (true, Some(part)) = (result.is_err(), &part) {
        let _ = std::fs::remove_file(part);
    }
    lock(&exports).remove(&request);
    emitter.emit(Event::DataCompared {
        request,
        cancelled: result.is_err() && running.cancelled.load(Ordering::SeqCst),
        result,
    });
}

/// One copy of tables: a connection of its own on each side.
async fn copy_tables(
    drivers: Drivers,
    request: RequestId,
    job: CopyJob,
    running: Arc<RunningJob>,
    exports: Jobs,
    emitter: Emitter,
) {
    let result = async {
        let target = running.target.as_ref().expect("a copy has two sides");
        if target.route.params.read_only {
            return Err(CopyError::because(READ_ONLY));
        }
        if running.driver != target.driver {
            return Err(CopyError::because(
                "both connections need the same type of database",
            ));
        }
        let driver = drivers.find(&running.driver).ok_or_else(|| {
            CopyError::because(format!("unknown database type {}", running.driver))
        })?;
        if driver.kind() == crate::DriverKind::File
            && copy::same_file(&running.route.params.host, &target.route.params.host)
        {
            return Err(CopyError::because(
                "the tables would be copied onto themselves",
            ));
        }
        let (from, to) = open_sides(&drivers, &running)
            .await
            .map_err(CopyError::because)?;
        let progress = {
            let emitter = emitter.clone();
            move |progress| emitter.emit(Event::ExportProgress { request, progress })
        };
        copy::run(
            from,
            to,
            driver.dialect(),
            job,
            progress,
            running.cancelled.clone(),
        )
        .await
    }
    .await;
    lock(&exports).remove(&request);
    let mut collations = Vec::new();
    let (result, cancelled) = match result {
        Ok(summary) => (Ok(summary), false),
        Err(CopyError::Failed(issue)) => (Err(issue), false),
        Err(CopyError::Collations(changes)) => {
            let issue = ImportIssue {
                line: None,
                statement: None,
                message: changes.first().map_or_else(String::new, |c| {
                    copy::unknown_collation(&c.from, &c.objects)
                }),
            };
            collations = changes;
            (Err(issue), false)
        }
        Err(CopyError::Cancelled) => (
            Err(ImportIssue {
                line: None,
                statement: None,
                message: "cancelled".into(),
            }),
            true,
        ),
    };
    emitter.emit(Event::Copied {
        request,
        result,
        cancelled,
        collations,
    });
}

/// What an import runs: an SQL script, or the rows of a CSV or Excel file.
enum ImportJob {
    Sql(ImportOptions),
    Csv(CsvImport),
}

/// Starts an import on a connection of its own, like the connection
/// `conn`.
#[allow(clippy::too_many_arguments)]
fn start_import(
    connections: &HashMap<ConnId, ConnHandle>,
    conn: ConnId,
    request: RequestId,
    path: PathBuf,
    job: ImportJob,
    drivers: &Drivers,
    exports: &Jobs,
    tasks: &mut JoinSet<()>,
    emitter: &Emitter,
) {
    let Some(handle) = connections.get(&conn) else {
        emitter.emit(Event::Imported {
            request,
            result: Err(ImportIssue {
                line: None,
                statement: None,
                message: NOT_CONNECTED.into(),
            }),
            cancelled: false,
        });
        return;
    };
    let running = Arc::new(RunningJob {
        driver: handle.driver.clone(),
        route: handle.route.clone(),
        cancelled: Arc::default(),
        server_id: AtomicU64::new(0),
        target: None,
    });
    lock(exports).insert(request, running.clone());
    tasks.spawn(import_file(
        drivers.clone(),
        request,
        path,
        job,
        running,
        exports.clone(),
        emitter.clone(),
    ));
}

/// One import: its own connection, the file read in chunks, progress
/// events.
async fn import_file(
    drivers: Drivers,
    request: RequestId,
    path: PathBuf,
    job: ImportJob,
    running: Arc<RunningJob>,
    exports: Jobs,
    emitter: Emitter,
) {
    let failed = |message: String| {
        ImportError::Failed(ImportIssue {
            line: None,
            statement: None,
            message,
        })
    };
    let result = async {
        // An import writes; a read-only session does not try.
        if running.route.params.read_only {
            return Err(failed(READ_ONLY.into()));
        }
        let unread = |e: std::io::Error| failed(format!("{}: {e}", path.display()));
        let source = import::Source::open(&path).map_err(unread)?;
        let mut connection = connect(&drivers, &running.driver, &running.route)
            .await
            .map_err(failed)?;
        running
            .server_id
            .store(connection.connection_id(), Ordering::SeqCst);
        let mut progress = |progress| emitter.emit(Event::ImportProgress { request, progress });
        let result = match &job {
            ImportJob::Sql(options) => {
                let options = ImportOptions {
                    syntax: drivers
                        .find(&running.driver)
                        .map_or_else(Default::default, |driver| driver.dialect().syntax()),
                    ..options.clone()
                };
                import::run(
                    connection.as_mut(),
                    source,
                    &options,
                    &mut progress,
                    &running.cancelled,
                )
                .await
            }
            ImportJob::Csv(plan) => match drivers.find(&running.driver) {
                Some(driver) => {
                    csv_import::run_file(
                        connection.as_mut(),
                        driver.dialect(),
                        &path,
                        source,
                        plan,
                        &mut progress,
                        &running.cancelled,
                    )
                    .await
                }
                None => Err(failed(format!("unknown database type {}", running.driver))),
            },
        };
        if let Err(error) = connection.close().await {
            tracing::debug!("closing the import connection failed: {error}");
        }
        result
    }
    .await;
    lock(&exports).remove(&request);
    let (result, cancelled) = match result {
        Ok(summary) => (Ok(summary), false),
        Err(ImportError::Cancelled) => (
            Err(ImportIssue {
                line: None,
                statement: None,
                message: "cancelled".into(),
            }),
            true,
        ),
        Err(ImportError::Failed(issue)) => (Err(issue), false),
    };
    emitter.emit(Event::Imported {
        request,
        result,
        cancelled,
    });
}

/// Runs a blocking call (the password store) off the runtime's threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::secrets::MemoryStore;
    use crate::TlsMode;

    fn worker() -> (Worker, Arc<AtomicUsize>) {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        let drivers = crate::drivers::tests::drivers();
        let secrets = Arc::new(MemoryStore::default());
        let worker = Worker::start_polled(drivers, secrets, move || {
            counter.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        (worker, wakes)
    }

    #[test]
    fn stores_loads_and_deletes_passwords() {
        let (worker, wakes) = worker();
        let session = "s1".to_owned();
        worker.send(Command::StorePassword {
            session: session.clone(),
            password: Some("pw".into()),
        });
        assert_eq!(
            worker.wait(),
            Event::PasswordStored {
                session: session.clone(),
                result: Ok(())
            }
        );
        worker.send(Command::LoadPassword {
            session: session.clone(),
        });
        assert_eq!(
            worker.wait(),
            Event::PasswordLoaded {
                session: session.clone(),
                result: Ok(Some("pw".into()))
            }
        );
        worker.send(Command::StorePassword {
            session: session.clone(),
            password: None,
        });
        worker.wait();
        worker.send(Command::LoadPassword {
            session: session.clone(),
        });
        assert_eq!(
            worker.wait(),
            Event::PasswordLoaded {
                session,
                result: Ok(None)
            }
        );
        // The UI is woken right after each event is queued.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while wakes.load(Ordering::SeqCst) < 4 && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn failed_connection_test_reports_an_error() {
        let (worker, _) = worker();
        let params = ConnectParams {
            host: "127.0.0.1".into(),
            port: 9,
            user: "root".into(),
            password: String::new(),
            database: None,
            tls: TlsMode::Disabled,
            read_only: false,
            ..ConnectParams::default()
        };
        worker.send(Command::TestConnection {
            request: 7,
            driver: "a".into(),
            params: params.clone(),
        });
        match worker.wait() {
            Event::ConnectionTested { request, result } => {
                assert_eq!(request, 7);
                assert!(result.is_err());
            }
            other => panic!("unexpected {other:?}"),
        }
        worker.send(Command::TestConnection {
            request: 8,
            driver: "nope".into(),
            params,
        });
        assert_eq!(
            worker.wait(),
            Event::ConnectionTested {
                request: 8,
                result: Err("unknown database type nope".into())
            }
        );
    }

    #[test]
    fn failed_connect_and_closed_connections_report_errors() {
        let (worker, _) = worker();
        worker.send(Command::Connect {
            conn: 1,
            driver: "a".into(),
            params: ConnectParams {
                host: "127.0.0.1".into(),
                port: 9,
                user: "root".into(),
                password: String::new(),
                database: None,
                tls: TlsMode::Disabled,
                read_only: false,
                ..ConnectParams::default()
            },
        });
        match worker.wait() {
            Event::Connected { conn: 1, result } => assert!(result.is_err()),
            other => panic!("unexpected {other:?}"),
        }

        worker.send(Command::ListDatabases {
            conn: 42,
            request: 3,
        });
        assert_eq!(
            worker.wait(),
            Event::Databases {
                conn: 42,
                request: 3,
                result: Err(NOT_CONNECTED.into())
            }
        );
        worker.send(Command::Disconnect { conn: 1 });
        worker.send(Command::ListObjects {
            conn: 1,
            request: 4,
            database: "db".into(),
        });
        assert_eq!(
            worker.wait(),
            Event::Objects {
                conn: 1,
                request: 4,
                database: "db".into(),
                result: Err(NOT_CONNECTED.into())
            }
        );
    }

    #[test]
    fn execute_on_a_closed_connection_reports_and_finishes() {
        let (worker, _) = worker();
        worker.send(Command::Execute {
            conn: 9,
            request: 1,
            database: None,
            statements: vec!["SELECT 1".into()],
            max_rows: 10,
            user: false,
        });
        assert_eq!(
            worker.wait(),
            Event::Statement {
                conn: 9,
                request: 1,
                index: 0,
                result: Err(NOT_CONNECTED.into())
            }
        );
        assert_eq!(
            worker.wait(),
            Event::Executed {
                conn: 9,
                request: 1,
                cancelled: false
            }
        );
        // Cancelling a connection that is not open does nothing.
        worker.send(Command::Cancel {
            conn: 9,
            request: None,
        });
    }

    #[test]
    fn events_go_to_the_sink() {
        let (tx, rx) = mpsc::channel();
        let worker = Worker::start(
            crate::drivers::tests::drivers(),
            Arc::new(MemoryStore::default()),
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();
        worker.send(Command::ListDatabases {
            conn: 5,
            request: 6,
        });
        let event = rx.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!(
            event,
            Event::Databases {
                conn: 5,
                request: 6,
                result: Err(NOT_CONNECTED.into())
            }
        );
        assert_eq!(worker.events().count(), 0);
    }

    #[test]
    fn exports_need_an_open_connection() {
        let (worker, _) = worker();
        let dir = std::env::temp_dir().join(format!("sondasql-export-{}", std::process::id()));
        let path = dir.join("dump.sql");
        worker.send(Command::Export {
            conn: 3,
            request: 9,
            job: ExportJob::Sql {
                database: "db".into(),
                options: crate::dump::DumpOptions::default(),
            },
            path: path.clone(),
        });
        assert_eq!(
            worker.wait(),
            Event::Exported {
                request: 9,
                result: Err(NOT_CONNECTED.into()),
                cancelled: false
            }
        );
        assert!(!path.exists());
        // Cancelling an export that does not run does nothing.
        worker.send(Command::CancelExport { request: 9 });
        let command: Command = serde_json::from_str(
            r#"{"type":"export","conn":1,"request":2,"path":"C:/x.sql",
                "job":{"kind":"csv","database":"db","table":"t","options":{}}}"#,
        )
        .unwrap();
        assert!(matches!(command, Command::Export { request: 2, .. }));
    }

    #[test]
    fn commands_and_events_as_json() {
        let command: Command = serde_json::from_str(
            r#"{"type":"execute","conn":1,"request":2,"database":null,
                "statements":["SELECT 1"],"maxRows":100}"#,
        )
        .unwrap();
        assert!(matches!(
            command,
            Command::Execute {
                conn: 1,
                request: 2,
                max_rows: 100,
                ..
            }
        ));
        let command: Command = serde_json::from_str(
            r#"{"type":"loadStructure","conn":1,"request":2,"database":"db",
                "name":"t","kind":"table"}"#,
        )
        .unwrap();
        assert!(matches!(
            command,
            Command::LoadStructure {
                kind: ObjectKind::Table,
                ..
            }
        ));
        let command: Command =
            serde_json::from_str(r#"{"type":"loadDiagram","conn":1,"request":2,"database":"db"}"#)
                .unwrap();
        assert!(matches!(command, Command::LoadDiagram { request: 2, .. }));
        assert!(serde_json::from_str::<Command>(r#"{"type":"shutdown"}"#).is_err());
        let command: Command =
            serde_json::from_str(r#"{"type":"setManualCommit","conn":1,"manual":true}"#).unwrap();
        assert!(matches!(
            command,
            Command::SetManualCommit {
                conn: 1,
                manual: true
            }
        ));
        let command: Command = serde_json::from_str(
            r#"{"type":"endTransaction","conn":1,"request":3,"commit":false}"#,
        )
        .unwrap();
        assert!(matches!(
            command,
            Command::EndTransaction { commit: false, .. }
        ));
        let event = serde_json::to_value(Event::Transaction {
            conn: 1,
            open: true,
            changes: 2,
        })
        .unwrap();
        assert_eq!(event["type"], "transaction");
        assert_eq!(event["changes"], 2);
        let event = serde_json::to_value(Event::TransactionLost { conn: 1 }).unwrap();
        assert_eq!(event["type"], "transactionLost");

        let event = serde_json::to_value(Event::Executed {
            conn: 1,
            request: 2,
            cancelled: true,
        })
        .unwrap();
        assert_eq!(event["type"], "executed");
        assert_eq!(event["cancelled"], true);
        let event = serde_json::to_value(Event::EditsApplied {
            conn: 1,
            request: 2,
            result: Err(EditError::RowCount { index: 0, rows: 2 }),
        })
        .unwrap();
        assert_eq!(event["type"], "editsApplied");
        assert_eq!(event["result"]["Err"]["kind"], "rowCount");
        assert_eq!(event["result"]["Err"]["detail"]["rows"], 2);
    }

    /// A server that never answers `SELECT hang` and, on the first
    /// connection only, the list of databases. `SELECT interruptible`
    /// runs until a cancel and then fails as a real server does.
    struct Stuck {
        opened: Arc<AtomicUsize>,
        interrupt: Arc<tokio::sync::Notify>,
        /// Every statement that reached a connection, without the checks
        /// of an idle one.
        seen: Arc<std::sync::Mutex<Vec<String>>>,
    }

    struct StuckConnection {
        number: usize,
        info: ServerInfo,
        interrupt: Arc<tokio::sync::Notify>,
        seen: Arc<std::sync::Mutex<Vec<String>>>,
        /// `BEGIN` opens one, `COMMIT`, `ROLLBACK` and `CREATE` close it.
        transaction: Option<u64>,
        transactions: u64,
        /// `UPDATE drop` or `UPDATE quietly` broke it: everything fails
        /// from then on.
        dead: bool,
    }

    impl crate::Driver for Stuck {
        fn id(&self) -> &'static str {
            "stuck"
        }

        fn name(&self) -> &'static str {
            "Stuck"
        }

        fn default_port(&self) -> u16 {
            1
        }

        fn connect<'a>(
            &'a self,
            _params: &'a ConnectParams,
        ) -> BoxFuture<'a, Result<Box<dyn Connection>, crate::Error>> {
            let number = self.opened.fetch_add(1, Ordering::SeqCst) + 1;
            let interrupt = self.interrupt.clone();
            let seen = self.seen.clone();
            Box::pin(async move {
                let info = ServerInfo {
                    product: crate::Product::MariaDb,
                    version: "11.4.4".into(),
                    version_string: "11.4.4-MariaDB".into(),
                    tls: false,
                };
                Ok(Box::new(StuckConnection {
                    number,
                    info,
                    interrupt,
                    seen,
                    transaction: None,
                    transactions: 0,
                    dead: false,
                }) as Box<dyn Connection>)
            })
        }

        fn dialect(&self) -> &'static dyn crate::edit::Dialect {
            crate::drivers::tests::Unreachable("x").dialect()
        }

        fn cancel<'a>(
            &'a self,
            _params: &'a ConnectParams,
            _connection_id: u64,
        ) -> BoxFuture<'a, Result<(), crate::Error>> {
            // Only `SELECT interruptible` stops; `SELECT hang` ignores the
            // cancel, as a server that does not answer.
            self.interrupt.notify_one();
            Box::pin(async { Ok(()) })
        }
    }

    impl Connection for StuckConnection {
        fn server_info(&self) -> &ServerInfo {
            &self.info
        }

        fn list_databases(&mut self) -> BoxFuture<'_, Result<Vec<String>, crate::Error>> {
            let number = self.number;
            Box::pin(async move {
                if number == 1 {
                    std::future::pending::<()>().await;
                }
                Ok(vec![format!("db{number}")])
            })
        }

        fn list_objects<'a>(
            &'a mut self,
            _database: &'a str,
        ) -> BoxFuture<'a, Result<Vec<DbObject>, crate::Error>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn select_page<'a>(
            &'a mut self,
            _query: &'a PageQuery,
        ) -> BoxFuture<'a, Result<Page, crate::Error>> {
            Box::pin(async { Err(crate::Error::Other("no pages".into())) })
        }

        fn connection_id(&self) -> u64 {
            self.number as u64
        }

        fn transaction(&self) -> Option<u64> {
            self.transaction
        }

        fn use_database<'a>(&'a mut self, _: &'a str) -> BoxFuture<'a, Result<(), crate::Error>> {
            Box::pin(async { Ok(()) })
        }

        fn execute<'a>(
            &'a mut self,
            sql: &'a str,
            max_rows: usize,
        ) -> BoxFuture<'a, Result<Vec<QueryOutcome>, crate::Error>> {
            Box::pin(async move {
                if !self.dead {
                    // The check of an idle connection asks for one row; when it
                    // runs depends on how fast the machine is.
                    if (sql, max_rows) != ("SELECT 1", 1) {
                        lock(&self.seen).push(format!("{}: {sql}", self.number));
                    }
                    match sql {
                        "BEGIN" => {
                            self.transactions += 1;
                            self.transaction = Some(self.transactions);
                        }
                        "COMMIT" | "ROLLBACK" => self.transaction = None,
                        _ if sql.starts_with("CREATE") => self.transaction = None,
                        _ => {}
                    }
                }
                if sql.starts_with("UPDATE one") {
                    return Ok(vec![QueryOutcome::Affected {
                        rows: 1,
                        last_insert_id: None,
                        warnings: 0,
                    }]);
                }
                // The server goes away after it answers.
                if sql == "UPDATE quietly" {
                    self.dead = true;
                    return Ok(Vec::new());
                }
                if sql == "UPDATE drop" || self.dead {
                    self.dead = true;
                    return Err(crate::Error::Connect {
                        address: "127.0.0.1:1".into(),
                        message: "connection reset".into(),
                    });
                }
                if sql == "SELECT fail" {
                    return Err(crate::Error::Server {
                        code: 1064,
                        message: "syntax error".into(),
                    });
                }
                if sql == "SELECT hang" {
                    std::future::pending::<()>().await;
                }
                if sql == "SELECT interruptible" {
                    self.interrupt.notified().await;
                    return Err(crate::Error::Server {
                        code: 1317,
                        message: "Query execution was interrupted".into(),
                    });
                }
                Ok(vec![QueryOutcome::Affected {
                    rows: 0,
                    last_insert_id: None,
                    warnings: 0,
                }])
            })
        }

        fn database_columns<'a>(
            &'a mut self,
            _: &'a str,
        ) -> BoxFuture<'a, Result<Vec<(String, String)>, crate::Error>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn table_columns<'a>(
            &'a mut self,
            _: &'a str,
            _: &'a str,
        ) -> BoxFuture<'a, Result<Vec<crate::ColumnInfo>, crate::Error>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn table_indexes<'a>(
            &'a mut self,
            _: &'a str,
            _: &'a str,
        ) -> BoxFuture<'a, Result<Vec<crate::IndexInfo>, crate::Error>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn table_foreign_keys<'a>(
            &'a mut self,
            _: &'a str,
            _: &'a str,
        ) -> BoxFuture<'a, Result<Vec<crate::ForeignKeyInfo>, crate::Error>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn create_statement<'a>(
            &'a mut self,
            _: &'a str,
            _: &'a str,
            _: ObjectKind,
        ) -> BoxFuture<'a, Result<String, crate::Error>> {
            Box::pin(async { Ok(String::new()) })
        }

        fn close(self: Box<Self>) -> BoxFuture<'static, Result<(), crate::Error>> {
            Box::pin(async { Ok(()) })
        }
    }

    fn stuck_worker() -> (Worker, Arc<AtomicUsize>) {
        stuck_worker_with(crate::SessionSetup::default())
    }

    fn stuck_worker_with(setup: crate::SessionSetup) -> (Worker, Arc<AtomicUsize>) {
        let (worker, opened, _) = stuck_worker_seeing(setup);
        (worker, opened)
    }

    /// Also hands out the statements that reached the connections.
    #[allow(clippy::type_complexity)]
    fn stuck_worker_seeing(
        setup: crate::SessionSetup,
    ) -> (Worker, Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<String>>>) {
        let opened = Arc::new(AtomicUsize::new(0));
        let seen: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let drivers = Drivers::new(vec![Arc::new(Stuck {
            opened: opened.clone(),
            interrupt: Arc::default(),
            seen: seen.clone(),
        })]);
        let worker =
            Worker::start_polled(drivers, Arc::new(MemoryStore::default()), || {}).unwrap();
        worker.send(Command::Connect {
            conn: 1,
            driver: "stuck".into(),
            params: ConnectParams {
                host: "127.0.0.1".into(),
                port: 1,
                user: "u".into(),
                password: String::new(),
                database: None,
                tls: TlsMode::Disabled,
                read_only: false,
                setup,
                ..ConnectParams::default()
            },
        });
        assert!(matches!(
            worker.wait(),
            Event::Connected {
                conn: 1,
                result: Ok(_)
            }
        ));
        (worker, opened, seen)
    }

    #[test]
    fn a_broken_connection_is_opened_again() {
        let (worker, opened) = stuck_worker();
        execute(&worker, 1, "UPDATE drop");
        assert!(matches!(
            worker.wait(),
            Event::Statement {
                result: Err(e),
                ..
            } if e.starts_with(BROKEN)
        ));
        assert!(matches!(worker.wait(), Event::Executed { .. }));
        // The next command finds it broken and opens it again first.
        execute(&worker, 2, "SELECT 2");
        assert_eq!(worker.wait(), Event::Reconnected { conn: 1 });
        assert!(matches!(
            worker.wait(),
            Event::Statement {
                request: 2,
                result: Ok(_),
                ..
            }
        ));
        assert_eq!(opened.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_reading_command_runs_again_on_a_new_connection() {
        let (worker, opened) = stuck_worker();
        // The server goes away unnoticed; the next read fails on the old
        // connection and runs again on a new one, without the error.
        execute(&worker, 1, "UPDATE quietly");
        assert!(matches!(
            worker.wait(),
            Event::Statement { result: Ok(_), .. }
        ));
        assert!(matches!(worker.wait(), Event::Executed { .. }));
        execute(&worker, 2, "SELECT 2");
        assert_eq!(worker.wait(), Event::Reconnected { conn: 1 });
        assert!(matches!(
            worker.wait(),
            Event::Statement {
                request: 2,
                result: Ok(_),
                ..
            }
        ));
        assert!(matches!(worker.wait(), Event::Executed { request: 2, .. }));
        assert_eq!(opened.load(Ordering::SeqCst), 2);
        // A write is never run twice: its error shows.
        execute(&worker, 3, "UPDATE quietly");
        assert!(matches!(
            worker.wait(),
            Event::Statement { result: Ok(_), .. }
        ));
        assert!(matches!(worker.wait(), Event::Executed { .. }));
        execute(&worker, 4, "UPDATE x");
        assert!(matches!(
            worker.wait(),
            Event::Statement {
                request: 4,
                result: Err(_),
                ..
            }
        ));
    }

    #[test]
    fn statements_past_the_query_timeout_are_cancelled() {
        let (worker, opened) = stuck_worker_with(crate::SessionSetup {
            query_timeout: 1,
            ..crate::SessionSetup::default()
        });
        execute(&worker, 1, "SELECT interruptible");
        assert_eq!(
            worker.wait(),
            Event::StatementTimedOut {
                conn: 1,
                request: 1,
                index: 0,
                seconds: 1
            }
        );
        // The error of the statement is shown: it was no cancel of the user.
        assert!(matches!(
            worker.wait(),
            Event::Statement {
                index: 0,
                result: Err(_),
                ..
            }
        ));
        assert!(matches!(
            worker.wait(),
            Event::Executed {
                cancelled: false,
                ..
            }
        ));
        // Quick statements do not time out, and the connection stays.
        execute(&worker, 2, "SELECT 2");
        assert!(matches!(
            worker.wait(),
            Event::Statement {
                request: 2,
                result: Ok(_),
                ..
            }
        ));
        assert_eq!(opened.load(Ordering::SeqCst), 1);
    }

    fn execute(worker: &Worker, request: RequestId, sql: &str) {
        worker.send(Command::Execute {
            conn: 1,
            request,
            database: None,
            statements: vec![sql.into()],
            max_rows: 10,
            user: false,
        });
    }

    /// Runs `sql` as a statement of the user.
    fn run_user(worker: &Worker, request: RequestId, sql: &str) {
        worker.send(Command::Execute {
            conn: 1,
            request,
            database: None,
            statements: vec![sql.into()],
            max_rows: 10,
            user: true,
        });
    }

    /// The events up to the end of the run `request`, and the transaction
    /// events after it.
    fn run_events(worker: &Worker, request: RequestId) -> Vec<Event> {
        let mut events = Vec::new();
        loop {
            let event = worker.wait();
            let end = matches!(event, Event::Executed { request: r, .. } if r == request);
            events.push(event);
            if end {
                break;
            }
        }
        // A change of the transaction comes right after.
        let more = worker
            .events
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_millis(200));
        events.extend(more);
        events
    }

    fn seen_since(seen: &std::sync::Mutex<Vec<String>>, from: usize) -> Vec<String> {
        lock(seen)[from..].to_vec()
    }

    #[test]
    fn a_cancel_of_one_request_leaves_the_others() {
        let (worker, opened, seen) = stuck_worker_seeing(crate::SessionSetup::default());
        execute(&worker, 1, "SELECT interruptible");
        run_user(&worker, 2, "UPDATE two");
        run_user(&worker, 3, "UPDATE three");
        std::thread::sleep(Duration::from_millis(50));
        // The second waits behind the first: it is skipped, and the first
        // goes on.
        let cancel = |request| {
            worker.send(Command::Cancel {
                conn: 1,
                request: Some(request),
            });
        };
        cancel(2);
        cancel(99);
        // It is answered at once.
        assert_eq!(
            worker.wait(),
            Event::Executed {
                conn: 1,
                request: 2,
                cancelled: true
            }
        );
        assert!(worker
            .events
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_millis(150))
            .is_err());
        cancel(1);
        let ended = |request, cancelled| Event::Executed {
            conn: 1,
            request,
            cancelled,
        };
        assert_eq!(worker.wait(), ended(1, true));
        assert!(matches!(
            worker.wait(),
            Event::Statement {
                request: 3,
                result: Ok(_),
                ..
            }
        ));
        assert_eq!(worker.wait(), ended(3, false));
        assert_eq!(seen_since(&seen, 1), ["1: UPDATE three"]);
        assert_eq!(opened.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn own_messages_are_translated() {
        use crate::config::Language;
        use crate::i18n::message;
        for text in [
            NOT_CONNECTED,
            READ_ONLY,
            TIMED_OUT,
            GIVEN_UP,
            TRANSACTION_LOST,
        ] {
            assert_ne!(message(Language::Pl, text), text);
        }
        let event = Event::CancelFailed {
            conn: 1,
            error: NOT_CONNECTED.into(),
        };
        assert_eq!(
            event.localized(Language::Pl),
            Event::CancelFailed {
                conn: 1,
                error: "połączenie jest zamknięte".into()
            }
        );
    }

    #[test]
    fn manual_commit_mode_runs_the_statements_of_the_user_in_a_transaction() {
        let (worker, _, seen) = stuck_worker_seeing(crate::SessionSetup::default());
        worker.send(Command::SetManualCommit {
            conn: 1,
            manual: true,
        });
        run_user(&worker, 1, "UPDATE a");
        let events = run_events(&worker, 1);
        assert_eq!(
            events.last(),
            Some(&Event::Transaction {
                conn: 1,
                open: true,
                changes: 1
            }),
            "{events:?}"
        );
        assert_eq!(seen_since(&seen, 0), ["1: BEGIN", "1: UPDATE a"]);
        // Reads change nothing and begin nothing.
        run_user(&worker, 2, "SELECT 1");
        let events = run_events(&worker, 2);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::Transaction { .. })),
            "{events:?}"
        );
        run_user(&worker, 3, "UPDATE b");
        assert_eq!(
            run_events(&worker, 3).last(),
            Some(&Event::Transaction {
                conn: 1,
                open: true,
                changes: 2
            })
        );
        // Statements of the tools run as they are, in the transaction.
        execute(&worker, 4, "UPDATE c");
        run_events(&worker, 4);
        assert_eq!(seen_since(&seen, 4), ["1: UPDATE c"]);
        worker.send(Command::EndTransaction {
            conn: 1,
            request: 5,
            commit: true,
        });
        assert_eq!(
            worker.wait(),
            Event::TransactionEnded {
                conn: 1,
                request: 5,
                commit: true,
                result: Ok(())
            }
        );
        assert_eq!(
            worker.wait(),
            Event::Transaction {
                conn: 1,
                open: false,
                changes: 0
            }
        );
        assert_eq!(seen_since(&seen, 5), ["1: COMMIT"]);
        // Without manual commit mode nothing begins.
        worker.send(Command::SetManualCommit {
            conn: 1,
            manual: false,
        });
        run_user(&worker, 6, "UPDATE d");
        run_events(&worker, 6);
        assert_eq!(seen_since(&seen, 6), ["1: UPDATE d"]);
        // A transaction the user begins is followed too.
        run_user(&worker, 7, "BEGIN");
        assert_eq!(
            run_events(&worker, 7).last(),
            Some(&Event::Transaction {
                conn: 1,
                open: true,
                changes: 0
            })
        );
        run_user(&worker, 8, "ROLLBACK");
        assert_eq!(
            run_events(&worker, 8).last(),
            Some(&Event::Transaction {
                conn: 1,
                open: false,
                changes: 0
            })
        );
    }

    #[test]
    fn a_session_can_start_in_manual_commit_mode() {
        let (worker, _, seen) = stuck_worker_seeing(crate::SessionSetup {
            manual_commit: true,
            ..crate::SessionSetup::default()
        });
        run_user(&worker, 1, "UPDATE a");
        assert_eq!(
            run_events(&worker, 1).last(),
            Some(&Event::Transaction {
                conn: 1,
                open: true,
                changes: 1
            })
        );
        assert_eq!(seen_since(&seen, 0), ["1: BEGIN", "1: UPDATE a"]);
    }

    #[test]
    fn a_transaction_the_server_closes_is_reported() {
        let (worker, _, _) = stuck_worker_seeing(crate::SessionSetup::default());
        worker.send(Command::SetManualCommit {
            conn: 1,
            manual: true,
        });
        run_user(&worker, 1, "UPDATE a");
        run_events(&worker, 1);
        // MySQL commits before a CREATE.
        run_user(&worker, 2, "CREATE TABLE t (id INT)");
        let events = run_events(&worker, 2);
        assert!(
            events.contains(&Event::TransactionClosed {
                conn: 1,
                committed: true
            }),
            "{events:?}"
        );
        assert_eq!(
            events.last(),
            Some(&Event::Transaction {
                conn: 1,
                open: false,
                changes: 0
            })
        );
    }

    #[test]
    fn edits_join_the_open_transaction() {
        let (worker, _, seen) = stuck_worker_seeing(crate::SessionSetup::default());
        worker.send(Command::SetManualCommit {
            conn: 1,
            manual: true,
        });
        worker.send(Command::ApplyEdits {
            conn: 1,
            request: 1,
            database: None,
            statements: vec!["UPDATE one 1".into()],
            checks: Vec::new(),
        });
        assert!(matches!(
            worker.wait(),
            Event::EditsApplied { result: Ok(1), .. }
        ));
        assert_eq!(
            worker.wait(),
            Event::Transaction {
                conn: 1,
                open: true,
                changes: 1
            }
        );
        assert_eq!(
            seen_since(&seen, 0),
            [
                "1: BEGIN",
                "1: SAVEPOINT sondasql_edits",
                "1: UPDATE one 1",
                "1: RELEASE SAVEPOINT sondasql_edits"
            ]
        );
        // A failure rolls back only the edits; the transaction stays.
        worker.send(Command::ApplyEdits {
            conn: 1,
            request: 2,
            database: None,
            statements: vec!["UPDATE one 2".into(), "UPDATE none".into()],
            checks: Vec::new(),
        });
        assert!(matches!(
            worker.wait(),
            Event::EditsApplied {
                result: Err(EditError::RowCount { index: 1, rows: 0 }),
                ..
            }
        ));
        assert_eq!(
            seen_since(&seen, 4),
            [
                "1: SAVEPOINT sondasql_edits",
                "1: UPDATE one 2",
                "1: UPDATE none",
                "1: ROLLBACK TO SAVEPOINT sondasql_edits",
                "1: RELEASE SAVEPOINT sondasql_edits"
            ]
        );
        worker.send(Command::EndTransaction {
            conn: 1,
            request: 3,
            commit: false,
        });
        assert!(matches!(
            worker.wait(),
            Event::TransactionEnded {
                commit: false,
                result: Ok(()),
                ..
            }
        ));
        assert_eq!(seen_since(&seen, 9), ["1: ROLLBACK"]);
        // A failure of the first edits leaves no empty transaction open.
        worker.send(Command::ApplyEdits {
            conn: 1,
            request: 4,
            database: None,
            statements: vec!["UPDATE none".into()],
            checks: Vec::new(),
        });
        while !matches!(worker.wait(), Event::EditsApplied { result: Err(_), .. }) {}
        assert_eq!(seen_since(&seen, 13), ["1: ROLLBACK"]);
    }

    #[test]
    fn a_broken_connection_loses_its_transaction_and_runs_nothing_again() {
        let (worker, opened, seen) = stuck_worker_seeing(crate::SessionSetup::default());
        worker.send(Command::SetManualCommit {
            conn: 1,
            manual: true,
        });
        // The server goes away after the change.
        run_user(&worker, 1, "UPDATE quietly");
        run_events(&worker, 1);
        // The next statement fails on the dead connection; nothing runs
        // again on a new one, and the user hears of the transaction now.
        run_user(&worker, 2, "SELECT 2");
        let events = run_events(&worker, 2);
        assert!(
            matches!(&events[0], Event::Statement { result: Err(e), .. } if e.starts_with(BROKEN)),
            "{events:?}"
        );
        let more: Vec<Event> = std::iter::from_fn(|| {
            worker
                .events
                .as_ref()
                .unwrap()
                .recv_timeout(Duration::from_millis(200))
                .ok()
        })
        .collect();
        let all: Vec<&Event> = events.iter().chain(&more).collect();
        assert!(
            all.contains(&&Event::TransactionLost { conn: 1 }),
            "{all:?}"
        );
        assert!(
            all.contains(&&Event::Transaction {
                conn: 1,
                open: false,
                changes: 0
            }),
            "{all:?}"
        );
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        assert_eq!(seen_since(&seen, 0), ["1: BEGIN", "1: UPDATE quietly"]);
        // Later work opens a new connection.
        run_user(&worker, 3, "SELECT 3");
        let events = run_events(&worker, 3);
        assert_eq!(events[0], Event::Reconnected { conn: 1 });
        assert_eq!(opened.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_transaction_found_lost_before_a_statement_runs_nothing() {
        let (worker, opened, seen) = stuck_worker_seeing(crate::SessionSetup::default());
        worker.send(Command::SetManualCommit {
            conn: 1,
            manual: true,
        });
        run_user(&worker, 1, "UPDATE quietly");
        run_events(&worker, 1);
        // Idle long enough to be checked first: the check finds it broken.
        std::thread::sleep(IDLE_CHECK + Duration::from_millis(100));
        run_user(&worker, 2, "UPDATE more");
        let events = run_events(&worker, 2);
        assert_eq!(events[0], Event::TransactionLost { conn: 1 }, "{events:?}");
        assert_eq!(events[1], Event::Reconnected { conn: 1 });
        assert!(
            matches!(&events[2], Event::Statement { result: Err(e), .. } if e == TRANSACTION_LOST),
            "{events:?}"
        );
        assert_eq!(opened.load(Ordering::SeqCst), 2);
        // The new connection ran nothing of it.
        assert!(
            !seen_since(&seen, 0).iter().any(|s| s.starts_with("2:")),
            "{:?}",
            seen_since(&seen, 0)
        );
        worker.send(Command::EndTransaction {
            conn: 1,
            request: 3,
            commit: true,
        });
        assert!(matches!(
            worker.wait(),
            Event::TransactionEnded { result: Ok(()), .. }
        ));
    }

    #[test]
    fn a_list_without_answer_times_out_and_the_queue_goes_on() {
        let (worker, opened) = stuck_worker();
        worker.send(Command::ListDatabases {
            conn: 1,
            request: 1,
        });
        execute(&worker, 2, "SELECT 1");
        assert_eq!(
            worker.wait(),
            Event::Databases {
                conn: 1,
                request: 1,
                result: Err(TIMED_OUT.into())
            }
        );
        assert!(matches!(
            worker.wait(),
            Event::Statement {
                request: 2,
                result: Ok(_),
                ..
            }
        ));
        assert!(matches!(
            worker.wait(),
            Event::Executed {
                request: 2,
                cancelled: false,
                ..
            }
        ));
        // The statement ran on a new connection.
        assert_eq!(opened.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_statement_that_ignores_the_cancel_is_given_up() {
        let (worker, opened) = stuck_worker();
        execute(&worker, 1, "SELECT hang");
        // Wait until the connection runs the statement.
        std::thread::sleep(Duration::from_millis(100));
        worker.send(Command::Cancel {
            conn: 1,
            request: None,
        });
        assert_eq!(
            worker.wait(),
            Event::Executed {
                conn: 1,
                request: 1,
                cancelled: true
            }
        );
        // The new connection answers.
        worker.send(Command::ListDatabases {
            conn: 1,
            request: 2,
        });
        assert_eq!(
            worker.wait(),
            Event::Databases {
                conn: 1,
                request: 2,
                result: Ok(vec!["db2".into()])
            }
        );
        assert_eq!(opened.load(Ordering::SeqCst), 2);
    }

    /// The `Imported` event of `request`, after its progress events.
    fn imported(worker: &Worker, request: RequestId) -> (Result<ImportSummary, ImportIssue>, bool) {
        loop {
            match worker.wait() {
                Event::Imported {
                    request: r,
                    result,
                    cancelled,
                } if r == request => return (result, cancelled),
                Event::ImportProgress { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn a_read_only_session_runs_only_what_reads() {
        let (worker, _) = stuck_worker();
        worker.send(Command::Connect {
            conn: 2,
            driver: "stuck".into(),
            params: ConnectParams {
                host: "127.0.0.1".into(),
                port: 1,
                user: "u".into(),
                password: String::new(),
                database: None,
                tls: TlsMode::Disabled,
                read_only: true,
                ..ConnectParams::default()
            },
        });
        assert!(matches!(
            worker.wait(),
            Event::Connected {
                conn: 2,
                result: Ok(_)
            }
        ));
        worker.send(Command::Execute {
            conn: 2,
            request: 1,
            database: None,
            statements: vec!["SELECT 1".into(), "DELETE FROM t".into(), "SELECT 2".into()],
            max_rows: 10,
            user: false,
        });
        assert!(matches!(
            worker.wait(),
            Event::Statement {
                index: 0,
                result: Ok(_),
                ..
            }
        ));
        let Event::Statement {
            index: 1,
            result: Err(error),
            ..
        } = worker.wait()
        else {
            panic!("the DELETE runs");
        };
        assert!(error.contains("read-only"), "{error}");
        assert!(matches!(worker.wait(), Event::Executed { request: 1, .. }));
        worker.send(Command::ApplyEdits {
            conn: 2,
            request: 2,
            database: None,
            statements: vec!["UPDATE t SET a = 1 LIMIT 1".into()],
            checks: Vec::new(),
        });
        assert!(matches!(
            worker.wait(),
            Event::EditsApplied {
                request: 2,
                result: Err(_),
                ..
            }
        ));
    }

    #[test]
    fn an_export_that_fails_keeps_the_file_that_was_there() {
        let (worker, _) = stuck_worker();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("backup.sql");
        std::fs::write(&path, "the last backup").unwrap();
        #[cfg(unix)]
        crate::private::restrict(&path).unwrap();
        let export = |request, job| {
            worker.send(Command::Export {
                conn: 1,
                request,
                job,
                path: path.clone(),
            });
            loop {
                if let Event::Exported { result, .. } = worker.wait() {
                    return result;
                }
            }
        };
        // The connection of the test has no pages to read.
        let csv = ExportJob::Csv {
            database: "db".into(),
            table: "t".into(),
            options: Default::default(),
        };
        assert!(export(1, csv).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "the last backup");
        let sql = ExportJob::Sql {
            database: "db".into(),
            options: Default::default(),
        };
        export(2, sql).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("-- SondaSQL export"), "{text}");
        // Closed to others as before.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // Nothing else is left behind.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn imports_run_a_file_and_list_or_stop_at_errors() {
        let (worker, _) = stuck_worker();
        let dir = std::env::temp_dir().join(format!("sondasql-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dump.sql");
        std::fs::write(&path, "SELECT 1;\nSELECT\n  fail;\nSELECT 2;\n").unwrap();
        // A statement over two lines is not `SELECT fail`: only the second
        // file fails.
        let import = |request, stop_on_error| {
            worker.send(Command::Import {
                conn: 1,
                request,
                path: path.clone(),
                options: ImportOptions {
                    database: Some("shop".into()),
                    stop_on_error,
                    ..ImportOptions::default()
                },
            });
            imported(&worker, request)
        };
        let (result, _) = import(1, true);
        assert_eq!(result.unwrap().statements, 3);

        std::fs::write(&path, "SELECT 1;\n\nSELECT fail;\nSELECT 2;").unwrap();
        let (result, cancelled) = import(2, true);
        assert!(!cancelled);
        let issue = result.unwrap_err();
        assert_eq!(issue.line, Some(3));
        assert_eq!(issue.statement.as_deref(), Some("SELECT fail"));
        assert!(issue.message.contains("syntax error"), "{issue:?}");

        let summary = import(3, false).0.unwrap();
        assert_eq!((summary.statements, summary.errors), (3, 1));
        assert_eq!(summary.issues[0].line, Some(3));

        std::fs::write(&path, "SELECT 1;\nSELECT interruptible;\nSELECT 3;").unwrap();
        worker.send(Command::Import {
            conn: 1,
            request: 4,
            path: path.clone(),
            options: ImportOptions::default(),
        });
        std::thread::sleep(Duration::from_millis(200));
        worker.send(Command::CancelImport { request: 4 });
        assert!(imported(&worker, 4).1, "cancelled");

        worker.send(Command::Import {
            conn: 1,
            request: 5,
            path: dir.join("missing.sql"),
            options: ImportOptions::default(),
        });
        assert!(imported(&worker, 5)
            .0
            .unwrap_err()
            .message
            .contains("missing.sql"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_error_of_a_cancelled_statement_is_not_reported() {
        let (worker, opened) = stuck_worker();
        worker.send(Command::Execute {
            conn: 1,
            request: 1,
            database: None,
            statements: vec![
                "SELECT 1".into(),
                "SELECT interruptible".into(),
                "SELECT 3".into(),
            ],
            max_rows: 10,
            user: false,
        });
        assert!(matches!(
            worker.wait(),
            Event::Statement {
                index: 0,
                result: Ok(_),
                ..
            }
        ));
        std::thread::sleep(Duration::from_millis(100));
        worker.send(Command::Cancel {
            conn: 1,
            request: None,
        });
        // No error for the interrupted statement, and the rest is skipped.
        assert_eq!(
            worker.wait(),
            Event::Executed {
                conn: 1,
                request: 1,
                cancelled: true
            }
        );
        // The connection stays open and is not opened again.
        execute(&worker, 2, "SELECT 2");
        assert!(matches!(
            worker.wait(),
            Event::Statement {
                request: 2,
                result: Ok(_),
                ..
            }
        ));
        assert_eq!(opened.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_finished_command_is_not_given_up_by_an_old_cancel() {
        let (worker, opened) = stuck_worker();
        execute(&worker, 1, "SELECT 1");
        assert!(matches!(worker.wait(), Event::Statement { .. }));
        assert!(matches!(worker.wait(), Event::Executed { .. }));
        worker.send(Command::Cancel {
            conn: 1,
            request: None,
        });
        std::thread::sleep(CANCEL_GRACE + Duration::from_millis(200));
        execute(&worker, 2, "SELECT 2");
        assert!(matches!(
            worker.wait(),
            Event::Statement {
                request: 2,
                result: Ok(_),
                ..
            }
        ));
        assert_eq!(opened.load(Ordering::SeqCst), 1);
    }
}
