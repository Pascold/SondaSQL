//! SSH tunnels: the database is reached through an SSH server, as
//! `ssh -L` does. A tunnel listens on a free port of `127.0.0.1` and sends
//! every connection made to it through the SSH session to the database
//! server, so drivers connect to it as to any server.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, Handle};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// How long connecting and logging in to the SSH server may take.
const CONNECT_LIMIT: Duration = Duration::from_secs(20);
/// Keeps idle tunnels open through firewalls that drop quiet connections.
const KEEPALIVE: Duration = Duration::from_secs(30);

/// How the SSH server is logged in to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SshAuth {
    #[default]
    Password,
    /// A private key file, with a passphrase or without.
    Key,
    /// The keys of a running SSH agent (ssh-agent, the OpenSSH agent of
    /// Windows or Pageant).
    Agent,
}

/// The SSH server a connection goes through.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshParams {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: SshAuth,
    /// The password, or the passphrase of the key file; empty for none.
    #[serde(default)]
    pub secret: String,
    /// The private key, for [`SshAuth::Key`]; `~` is the home folder.
    #[serde(default)]
    pub key_file: String,
    /// The fingerprint of the server's key the user trusts, such as
    /// `SHA256:…`. A server with another key is refused.
    #[serde(default)]
    pub host_key: String,
}

/// Never prints the password, so parameters can be logged safely.
impl fmt::Debug for SshParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshParams")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("auth", &self.auth)
            .field("secret", &"***")
            .field("key_file", &self.key_file)
            .field("host_key", &self.host_key)
            .finish()
    }
}

impl SshParams {
    /// `host:port`, for messages.
    pub fn address(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// The key an SSH server shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKey {
    /// Such as `ssh-ed25519`.
    pub algorithm: String,
    /// `SHA256:…`, as `ssh-keygen -l` shows it.
    pub fingerprint: String,
}

/// Checks the server's key against the trusted fingerprint and remembers
/// the key it saw.
struct Client {
    trusted: Option<String>,
    seen: Arc<Mutex<Option<HostKey>>>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let (algorithm, fingerprint) = match server_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => (
                key.algorithm().to_string(),
                key.fingerprint(HashAlg::Sha256).to_string(),
            ),
            PublicKeyOrCertificate::Certificate(certificate) => (
                certificate.algorithm().to_string(),
                certificate
                    .public_key()
                    .fingerprint(HashAlg::Sha256)
                    .to_string(),
            ),
        };
        let accepted = self.trusted.as_deref() == Some(fingerprint.as_str());
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(HostKey {
            algorithm,
            fingerprint,
        });
        Ok(accepted)
    }
}

fn config() -> Arc<client::Config> {
    let mut config = client::Config::default();
    config.keepalive_interval = Some(KEEPALIVE);
    config.keepalive_max = 4;
    config.nodelay = true;
    Arc::new(config)
}

/// Connects to the SSH server, checking its key against `trusted`
/// (`None` to only read the key).
async fn handshake(
    ssh: &SshParams,
    trusted: Option<String>,
) -> (Result<Handle<Client>, russh::Error>, Option<HostKey>) {
    let seen = Arc::new(Mutex::new(None));
    let client = Client {
        trusted,
        seen: seen.clone(),
    };
    let address = (ssh.host.trim().to_owned(), ssh.port);
    let result =
        match tokio::time::timeout(CONNECT_LIMIT, client::connect(config(), address, client)).await
        {
            Ok(result) => result,
            Err(_) => Err(russh::Error::ConnectionTimeout),
        };
    let seen = seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
    (result, seen)
}

/// The key the SSH server shows, to ask the user whether to trust it. No
/// login is tried.
pub async fn host_key(host: &str, port: u16) -> Result<HostKey, String> {
    let ssh = SshParams {
        host: host.to_owned(),
        port,
        ..SshParams::default()
    };
    let (result, seen) = handshake(&ssh, None).await;
    match (seen, result) {
        (Some(key), _) => Ok(key),
        (None, Err(error)) => Err(failure(&ssh, &error.to_string())),
        (None, Ok(_)) => Err(failure(&ssh, "the server showed no key")),
    }
}

fn failure(ssh: &SshParams, message: &str) -> String {
    format!("SSH {}: {message}", ssh.address())
}

/// `~/…` in the home folder.
fn key_path(file: &str) -> PathBuf {
    let file = file.trim();
    if let Some(rest) = file.strip_prefix("~/").or_else(|| file.strip_prefix("~\\")) {
        if let Some(dirs) = directories::BaseDirs::new() {
            return dirs.home_dir().join(rest);
        }
    }
    PathBuf::from(file)
}

