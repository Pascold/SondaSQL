//! User settings: model, defaults and persistence.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::ssh::{SshAuth, SshParams};
use crate::{ConnectParams, TlsMode};
use serde::{Deserialize, Serialize};

/// Current schema version of `config.toml`.
pub const CONFIG_VERSION: u32 = 1;

/// Rows per page of the Data tab unless the user chooses otherwise.
pub const DEFAULT_PAGE_SIZE: u32 = 1000;
/// Smallest and largest page size.
pub const PAGE_SIZES: (u32, u32) = (10, 100_000);
/// Most SQL files listed under File > Recent SQL files.
pub const MAX_RECENT_FILES: usize = 10;
/// Colors a session can have, as the web view names them.
pub const SESSION_COLORS: [&str; 6] = ["red", "orange", "yellow", "green", "blue", "purple"];

const FILE_HEADER: &str = "\
# SondaSQL configuration.
# Passwords are never stored here; they live in the system password store.

";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot access {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid configuration file: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("cannot serialize configuration: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error(
        "configuration version {0} is newer than this SondaSQL supports ({CONFIG_VERSION}); \
         please update SondaSQL"
    )]
    TooNew(i64),
}

/// UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    En,
    Pl,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::En, Language::Pl];

    /// Language matching a BCP 47 locale such as `pl-PL`, English otherwise.
    pub fn from_locale(locale: &str) -> Language {
        if locale.to_ascii_lowercase().starts_with("pl") {
            Language::Pl
        } else {
            Language::En
        }
    }

    /// Name of the language in the language itself.
    pub fn native_name(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Pl => "Polski",
        }
    }
}

/// UI colour theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Dark,
    Light,
    /// Follow the operating system.
    #[default]
    System,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::Dark, Theme::Light, Theme::System];
}

/// A saved connection. The password is not part of it: it lives in the
/// system password store under the session id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// Stable identifier, also the key of the saved password.
    pub id: String,
    pub name: String,
    /// Driver id, see [`crate::Driver::id`].
    pub driver: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Database selected after connecting; empty for none.
    pub database: String,
    /// Encrypt the connection.
    pub tls: bool,
    /// With TLS, check that the certificate is valid for the host.
    pub tls_verify: bool,
    /// Keep the password in the system password store.
    pub save_password: bool,
    /// Marks the session in the tree and the status bar, for example red
    /// for production: one of [`SESSION_COLORS`], empty for none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// Only statements that read run; editing, operations from the tree
    /// and imports are refused.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// The folder of the session manager it is listed in, such as
    /// `Production`; empty for none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// The SSH server the connection goes through.
    #[serde(skip_serializing_if = "SshSession::is_unused")]
    pub ssh: SshSession,
    /// The server product seen at the last connection, such as `mariadb`
    /// (see [`crate::Product`]), so the session shows its icon before it
    /// connects; empty until it has connected.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub product: String,
    /// A note about the session.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub comment: String,
    /// Ask for the user and password on every connection; none is saved.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub prompt_login: bool,
    /// Compress what goes between client and server (MariaDB and MySQL).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub compress: bool,
    /// The databases the tree shows, separated by semicolons; empty for all.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub databases: String,
    /// A regular expression: databases whose names match are not shown.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hide_databases: String,
    /// A file of statements run on every new connection.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub startup_script: String,
    /// Statements stop after this many seconds; 0 for no limit.
    #[serde(skip_serializing_if = "is_zero")]
    pub query_timeout: u32,
    /// Seconds without work after which the connection is checked; 0 for
    /// never.
    #[serde(skip_serializing_if = "is_zero")]
    pub keepalive: u32,
    /// Use the time zone of this computer in the session.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub client_time_zone: bool,
    /// Connections start in manual commit mode: changes wait in a
    /// transaction until they are committed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub manual_commit: bool,
    /// Allow the clear-text password plugin (MariaDB and MySQL).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cleartext_auth: bool,
    /// With TLS checked, the certificate must also be valid for the host
    /// name; otherwise only its authority is checked.
    #[serde(skip_serializing_if = "is_true")]
    pub tls_verify_host: bool,
    /// With TLS: encrypted from the first byte (SQL Server 2022 and later).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tls_strict: bool,
    /// Certificate files in PEM: the authority, and the client's
    /// certificate and key.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tls_ca: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tls_cert: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tls_key: String,
    /// The file statements are written to; `%session`, `%y`, `%m` and
    /// `%d` become the session's name and the date.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub log_file: String,
    /// Which statements the log keeps: structure, data, reads.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub log_ddl: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub log_dml: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub log_reads: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_true(b: &bool) -> bool {
    *b
}

/// How often a session connected, kept apart from the session itself so
/// saving the session form does not touch it. Times are Unix seconds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionStats {
    /// When the session was made; 0 if not known (made before SondaSQL
    /// counted).
    pub created: u64,
    pub last_connected: u64,
    pub connected: u64,
    pub failed: u64,
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The SSH tunnel of a session. Its password or the passphrase of its key
/// is kept in the system password store, see [`ssh_secret_id`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshSession {
    /// Connect through the SSH server.
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: SshAuth,
    /// The private key, for [`SshAuth::Key`].
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key_file: String,
    /// Fingerprint of the server's key the user trusts; empty until the
    /// first connection asks.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host_key: String,
}

impl Default for SshSession {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: 22,
            user: String::new(),
            auth: SshAuth::Password,
            key_file: String::new(),
            host_key: String::new(),
        }
    }
}

impl SshSession {
    /// Nothing worth writing to the file.
    fn is_unused(&self) -> bool {
        !self.enabled && self.host.is_empty()
    }

    /// A secret (password or passphrase) is asked for.
    pub fn has_secret(&self) -> bool {
        self.enabled && self.auth != SshAuth::Agent
    }
}

/// Key of a session's SSH password or passphrase in the password store.
pub fn ssh_secret_id(session_id: &str) -> String {
    format!("{session_id}-ssh")
}

impl Default for Session {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            driver: "mysql".into(),
            host: "localhost".into(),
            port: 3306,
            user: "root".into(),
            database: String::new(),
            tls: false,
            tls_verify: false,
            save_password: true,
            color: String::new(),
            read_only: false,
            folder: String::new(),
            ssh: SshSession::default(),
            product: String::new(),
            comment: String::new(),
            prompt_login: false,
            compress: false,
            databases: String::new(),
            hide_databases: String::new(),
            startup_script: String::new(),
            query_timeout: 0,
            keepalive: 0,
            client_time_zone: false,
            manual_commit: false,
            cleartext_auth: false,
            tls_verify_host: true,
            tls_strict: false,
            tls_ca: String::new(),
            tls_cert: String::new(),
            tls_key: String::new(),
            log_file: String::new(),
            log_ddl: false,
            log_dml: false,
            log_reads: false,
        }
    }
}

