//! Statements of a session written down in a file, as the session chose:
//! those that change the structure (DDL), the data (DML), or that read.

use std::io::Write;
use std::path::PathBuf;

use serde::Deserialize;

use crate::sql::SqlSyntax;

/// What a statement does, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementKind {
    /// Changes tables, views, routines or privileges: `CREATE`, `ALTER`,
    /// `DROP`, `TRUNCATE`, `RENAME`, `COMMENT`, `GRANT`, `REVOKE`.
    Ddl,
    /// Changes data or does anything else that writes.
    Dml,
    /// Only reads (see [`crate::sql::run::reads_only`]).
    Read,
}

impl StatementKind {
    pub fn of(sql: &str, syntax: SqlSyntax) -> Self {
        use crate::sql::tokens::{tokenize_with, TokenKind};
        if crate::sql::run::reads_only(sql, syntax) {
            return Self::Read;
        }
        let first = tokenize_with(sql, syntax)
            .into_iter()
            .find(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
            .map(|t| sql[t.start..t.end].to_ascii_uppercase())
            .unwrap_or_default();
        match first.as_str() {
            "CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "RENAME" | "COMMENT" | "GRANT"
            | "REVOKE" => Self::Ddl,
            _ => Self::Dml,
        }
    }
}

/// Where and which statements of a session are written down.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QueryLog {
    /// The file; `%y`, `%m` and `%d` become the year, month and day the
    /// statement ran.
    pub path: String,
    pub ddl: bool,
    pub dml: bool,
    pub reads: bool,
}

impl QueryLog {
    /// Whether statements of `kind` are written down.
    pub fn wants(&self, kind: StatementKind) -> bool {
        match kind {
            StatementKind::Ddl => self.ddl,
            StatementKind::Dml => self.dml,
            StatementKind::Read => self.reads,
        }
    }

    /// The file for the day of `now`.
    pub fn file(&self, now: &jiff::ZonedDateTime) -> PathBuf {
        PathBuf::from(
            self.path
                .replace("%y", &format!("{:04}", now.year()))
                .replace("%m", &format!("{:02}", now.month()))
                .replace("%d", &format!("{:02}", now.day())),
        )
    }

    /// The file for today.
    pub fn today_file(&self) -> PathBuf {
        self.file(&jiff::ZonedDateTime::now())
    }

    /// Appends `sql` with the time it ran, if the log wants its kind. A
    /// file that cannot be written is only noted in the program log, as the
    /// statement itself has run.
    pub fn write(&self, sql: &str, syntax: SqlSyntax) {
        if self.path.trim().is_empty() || !self.wants(StatementKind::of(sql, syntax)) {
            return;
        }
        let now = jiff::ZonedDateTime::now();
        let file = self.file(&now);
        let entry = format!(
            "-- {}\n{}{}\n",
            now.strftime("%Y-%m-%d %H:%M:%S"),
            without_passwords(sql)
                .as_deref()
                .unwrap_or(sql)
                .trim()
                .trim_end_matches(';'),
            if syntax == SqlSyntax::TSql {
                "\nGO"
            } else {
                ";"
            }
        );
        let result = (|| -> std::io::Result<()> {
            if let Some(folder) = file.parent().filter(|f| !f.as_os_str().is_empty()) {
                crate::private::create_dir_all(folder)?;
            }
            crate::private::options()
                .create(true)
                .append(true)
                .open(&file)?
                .write_all(entry.as_bytes())
        })();
        if let Err(error) = result {
            tracing::warn!("cannot write the query log {}: {error}", file.display());
        }
    }
}

/// `sql` with `***` for the passwords of users, roles and other servers in
/// it; `None` if it has none.
pub fn without_passwords(sql: &str) -> Option<String> {
    // A string can end elsewhere in the other syntax: what is a password
    // in either is left out.
    let once = mask(sql, SqlSyntax::MySql);
    let twice = mask(once.as_deref().unwrap_or(sql), SqlSyntax::Postgres);
    let twice = twice.or(once);
    mask_tsql(twice.as_deref().unwrap_or(sql)).or(twice)
}

