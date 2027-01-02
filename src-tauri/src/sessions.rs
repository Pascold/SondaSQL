//! Commands of the session manager and of open connections. Sessions live
//! in `config.toml`, passwords in the system password store; both go
//! through the core.

use serde::{Deserialize, Serialize};
use sondasql_core::config::{self, ssh_secret_id, PasswordAction, Session, SessionProblem};
use sondasql_core::worker::{Command, ConnId, RequestId};
use sondasql_core::{DriverKind, ObjectKind, TlsMode};
use tauri::State;

use crate::commands::{text_with, AppState};
use crate::worker::WorkerState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverInfo {
    id: &'static str,
    name: &'static str,
    default_port: u16,
    /// A server, or a file (the session's host is its path).
    kind: DriverKind,
    /// The tree shows schemas inside databases.
    schemas: bool,
    /// The kinds of objects the database has.
    object_kinds: &'static [ObjectKind],
    creates_databases: bool,
    /// An SQL export can have the privileges on its objects.
    dumps_privileges: bool,
    /// How the editor colors SQL.
    syntax: sondasql_core::sql::SqlSyntax,
    /// What ends a statement in a script.
    statement_end: &'static str,
    /// The server can search with regular expressions.
    search_regex: bool,
    /// A statement of another connection can be stopped alone.
    kills_queries: bool,
    /// A user manager, and whether accounts have hosts.
    users: bool,
    hosts: bool,
    processes: bool,
    variables: bool,
    maintenance: Vec<sondasql_core::maintenance::MaintenanceKind>,
    /// Engines, character sets and unsigned numbers (MariaDB, MySQL).
    table_options: bool,
}

/// Whether sessions of `driver` reach a server or open a file.
fn driver_kind(driver: &str) -> DriverKind {
    crate::drivers::registry()
        .find(driver)
        .map_or(DriverKind::Server, |d| d.kind())
}

/// The database types SondaSQL can connect to; the first is the default.
#[tauri::command]
pub fn drivers() -> Vec<DriverInfo> {
    crate::drivers::registry()
        .all()
        .iter()
        .map(|driver| {
            let dialect = driver.dialect();
            DriverInfo {
                id: driver.id(),
                name: driver.name(),
                default_port: driver.default_port(),
                kind: driver.kind(),
                schemas: driver.schemas(),
                object_kinds: driver.object_kinds(),
                creates_databases: driver.creates_databases(),
                dumps_privileges: driver.dumps_privileges(),
                syntax: dialect.syntax(),
                statement_end: dialect.statement_end(),
                search_regex: dialect.search_regex(),
                kills_queries: dialect.kill(1, true).is_some(),
                users: dialect.users().is_some(),
                hosts: dialect.users().is_some_and(|u| u.hosts()),
                processes: dialect.process_list().is_some(),
                variables: dialect.server_variables().is_some(),
                maintenance: dialect.maintenance_kinds().to_vec(),
                table_options: dialect.table_option_lists().is_some(),
            }
        })
        .collect()
}

/// The saved sessions, in the order of the list.
#[tauri::command]
pub fn sessions(state: State<'_, AppState>) -> Vec<Session> {
    state.config().sessions.clone()
}

/// A new, unsaved session called `name` for the default database type.
#[tauri::command]
pub fn new_session(state: State<'_, AppState>, name: String) -> Session {
    let driver = crate::drivers::registry().default_driver();
    Session {
        id: config::new_session_id(&state.config().sessions),
        name,
        driver: driver.id().to_owned(),
        port: driver.default_port(),
        ..Session::default()
    }
}

/// Keeps the server product a session connected to, such as `mariadb`, for
/// its icon; returns the sessions when that changed them, `None` otherwise.
#[tauri::command]
pub fn remember_product(
    state: State<'_, AppState>,
    id: String,
    product: String,
) -> Result<Option<Vec<Session>>, String> {
    let mut config = state.config();
    if !config.remember_product(&id, &product) {
        return Ok(None);
    }
    state.save_config(&config)?;
    Ok(Some(config.sessions.clone()))
}