impl Session {
    pub fn tls_mode(&self) -> TlsMode {
        if self.tls && self.tls_strict {
            return TlsMode::Strict;
        }
        match (self.tls, self.tls_verify, self.tls_verify_host) {
            (false, _, _) => TlsMode::Disabled,
            (true, false, _) => TlsMode::Unverified,
            (true, true, true) => TlsMode::Verified,
            (true, true, false) => TlsMode::VerifiedCa,
        }
    }

    /// `ssh_secret` is the SSH password or the passphrase of the key.
    pub fn connect_params(&self, password: &str, ssh_secret: &str) -> ConnectParams {
        let database = self.database.trim();
        ConnectParams {
            host: self.host.trim().to_owned(),
            port: self.port,
            user: self.user.clone(),
            password: password.to_owned(),
            database: (!database.is_empty()).then(|| database.to_owned()),
            tls: self.tls_mode(),
            read_only: self.read_only,
            ssh: self.ssh.enabled.then(|| SshParams {
                host: self.ssh.host.trim().to_owned(),
                port: self.ssh.port,
                user: self.ssh.user.trim().to_owned(),
                auth: self.ssh.auth,
                secret: if self.ssh.has_secret() {
                    ssh_secret.to_owned()
                } else {
                    String::new()
                },
                key_file: self.ssh.key_file.trim().to_owned(),
                host_key: self.ssh.host_key.clone(),
            }),
            tls_host: None,
            tls_files: crate::TlsFiles {
                ca: self.tls_ca.trim().to_owned(),
                cert: self.tls_cert.trim().to_owned(),
                key: self.tls_key.trim().to_owned(),
            },
            compress: self.compress,
            cleartext_auth: self.cleartext_auth,
            setup: crate::SessionSetup {
                client_time_zone: self.client_time_zone,
                query_timeout: self.query_timeout,
                startup_script: self.startup_script.trim().to_owned(),
                keepalive: self.keepalive,
                // A read-only session changes nothing to commit.
                manual_commit: self.manual_commit && !self.read_only,
                log: self.query_log(),
            },
        }
    }

    /// The log of the session's statements, if it keeps one.
    pub fn query_log(&self) -> Option<crate::log::QueryLog> {
        let path = self.log_file.trim();
        if path.is_empty() || !(self.log_ddl || self.log_dml || self.log_reads) {
            return None;
        }
        // The name goes into a path: characters no file name may have go.
        let name: String = self
            .name
            .chars()
            .map(|c| {
                if "<>:\"/\\|?*".contains(c) || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        Some(crate::log::QueryLog {
            path: path.replace("%session", name.trim()),
            ddl: self.log_ddl,
            dml: self.log_dml,
            reads: self.log_reads,
        })
    }

    /// The session as it is saved: names trimmed and the port, typed as
    /// text, checked. Otherwise every field that is wrong.
    pub fn checked(&self, port: &str) -> Result<Session, Vec<SessionProblem>> {
        self.checked_for(port, crate::DriverKind::Server)
    }

    /// The same for a database of `kind`: a file needs only its path (in
    /// the host), no port, user, encryption or tunnel.
    pub fn checked_for(
        &self,
        port: &str,
        kind: crate::DriverKind,
    ) -> Result<Session, Vec<SessionProblem>> {
        if kind == crate::DriverKind::File {
            let mut session = self.clone();
            session.port = 0;
            session.tls = false;
            session.tls_verify = false;
            session.ssh.enabled = false;
            let checked = session.checked_parts("0", false);
            return match checked {
                Ok(session) => Ok(session),
                Err(problems) => Err(problems
                    .into_iter()
                    .map(|p| {
                        if p == SessionProblem::Host {
                            SessionProblem::File
                        } else {
                            p
                        }
                    })
                    .collect()),
            };
        }
        self.checked_parts(port, true)
    }

    fn checked_parts(&self, port: &str, server: bool) -> Result<Session, Vec<SessionProblem>> {
        let mut problems = Vec::new();
        let mut session = self.clone();
        session.name = session.name.trim().to_owned();
        session.folder = session.folder.trim().to_owned();
        session.host = session.host.trim().to_owned();
        session.database = session.database.trim().to_owned();
        session.comment = session.comment.trim_end().to_owned();
        session.databases = session
            .databases
            .split(';')
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .collect::<Vec<_>>()
            .join(";");
        session.hide_databases = session.hide_databases.trim().to_owned();
        // Its password is asked for every time, never kept.
        if session.prompt_login {
            session.save_password = false;
        }
        for path in [
            &mut session.startup_script,
            &mut session.tls_ca,
            &mut session.tls_cert,
            &mut session.tls_key,
            &mut session.log_file,
        ] {
            *path = path.trim().to_owned();
        }
        if !SESSION_COLORS.contains(&session.color.as_str()) {
            session.color.clear();
        }
        if session.name.is_empty() {
            problems.push(SessionProblem::Name);
        }
        if session.host.is_empty() {
            problems.push(SessionProblem::Host);
        }
        if server {
            match port.trim().parse::<u16>() {
                Ok(port) if port > 0 => session.port = port,
                _ => problems.push(SessionProblem::Port),
            }
            // A session that asks for the login has no user of its own.
            if session.user.is_empty() && !session.prompt_login {
                problems.push(SessionProblem::User);
            }
            if session.tls && session.tls_cert.is_empty() != session.tls_key.is_empty() {
                problems.push(SessionProblem::TlsClientPair);
            }
        }
        let ssh = &mut session.ssh;
        ssh.host = ssh.host.trim().to_owned();
        ssh.user = ssh.user.trim().to_owned();
        ssh.key_file = ssh.key_file.trim().to_owned();
        if ssh.enabled {
            if ssh.host.is_empty() {
                problems.push(SessionProblem::SshHost);
            }
            if ssh.port == 0 {
                problems.push(SessionProblem::SshPort);
            }
            if ssh.user.is_empty() {
                problems.push(SessionProblem::SshUser);
            }
            if ssh.auth == SshAuth::Key && ssh.key_file.is_empty() {
                problems.push(SessionProblem::SshKeyFile);
            }
        }
        if problems.is_empty() {
            Ok(session)
        } else {
            Err(problems)
        }
    }
}

/// A field of a session that cannot be saved as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionProblem {
    /// The name is empty.
    Name,
    /// The host is empty.
    Host,
    /// The port is not a number from 1 to 65535.
    Port,
    /// The user is empty.
    User,
    /// A database file is not chosen.
    File,
    /// The SSH host is empty.
    SshHost,
    /// The SSH port is 0.
    SshPort,
    /// The SSH user is empty.
    SshUser,
    /// Logging in with a key, but no key file is chosen.
    SshKeyFile,
    /// A client certificate without its key, or a key without its
    /// certificate.
    TlsClientPair,
}

impl SessionProblem {
    /// Key of the message in `assets/i18n`.
    pub fn text_key(self) -> &'static str {
        match self {
            SessionProblem::Name => "sessions.problem_name",
            SessionProblem::Host => "sessions.problem_host",
            SessionProblem::Port => "sessions.problem_port",
            SessionProblem::User => "sessions.problem_user",
            SessionProblem::File => "sessions.problem_file",
            SessionProblem::SshHost => "sessions.problem_ssh_host",
            SessionProblem::SshPort => "sessions.problem_ssh_port",
            SessionProblem::SshUser => "sessions.problem_ssh_user",
            SessionProblem::SshKeyFile => "sessions.problem_ssh_key_file",
            SessionProblem::TlsClientPair => "sessions.problem_tls_client_pair",
        }
    }
}

