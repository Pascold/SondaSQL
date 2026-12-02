//! The background worker of the core. Commands come from the web view;
//! every event goes back to it as the Tauri event `worker`.

use std::sync::{Arc, Mutex};

use sondasql_core::secrets::KeyringStore;
use sondasql_core::worker::{Command, Worker};
use tauri::{AppHandle, Emitter};

/// Name of the Tauri event that carries worker events.
pub const EVENT: &str = "worker";

/// The running worker; `None` if it could not start or has stopped.
#[derive(Default)]
pub struct WorkerState(Mutex<Option<Worker>>);

impl WorkerState {
    /// Starts the worker. On failure the reason is returned and commands
    /// report that the worker is missing.
    pub fn start(&self, app: AppHandle) -> Result<(), String> {
        let worker = Worker::start(
            crate::drivers::registry().clone(),
            Arc::new(KeyringStore),
            move |event| {
                if let Err(error) = app.emit(EVENT, &event) {
                    tracing::error!("cannot hand an event to the web view: {error}");
                }
            },
        )
        .map_err(|error| error.to_string())?;
        *self.lock() = Some(worker);
        Ok(())
    }

    /// Hands `command` to the worker; false if it is not running.
    pub fn send(&self, command: Command) -> bool {
        match &*self.lock() {
            Some(worker) => {
                worker.send(command);
                true
            }
            None => false,
        }
    }

    /// Closes the connections properly and stops the worker.
    pub fn stop(&self) {
        let worker = self.lock().take();
        drop(worker);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Worker>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}