/// Puts the saved sessions in the order of `ids` and returns them.
#[tauri::command]
pub fn order_sessions(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> Result<Vec<Session>, String> {
    let mut config = state.config();
    if config.order_sessions(&ids) {
        state.save_config(&config)?;
    }
    Ok(config.sessions.clone())
}

/// An id no saved session uses, for a copy of a session.
#[tauri::command]
pub fn new_session_id(state: State<'_, AppState>) -> String {
    config::new_session_id(&state.config().sessions)
}

/// The session form: the port is kept as typed.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionForm {
    session: Session,
    port: String,
    password: String,
    /// The password was typed in since the session was loaded or saved.
    #[serde(default)]
    password_changed: bool,
    /// The SSH password or the passphrase of the SSH key.
    #[serde(default)]
    ssh_secret: String,
    #[serde(default)]
    ssh_secret_changed: bool,
}

/// Why a session could not be saved or tested.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FormError {
    /// Text keys of the wrong fields.
    Invalid { problems: Vec<&'static str> },
    /// A translated message.
    Failed { message: String },
}

fn problems(problems: Vec<SessionProblem>) -> FormError {
    FormError::Invalid {
        problems: problems.into_iter().map(SessionProblem::text_key).collect(),
    }
}

/// The session as it would be saved, or the text keys of the wrong fields.
#[tauri::command]
pub fn check_session(session: Session, port: String) -> Result<Session, FormError> {
    session
        .checked_for(&port, driver_kind(&session.driver))
        .map_err(problems)
}

/// Saves the session to `config.toml` and its password to the password
/// store. Returns the session as saved.
#[tauri::command]
pub fn save_session(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    form: SessionForm,
) -> Result<Session, FormError> {
    save(&state, &worker, form)
}

fn save(state: &AppState, worker: &WorkerState, form: SessionForm) -> Result<Session, FormError> {
    let session = form
        .session
        .checked_for(&form.port, driver_kind(&form.session.driver))
        .map_err(problems)?;
    let mut config = state.config();
    let before = config.session(&session.id);
    let actions = [
        (
            session.id.clone(),
            PasswordAction::on_save(&session, before, form.password_changed, &form.password),
        ),
        (
            ssh_secret_id(&session.id),
            PasswordAction::on_save_ssh(
                &session,
                before,
                form.ssh_secret_changed,
                &form.ssh_secret,
            ),
        ),
    ];
    config.upsert_session(session.clone());
    state
        .save_config(&config)
        .map_err(|message| FormError::Failed { message })?;
    drop(config);
    for (key, action) in actions {
        let password = match action {
            PasswordAction::Keep => continue,
            PasswordAction::Store(password) => Some(password),
            PasswordAction::Remove => None,
        };
        let command = Command::StorePassword {
            session: key,
            password,
        };
        if !worker.send(command) {
            return Err(FormError::Failed {
                message: worker_missing(state),
            });
        }
    }
    Ok(session)
}

/// Removes the session and its saved password. The database is not
/// touched.
#[tauri::command]
pub fn delete_session(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    editors: State<'_, crate::files::EditorsState>,
    id: String,
) -> Result<(), String> {
    let mut config = state.config();
    if config.remove_session(&id).is_none() {
        return Ok(());
    }
    state.save_config(&config)?;
    drop(config);
    editors.remove(&id);
    for session in [ssh_secret_id(&id), id] {
        let command = Command::StorePassword {
            session,
            password: None,
        };
        if !worker.send(command) {
            return Err(worker_missing(&state));
        }
    }
    Ok(())
}

/// Asks the password store for the saved password, or with `ssh` for the
/// SSH password or passphrase; the answer comes as the worker event
/// `passwordLoaded`, for the key `id` or `id-ssh`.
#[tauri::command]
pub fn load_password(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    id: String,
    ssh: bool,
) -> Result<(), String> {
    let session = if ssh { ssh_secret_id(&id) } else { id };
    send(&state, &worker, Command::LoadPassword { session })
}

