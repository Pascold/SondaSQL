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

    /// A session's startup script runs on its connection, its statements
    /// go to its log, and a ping keeps the idle connection.
    #[test]
    fn startup_script_log_and_ping() {
        let worker = Worker::start_polled(
            crate::drivers::registry().clone(),
            Arc::new(MemoryStore::default()),
            || {},
        )
        .unwrap();
        let dir = std::env::temp_dir().join(format!("sondasql-setup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("init.sql");
        std::fs::write(
            &script,
            "CREATE TABLE IF NOT EXISTS seen (n INTEGER);\nINSERT INTO seen VALUES (1);\n",
        )
        .unwrap();
        let log = sondasql_core::log::QueryLog {
            path: dir.join("log").join("%y.sql").display().to_string(),
            ddl: true,
            dml: true,
            reads: false,
        };
        let params = ConnectParams {
            host: dir.join("s.db").display().to_string(),
            setup: sondasql_core::SessionSetup {
                startup_script: script.display().to_string(),
                keepalive: 1,
                log: Some(log.clone()),
                ..Default::default()
            },
            ..ConnectParams::default()
        };
        worker.send(Command::Connect {
            conn: 1,
            driver: "sqlite".into(),
            params: params.clone(),
        });
        let event = next(&worker, "connected");
        assert!(
            matches!(&event, Event::Connected { result: Ok(_), .. }),
            "{event:?}"
        );
        // Idle past a few pings, then still answering.
        std::thread::sleep(Duration::from_millis(2500));
        worker.send(Command::Execute {
            conn: 1,
            request: 1,
            database: None,
            statements: vec![
                "SELECT count(*) FROM seen".into(),
                "UPDATE seen SET n = 2".into(),
            ],
            max_rows: 10,
            user: false,
        });
        let mut counted = None;
        loop {
            match next(&worker, "statements") {
                Event::Statement {
                    index: 0, result, ..
                } => {
                    let (outcomes, _) = result.expect("select");
                    if let sondasql_core::QueryOutcome::Rows { rows, .. } = &outcomes[0] {
                        counted = Some(rows.rows[0][0].to_text());
                    }
                }
                Event::Statement { result, .. } => {
                    result.expect("update");
                }
                Event::Executed { .. } => break,
                _ => {}
            }
        }
        assert_eq!(counted.as_deref(), Some("1"), "the script ran once");
        let written = std::fs::read_to_string(log.today_file()).unwrap();
        assert!(written.contains("UPDATE seen SET n = 2;"), "{written}");
        assert!(!written.contains("SELECT count"), "reads are not wanted");

        // A script that fails says where.
        std::fs::write(&script, "SELECT 1;\nSELEC nonsense;").unwrap();
        worker.send(Command::Connect {
            conn: 2,
            driver: "sqlite".into(),
            params,
        });
        match next(&worker, "connected") {
            Event::Connected {
                result: Err(error), ..
            } => {
                assert!(
                    error.contains("init.sql") && error.contains("line 2"),
                    "{error}"
                );
            }
            other => panic!("{other:?}"),
        }
        drop(worker);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pages_come_in_the_order_of_the_key() {
        let file = std::env::temp_dir().join(format!("sondasql-order-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let worker = Worker::start_polled(
            crate::drivers::registry().clone(),
            Arc::new(MemoryStore::default()),
            || {},
        )
        .unwrap();
        worker.send(Command::Connect {
            conn: 1,
            driver: "sqlite".into(),
            params: ConnectParams {
                host: file.display().to_string(),
                ..ConnectParams::default()
            },
        });
        next(&worker, "connected");
        worker.send(Command::Execute {
            conn: 1,
            request: 1,
            database: None,
            statements: vec![
                "CREATE TABLE t (k TEXT PRIMARY KEY, n INT)".into(),
                "INSERT INTO t VALUES ('c', 1), ('a', 1), ('b', 0)".into(),
            ],
            max_rows: 10,
            user: false,
        });
        while !matches!(next(&worker, "executed"), Event::Executed { .. }) {}
        let keys = |order: Option<(&str, bool)>| -> String {
            worker.send(Command::SelectPage {
                conn: 1,
                request: 2,
                query: sondasql_core::PageQuery {
                    database: "main".into(),
                    table: "t".into(),
                    filter: None,
                    order: order.map(|(column, descending)| sondasql_core::SortOrder {
                        column: column.into(),
                        descending,
                    }),
                    key: Vec::new(),
                    dump: None,
                    offset: 0,
                    limit: 10,
                },
            });
            match next(&worker, "page") {
                Event::Page { result, .. } => result
                    .unwrap()
                    .0
                    .rows
                    .rows
                    .iter()
                    .map(|row| match &row[0] {
                        sondasql_core::Value::Text(text) => text.clone(),
                        other => panic!("{other:?}"),
                    })
                    .collect(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(keys(None), "abc");
        assert_eq!(keys(Some(("n", false))), "bac");
        assert_eq!(keys(Some(("n", true))), "cab");
        drop(worker);
        let _ = std::fs::remove_file(&file);
    }
}
