//! Sessions of HeidiSQL, read from its settings: the Windows registry
//! (`HKEY_CURRENT_USER\Software\HeidiSQL\Servers`, read by the
//! application) or the `portable_settings.txt` of a portable copy. Folders
//! become the session's folder; passwords, which HeidiSQL keeps in a
//! reversible encoding, come along only when the user asks.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::config::{Session, SshSession};
use crate::ssh::SshAuth;

/// Deepest folder nesting read; HeidiSQL's settings can hold keys nested
/// in themselves by mistake.
const MAX_DEPTH: usize = 8;

/// A key of the settings with its values and subkeys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub values: BTreeMap<String, String>,
    pub children: Vec<Node>,
}

impl Node {
    fn value(&self, name: &str) -> &str {
        self.values.get(name).map_or("", |v| v.trim())
    }

    fn child_mut(&mut self, name: &str) -> &mut Node {
        let at = match self.children.iter().position(|c| c.name == name) {
            Some(at) => at,
            None => {
                self.children.push(Node {
                    name: name.to_owned(),
                    ..Node::default()
                });
                self.children.len() - 1
            }
        };
        &mut self.children[at]
    }
}

/// The `Servers` key of a `portable_settings.txt`: lines of
/// `Servers\Folder\Session\Value<|||>type<|||>text`.
pub fn parse_portable(text: &str) -> Node {
    let mut root = Node::default();
    for line in text.lines() {
        let mut parts = line.splitn(3, "<|||>");
        let (Some(path), Some(_kind), Some(value)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Some(path) = path.strip_prefix("Servers\\") else {
            continue;
        };
        let mut names: Vec<&str> = path.split('\\').collect();
        let Some(value_name) = names.pop() else {
            continue;
        };
        if names.is_empty() || names.len() > MAX_DEPTH {
            continue;
        }
        let mut node = &mut root;
        for name in names {
            node = node.child_mut(name);
        }
        // Line breaks are kept as this mark in the file.
        let value = value.replace("<}}}>", "\r\n");
        node.values.insert(value_name.to_owned(), value);
    }
    root
}

/// A password as HeidiSQL keeps it: each character's code plus a salt as
/// two hex digits, then the salt digit (1 to 9). Since HeidiSQL 12.11 a
/// password with characters above U+00FF has four hex digits for each UTF-16
/// unit, and a `0` after the salt digit. Empty if it cannot be read.
pub fn decode_password(encoded: &str) -> String {
    let encoded = encoded.trim();
    match encoded.strip_suffix('0') {
        Some(wide) => decode_units(wide, 4, u32::from(u16::MAX) + 1),
        None => decode_units(encoded, 2, 255),
    }
    .unwrap_or_default()
}

/// Takes the salt, the last digit, off units of `width` hex digits, which
/// start again after `wrap`.
fn decode_units(encoded: &str, width: usize, wrap: u32) -> Option<String> {
    let salt = encoded.chars().last()?.to_digit(10)?;
    let units = encoded.as_bytes()[..encoded.len() - 1]
        .chunks_exact(width)
        .map(|unit| {
            let code = u32::from_str_radix(std::str::from_utf8(unit).ok()?, 16).ok()?;
            let code = code.checked_sub(salt).unwrap_or(code + wrap - salt);
            u16::try_from(code).ok()
        })
        .collect::<Option<Vec<u16>>>()?;
    String::from_utf16(&units).ok()
}

/// What kind of HeidiSQL session it is (its `NetType`).
fn kind(net_type: u32) -> Result<(&'static str, bool), &'static str> {
    // HeidiSQL's TNetType: the driver SondaSQL uses, and an SSH tunnel.
    match net_type {
        0 | 11 => Ok(("mysql", false)),
        2 => Ok(("mysql", true)),
        8 => Ok(("postgres", false)),
        9 => Ok(("postgres", true)),
        10 => Ok(("sqlite", false)),
        1 => Err("MariaDB / MySQL (named pipe)"),
        4 => Ok(("mssql", false)),
        3 | 5..=7 => Err("Microsoft SQL Server (not TCP/IP)"),
        12 | 13 => Err("InterBase"),
        14 | 15 => Err("Firebird"),
        _ => Err("?"),
    }
}

/// A session found in HeidiSQL's settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    /// Its place in the list, to pick it for the import.
    pub index: usize,
    pub name: String,
    /// The folders it is in, joined with ` / `; empty for none.
    pub folder: String,
    /// The session as SondaSQL saves it; `None` for a database type
    /// SondaSQL has no driver for, named in `kind`.
    pub session: Option<Session>,
    pub kind: String,
    /// HeidiSQL keeps a password (or an SSH password) for it.
    pub has_password: bool,
    /// How often HeidiSQL connected with it.
    #[serde(skip)]
    pub stats: crate::config::SessionStats,
    /// The passwords, decoded; never sent to the user interface.
    #[serde(skip)]
    pub password: Option<String>,
    #[serde(skip)]
    pub ssh_password: Option<String>,
}

fn session(node: &Node, folder: &str, driver: &'static str, tunnel: bool) -> Session {
    let databases = node.value("Databases");
    let database = databases.split(';').next().unwrap_or_default().trim();
    let sqlite = driver == "sqlite";
    let ssh_active = tunnel || node.value("SSHtunnelActive") == "1";
    let key_file = node.value("SSHtunnelPrivateKey");
    Session {
        id: String::new(),
        name: node.name.clone(),
        driver: driver.to_owned(),
        // SQLite keeps its files, separated by `;`, in the host.
        host: if sqlite {
            node.value("Host")
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned()
        } else {
            node.value("Host").to_owned()
        },
        port: node.value("Port").parse().unwrap_or(match driver {
            "postgres" => 5432,
            "mssql" => 1433,
            "sqlite" => 0,
            _ => 3306,
        }),
        user: node.value("User").to_owned(),
        database: if sqlite {
            String::new()
        } else {
            database.to_owned()
        },
        // The login of SQL Server is encrypted at least, so all of it can be.
        tls: !sqlite && (node.value("SSL_Active") == "1" || driver == "mssql"),
        // 0 checks nothing, 1 the authority, 2 also the host name.
        tls_verify: !sqlite && matches!(node.value("SSL_Verification"), "1" | "2"),
        tls_verify_host: node.value("SSL_Verification") != "1",
        tls_ca: node.value("SSL_CA").to_owned(),
        tls_cert: node.value("SSL_Cert").to_owned(),
        tls_key: node.value("SSL_Key").to_owned(),
        save_password: node.value("LoginPrompt") != "1",
        prompt_login: node.value("LoginPrompt") == "1",
        folder: folder.to_owned(),
        comment: node.value("Comment").to_owned(),
        compress: node.value("Compressed") == "1",
        databases: if sqlite {
            String::new()
        } else {
            databases.to_owned()
        },
        hide_databases: node.value("IgnoreDatabasePattern").to_owned(),
        startup_script: node.value("StartupScriptFilename").to_owned(),
        // HeidiSQL's query timeout is how long the client waits (30
        // seconds unless changed), not a limit on the server: it stays out.
        keepalive: node.value("KeepAlive").parse().unwrap_or(0),
        client_time_zone: node.value("LocalTimeZone") == "1",
        cleartext_auth: node.value("CleartextPluginEnabled") == "1",
        log_ddl: node.value("LogFileDdl") == "1",
        log_dml: node.value("LogFileDml") == "1",
        log_file: if node.value("LogFileDdl") == "1" || node.value("LogFileDml") == "1" {
            // SondaSQL has no folder per database.
            node.value("LogFilePath")
                .replace("\\%db", "")
                .replace("/%db", "")
                .replace("%db", "")
        } else {
            String::new()
        },
        ssh: SshSession {
            enabled: ssh_active && !sqlite && !node.value("SSHtunnelHost").is_empty(),
            host: node.value("SSHtunnelHost").to_owned(),
            port: node.value("SSHtunnelHostPort").parse().unwrap_or(22),
            user: node.value("SSHtunnelUser").to_owned(),
            auth: if key_file.is_empty() {
                SshAuth::Password
            } else {
                SshAuth::Key
            },
            key_file: key_file.to_owned(),
            host_key: String::new(),
        },
        ..Session::default()
    }
}

fn walk(node: &Node, folders: &mut Vec<String>, out: &mut Vec<Found>) {
    if folders.len() >= MAX_DEPTH {
        return;
    }
    for child in &node.children {
        if child.value("Folder") == "1" {
            folders.push(child.name.clone());
            walk(child, folders, out);
            folders.pop();
            continue;
        }
        // Keys without a type are no sessions (`QueryHistory` and the like
        // inside a session are never walked into).
        let Ok(net_type) = child.value("NetType").parse::<u32>() else {
            continue;
        };
        let folder = folders.join(" / ");
        let encoded = child.value("Password");
        let ssh_encoded = child.value("SSHtunnelPassword");
        let password = (!encoded.is_empty()).then(|| decode_password(encoded));
        let ssh_password = (!ssh_encoded.is_empty()).then(|| decode_password(ssh_encoded));
        let (session, kind) = match kind(net_type) {
            Ok((driver, tunnel)) => (
                Some(session(child, &folder, driver, tunnel)),
                driver.to_owned(),
            ),
            Err(name) => (None, name.to_owned()),
        };
        out.push(Found {
            index: out.len(),
            name: child.name.clone(),
            folder,
            session,
            kind,
            has_password: password.as_deref().is_some_and(|p| !p.is_empty())
                || ssh_password.as_deref().is_some_and(|p| !p.is_empty()),
            stats: crate::config::SessionStats {
                created: heidi_time(child.value("SessionCreated")),
                last_connected: heidi_time(child.value("LastConnect")),
                connected: child.value("ConnectCount").parse().unwrap_or(0),
                failed: child.value("RefusedCount").parse().unwrap_or(0),
            },
            password,
            ssh_password,
        });
    }
}

/// A time as HeidiSQL writes it (`2026-12-03 16:21:38`, local time) in
/// Unix seconds; 0 when there is none.
fn heidi_time(text: &str) -> u64 {
    jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M:%S", text.trim())
        .ok()
        .and_then(|time| time.to_zoned_datetime(jiff::tz::TimeZone::system()).ok())
        .and_then(|zoned| u64::try_from(zoned.timestamp().as_second()).ok())
        .unwrap_or(0)
}

/// Every session of the `Servers` key, folders first as HeidiSQL lists
/// them.
pub fn sessions(servers: &Node) -> Vec<Found> {
    let mut out = Vec::new();
    walk(servers, &mut Vec::new(), &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How HeidiSQL writes a password.
    fn encode(password: &str, salt: u32) -> String {
        let mut out: String = password
            .chars()
            .map(|c| {
                let mut code = c as u32 + salt;
                if code > 255 {
                    code -= 255;
                }
                format!("{code:02X}")
            })
            .collect();
        out.push_str(&salt.to_string());
        out
    }

    #[test]
    fn passwords_are_decoded() {
        for salt in [1, 3, 9] {
            for password in ["Pa55;word!", "10", "\u{fc}\u{fe}"] {
                assert_eq!(decode_password(&encode(password, salt)), password);
            }
        }
        assert_eq!(decode_password(""), "");
        assert_eq!(decode_password("zz5"), "");
    }

    #[test]
    fn passwords_with_wide_characters_are_decoded() {
        // "Zażółć 1" with the salt 3, written out by hand.
        let encoded = "005D0064017F00F60145010A0023003430";
        assert_eq!(decode_password(encoded), "Zażółć 1");
        for salt in [1, 9] {
            for password in ["łódź", "密码", "a😀b", "\u{ffff}"] {
                let mut encoded: String = password
                    .encode_utf16()
                    .map(|unit| format!("{:04X}", (u32::from(unit) + salt) % 65536))
                    .collect();
                encoded.push_str(&format!("{salt}0"));
                assert_eq!(decode_password(&encoded), password);
            }
        }
        for broken in ["0", "x0", "zzzz50", "D83E10"] {
            assert_eq!(decode_password(broken), "", "{broken}");
        }
    }

    #[test]
    fn portable_settings_become_sessions() {
        let text = format!(
            "Servers\\Local\\Host<|||>1<|||>127.0.0.1\r\n\
             Servers\\Local\\NetType<|||>3<|||>0\r\n\
             Servers\\Local\\Port<|||>1<|||>3307\r\n\
             Servers\\Local\\User<|||>1<|||>root\r\n\
             Servers\\Local\\Password<|||>1<|||>{}\r\n\
             Servers\\Local\\Databases<|||>1<|||>shop;crm\r\n\
             Servers\\Local\\Compressed<|||>3<|||>1\r\n\
             Servers\\Local\\KeepAlive<|||>3<|||>20\r\n\
             Servers\\Local\\QueryTimeout<|||>3<|||>30\r\n\
             Servers\\Local\\Comment<|||>1<|||>Test box\r\n\
             Servers\\Local\\IgnoreDatabasePattern<|||>1<|||>^sys$\r\n\
             Servers\\Local\\LogFileDdl<|||>3<|||>1\r\n\
             Servers\\Local\\LogFilePath<|||>1<|||>C:\\Logs\\%session\\%db\\%y%m%d.sql\r\n\
             Servers\\Local\\SessionCreated<|||>1<|||>2026-12-03 16:21:38\r\n\
             Servers\\Local\\ConnectCount<|||>3<|||>7\r\n\
             Servers\\Local\\QueryHistory\\1<|||>1<|||>SELECT 1\r\n\
             Servers\\Prod\\Folder<|||>3<|||>1\r\n\
             Servers\\Prod\\EU\\Folder<|||>3<|||>1\r\n\
             Servers\\Prod\\EU\\Shop PG\\NetType<|||>3<|||>9\r\n\
             Servers\\Prod\\EU\\Shop PG\\Host<|||>1<|||>10.0.0.5\r\n\
             Servers\\Prod\\EU\\Shop PG\\SSHtunnelHost<|||>1<|||>bastion\r\n\
             Servers\\Prod\\EU\\Shop PG\\SSHtunnelHostPort<|||>3<|||>2222\r\n\
             Servers\\Prod\\EU\\Shop PG\\SSHtunnelUser<|||>1<|||>deploy\r\n\
             Servers\\Prod\\EU\\Shop PG\\SSHtunnelPrivateKey<|||>1<|||>C:\\keys\\id.ppk\r\n\
             Servers\\Prod\\EU\\Shop PG\\SSL_Active<|||>3<|||>1\r\n\
             Servers\\Prod\\EU\\Shop PG\\SSL_Verification<|||>3<|||>1\r\n\
             Servers\\Prod\\EU\\Shop PG\\SSL_CA<|||>1<|||>C:\\certs\\ca.pem\r\n\
             Servers\\Prod\\EU\\Shop PG\\LoginPrompt<|||>3<|||>1\r\n\
             Servers\\Files\\NetType<|||>3<|||>10\r\n\
             Servers\\Files\\Host<|||>1<|||>C:\\data\\a.db;C:\\data\\b.db\r\n\
             Servers\\MS\\NetType<|||>3<|||>4\r\n\
             Servers\\MS\\Host<|||>1<|||>BOX\\SQLEXPRESS\r\n\
             Servers\\Pipe\\NetType<|||>3<|||>3\r\n\
             Settings\\Other<|||>1<|||>x\r\n",
            encode("secret", 4)
        );
        let found = sessions(&parse_portable(&text));
        let names: Vec<(&str, &str)> = found
            .iter()
            .map(|f| (f.name.as_str(), f.folder.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("Local", ""),
                ("Shop PG", "Prod / EU"),
                ("Files", ""),
                ("MS", ""),
                ("Pipe", "")
            ]
        );
        let local = found[0].session.as_ref().unwrap();
        assert!(local.compress);
        assert_eq!(local.keepalive, 20);
        assert_eq!(local.query_timeout, 0, "HeidiSQL's timeout is the client's");
        assert_eq!(local.comment, "Test box");
        assert_eq!(local.databases, "shop;crm");
        assert_eq!(local.hide_databases, "^sys$");
        assert_eq!(local.log_file, "C:\\Logs\\%session\\%y%m%d.sql");
        assert!(local.log_ddl && !local.log_dml);
        assert_eq!(found[0].stats.connected, 7);
        assert!(found[0].stats.created > 1_700_000_000);
        assert_eq!(found[0].stats.last_connected, 0);
        let pg = found[1].session.as_ref().unwrap();
        assert!(pg.tls && pg.tls_verify && !pg.tls_verify_host);
        assert_eq!(pg.tls_ca, "C:\\certs\\ca.pem");
        assert!(pg.prompt_login && !pg.save_password);
        assert_eq!(
            (local.driver.as_str(), local.port, local.database.as_str()),
            ("mysql", 3307, "shop")
        );
        assert_eq!(found[0].password.as_deref(), Some("secret"));
        assert!(found[0].has_password);
        let pg = found[1].session.as_ref().unwrap();
        assert_eq!(pg.driver, "postgres");
        assert_eq!(pg.port, 5432);
        assert!(pg.tls && pg.ssh.enabled);
        assert_eq!(
            (pg.ssh.host.as_str(), pg.ssh.port, pg.ssh.user.as_str()),
            ("bastion", 2222, "deploy")
        );
        assert_eq!(pg.ssh.auth, SshAuth::Key);
        let file = found[2].session.as_ref().unwrap();
        assert_eq!(
            (file.driver.as_str(), file.host.as_str()),
            ("sqlite", "C:\\data\\a.db")
        );
        let server = found[3].session.as_ref().unwrap();
        assert_eq!(
            (server.driver.as_str(), server.host.as_str(), server.port),
            ("mssql", "BOX\\SQLEXPRESS", 1433)
        );
        assert!(server.tls && !server.tls_verify);
        assert!(found[4].session.is_none());
        assert_eq!(found[4].kind, "Microsoft SQL Server (not TCP/IP)");
    }

    #[test]
    fn keys_nested_in_themselves_end() {
        let mut node = Node {
            name: "Loop".into(),
            values: BTreeMap::from([("Folder".into(), "1".into())]),
            ..Node::default()
        };
        for _ in 0..20 {
            node = Node {
                name: "Loop".into(),
                values: BTreeMap::from([("Folder".into(), "1".into())]),
                children: vec![node],
            };
        }
        let root = Node {
            children: vec![node],
            ..Node::default()
        };
        assert!(sessions(&root).is_empty());
    }
}