/// What saving a session does with its password in the system password
/// store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasswordAction {
    /// Leave the store alone.
    Keep,
    Store(String),
    Remove,
}

impl PasswordAction {
    /// `session` is saved; `before` is the saved version (`None` for a new
    /// session) and `changed` tells whether the password was typed in since
    /// then.
    pub fn on_save(
        session: &Session,
        before: Option<&Session>,
        changed: bool,
        password: &str,
    ) -> Self {
        if session.save_password {
            if !changed && before.is_some() {
                PasswordAction::Keep
            } else if password.is_empty() {
                PasswordAction::Remove
            } else {
                PasswordAction::Store(password.to_owned())
            }
        } else if before.is_some_and(|b| b.save_password) {
            // The password is no longer kept.
            PasswordAction::Remove
        } else {
            PasswordAction::Keep
        }
    }

    /// The same for the SSH password or passphrase, kept under
    /// [`ssh_secret_id`] when the session keeps passwords and its tunnel
    /// asks for one.
    pub fn on_save_ssh(
        session: &Session,
        before: Option<&Session>,
        changed: bool,
        secret: &str,
    ) -> Self {
        let kept = |s: &Session| s.save_password && s.ssh.has_secret();
        if kept(session) {
            if !changed && before.is_some_and(kept) {
                PasswordAction::Keep
            } else if secret.is_empty() {
                PasswordAction::Remove
            } else {
                PasswordAction::Store(secret.to_owned())
            }
        } else if before.is_some_and(kept) {
            PasswordAction::Remove
        } else {
            PasswordAction::Keep
        }
    }
}

/// True if `id` can identify a session and its saved password.
pub fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A new session id that none of `sessions` uses. Ids are never derived
/// from the name or the host, so renaming a session keeps its password.
pub fn new_session_id(sessions: &[Session]) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut candidate = (nanos as u64) & 0xFFFF_FFFF_FFFF;
    loop {
        let id = format!("{candidate:012x}");
        if !sessions.iter().any(|s| s.id == id) {
            return id;
        }
        candidate = candidate.wrapping_add(1);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub config_version: u32,
    /// `None` means "follow the system language".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<Language>,
    pub theme: Theme,
    /// Rows per page in the Data tab.
    pub page_size: u32,
    /// Ask GitHub on start whether a newer release exists.
    pub check_updates: bool,
    /// A session opens the tabs it had the last time, not only its query
    /// editors.
    pub restore_tabs: bool,
    /// Ask before an `UPDATE` or `DELETE` without `WHERE` runs.
    pub confirm_every_row: bool,
    /// SQL files opened or saved last, newest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_files: Vec<String>,
    /// In the order of the session list.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<Session>,
    /// How often each session connected, by session id.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub session_stats: std::collections::BTreeMap<String, SessionStats>,
    /// Keyboard shortcuts changed from their defaults: the id of a command
    /// and its keys, such as `"query.new" = "mod+shift+n"`. Empty keys
    /// mean the command has no shortcut.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub shortcuts: std::collections::BTreeMap<String, String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            config_version: CONFIG_VERSION,
            language: None,
            theme: Theme::default(),
            page_size: DEFAULT_PAGE_SIZE,
            check_updates: true,
            restore_tabs: false,
            confirm_every_row: true,
            recent_files: Vec::new(),
            sessions: Vec::new(),
            session_stats: Default::default(),
            shortcuts: Default::default(),
        }
    }
}

/// True if `id` and `keys` can be a changed shortcut: an id such as
/// `query.new` and keys such as `mod+shift+n` or none. The web view
/// knows the commands; this only keeps odd text out of the file.
pub fn valid_shortcut(id: &str, keys: &str) -> bool {
    let id_ok = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_');
    id_ok && keys.chars().count() <= 40 && !keys.chars().any(char::is_control)
}

/// What an import of settings and sessions changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    /// Sessions added.
    pub added: usize,
    /// Sessions left out: the same session is here already.
    pub known: usize,
    /// The settings were taken.
    pub settings: bool,
}

impl AppConfig {
    /// The settings and sessions to take to another computer: no recent
    /// files and no statistics. Passwords are never in the file.
    pub fn exported(&self) -> Self {
        Self {
            recent_files: Vec::new(),
            session_stats: Default::default(),
            ..self.clone()
        }
    }

    /// Takes the settings (with `settings`) and the sessions (with
    /// `sessions`) of an exported file. A session that is here already, up
    /// to its id, is left out; one whose id is taken gets a new id.
    pub fn import(&mut self, other: AppConfig, settings: bool, sessions: bool) -> Imported {
        let mut imported = Imported::default();
        if settings {
            self.language = other.language;
            self.theme = other.theme;
            self.page_size = other.page_size.clamp(PAGE_SIZES.0, PAGE_SIZES.1);
            self.check_updates = other.check_updates;
            self.restore_tabs = other.restore_tabs;
            self.confirm_every_row = other.confirm_every_row;
            self.shortcuts = other.shortcuts;
            imported.settings = true;
        }
        if sessions {
            for mut session in other.sessions {
                let same = |known: &Session| {
                    Session {
                        id: session.id.clone(),
                        ..known.clone()
                    } == session
                };
                if self.sessions.iter().any(same) {
                    imported.known += 1;
                    continue;
                }
                if !valid_session_id(&session.id)
                    || self.sessions.iter().any(|s| s.id == session.id)
                {
                    session.id = new_session_id(&self.sessions);
                }
                self.sessions.push(session);
                imported.added += 1;
            }
        }
        imported
    }