/// Logs in to an open SSH session.
async fn login(handle: &mut Handle<Client>, ssh: &SshParams) -> Result<(), String> {
    let user = ssh.user.trim().to_owned();
    let accepted = match ssh.auth {
        SshAuth::Password => handle
            .authenticate_password(user, ssh.secret.clone())
            .await
            .map_err(|e| e.to_string())?
            .success(),
        SshAuth::Key => {
            if ssh.key_file.trim().is_empty() {
                return Err("no private key file is given".into());
            }
            let path = key_path(&ssh.key_file);
            let passphrase = (!ssh.secret.is_empty()).then_some(ssh.secret.as_str());
            let key = russh::keys::load_secret_key(&path, passphrase).map_err(|e| match e {
                russh::keys::Error::KeyIsEncrypted => {
                    format!("the key {} needs its passphrase", path.display())
                }
                e => format!("{}: {e}", path.display()),
            })?;
            let hash = handle
                .best_supported_rsa_hash()
                .await
                .map_err(|e| e.to_string())?
                .flatten();
            handle
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(|e| e.to_string())?
                .success()
        }
        SshAuth::Agent => agent_login(handle, &user).await?,
    };
    if accepted {
        Ok(())
    } else {
        Err(format!(
            "the server refused the login of {}",
            ssh.user.trim()
        ))
    }
}

/// Tries every key of the SSH agent.
#[cfg(unix)]
async fn agent_login(handle: &mut Handle<Client>, user: &str) -> Result<bool, String> {
    let agent = russh::keys::agent::client::AgentClient::connect_env()
        .await
        .map_err(|e| format!("no SSH agent is running ({e})"))?;
    agent_keys(handle, user, agent).await
}

/// Tries every key of the OpenSSH agent of Windows, or else of Pageant.
#[cfg(windows)]
async fn agent_login(handle: &mut Handle<Client>, user: &str) -> Result<bool, String> {
    use russh::keys::agent::client::AgentClient;
    if let Ok(agent) = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
        if agent_keys(handle, user, agent).await? {
            return Ok(true);
        }
    }
    match AgentClient::connect_pageant().await {
        Ok(agent) => agent_keys(handle, user, agent).await,
        Err(e) => Err(format!("no SSH agent or Pageant is running ({e})")),
    }
}

async fn agent_keys<S>(
    handle: &mut Handle<Client>,
    user: &str,
    mut agent: russh::keys::agent::client::AgentClient<S>,
) -> Result<bool, String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let identities = agent
        .request_identities()
        .await
        .map_err(|e| format!("the SSH agent: {e}"))?;
    let hash = handle
        .best_supported_rsa_hash()
        .await
        .map_err(|e| e.to_string())?
        .flatten();
    for identity in identities {
        let key = identity.public_key().into_owned();
        match handle
            .authenticate_publickey_with(user, key, hash, &mut agent)
            .await
        {
            Ok(result) if result.success() => return Ok(true),
            Ok(_) => {}
            Err(error) => tracing::debug!("the SSH agent did not sign: {error}"),
        }
    }
    Ok(false)
}

/// An open tunnel. Dropping it closes the port and the SSH session.
pub struct Tunnel {
    local: SocketAddr,
    handle: Arc<Handle<Client>>,
    listener: JoinHandle<()>,
}

impl fmt::Debug for Tunnel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tunnel")
            .field("local", &self.local)
            .finish()
    }
}

