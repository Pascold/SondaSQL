//! Commands of the session manager and of open connections. Sessions live
//! in `config.toml`, passwords in the system password store; both go
//! through the core.

use serde::{Deserialize, Serialize};
use sondasql_core::config::{self, PasswordAction, Session, SessionProblem};
use sondasql_core::worker::{Command, ConnId, RequestId};
use sondasql_core::TlsMode;
use tauri::State;

use crate::commands::{text_with, AppState};
use crate::worker::WorkerState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverInfo {
    id: &'static str,
    name: &'static str,
    default_port: u16,
}

/// The database types SondaSQL can connect to; the first is the default.
#[tauri::command]
pub fn drivers() -> Vec<DriverInfo> {
    crate::drivers::registry()
        .all()
        .iter()
        .map(|driver| DriverInfo {
            id: driver.id(),
            name: driver.name(),
            default_port: driver.default_port(),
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
    session.checked(&port).map_err(problems)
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
    let session = form.session.checked(&form.port).map_err(problems)?;
    let mut config = state.config();
    let action = PasswordAction::on_save(
        &session,
        config.session(&session.id),
        form.password_changed,
        &form.password,
    );
    config.upsert_session(session.clone());
    state
        .save_config(&config)
        .map_err(|message| FormError::Failed { message })?;
    drop(config);
    let password = match action {
        PasswordAction::Keep => return Ok(session),
        PasswordAction::Store(password) => Some(password),
        PasswordAction::Remove => None,
    };
    let command = Command::StorePassword {
        session: session.id.clone(),
        password,
    };
    if !worker.send(command) {
        return Err(FormError::Failed {
            message: worker_missing(state),
        });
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
    let command = Command::StorePassword {
        session: id,
        password: None,
    };
    if worker.send(command) {
        Ok(())
    } else {
        Err(worker_missing(&state))
    }
}

/// Asks the password store for the saved password; the answer comes as
/// the worker event `passwordLoaded`.
#[tauri::command]
pub fn load_password(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    id: String,
) -> Result<(), String> {
    send(&state, &worker, Command::LoadPassword { session: id })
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
    let session = form.session.checked(&form.port).map_err(problems)?;
    let command = Command::TestConnection {
        request,
        driver: session.driver.clone(),
        params: session.connect_params(&form.password),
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
) -> Result<ConnectionDescription, String> {
    let session = state
        .config()
        .session(&id)
        .cloned()
        .ok_or_else(|| format!("unknown session {id}"))?;
    let params = session.connect_params(&password);
    let description = ConnectionDescription {
        address: params.address(),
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
