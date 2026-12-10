//! The background worker of the core. Commands come from the web view;
//! every event goes back to it as the Tauri event `worker`.

use std::sync::{Arc, Mutex};

use sondasql_core::secrets::KeyringStore;
use sondasql_core::worker::{Command, Worker};
use tauri::AppHandle;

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
            move |event| crate::results::forward(&app, event),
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sondasql_core::secrets::MemoryStore;
    use sondasql_core::worker::Event;
    use sondasql_core::ConnectParams;

    use super::*;

    fn next(worker: &Worker, what: &str) -> Event {
        let started = std::time::Instant::now();
        loop {
            if let Some(event) = worker.events().next() {
                return event;
            }
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "no event: {what}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A SQLite connection leaves the worker free for the next ones.
    #[test]
    fn connections_after_sqlite() {
        let worker = Worker::start_polled(
            crate::drivers::registry().clone(),
            Arc::new(MemoryStore::default()),
            || {},
        )
        .unwrap();
        let dir = std::env::temp_dir().join(format!("sondasql-worker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for conn in 1..=3u64 {
            let params = ConnectParams {
                host: dir.join(format!("{conn}.db")).display().to_string(),
                ..ConnectParams::default()
            };
            worker.send(Command::Connect {
                conn,
                driver: "sqlite".into(),
                params,
            });
            let event = next(&worker, "connected");
            assert!(
                matches!(&event, Event::Connected { result: Ok(_), .. }),
                "{event:?}"
            );
            worker.send(Command::ListDatabases {
                conn,
                request: conn,
            });
            let event = next(&worker, "databases");
            assert!(
                matches!(&event, Event::Databases { result: Ok(_), .. }),
                "{event:?}"
            );
            worker.send(Command::ListObjects {
                conn,
                request: conn,
                database: "main".into(),
            });
            let event = next(&worker, "objects");
            assert!(
                matches!(&event, Event::Objects { result: Ok(_), .. }),
                "{event:?}"
            );
            worker.send(Command::LoadCompletions {
                conn,
                request: conn,
                database: "main".into(),
            });
            let event = next(&worker, "completions");
            assert!(
                matches!(&event, Event::Completions { result: Ok(_), .. }),
                "{event:?}"
            );
        }
        worker.send(Command::Disconnect { conn: 1 });
        worker.send(Command::TestConnection {
            request: 9,
            driver: "sqlite".into(),
            params: ConnectParams {
                host: dir.join("t.db").display().to_string(),
                ..ConnectParams::default()
            },
        });
        let event = next(&worker, "tested");
        assert!(
            matches!(&event, Event::ConnectionTested { result: Ok(_), .. }),
            "{event:?}"
        );
        drop(worker);
        let _ = std::fs::remove_dir_all(dir);
    }
}