    /// Puts `path` first in the recent files. Returns whether the list
    /// changed.
    pub fn add_recent_file(&mut self, path: &str) -> bool {
        if self.recent_files.first().is_some_and(|first| first == path) {
            return false;
        }
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.to_owned());
        self.recent_files.truncate(MAX_RECENT_FILES);
        true
    }

    /// Takes `path` off the recent files. Returns whether it was there.
    pub fn remove_recent_file(&mut self, path: &str) -> bool {
        let before = self.recent_files.len();
        self.recent_files.retain(|p| p != path);
        self.recent_files.len() != before
    }

    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    /// Keeps `product` as the server product of session `id`; `false` when
    /// it was known already (or the session is gone), so nothing changed.
    pub fn remember_product(&mut self, id: &str, product: &str) -> bool {
        match self.sessions.iter_mut().find(|s| s.id == id) {
            Some(session) if session.product != product => {
                session.product = product.to_owned();
                true
            }
            _ => false,
        }
    }

    /// Puts the sessions in the order of `ids`; sessions it does not name
    /// follow in their old order. `false` when the order stayed the same.
    pub fn order_sessions(&mut self, ids: &[String]) -> bool {
        let before: Vec<String> = self.sessions.iter().map(|s| s.id.clone()).collect();
        let rank = |id: &str| ids.iter().position(|i| i == id).unwrap_or(ids.len());
        self.sessions.sort_by_key(|s| rank(&s.id));
        self.sessions.iter().map(|s| &s.id).ne(before.iter())
    }

    /// Counts a connection of session `id`, made or failed.
    pub fn record_connection(&mut self, id: &str, ok: bool) {
        let stats = self.session_stats.entry(id.to_owned()).or_default();
        if ok {
            stats.connected += 1;
            stats.last_connected = now_seconds();
        } else {
            stats.failed += 1;
        }
    }

    /// Replaces the session with the same id, or adds it at the end.
    pub fn upsert_session(&mut self, session: Session) {
        if !self.sessions.iter().any(|s| s.id == session.id) {
            self.session_stats
                .entry(session.id.clone())
                .or_default()
                .created = now_seconds();
        }
        match self.sessions.iter_mut().find(|s| s.id == session.id) {
            Some(existing) => *existing = session,
            None => self.sessions.push(session),
        }
    }

    pub fn remove_session(&mut self, id: &str) -> Option<Session> {
        let index = self.sessions.iter().position(|s| s.id == id)?;
        self.session_stats.remove(id);
        Some(self.sessions.remove(index))
    }

    /// Parses a configuration file. Missing keys get their defaults and
    /// unknown keys are dropped, so older and newer files keep working.
    /// Sessions are read one by one: a broken entry is dropped instead of
    /// making the whole file unreadable.
    pub fn from_toml(text: &str) -> Result<Self, ConfigError> {
        let mut table: toml::Table = toml::from_str(text)?;
        let version = table
            .get("config_version")
            .and_then(toml::Value::as_integer)
            .unwrap_or(0);
        if version > i64::from(CONFIG_VERSION) {
            return Err(ConfigError::TooNew(version));
        }
        let sessions = table.remove("sessions");
        // A broken list only loses the list.
        let recent_files = table
            .remove("recent_files")
            .and_then(|value| value.try_into::<Vec<String>>().ok())
            .unwrap_or_default();
        // Broken counts only lose the counts.
        let session_stats = table
            .remove("session_stats")
            .and_then(|value| value.try_into().ok())
            .unwrap_or_default();
        let mut config: AppConfig = table.try_into()?;
        config.session_stats = session_stats;
        config.config_version = CONFIG_VERSION;
        config.page_size = config.page_size.clamp(PAGE_SIZES.0, PAGE_SIZES.1);
        config.sessions = parse_sessions(sessions);
        config.recent_files = recent_files;
        config.recent_files.truncate(MAX_RECENT_FILES);
        Ok(config)
    }

    pub fn to_toml(&self) -> Result<String, ConfigError> {
        Ok(format!("{FILE_HEADER}{}", toml::to_string_pretty(self)?))
    }

    /// Loads the configuration, returning defaults if the file does not
    /// exist.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_toml(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(ConfigError::Io {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// Saves the configuration atomically (temporary file + rename).
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        write_private(path, self.to_toml()?.as_bytes())
    }
}

/// Reads the `[[sessions]]` entries. Missing fields get their defaults;
/// entries with an invalid or repeated id are dropped.
fn parse_sessions(value: Option<toml::Value>) -> Vec<Session> {
    let Some(toml::Value::Array(entries)) = value else {
        return Vec::new();
    };
    let mut sessions: Vec<Session> = Vec::new();
    for entry in entries {
        match entry.try_into::<Session>() {
            Ok(session)
                if valid_session_id(&session.id)
                    && !sessions.iter().any(|s| s.id == session.id) =>
            {
                sessions.push(session);
            }
            Ok(session) => tracing::warn!("dropping a session with the id {:?}", session.id),
            Err(error) => tracing::warn!("dropping an unreadable session: {error}"),
        }
    }
    sessions
}

/// Why the settings could not be read; the defaults are used instead.
#[derive(Debug)]
pub struct LoadProblem {
    pub error: ConfigError,
    /// Where the unreadable file was copied to, if it was.
    pub backup: Option<PathBuf>,
}

/// Loads `config.toml`. A file that cannot be parsed (or is too new) is
/// copied to `config.toml.bak` and the defaults are used, so saving new
/// settings never loses it.
pub fn load_or_default(path: &Path) -> (AppConfig, Option<LoadProblem>) {
    match AppConfig::load(path) {
        Ok(config) => (config, None),
        Err(error) => {
            tracing::error!("cannot read {}: {error}", path.display());
            let backup = match &error {
                ConfigError::Parse(_) | ConfigError::TooNew(_) => back_up(path).ok(),
                ConfigError::Io { .. } | ConfigError::Serialize(_) => None,
            };
            (AppConfig::default(), Some(LoadProblem { error, backup }))
        }
    }
}