impl Tunnel {
    /// Logs in to the SSH server and forwards a free local port to
    /// `target_host:target_port`, as the SSH server sees it.
    pub async fn open(
        ssh: &SshParams,
        target_host: &str,
        target_port: u16,
    ) -> Result<Self, String> {
        if ssh.host_key.is_empty() {
            return Err(failure(ssh, "the server's key is not trusted yet"));
        }
        let (result, seen) = handshake(ssh, Some(ssh.host_key.clone())).await;
        let mut handle = match result {
            Ok(handle) => handle,
            Err(russh::Error::UnknownKey) => {
                let seen = seen.map(|k| k.fingerprint).unwrap_or_default();
                return Err(failure(
                    ssh,
                    &format!(
                        "the server's key changed: {seen} instead of the trusted {}. \
                         If the server was set up again, forget the key in the session",
                        ssh.host_key
                    ),
                ));
            }
            Err(error) => return Err(failure(ssh, &error.to_string())),
        };
        tokio::time::timeout(CONNECT_LIMIT, login(&mut handle, ssh))
            .await
            .map_err(|_| failure(ssh, "logging in took too long"))?
            .map_err(|e| failure(ssh, &e))?;
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| format!("a local port for the SSH tunnel: {e}"))?;
        let local = listener.local_addr().map_err(|e| e.to_string())?;
        let handle = Arc::new(handle);
        let target = (target_host.trim().to_owned(), target_port);
        let listener = tokio::spawn(forward(listener, handle.clone(), target));
        Ok(Self {
            local,
            handle,
            listener,
        })
    }

    /// The local port connections go to.
    pub fn port(&self) -> u16 {
        self.local.port()
    }

    /// The SSH session ended, for example after a network failure.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed() || self.listener.is_finished()
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.listener.abort();
        let handle = self.handle.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = handle
                    .disconnect(russh::Disconnect::ByApplication, "", "en")
                    .await;
            });
        }
    }
}

