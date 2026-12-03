//! Background work: a tokio runtime on its own thread. The user interface
//! sends [`Command`]s and gets [`Event`]s through a sink it chooses, so it
//! never waits for a server or the password store.
//!
//! Every open connection is a task of its own with a queue: its requests
//! run one after another, and a slow connection never holds up another.
//! Cancelling does not wait in that queue: it stops the running statement
//! from a second, short connection.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc as tokio_mpsc;
use tokio::task::JoinSet;

use crate::drivers::Drivers;
use crate::dump::{self, ExportError, ExportJob, ExportProgress, ExportSummary};
use crate::secrets::SecretStore;
use crate::{
    ConnectParams, Connection, DbObject, ObjectKind, Page, PageQuery, QueryOutcome, ServerInfo,
    TableStructure,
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
    /// Tables and columns of `database`, for completing names.
    LoadCompletions {
        conn: ConnId,
        request: RequestId,
        database: String,
    },
    /// Runs the statements of edited rows in one transaction. Each must
    /// change exactly one row, or everything is rolled back.
    ApplyEdits {
        conn: ConnId,
        request: RequestId,
        statements: Vec<String>,
    },
    /// Stops the statement the connection runs and skips the rest of the
    /// running [`Command::Execute`].
    Cancel {
        conn: ConnId,
    },
    /// Writes whole tables or a database to the file `path`, over a
    /// connection of its own, so the connection `conn` stays free.
    Export {
        conn: ConnId,
        request: RequestId,
        job: ExportJob,
        path: PathBuf,
    },
    /// Stops the export `request`; the file it began is removed.
    CancelExport {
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
    LoadCompletions {
        request: RequestId,
        database: String,
    },
    ApplyEdits {
        request: RequestId,
        statements: Vec<String>,
    },
    Execute {
        request: RequestId,
        database: Option<String>,
        statements: Vec<String>,
        max_rows: usize,
    },
}

/// What the dispatcher keeps of an open connection.
struct ConnHandle {
    queue: tokio_mpsc::UnboundedSender<ConnCommand>,
    driver: String,
    params: ConnectParams,
    /// Server-side id, known once connected (0 before).
    server_id: Arc<AtomicU64>,
    /// Set by a cancel; the connection skips the remaining statements.
    cancelled: Arc<AtomicBool>,
}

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

/// How long the exit waits for the connections to close.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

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
    let exports: Exports = Arc::default();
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
                let handle = ConnHandle {
                    queue,
                    driver: driver.clone(),
                    params: params.clone(),
                    server_id: Arc::default(),
                    cancelled: Arc::default(),
                };
                let drivers = drivers.clone();
                let connecting = async move { connect(&drivers, &driver, &params).await };
                let task = run_connection(
                    conn,
                    connecting,
                    work,
                    handle.server_id.clone(),
                    handle.cancelled.clone(),
                    emitter.clone(),
                );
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
            } => {
                if let Some(handle) = connections.get(&conn) {
                    handle.cancelled.store(false, Ordering::SeqCst);
                }
                let work = ConnCommand::Execute {
                    request,
                    database,
                    statements,
                    max_rows,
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
                statements,
            } => {
                if !queue(
                    &connections,
                    conn,
                    ConnCommand::ApplyEdits {
                        request,
                        statements,
                    },
                ) {
                    emitter.emit(Event::EditsApplied {
                        conn,
                        request,
                        result: Err(EditError::Other(NOT_CONNECTED.into())),
                    });
                }
            }
            Command::Cancel { conn } => {
                if let Some(handle) = connections.get(&conn) {
                    handle.cancelled.store(true, Ordering::SeqCst);
                    let server_id = handle.server_id.load(Ordering::SeqCst);
                    if server_id != 0 {
                        tokio::spawn(cancel(
                            drivers.clone(),
                            conn,
                            handle.driver.clone(),
                            handle.params.clone(),
                            server_id,
                            emitter.clone(),
                        ));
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
                    let running = Arc::new(RunningExport {
                        driver: handle.driver.clone(),
                        params: handle.params.clone(),
                        cancelled: AtomicBool::new(false),
                        server_id: AtomicU64::new(0),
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
            Command::CancelExport { request } => {
                if let Some(running) = lock(&exports).get(&request).cloned() {
                    running.cancelled.store(true, Ordering::SeqCst);
                    let server_id = running.server_id.load(Ordering::SeqCst);
                    if server_id != 0 {
                        let drivers = drivers.clone();
                        tokio::spawn(async move {
                            if let Some(driver) = drivers.find(&running.driver) {
                                if let Err(error) = driver.cancel(&running.params, server_id).await
                                {
                                    tracing::warn!("cancelling export {request} failed: {error}");
                                }
                            }
                        });
                    }
                }
            }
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
    connections
        .get(&conn)
        .is_some_and(|handle| handle.queue.send(work).is_ok())
}

async fn cancel(
    drivers: Drivers,
    conn: ConnId,
    driver: String,
    params: ConnectParams,
    server_id: u64,
    emitter: Emitter,
) {
    let result = match drivers.find(&driver) {
        Some(driver) => driver
            .cancel(&params, server_id)
            .await
            .map_err(|e| e.to_string()),
        None => Err(format!("unknown database type {driver}")),
    };
    if let Err(error) = result {
        tracing::warn!("cancelling on connection {conn} failed: {error}");
        emitter.emit(Event::CancelFailed { conn, error });
    }
}

/// One open connection: waits for `connecting`, then works through its
/// queue until the queue is dropped.
async fn run_connection(
    conn: ConnId,
    connecting: impl Future<Output = Result<Box<dyn Connection>, String>>,
    mut queue: tokio_mpsc::UnboundedReceiver<ConnCommand>,
    server_id: Arc<AtomicU64>,
    cancelled: Arc<AtomicBool>,
    emitter: Emitter,
) {
    let mut connection = match connecting.await {
        Ok(connection) => connection,
        Err(error) => {
            emitter.emit(Event::Connected {
                conn,
                result: Err(error),
            });
            return;
        }
    };
    server_id.store(connection.connection_id(), Ordering::SeqCst);
    emitter.emit(Event::Connected {
        conn,
        result: Ok(connection.server_info().clone()),
    });
    while let Some(work) = queue.recv().await {
        match work {
            ConnCommand::ListDatabases { request } => emitter.emit(Event::Databases {
                conn,
                request,
                result: connection.list_databases().await.map_err(|e| e.to_string()),
            }),
            ConnCommand::ListObjects { request, database } => {
                let result = connection
                    .list_objects(&database)
                    .await
                    .map_err(|e| e.to_string());
                emitter.emit(Event::Objects {
                    conn,
                    request,
                    database,
                    result,
                });
            }
            ConnCommand::SelectPage { request, query } => {
                let started = Instant::now();
                let result = connection
                    .select_page(&query)
                    .await
                    .map(|page| (page, started.elapsed()))
                    .map_err(|e| e.to_string());
                emitter.emit(Event::Page {
                    conn,
                    request,
                    result,
                });
            }
            ConnCommand::LoadCompletions { request, database } => {
                let result = connection
                    .database_columns(&database)
                    .await
                    .map_err(|e| e.to_string());
                emitter.emit(Event::Completions {
                    conn,
                    request,
                    database,
                    result,
                });
            }
            ConnCommand::ApplyEdits {
                request,
                statements,
            } => {
                let result = apply_edits(connection.as_mut(), &statements).await;
                emitter.emit(Event::EditsApplied {
                    conn,
                    request,
                    result,
                });
            }
            ConnCommand::LoadStructure {
                request,
                database,
                name,
                kind,
            } => {
                let result = load_structure(connection.as_mut(), &database, &name, kind)
                    .await
                    .map_err(|e| e.to_string());
                emitter.emit(Event::Structure {
                    conn,
                    request,
                    result,
                });
            }
            ConnCommand::Execute {
                request,
                database,
                statements,
                max_rows,
            } => {
                let run = Run {
                    conn,
                    request,
                    cancelled: &cancelled,
                    emitter: &emitter,
                };
                run.execute(connection.as_mut(), database, statements, max_rows)
                    .await;
            }
        }
    }
    if let Err(error) = connection.close().await {
        tracing::debug!("closing connection {conn} failed: {error}");
    }
}

/// Runs `statements` in a transaction; each must change exactly one row.
async fn apply_edits(
    connection: &mut dyn Connection,
    statements: &[String],
) -> Result<usize, EditError> {
    connection
        .execute("START TRANSACTION", 0)
        .await
        .map_err(|e| EditError::Other(e.to_string()))?;
    for (index, sql) in statements.iter().enumerate() {
        let failure = match connection.execute(sql, 0).await {
            Ok(outcomes) => match outcomes.as_slice() {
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
        if let Some(failure) = failure {
            if let Err(error) = connection.execute("ROLLBACK", 0).await {
                tracing::error!("rolling back the edits failed: {error}");
            }
            return Err(failure);
        }
    }
    connection
        .execute("COMMIT", 0)
        .await
        .map_err(|e| EditError::Other(e.to_string()))?;
    Ok(statements.len())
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
    }
    structure.create_statement = connection.create_statement(database, name, kind).await?;
    Ok(structure)
}

/// One [`ConnCommand::Execute`] in progress.
struct Run<'a> {
    conn: ConnId,
    request: RequestId,
    cancelled: &'a AtomicBool,
    emitter: &'a Emitter,
}

impl Run<'_> {
    async fn execute(
        &self,
        connection: &mut dyn Connection,
        database: Option<String>,
        statements: Vec<String>,
        max_rows: usize,
    ) {
        let mut stopped = false;
        if let Some(database) = database {
            if let Err(error) = connection.use_database(&database).await {
                self.statement(0, Err(error.to_string()));
                stopped = true;
            }
        }
        for (index, sql) in statements.iter().enumerate() {
            if stopped || self.cancelled.load(Ordering::SeqCst) {
                break;
            }
            let started = Instant::now();
            let result = connection
                .execute(sql, max_rows)
                .await
                .map(|outcomes| (outcomes, started.elapsed()))
                .map_err(|e| e.to_string());
            stopped = result.is_err();
            self.statement(index, result);
        }
        self.emitter.emit(Event::Executed {
            conn: self.conn,
            request: self.request,
            cancelled: self.cancelled.load(Ordering::SeqCst),
        });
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
        | Command::SelectPage { .. }
        | Command::Execute { .. }
        | Command::LoadStructure { .. }
        | Command::ApplyEdits { .. }
        | Command::LoadCompletions { .. }
        | Command::Cancel { .. }
        | Command::Export { .. }
        | Command::CancelExport { .. } => return None,
    };
    Some(event)
}

async fn connect(
    drivers: &Drivers,
    driver: &str,
    params: &ConnectParams,
) -> Result<Box<dyn Connection>, String> {
    let driver = drivers
        .find(driver)
        .ok_or_else(|| format!("unknown database type {driver}"))?;
    driver.connect(params).await.map_err(|e| e.to_string())
}

async fn test_connection(
    drivers: &Drivers,
    driver: &str,
    params: &ConnectParams,
) -> Result<ServerInfo, String> {
    let connection = connect(drivers, driver, params).await?;
    let info = connection.server_info().clone();
    if let Err(error) = connection.close().await {
        tracing::debug!("closing the test connection failed: {error}");
    }
    Ok(info)
}

/// An export in progress, for cancelling it.
struct RunningExport {
    driver: String,
    params: ConnectParams,
    cancelled: AtomicBool,
    /// Server-side id of the export's own connection (0 before).
    server_id: AtomicU64,
}

type Exports = Arc<std::sync::Mutex<HashMap<RequestId, Arc<RunningExport>>>>;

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
    running: Arc<RunningExport>,
    exports: Exports,
    emitter: Emitter,
) {
    let result = async {
        let mut connection = connect(&drivers, &running.driver, &running.params)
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
        let file = std::fs::File::create(&path)
            .map_err(|e| ExportError::Failed(format!("{}: {e}", path.display())))?;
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
        drop(out);
        if let Err(error) = connection.close().await {
            tracing::debug!("closing the export connection failed: {error}");
        }
        result
    }
    .await;
    if result.is_err() {
        // Half a file would look like a whole one.
        let _ = std::fs::remove_file(&path);
    }
    lock(&exports).remove(&request);
    emitter.emit(Event::Exported {
        request,
        cancelled: matches!(result, Err(ExportError::Cancelled)),
        result: result.map_err(|e| e.to_string()),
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
        worker.send(Command::Cancel { conn: 9 });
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
        assert!(serde_json::from_str::<Command>(r#"{"type":"shutdown"}"#).is_err());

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
}