/// Size and position of the main window, kept in `window.toml` so the
/// window opens where it was closed. Sizes and positions are in logical
/// pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

impl WindowState {
    /// The saved state; `None` if there is none or it cannot be read
    /// (the window then opens with its default size).
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let state: Self = toml::from_str(&text)
            .map_err(|e| tracing::warn!("ignoring {}: {e}", path.display()))
            .ok()?;
        (state.width >= 100.0
            && state.height >= 100.0
            && state.x.is_finite()
            && state.y.is_finite())
        .then_some(state)
    }

    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        write_private(path, toml::to_string(self)?.as_bytes())
    }
}

/// Copies a configuration file that could not be read next to it
/// (`config.toml.bak`), so saving new settings does not lose it.
pub fn back_up(path: &Path) -> Result<PathBuf, ConfigError> {
    let backup = path.with_extension("toml.bak");
    std::fs::copy(path, &backup)
        .and_then(|_| crate::private::restrict(&backup))
        .map_err(|source| ConfigError::Io {
            path: backup.clone(),
            source,
        })?;
    Ok(backup)
}

/// Writes `contents` to `path` via a temporary file in the same directory so
/// a crash never leaves a half-written file behind.
pub fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), ConfigError> {
    write(path, contents, false)
}

/// [`write_atomic`] for the files of the data folder, which only the
/// owner may read (see [`crate::private`]).
pub fn write_private(path: &Path, contents: &[u8]) -> Result<(), ConfigError> {
    write(path, contents, true)
}

fn write(path: &Path, contents: &[u8], private: bool) -> Result<(), ConfigError> {
    let io_err = |source| ConfigError::Io {
        path: path.to_owned(),
        source,
    };
    if let Some(dir) = path.parent() {
        if private {
            crate::private::create_dir_all(dir).map_err(io_err)?;
        } else {
            std::fs::create_dir_all(dir).map_err(io_err)?;
        }
    }
    let tmp = temporary_beside(path);
    let created = if private {
        crate::private::options()
            .write(true)
            .create_new(true)
            .open(&tmp)
    } else {
        crate::private::create_like(&tmp, path)
    };
    let written = created.and_then(|mut file| {
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    });
    written.map_err(|error| {
        let _ = std::fs::remove_file(&tmp);
        io_err(error)
    })
}