/// The passwords and secrets of SQL Server, such as
/// `CREATE LOGIN a WITH PASSWORD = N'…'`, anywhere in a batch.
fn mask_tsql(sql: &str) -> Option<String> {
    use crate::sql::tokens::{tokenize_with, TokenKind};
    // Most statements have nothing of the kind, and can be long.
    let about = |word: &str| {
        sql.as_bytes()
            .windows(word.len())
            .any(|w| w.eq_ignore_ascii_case(word.as_bytes()))
    };
    if !(about("PASSWORD") || about("SECRET")) {
        return None;
    }
    let mut made = false;
    let mut of_logins = false;
    let mut before = [String::new(), String::new()];
    let mut out = String::new();
    let mut from = 0;
    for token in tokenize_with(sql, SqlSyntax::TSql) {
        if matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment) {
            continue;
        }
        let text = &sql[token.start..token.end];
        let word = if text.len() > 40 {
            String::new()
        } else {
            text.to_ascii_uppercase()
        };
        match word.as_str() {
            "CREATE" | "ALTER" | "OPEN" | "BACKUP" | "RESTORE" => (made, of_logins) = (true, false),
            "LOGIN" | "USER" | "ROLE" | "CREDENTIAL" | "KEY" | "CERTIFICATE" if made => {
                of_logins = true;
            }
            _ => {}
        }
        let named = before[0].ends_with("PASSWORD") || before[0] == "SECRET";
        if token.kind == TokenKind::String && of_logins && named && before[1] == "=" {
            out.push_str(&sql[from..token.start]);
            out.push_str("'***'");
            from = token.end;
        }
        before = [std::mem::take(&mut before[1]), word];
    }
    if from == 0 {
        return None;
    }
    out.push_str(&sql[from..]);
    Some(out)
}