/// Sends every connection to the local port through the SSH session.
async fn forward(listener: TcpListener, handle: Arc<Handle<Client>>, target: (String, u16)) {
    let mut connections = tokio::task::JoinSet::new();
    loop {
        let (mut socket, from) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(error) => {
                tracing::warn!("the SSH tunnel stopped accepting: {error}");
                return;
            }
        };
        let handle = handle.clone();
        let (host, port) = target.clone();
        connections.spawn(async move {
            let channel = match handle
                .channel_open_direct_tcpip(
                    host,
                    u32::from(port),
                    from.ip().to_string(),
                    u32::from(from.port()),
                )
                .await
            {
                Ok(channel) => channel,
                Err(error) => {
                    tracing::warn!("the SSH server did not open the tunnel: {error}");
                    return;
                }
            };
            let mut stream = channel.into_stream();
            if let Err(error) = tokio::io::copy_bidirectional(&mut socket, &mut stream).await {
                tracing::debug!("a tunneled connection ended: {error}");
            }
        });
        // Finished connections are not kept.
        while connections.try_join_next().is_some() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_not_printed() {
        let ssh = SshParams {
            host: "bastion".into(),
            port: 22,
            user: "me".into(),
            secret: "hunter2".into(),
            ..SshParams::default()
        };
        let shown = format!("{ssh:?}");
        assert!(!shown.contains("hunter2"));
        assert_eq!(ssh.address(), "bastion:22");
    }

    #[test]
    fn key_files_may_start_at_home() {
        let home = directories::BaseDirs::new().unwrap().home_dir().to_owned();
        assert_eq!(key_path("~/.ssh/id_ed25519"), home.join(".ssh/id_ed25519"));
        assert_eq!(key_path(" /keys/a "), PathBuf::from("/keys/a"));
    }

    use russh::keys::ssh_key::private::Ed25519Keypair;
    use russh::keys::ssh_key::{LineEnding, PrivateKey, PublicKey};
    use russh::server::{
        Auth, ChannelOpenHandle, Msg, Session as ServerSession, VerifiedPublicKey,
    };
    use russh::Channel;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    fn key(seed: u8) -> PrivateKey {
        PrivateKey::from(Ed25519Keypair::from_seed(&[seed; 32]))
    }

    /// An SSH server that lets `me` in with the password `pw` or the
    /// client key, and forwards ports.
    #[derive(Clone)]
    struct TestServer {
        client_key: PublicKey,
    }

    impl russh::server::Handler for TestServer {
        type Error = russh::Error;

        async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
            Ok(if user == "me" && password == "pw" {
                Auth::Accept
            } else {
                Auth::reject()
            })
        }

        async fn auth_publickey(
            &mut self,
            user: &str,
            key: VerifiedPublicKey<'_>,
        ) -> Result<Auth, Self::Error> {
            Ok(
                if user == "me" && key.public_key.key_data() == self.client_key.key_data() {
                    Auth::Accept
                } else {
                    Auth::reject()
                },
            )
        }

        async fn channel_open_direct_tcpip(
            &mut self,
            channel: Channel<Msg>,
            host: &str,
            port: u32,
            _originator: &str,
            _originator_port: u32,
            reply: ChannelOpenHandle,
            _session: &mut ServerSession,
        ) -> Result<(), Self::Error> {
            let target = format!("{host}:{port}");
            reply.accept().await;
            tokio::spawn(async move {
                if let Ok(mut socket) = TcpStream::connect(target).await {
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
                }
            });
            Ok(())
        }
    }

    /// Starts the SSH server and a server that answers every line with
    /// it in upper case; returns their ports.
    async fn servers() -> (u16, u16) {
        let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_port = echo.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = echo.accept().await {
                tokio::spawn(async move {
                    let mut buffer = [0; 64];
                    while let Ok(n) = socket.read(&mut buffer).await {
                        if n == 0
                            || socket
                                .write_all(&buffer[..n].to_ascii_uppercase())
                                .await
                                .is_err()
                        {
                            break;
                        }
                    }
                });
            }
        });
        let mut config = russh::server::Config::default();
        config.keys = vec![key(1)];
        config.auth_rejection_time = Duration::from_millis(10);
        config.auth_rejection_time_initial = Some(Duration::ZERO);
        let config = Arc::new(config);
        let server = TestServer {
            client_key: key(2).public_key().clone(),
        };
        let ssh = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ssh_port = ssh.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((socket, _)) = ssh.accept().await {
                let _ = russh::server::run_stream(config.clone(), socket, server.clone()).await;
            }
        });
        (ssh_port, echo_port)
    }

    async fn ask(port: u16, text: &str) -> String {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        socket.write_all(text.as_bytes()).await.unwrap();
        let mut answer = vec![0; text.len()];
        socket.read_exact(&mut answer).await.unwrap();
        String::from_utf8(answer).unwrap()
    }

    #[tokio::test]
    async fn tunnels_forward_connections_through_the_ssh_server() {
        let (ssh_port, echo_port) = servers().await;
        let fingerprint = key(1).public_key().fingerprint(HashAlg::Sha256).to_string();
        let shown = host_key("127.0.0.1", ssh_port).await.unwrap();
        assert_eq!(shown.fingerprint, fingerprint);
        assert_eq!(shown.algorithm, "ssh-ed25519");

        let mut ssh = SshParams {
            host: "127.0.0.1".into(),
            port: ssh_port,
            user: "me".into(),
            auth: SshAuth::Password,
            secret: "pw".into(),
            key_file: String::new(),
            host_key: fingerprint.clone(),
        };
        let tunnel = Tunnel::open(&ssh, "127.0.0.1", echo_port).await.unwrap();
        // Every connection to the local port goes through.
        assert_eq!(ask(tunnel.port(), "first").await, "FIRST");
        assert_eq!(ask(tunnel.port(), "second").await, "SECOND");
        // More than the window of an SSH channel, both ways at once.
        let (mut from, mut to) = TcpStream::connect(("127.0.0.1", tunnel.port()))
            .await
            .unwrap()
            .into_split();
        let sent = b"rows of a large table ".repeat(400_000);
        let mut received = vec![0; sent.len()];
        let (written, read) = tokio::join!(to.write_all(&sent), from.read_exact(&mut received));
        written.unwrap();
        read.unwrap();
        assert!(received == sent.to_ascii_uppercase());
        assert!(!tunnel.is_closed());
        drop(tunnel);

        ssh.secret = "wrong".into();
        let error = Tunnel::open(&ssh, "127.0.0.1", echo_port)
            .await
            .unwrap_err();
        assert!(error.contains("refused the login"), "{error}");

        // A key file, here without a passphrase.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("id_ed25519");
        std::fs::write(&path, key(2).to_openssh(LineEnding::LF).unwrap().as_bytes()).unwrap();
        ssh.auth = SshAuth::Key;
        ssh.secret = String::new();
        ssh.key_file = path.display().to_string();
        let tunnel = Tunnel::open(&ssh, "127.0.0.1", echo_port).await.unwrap();
        assert_eq!(ask(tunnel.port(), "key").await, "KEY");
        drop(tunnel);

        // Another key than the trusted one: someone may be in between.
        ssh.host_key = key(3).public_key().fingerprint(HashAlg::Sha256).to_string();
        let error = Tunnel::open(&ssh, "127.0.0.1", echo_port)
            .await
            .unwrap_err();
        assert!(
            error.contains("changed") && error.contains(&fingerprint),
            "{error}"
        );
    }

    #[tokio::test]
    async fn untrusted_servers_are_refused() {
        let ssh = SshParams {
            host: "127.0.0.1".into(),
            port: 1,
            ..SshParams::default()
        };
        let error = Tunnel::open(&ssh, "127.0.0.1", 3306).await.unwrap_err();
        assert!(error.contains("not trusted"), "{error}");
    }
}