/// Reads the key of the SSH server `host:port`; the answer comes as the
/// worker event `sshHostKey`.
#[tauri::command]
pub fn ssh_host_key(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    request: RequestId,
    host: String,
    port: u16,
) -> Result<(), String> {
    let command = Command::SshHostKey {
        request,
        host: host.trim().to_owned(),
        port,
    };
    send(&state, &worker, command)
}

/// Counts a connection of session `id`, made or failed.
#[tauri::command]
pub fn record_connection(state: State<'_, AppState>, id: String, ok: bool) -> Result<(), String> {
    let mut config = state.config();
    if config.session(&id).is_none() {
        return Ok(());
    }
    config.record_connection(&id, ok);
    state.save_config(&config)
}

/// How often session `id` connected, and when it was made.
#[tauri::command]
pub fn session_stats(state: State<'_, AppState>, id: String) -> config::SessionStats {
    state
        .config()
        .session_stats
        .get(&id)
        .cloned()
        .unwrap_or_default()
}

/// Where a session writes its statements unless it names a file.
#[tauri::command]
pub fn default_log_path(state: State<'_, AppState>) -> String {
    let folder = state
        .paths()
        .map(|p| p.query_logs())
        .unwrap_or_else(|| std::path::PathBuf::from("logs"));
    folder
        .join("%session")
        .join("%y-%m-%d.sql")
        .display()
        .to_string()
}

