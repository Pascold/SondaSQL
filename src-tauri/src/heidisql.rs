//! Import of HeidiSQL sessions, from the registry or from the
//! `portable_settings.txt` of a portable copy. Passwords stay on this
//! side: they go to the password store, never to the web view.

use serde::Deserialize;
use sondasql_core::config::{self, Session};
use sondasql_core::heidisql::{self, Found, Node};
use sondasql_core::worker::Command;
use tauri::{AppHandle, State};

use crate::commands::{text_with, AppState};
use crate::worker::WorkerState;

/// Where HeidiSQL keeps its sessions.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Source {
    Registry,
    File { path: String },
}

/// The `Servers` key of the registry.
#[cfg(windows)]
fn registry() -> Result<Node, String> {
    use winreg::enums::{RegType, HKEY_CURRENT_USER};
    use winreg::RegKey;

    fn read(key: &RegKey, name: &str, depth: usize) -> Node {
        let mut node = Node {
            name: name.to_owned(),
            ..Node::default()
        };
        for (value, data) in key.enum_values().flatten() {
            let text = match data.vtype {
                RegType::REG_DWORD => key.get_value::<u32, _>(&value).map(|v| v.to_string()),
                _ => key.get_value::<String, _>(&value),
            };
            if let Ok(text) = text {
                node.values.insert(value, text);
            }
        }
        // A session's subkeys (query history and the like) are no
        // sessions; only folders are walked into, and not too deep.
        let folder = node.values.get("Folder").is_some_and(|v| v == "1");
        if (folder || depth == 0) && depth < 8 {
            for child in key.enum_keys().flatten() {
                if let Ok(sub) = key.open_subkey(&child) {
                    node.children.push(read(&sub, &child, depth + 1));
                }
            }
        }
        node
    }

    let servers = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Software\\HeidiSQL\\Servers")
        .map_err(|e| e.to_string())?;
    Ok(read(&servers, "Servers", 0))
}

#[cfg(not(windows))]
fn registry() -> Result<Node, String> {
    Err("HeidiSQL keeps its sessions in the registry only on Windows".into())
}

fn load(source: &Source) -> Result<Vec<Found>, String> {
    let servers = match source {
        Source::Registry => registry()?,
        Source::File { path } => {
            let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
            // Written in UTF-8, with or without a byte order mark.
            let text = String::from_utf8_lossy(&bytes);
            heidisql::parse_portable(text.trim_start_matches('\u{feff}'))
        }
    };
    Ok(heidisql::sessions(&servers))
}

/// The sessions HeidiSQL has; those of database types SondaSQL has no
/// driver for come without a session.
#[tauri::command]
pub fn heidisql_sessions(state: State<'_, AppState>, source: Source) -> Result<Vec<Found>, String> {
    let found = load(&source)
        .map_err(|e| text_with(state.language(), "heidisql.read_failed", &[("error", &e)]))?;
    Ok(found
        .into_iter()
        .map(|mut f| {
            if f.session
                .as_ref()
                .is_some_and(|s| crate::drivers::registry().find(&s.driver).is_none())
            {
                f.session = None;
            }
            f
        })
        .collect())
}

/// Asks for the `portable_settings.txt` of a portable HeidiSQL.
#[tauri::command]
pub async fn pick_heidisql_file(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let Some(path) = app
        .dialog()
        .file()
        .add_filter("HeidiSQL", &["txt"])
        .add_filter("*", &["*"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

/// Adds the sessions at `picks` of `source` to the saved sessions, with
/// their passwords in the password store if `passwords`. Returns the
/// sessions made.
#[tauri::command]
pub fn import_heidisql(
    state: State<'_, AppState>,
    worker: State<'_, WorkerState>,
    source: Source,
    picks: Vec<usize>,
    passwords: bool,
) -> Result<Vec<Session>, String> {
    let found = load(&source)
        .map_err(|e| text_with(state.language(), "heidisql.read_failed", &[("error", &e)]))?;
    let mut config = state.config();
    let mut made = Vec::new();
    let mut secrets = Vec::new();
    for found in found.into_iter().filter(|f| picks.contains(&f.index)) {
        let Some(mut session) = found.session else {
            continue;
        };
        if crate::drivers::registry().find(&session.driver).is_none() {
            continue;
        }
        session.id = config::new_session_id(&config.sessions);
        if passwords && session.save_password {
            if let Some(password) = found.password.filter(|p| !p.is_empty()) {
                secrets.push((session.id.clone(), password));
            }
            if let Some(password) = found.ssh_password.filter(|p| !p.is_empty()) {
                if session.ssh.has_secret() {
                    secrets.push((config::ssh_secret_id(&session.id), password));
                }
            }
        }
        config.upsert_session(session.clone());
        // The counts of HeidiSQL go on; a session it does not date keeps
        // the time of the import.
        let stats = config.session_stats.entry(session.id.clone()).or_default();
        let created = stats.created;
        *stats = found.stats.clone();
        if stats.created == 0 {
            stats.created = created;
        }
        made.push(session);
    }
    state.save_config(&config)?;
    drop(config);
    for (session, password) in secrets {
        let command = Command::StorePassword {
            session,
            password: Some(password),
        };
        if !worker.send(command) {
            return Err(text_with(state.language(), "status.worker_missing", &[]));
        }
    }
    Ok(made)
}

/// HeidiSQL keeps its sessions in the registry only on Windows.
#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// Reads the HeidiSQL of this computer, if there is one.
    #[test]
    #[ignore = "needs HeidiSQL on this computer"]
    fn the_registry_is_read() {
        let found = load(&Source::Registry).expect("HeidiSQL in the registry");
        for f in &found {
            println!(
                "{:?} | {:?} | {} | {:?}",
                f.name,
                f.folder,
                f.kind,
                f.session
                    .as_ref()
                    .map(|s| (&s.driver, &s.host, s.port, &s.database))
            );
        }
        assert!(!found.is_empty());
    }
}