/// A name for a file that becomes `path` once it is complete: in the same
/// directory, and not taken.
pub fn temporary_beside(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    (0..)
        .map(|n| path.with_file_name(format!("{name}.{n}.part")))
        .find(|p| !p.exists())
        .expect("endless")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_folder_and_read_only_of_a_session() {
        let session = Session {
            id: "p1".into(),
            name: "prod".into(),
            color: "red".into(),
            read_only: true,
            folder: " Production ".into(),
            ..Session::default()
        };
        assert!(session.connect_params("", "").read_only);
        let checked = session.checked("3306").unwrap();
        assert_eq!(checked.color, "red");
        assert_eq!(checked.folder, "Production");
        let odd = Session {
            color: "pink".into(),
            ..checked.clone()
        };
        assert_eq!(odd.checked("3306").unwrap().color, "");
        let mut config = AppConfig::default();
        config.sessions.push(checked.clone());
        let back = AppConfig::from_toml(&config.to_toml().unwrap()).unwrap();
        assert_eq!(back.sessions, [checked]);
        let plain = AppConfig::from_toml("[[sessions]]\nid = \"a\"\nname = \"x\"\n").unwrap();
        assert!(!plain.sessions[0].read_only);
        assert_eq!(plain.sessions[0].color, "");
        assert_eq!(plain.sessions[0].folder, "");
    }

    #[test]
    fn recent_files_are_newest_first_and_survive_a_broken_list() {
        let mut config = AppConfig::default();
        assert!(config.add_recent_file("a.sql"));
        assert!(config.add_recent_file("b.sql"));
        assert!(!config.add_recent_file("b.sql"));
        assert!(config.add_recent_file("a.sql"));
        assert_eq!(config.recent_files, ["a.sql", "b.sql"]);
        for k in 0..20 {
            config.add_recent_file(&format!("{k}.sql"));
        }
        assert_eq!(config.recent_files.len(), MAX_RECENT_FILES);
        assert_eq!(config.recent_files[0], "19.sql");
        assert!(config.remove_recent_file("19.sql"));
        assert!(!config.remove_recent_file("19.sql"));

        let text = config.to_toml().unwrap();
        assert_eq!(AppConfig::from_toml(&text).unwrap(), config);
        let broken = AppConfig::from_toml(
            "recent_files = 5
theme = \"light\"
",
        )
        .unwrap();
        assert!(broken.recent_files.is_empty());
        assert_eq!(broken.theme, Theme::Light);
    }

    #[test]
    fn defaults_round_trip() {
        let config = AppConfig::default();
        let text = config.to_toml().unwrap();
        assert!(text.starts_with("# SondaSQL configuration."));
        assert!(!text.contains("language"));
        assert_eq!(AppConfig::from_toml(&text).unwrap(), config);
    }

    #[test]
    fn missing_keys_get_defaults_and_unknown_keys_are_dropped() {
        let config = AppConfig::from_toml("theme = \"light\"\nfuture_option = 1\n").unwrap();
        assert_eq!(config.theme, Theme::Light);
        assert_eq!(config.language, None);
        assert_eq!(config.config_version, CONFIG_VERSION);
        assert!(!config.to_toml().unwrap().contains("future_option"));
    }

    #[test]
    fn settings_and_sessions_go_to_another_computer() {
        let session = |id: &str, host: &str| Session {
            id: id.into(),
            name: host.into(),
            host: host.into(),
            ..Session::default()
        };
        let mut there = AppConfig {
            theme: Theme::Dark,
            recent_files: vec!["a.sql".into()],
            sessions: vec![session("s1", "alpha"), session("s2", "beta")],
            ..AppConfig::default()
        };
        there.shortcuts.insert("query.new".into(), "f8".into());
        there
            .session_stats
            .insert("s1".into(), SessionStats::default());
        let exported = there.exported();
        assert!(exported.recent_files.is_empty() && exported.session_stats.is_empty());
        let file = exported.to_toml().unwrap();

        let mut here = AppConfig {
            sessions: vec![session("x9", "alpha"), session("s2", "gamma")],
            ..AppConfig::default()
        };
        let imported = here.import(AppConfig::from_toml(&file).unwrap(), true, true);
        // `alpha` is here under another id; `beta` is new, but its id is
        // taken by `gamma`.
        assert_eq!(
            imported,
            Imported {
                added: 1,
                known: 1,
                settings: true
            }
        );
        assert_eq!(here.theme, Theme::Dark);
        assert_eq!(
            here.shortcuts.get("query.new").map(String::as_str),
            Some("f8")
        );
        let beta = here.sessions.iter().find(|s| s.host == "beta").unwrap();
        assert_ne!(beta.id, "s2");
        assert_eq!(here.sessions.len(), 3);

        let mut only = AppConfig::default();
        let imported = only.import(AppConfig::from_toml(&file).unwrap(), false, true);
        assert!(!imported.settings);
        assert_eq!(only.theme, Theme::default());
        assert_eq!(only.sessions.len(), 2);
    }

    #[test]
    fn shortcuts_are_stored_when_changed() {
        assert!(!AppConfig::default()
            .to_toml()
            .unwrap()
            .contains("shortcuts"));
        let mut config = AppConfig::default();
        config.sessions.push(Session {
            id: "abc".into(),
            ..Session::default()
        });
        config
            .shortcuts
            .insert("query.new".into(), "mod+shift+n".into());
        config
            .shortcuts
            .insert("query.explain".into(), String::new());
        let text = config.to_toml().unwrap();
        assert!(text.contains("\"query.new\" = \"mod+shift+n\""), "{text}");
        assert_eq!(AppConfig::from_toml(&text).unwrap(), config);
    }

    #[test]
    fn valid_shortcuts() {
        assert!(valid_shortcut("query.new", "mod+shift+n"));
        assert!(valid_shortcut("grid.find_next", ""));
        assert!(valid_shortcut("tab.close", "mod+,"));
        assert!(!valid_shortcut("", "f5"));
        assert!(!valid_shortcut("Query New", "f5"));
        assert!(!valid_shortcut("query.new", "mod+\n"));
        assert!(!valid_shortcut("query.new", &"a".repeat(41)));
    }

    #[test]
    fn language_is_stored_when_chosen() {
        let config = AppConfig {
            language: Some(Language::Pl),
            ..AppConfig::default()
        };
        let text = config.to_toml().unwrap();
        assert!(text.contains("language = \"pl\""));
        assert_eq!(AppConfig::from_toml(&text).unwrap(), config);
    }

    #[test]
    fn newer_files_are_rejected() {
        let error = AppConfig::from_toml("config_version = 99\n").unwrap_err();
        assert!(matches!(error, ConfigError::TooNew(99)));
    }

    #[test]
    fn update_check_is_on_by_default_and_can_be_disabled() {
        assert!(AppConfig::default().check_updates);
        assert!(!AppConfig::default().restore_tabs);
        assert!(
            AppConfig::from_toml("config_version = 1\n")
                .unwrap()
                .check_updates
        );
        let config = AppConfig::from_toml("check_updates = false\n").unwrap();
        assert!(!config.check_updates);
        let text = config.to_toml().unwrap();
        assert!(!AppConfig::from_toml(&text).unwrap().check_updates);
    }

    #[test]
    fn page_size_defaults_and_limits() {
        assert_eq!(AppConfig::default().page_size, DEFAULT_PAGE_SIZE);
        assert_eq!(
            AppConfig::from_toml("page_size = 3\n").unwrap().page_size,
            10
        );
        assert_eq!(
            AppConfig::from_toml("page_size = 9999999\n")
                .unwrap()
                .page_size,
            100_000
        );
        assert_eq!(
            AppConfig::from_toml("page_size = 250\n").unwrap().page_size,
            250
        );
    }

    #[test]
    fn invalid_values_are_errors() {
        assert!(AppConfig::from_toml("theme = \"purple\"\n").is_err());
        assert!(AppConfig::from_toml("not toml at all [").is_err());
    }

    #[test]
    fn save_load_and_back_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("config.toml");
        assert_eq!(AppConfig::load(&path).unwrap(), AppConfig::default());

        let config = AppConfig {
            language: Some(Language::En),
            theme: Theme::System,
            ..AppConfig::default()
        };
        config.save(&path).unwrap();
        assert_eq!(AppConfig::load(&path).unwrap(), config);
        let files = std::fs::read_dir(path.parent().unwrap()).unwrap();
        assert_eq!(files.count(), 1, "nothing but the settings");

        let backup = back_up(&path).unwrap();
        assert_eq!(backup, dir.path().join("nested").join("config.toml.bak"));
        assert_eq!(
            std::fs::read_to_string(backup).unwrap(),
            std::fs::read_to_string(&path).unwrap()
        );
    }

    #[test]
    fn window_state_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("window.toml");
        assert_eq!(WindowState::load(&path), None);
        let state = WindowState {
            x: -1200.0,
            y: 40.5,
            width: 1280.0,
            height: 800.0,
            maximized: true,
        };
        state.save(&path).unwrap();
        assert_eq!(WindowState::load(&path), Some(state));
        // A tiny or broken window is not restored.
        WindowState {
            width: 10.0,
            ..state
        }
        .save(&path)
        .unwrap();
        assert_eq!(WindowState::load(&path), None);
        std::fs::write(&path, "width = [").unwrap();
        assert_eq!(WindowState::load(&path), None);
    }

    #[test]
    fn unreadable_files_are_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let (config, problem) = load_or_default(&path);
        assert_eq!(config, AppConfig::default());
        assert!(problem.is_none());

        std::fs::write(&path, "theme = [").unwrap();
        let (config, problem) = load_or_default(&path);
        assert_eq!(config, AppConfig::default());
        let problem = problem.unwrap();
        assert!(matches!(problem.error, ConfigError::Parse(_)));
        let backup = problem.backup.unwrap();
        assert_eq!(std::fs::read_to_string(backup).unwrap(), "theme = [");
    }

    fn session(id: &str) -> Session {
        Session {
            id: id.into(),
            name: format!("Session {id}"),
            ..Session::default()
        }
    }

    #[test]
    fn sessions_take_the_order_given() {
        let mut config = AppConfig::default();
        for id in ["a", "b", "c", "d"] {
            config.upsert_session(session(id));
        }
        let ids = |c: &AppConfig| c.sessions.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        assert!(config.order_sessions(&["c".into(), "a".into(), "x".into()]));
        assert_eq!(ids(&config), ["c", "a", "b", "d"]);
        assert!(!config.order_sessions(&ids(&config)));
        assert!(config.remember_product("b", "mariadb"));
        assert!(!config.remember_product("b", "mariadb"));
        assert_eq!(config.session("b").unwrap().product, "mariadb");
    }

    #[test]
    fn sessions_round_trip() {
        let config = AppConfig {
            sessions: vec![
                session("a1"),
                Session {
                    tls: true,
                    database: "testdb".into(),
                    ..session("b2")
                },
            ],
            ..AppConfig::default()
        };
        let text = config.to_toml().unwrap();
        assert!(text.contains("[[sessions]]"));
        assert!(!text
            .lines()
            .any(|line| line.trim_start().starts_with("password")));
        assert_eq!(AppConfig::from_toml(&text).unwrap(), config);
    }

    #[test]
    fn broken_sessions_are_dropped_one_by_one() {
        let text = r#"
            [[sessions]]
            id = "ok1"
            name = "Kept"
            port = 3307

            [[sessions]]
            id = "bad port"
            port = "not a number"

            [[sessions]]
            id = ""
            name = "No id"

            [[sessions]]
            id = "ok1"
            name = "Repeated id"
        "#;
        let config = AppConfig::from_toml(text).unwrap();
        assert_eq!(config.sessions.len(), 1);
        let kept = &config.sessions[0];
        assert_eq!(kept.name, "Kept");
        assert_eq!(kept.port, 3307);
        assert_eq!(kept.host, "localhost", "missing fields get defaults");
    }

    #[test]
    fn upsert_and_remove_sessions() {
        let mut config = AppConfig::default();
        config.upsert_session(session("a"));
        config.upsert_session(session("b"));
        config.upsert_session(Session {
            name: "Renamed".into(),
            ..session("a")
        });
        assert_eq!(config.sessions.len(), 2);
        assert_eq!(config.session("a").unwrap().name, "Renamed");
        assert_eq!(config.remove_session("a").unwrap().id, "a");
        assert!(config.remove_session("a").is_none());
        assert_eq!(config.sessions.len(), 1);
    }

    #[test]
    fn new_session_ids_are_unique_and_valid() {
        let mut sessions = Vec::new();
        for _ in 0..50 {
            let id = new_session_id(&sessions);
            assert!(valid_session_id(&id), "{id}");
            sessions.push(session(&id));
        }
        assert!(!valid_session_id(""));
        assert!(!valid_session_id("with space"));
    }

    #[test]
    fn sessions_are_checked_and_trimmed() {
        let mut draft = session("abc");
        draft.name = "  Local ".into();
        draft.host = " localhost".into();
        draft.database = " testdb ".into();
        let checked = draft.checked(" 3307 ").unwrap();
        assert_eq!(checked.name, "Local");
        assert_eq!(checked.host, "localhost");
        assert_eq!(checked.database, "testdb");
        assert_eq!(checked.port, 3307);

        draft.name = " ".into();
        draft.host = String::new();
        draft.user = String::new();
        assert_eq!(
            draft.checked("70000").unwrap_err(),
            vec![
                SessionProblem::Name,
                SessionProblem::Host,
                SessionProblem::Port,
                SessionProblem::User,
            ]
        );
        assert!(session("abc").checked("0").is_err());
        assert_eq!(SessionProblem::Port.text_key(), "sessions.problem_port");
    }

    #[test]
    fn password_actions_on_save() {
        let saved = session("abc");
        let not_kept = Session {
            save_password: false,
            ..saved.clone()
        };
        let on_save = PasswordAction::on_save;
        assert_eq!(
            on_save(&saved, None, false, "pw"),
            PasswordAction::Store("pw".into())
        );
        assert_eq!(on_save(&saved, None, false, ""), PasswordAction::Remove);
        assert_eq!(
            on_save(&saved, Some(&saved), false, "pw"),
            PasswordAction::Keep
        );
        assert_eq!(
            on_save(&saved, Some(&saved), true, "new"),
            PasswordAction::Store("new".into())
        );
        assert_eq!(
            on_save(&saved, Some(&saved), true, ""),
            PasswordAction::Remove
        );
        assert_eq!(
            on_save(&not_kept, Some(&saved), false, "pw"),
            PasswordAction::Remove
        );
        assert_eq!(
            on_save(&not_kept, Some(&not_kept), true, "pw"),
            PasswordAction::Keep
        );
        assert_eq!(on_save(&not_kept, None, true, "pw"), PasswordAction::Keep);
    }

    #[test]
    fn manual_commit_reaches_the_connection_unless_read_only() {
        let s = Session {
            manual_commit: true,
            ..session("x")
        };
        let params = s.checked("3306").unwrap().connect_params("pw", "");
        assert!(params.setup.manual_commit);
        let read_only = Session {
            read_only: true,
            ..s
        };
        let params = read_only.checked("3306").unwrap().connect_params("pw", "");
        assert!(!params.setup.manual_commit);
        // Saved only when on.
        let text = toml::to_string(&session("y")).unwrap();
        assert!(!text.contains("manual_commit"), "{text}");
    }

    #[test]
    fn heidisql_like_options_reach_the_connection() {
        let s = Session {
            name: "Prod: main".into(),
            tls: true,
            tls_verify: true,
            tls_verify_host: false,
            tls_ca: " ca.pem ".into(),
            tls_cert: "client.pem".into(),
            tls_key: "client.key".into(),
            compress: true,
            cleartext_auth: true,
            client_time_zone: true,
            query_timeout: 30,
            keepalive: 20,
            startup_script: "init.sql".into(),
            log_file: "logs/%session/%y.sql".into(),
            log_ddl: true,
            ..session("x")
        };
        let checked = s.checked("3306").unwrap();
        let params = checked.connect_params("pw", "");
        assert_eq!(params.tls, TlsMode::VerifiedCa);
        assert_eq!(params.tls_files.ca, "ca.pem");
        assert!(params.compress && params.cleartext_auth);
        assert!(params.setup.client_time_zone);
        assert_eq!(params.setup.query_timeout, 30);
        assert_eq!(params.setup.keepalive, 20);
        assert_eq!(params.setup.startup_script, "init.sql");
        let log = params.setup.log.unwrap();
        assert_eq!(log.path, "logs/Prod_ main/%y.sql");
        assert!(log.ddl && !log.dml && !log.reads);
        // No kind chosen, no log.
        let quiet = Session {
            log_ddl: false,
            ..checked.clone()
        };
        assert!(quiet.query_log().is_none());

        // A client certificate needs its key.
        let half = Session {
            tls_key: String::new(),
            ..s.clone()
        };
        assert_eq!(
            half.checked("3306"),
            Err(vec![SessionProblem::TlsClientPair])
        );
        // A session that asks for the login needs no user and keeps no
        // password.
        let asking = Session {
            user: String::new(),
            prompt_login: true,
            save_password: true,
            ..session("y")
        };
        let asking = asking.checked("3306").unwrap();
        assert!(!asking.save_password);

        // The options survive the file; defaults stay out of it.
        let mut config = AppConfig::default();
        config.upsert_session(checked.clone());
        let text = config.to_toml().unwrap();
        assert!(!text.contains("tls_verify_host = true"));
        assert!(text.contains("tls_verify_host = false"));
        let back = AppConfig::from_toml(&text).unwrap();
        assert_eq!(back.sessions[0], checked);
        assert!(back.session_stats["x"].created > 0);
        let plain = AppConfig::from_toml(
            &AppConfig {
                sessions: vec![session("z")],
                ..AppConfig::default()
            }
            .to_toml()
            .unwrap(),
        )
        .unwrap();
        assert!(plain.sessions[0].tls_verify_host);
    }

    #[test]
    fn connections_are_counted() {
        let mut config = AppConfig::default();
        config.upsert_session(session("a"));
        config.record_connection("a", true);
        config.record_connection("a", false);
        config.record_connection("a", true);
        let stats = &config.session_stats["a"];
        assert_eq!((stats.connected, stats.failed), (2, 1));
        assert!(stats.last_connected >= stats.created && stats.created > 0);
        // Saving the session again keeps its counts.
        config.upsert_session(session("a"));
        assert_eq!(config.session_stats["a"].connected, 2);
        let text = config.to_toml().unwrap();
        assert_eq!(
            AppConfig::from_toml(&text).unwrap().session_stats,
            config.session_stats
        );
        // Broken counts do not break the file.
        let broken = format!("{text}\n[session_stats.b]\nconnected = \"many\"\n");
        assert!(AppConfig::from_toml(&broken).is_ok());
        config.remove_session("a");
        assert!(config.session_stats.is_empty());
    }

    #[test]
    fn connect_params_from_a_session() {
        let mut s = Session {
            host: " db.local ".into(),
            database: "  ".into(),
            ..session("x")
        };
        let params = s.connect_params("pw", "ssh-pw");
        assert_eq!(params.host, "db.local");
        assert_eq!(params.ssh, None, "no tunnel unless it is on");
        assert_eq!(params.database, None);
        assert_eq!(params.password, "pw");
        assert_eq!(params.tls, TlsMode::Disabled);
        s.tls = true;
        assert_eq!(s.tls_mode(), TlsMode::Unverified);
        s.tls_verify = true;
        assert_eq!(s.tls_mode(), TlsMode::Verified);
        s.tls = false;
        assert_eq!(s.tls_mode(), TlsMode::Disabled, "verify needs TLS");
    }

    #[test]
    fn ssh_tunnels_of_sessions() {
        let mut s = Session {
            ssh: SshSession {
                enabled: true,
                host: " bastion ".into(),
                user: "me".into(),
                auth: SshAuth::Key,
                ..SshSession::default()
            },
            ..session("x")
        };
        assert_eq!(s.checked("3306"), Err(vec![SessionProblem::SshKeyFile]));
        s.ssh.key_file = "~/.ssh/id_ed25519".into();
        s.ssh.port = 0;
        assert_eq!(s.checked("3306"), Err(vec![SessionProblem::SshPort]));
        s.ssh.port = 2222;
        let s = s.checked("3306").unwrap();
        assert_eq!(s.ssh.host, "bastion");
        let ssh = s.connect_params("pw", "phrase").ssh.unwrap();
        assert_eq!((ssh.port, ssh.secret.as_str()), (2222, "phrase"));
        assert_eq!(ssh.auth, SshAuth::Key);

        // An agent needs no secret, and none is passed on.
        let agent = Session {
            ssh: SshSession {
                auth: SshAuth::Agent,
                ..s.ssh.clone()
            },
            ..s.clone()
        };
        assert_eq!(agent.connect_params("pw", "x").ssh.unwrap().secret, "");

        // A tunnel that is off is not checked; an unused one is not saved.
        let off = Session {
            ssh: SshSession {
                enabled: false,
                host: String::new(),
                ..SshSession::default()
            },
            ..session("y")
        };
        assert!(off.checked("3306").is_ok());
        let text = toml::to_string(&off).unwrap();
        assert!(!text.contains("ssh"), "{text}");
        let text = toml::to_string(&s).unwrap();
        let back: Session = toml::from_str(&text).unwrap();
        assert_eq!(back, s);
        assert_eq!(ssh_secret_id("abc"), "abc-ssh");
    }

    #[test]
    fn file_sessions_need_only_a_file() {
        let file = Session {
            driver: "sqlite".into(),
            host: " C:\\data\\shop.db ".into(),
            user: String::new(),
            tls: true,
            ..session("f")
        };
        let checked = file.checked_for("", crate::DriverKind::File).unwrap();
        assert_eq!(checked.host, "C:\\data\\shop.db");
        assert!(!checked.tls);
        let missing = Session {
            host: String::new(),
            ..file
        };
        assert_eq!(
            missing.checked_for("", crate::DriverKind::File),
            Err(vec![SessionProblem::File])
        );
    }

    #[test]
    fn ssh_secrets_on_save() {
        let mut tunneled = session("x");
        tunneled.ssh.enabled = true;
        let on_save = PasswordAction::on_save_ssh;
        assert_eq!(
            on_save(&tunneled, None, false, "s"),
            PasswordAction::Store("s".into())
        );
        assert_eq!(
            on_save(&tunneled, Some(&tunneled), false, "s"),
            PasswordAction::Keep
        );
        // The tunnel was switched on: its secret is new.
        let plain = session("x");
        assert_eq!(
            on_save(&tunneled, Some(&plain), false, "s"),
            PasswordAction::Store("s".into())
        );
        assert_eq!(
            on_save(&plain, Some(&tunneled), false, ""),
            PasswordAction::Remove
        );
        let mut agent = tunneled.clone();
        agent.ssh.auth = SshAuth::Agent;
        assert_eq!(
            on_save(&agent, Some(&tunneled), false, "s"),
            PasswordAction::Remove
        );
        assert_eq!(on_save(&plain, None, false, ""), PasswordAction::Keep);
    }

    #[test]
    fn language_from_locale() {
        assert_eq!(Language::from_locale("pl-PL"), Language::Pl);
        assert_eq!(Language::from_locale("PL"), Language::Pl);
        assert_eq!(Language::from_locale("en-US"), Language::En);
        assert_eq!(Language::from_locale("de"), Language::En);
    }
}