/// Asks for a file of a session: an SQL script, a certificate or a key
/// (`kind` is `sql` or `pem`), or where to write the query log
/// (`log`); `None` when the user cancelled.
#[tauri::command]
pub async fn pick_session_file(
    app: tauri::AppHandle,
    kind: String,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let dialog = app.dialog().file();
    let picked = match kind.as_str() {
        "sql" => dialog
            .add_filter("SQL", &["sql", "txt"])
            .blocking_pick_file(),
        "pem" => dialog
            .add_filter("PEM", &["pem", "crt", "cer", "key"])
            .blocking_pick_file(),
        _ => dialog
            .add_filter("SQL", &["sql", "log", "txt"])
            .blocking_save_file(),
    };
    let Some(path) = picked else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

/// Asks for the private key of an SSH tunnel, starting in `~/.ssh`;
/// `None` when the user cancelled.
#[tauri::command]
pub async fn pick_ssh_key(app: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let mut dialog = app.dialog().file();
    if let Some(dirs) = directories::BaseDirs::new() {
        let ssh = dirs.home_dir().join(".ssh");
        if ssh.is_dir() {
            dialog = dialog.set_directory(ssh);
        }
    }
    let Some(path) = dialog.blocking_pick_file() else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

/// Asks for a database file: one that exists, or with `create` a new
/// one; `None` when the user cancelled.
#[tauri::command]
pub async fn pick_database_file(
    app: tauri::AppHandle,
    create: bool,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let dialog = app
        .dialog()
        .file()
        .add_filter("SQLite", &["db", "sqlite", "sqlite3", "db3"])
        .add_filter("*", &["*"]);
    let path = if create {
        dialog.set_file_name("database.db").blocking_save_file()
    } else {
        dialog.blocking_pick_file()
    };
    let Some(path) = path else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

/// Saves that the user trusts the SSH server key `host_key` of the saved
/// session `id`; the rest of the session stays as saved. Nothing happens
/// for a session that is not saved yet.
#[tauri::command]
pub fn trust_ssh_key(
    state: State<'_, AppState>,
    id: String,
    host_key: String,
) -> Result<(), String> {
    let mut config = state.config();
    let Some(session) = config.sessions.iter_mut().find(|s| s.id == id) else {
        return Ok(());
    };
    session.ssh.host_key = host_key;
    state.save_config(&config)
}

/// Connects with the session in the form without saving it; the answer
/// comes as the worker event `connectionTested`.
#[tauri::command]
pub fn test_session(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    request: RequestId,
    form: SessionForm,
) -> Result<(), FormError> {
    let session = form
        .session
        .checked_for(&form.port, driver_kind(&form.session.driver))
        .map_err(problems)?;
    let command = Command::TestConnection {
        request,
        driver: session.driver.clone(),
        params: session.connect_params(&form.password, &form.ssh_secret),
    };
    send(&state, &worker, command).map_err(|message| FormError::Failed { message })
}

/// What the web view shows about an open connection.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionDescription {
    session: Session,
    /// `host:port`.
    address: String,
    tls: TlsMode,
}

/// Opens connection `conn` with the saved session `id`; the answer comes
/// as the worker event `connected`.
#[tauri::command]
pub fn connect_session(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    conn: ConnId,
    id: String,
    password: String,
    ssh_secret: String,
    user: Option<String>,
) -> Result<ConnectionDescription, String> {
    let mut session = state
        .config()
        .session(&id)
        .cloned()
        .ok_or_else(|| format!("unknown session {id}"))?;
    // A session that asks for the login gets it with the password.
    if let Some(user) = user.filter(|u| !u.trim().is_empty()) {
        session.user = user.trim().to_owned();
    }
    let params = session.connect_params(&password, &ssh_secret);
    let description = ConnectionDescription {
        address: match &params.ssh {
            Some(ssh) => format!("{} (SSH {})", params.address(), ssh.address()),
            // A file has its path, not a host and port.
            None if driver_kind(&session.driver) == DriverKind::File => params.host.clone(),
            None => params.address(),
        },
        tls: params.tls,
        session: session.clone(),
    };
    send(
        &state,
        &worker,
        Command::Connect {
            conn,
            driver: session.driver,
            params,
        },
    )?;
    Ok(description)
}

/// Hands any other command to the worker: listing databases and objects,
/// disconnecting and so on. The answers come as worker events.
#[tauri::command]
pub fn worker_send(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    results: State<'_, crate::results::ResultStore>,
    queries: State<'_, crate::queries::QueryState>,
    command: Command,
) -> Result<(), String> {
    if let Command::Disconnect { conn } = command {
        results.release_connection(conn);
        queries.release_connection(conn);
    }

    send(&state, &worker, command)
}

fn send(state: &AppState, worker: &WorkerState, command: Command) -> Result<(), String> {
    if worker.send(command) {
        Ok(())
    } else {
        Err(worker_missing(state))
    }
}

fn worker_missing(state: &AppState) -> String {
    text_with(state.language(), "status.worker_missing", &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(session: Session, port: &str, password: &str, changed: bool) -> SessionForm {
        SessionForm {
            session,
            port: port.into(),
            password: password.into(),
            password_changed: changed,
            ssh_secret: String::new(),
            ssh_secret_changed: false,
        }
    }

    #[test]
    fn invalid_sessions_are_not_saved() {
        let state = AppState::for_tests();
        let worker = WorkerState::default();
        let session = Session {
            id: "abc".into(),
            name: " ".into(),
            ..Session::default()
        };
        let error = save(&state, &worker, form(session, "x", "", false)).unwrap_err();
        assert_eq!(
            error,
            FormError::Invalid {
                problems: vec!["sessions.problem_name", "sessions.problem_port"]
            }
        );
        assert!(state.config().sessions.is_empty());
    }

    #[test]
    fn a_missing_worker_is_reported_after_saving() {
        let state = AppState::for_tests();
        let worker = WorkerState::default();
        let session = Session {
            id: "abc".into(),
            name: "Local".into(),
            ..Session::default()
        };
        // A new session with a password must store it, which needs the
        // worker; the session itself is saved.
        let error = save(&state, &worker, form(session.clone(), "3306", "pw", true)).unwrap_err();
        assert!(matches!(error, FormError::Failed { .. }));
        assert_eq!(state.config().sessions, vec![session.clone()]);

        // Unchanged password: nothing for the worker to do.
        let saved = save(&state, &worker, form(session.clone(), "3307", "pw", false)).unwrap();
        assert_eq!(saved.port, 3307);
    }

    #[test]
    fn drivers_are_listed() {
        let drivers = drivers();
        assert_eq!(drivers[0].id, "mysql");
        assert_eq!(drivers[0].default_port, 3306);
    }
}