fn mask(sql: &str, syntax: crate::sql::SqlSyntax) -> Option<String> {
    use crate::sql::tokens::{is_executable_comment, tokenize_with, TokenKind};
    if !matches!(
        crate::sql::run::first_word(sql).as_str(),
        "" | "CREATE" | "ALTER" | "GRANT" | "SET" | "CHANGE" | "START"
    ) {
        return None;
    }
    let mut words = 0;
    let mut about_logins = false;
    // The next string is a password.
    let mut armed = false;
    // `SET PASSWORD FOR 'user' = 'password'`
    let mut after_equals = false;
    let mut out = String::new();
    let mut from = 0;
    for token in tokenize_with(sql, syntax) {
        let text = &sql[token.start..token.end];
        match token.kind {
            TokenKind::Comment if is_executable_comment(text) => {
                // As code of its own, such as `/*!50700 ALTER USER … */`.
                let code = text.find(char::is_whitespace).unwrap_or(text.len());
                if let Some(masked) = mask(&text[code..], syntax) {
                    out.push_str(&sql[from..token.start + code]);
                    out.push_str(&masked);
                    from = token.end;
                }
            }
            TokenKind::Whitespace | TokenKind::Comment => {}
            // In `ANSI_QUOTES` a name, but then it is no password.
            TokenKind::String | TokenKind::QuotedIdentifier
                if armed && about_logins && !text.starts_with('`') =>
            {
                out.push_str(&sql[from..token.start]);
                out.push_str("'***'");
                from = token.end;
            }
            _ => {
                let word = text.to_ascii_uppercase();
                words += 1;
                about_logins |= words <= 5
                    && matches!(
                        word.as_str(),
                        "USER"
                            | "ROLE"
                            | "GROUP"
                            | "GRANT"
                            | "PASSWORD"
                            | "SERVER"
                            | "MASTER"
                            | "REPLICATION"
                            | "REPLICA"
                            | "SLAVE"
                            | "SUBSCRIPTION"
                            | "MAPPING"
                    );
                if word == "IDENTIFIED" || word.ends_with("PASSWORD") || word == "CONNECTION" {
                    armed = true;
                } else if word == "FOR" {
                    armed = false;
                    after_equals = true;
                } else if word == "=" && after_equals {
                    armed = true;
                } else if word == "," {
                    armed = false;
                }
            }
        }
    }
    if from == 0 {
        return None;
    }
    out.push_str(&sql[from..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_left_out() {
        for (sql, masked) in [
            (
                "CREATE USER 'a'@'%' IDENTIFIED BY 'geheim', 'b' IDENTIFIED BY \"geheim\"",
                "CREATE USER 'a'@'%' IDENTIFIED BY '***', 'b' IDENTIFIED BY '***'",
            ),
            (
                "alter user a identified with mysql_native_password by 'geheim' replace 'geheim'",
                "alter user a identified with mysql_native_password by '***' replace '***'",
            ),
            (
                "SET PASSWORD FOR 'a'@'%' = PASSWORD('geheim')",
                "SET PASSWORD FOR 'a'@'%' = PASSWORD('***')",
            ),
            ("SET PASSWORD = 'geheim'", "SET PASSWORD = '***'"),
            (
                "GRANT ALL ON *.* TO 'a' IDENTIFIED BY 'geheim'",
                "GRANT ALL ON *.* TO 'a' IDENTIFIED BY '***'",
            ),
            (
                "/*!50700 ALTER USER a IDENTIFIED BY 'geheim' */",
                "/*!50700 ALTER USER a IDENTIFIED BY '***' */",
            ),
            (
                "CHANGE MASTER TO MASTER_HOST='h', MASTER_PASSWORD='geheim', MASTER_PORT=1",
                "CHANGE MASTER TO MASTER_HOST='h', MASTER_PASSWORD='***', MASTER_PORT=1",
            ),
            (
                "ALTER ROLE a WITH LOGIN ENCRYPTED PASSWORD 'geheim'",
                "ALTER ROLE a WITH LOGIN ENCRYPTED PASSWORD '***'",
            ),
            (
                "CREATE ROLE a PASSWORD $$geheim$$",
                "CREATE ROLE a PASSWORD '***'",
            ),
            (
                "CREATE USER MAPPING FOR a SERVER s OPTIONS (user 'u', password 'geheim')",
                "CREATE USER MAPPING FOR a SERVER s OPTIONS (user 'u', password '***')",
            ),
        ] {
            assert_eq!(without_passwords(sql).as_deref(), Some(masked), "{sql}");
        }
        for sql in [
            "SELECT * FROM users WHERE password = 'x'",
            "INSERT INTO users (password) VALUES ('x')",
            "CREATE TABLE t (a INT, password VARCHAR(9) DEFAULT 'x')",
            "ALTER USER a ACCOUNT LOCK",
            "SET names = 'utf8'",
            "CREATE USER 'a'@'%'",
        ] {
            assert_eq!(without_passwords(sql), None, "{sql}");
        }
    }

    #[test]
    fn statements_by_kind() {
        assert_eq!(
            StatementKind::of("SELECT 1", SqlSyntax::MySql),
            StatementKind::Read
        );
        assert_eq!(
            StatementKind::of("  -- note\n create table t (x int)", SqlSyntax::MySql),
            StatementKind::Ddl
        );
        assert_eq!(
            StatementKind::of("TRUNCATE t", SqlSyntax::MySql),
            StatementKind::Ddl
        );
        assert_eq!(
            StatementKind::of("insert into t values (1)", SqlSyntax::MySql),
            StatementKind::Dml
        );
        assert_eq!(
            StatementKind::of("CALL p()", SqlSyntax::MySql),
            StatementKind::Dml
        );
    }

    #[test]
    fn the_log_keeps_the_kinds_it_wants() {
        let dir = tempfile::tempdir().unwrap();
        let log = QueryLog {
            path: dir
                .path()
                .join("s")
                .join("%y-%m-%d.sql")
                .display()
                .to_string(),
            ddl: true,
            dml: false,
            reads: true,
        };
        log.write("CREATE TABLE t (x int);", SqlSyntax::MySql);
        log.write("INSERT INTO t VALUES (1)", SqlSyntax::MySql);
        log.write("SELECT * FROM t", SqlSyntax::MySql);
        log.write("CREATE USER a IDENTIFIED BY 'geheim'", SqlSyntax::MySql);
        let file = log.file(&jiff::ZonedDateTime::now());
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("CREATE TABLE t (x int);\n"), "{text}");
        assert!(!text.contains("INSERT"));
        assert!(text.contains("SELECT * FROM t;\n"));
        assert!(text.contains("CREATE USER a IDENTIFIED BY '***';\n"));
        assert_eq!(text.matches("-- ").count(), 3);
        assert!(file
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with(".sql"));
        // Nothing is written without a path.
        QueryLog {
            path: String::new(),
            ..log
        }
        .write("SELECT 2", SqlSyntax::MySql);
    }
}
