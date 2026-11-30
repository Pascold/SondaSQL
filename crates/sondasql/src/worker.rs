//! Background work: a tokio runtime on its own thread. The UI sends
//! [`Command`]s and receives [`Event`]s; every event wakes the UI, which
//! therefore never waits for a server or the password store.

use std::sync::mpsc;
use std::sync::Arc;

use sondasql_core::{ConnectParams, ServerInfo};
use tokio::sync::mpsc as tokio_mpsc;

use crate::secrets::SecretStore;

/// Identifies a request so its answer can be matched, and an answer to an
/// outdated request ignored.
pub type RequestId = u64;

#[derive(Debug)]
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
}

pub struct Worker {
    commands: tokio_mpsc::UnboundedSender<Command>,
    events: mpsc::Receiver<Event>,
}

impl Worker {
    /// Starts the runtime thread. `wake` is called after every event, for
    /// example `egui::Context::request_repaint`.
    pub fn start(
        secrets: Arc<dyn SecretStore>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("sondasql-worker")
            .enable_all()
            .build()?;
        let (command_tx, mut command_rx) = tokio_mpsc::unbounded_channel::<Command>();
        let (event_tx, event_rx) = mpsc::channel();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        std::thread::Builder::new()
            .name("sondasql-runtime".into())
            .spawn(move || {
                runtime.block_on(async move {
                    while let Some(command) = command_rx.recv().await {
                        let events = event_tx.clone();
                        let wake = wake.clone();
                        let secrets = secrets.clone();
                        tokio::spawn(async move {
                            let event = handle(command, secrets).await;
                            if events.send(event).is_ok() {
                                wake();
                            }
                        });
                    }
                });
            })?;
        Ok(Self {
            commands: command_tx,
            events: event_rx,
        })
    }

    pub fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            tracing::error!("the worker has stopped");
        }
    }

    /// Events that arrived since the last call.
    pub fn events(&self) -> impl Iterator<Item = Event> + '_ {
        self.events.try_iter()
    }

    #[cfg(test)]
    fn wait(&self) -> Event {
        self.events
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("no event from the worker")
    }
}

async fn handle(command: Command, secrets: Arc<dyn SecretStore>) -> Event {
    match command {
        Command::TestConnection {
            request,
            driver,
            params,
        } => Event::ConnectionTested {
            request,
            result: test_connection(&driver, &params).await,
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
    }
}

async fn test_connection(driver: &str, params: &ConnectParams) -> Result<ServerInfo, String> {
    let driver =
        crate::drivers::find(driver).ok_or_else(|| format!("unknown database type {driver}"))?;
    let connection = driver.connect(params).await.map_err(|e| e.to_string())?;
    let info = connection.server_info().clone();
    if let Err(error) = connection.close().await {
        tracing::debug!("closing the test connection failed: {error}");
    }
    Ok(info)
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

    use sondasql_core::TlsMode;

    use super::*;
    use crate::secrets::MemoryStore;

    fn worker() -> (Worker, Arc<AtomicUsize>) {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        let worker = Worker::start(Arc::new(MemoryStore::default()), move || {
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
            driver: "mysql".into(),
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
}
