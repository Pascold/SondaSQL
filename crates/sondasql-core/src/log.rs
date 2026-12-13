//! Statements of a session written down in a file, as the session chose:
//! those that change the structure (DDL), the data (DML), or that read.

use std::io::Write;
use std::path::PathBuf;

use serde::Deserialize;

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
    pub fn of(sql: &str) -> Self {
        use crate::sql::tokens::{tokenize, TokenKind};
        if crate::sql::run::reads_only(sql) {
            return Self::Read;
        }
        let first = tokenize(sql)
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
    pub fn write(&self, sql: &str) {
        if self.path.trim().is_empty() || !self.wants(StatementKind::of(sql)) {
            return;
        }
        let now = jiff::ZonedDateTime::now();
        let file = self.file(&now);
        let entry = format!(
            "-- {}\n{};\n",
            now.strftime("%Y-%m-%d %H:%M:%S"),
            sql.trim().trim_end_matches(';')
        );
        let result = (|| -> std::io::Result<()> {
            if let Some(folder) = file.parent().filter(|f| !f.as_os_str().is_empty()) {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::OpenOptions::new()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_by_kind() {
        assert_eq!(StatementKind::of("SELECT 1"), StatementKind::Read);
        assert_eq!(
            StatementKind::of("  -- note\n create table t (x int)"),
            StatementKind::Ddl
        );
        assert_eq!(StatementKind::of("TRUNCATE t"), StatementKind::Ddl);
        assert_eq!(
            StatementKind::of("insert into t values (1)"),
            StatementKind::Dml
        );
        assert_eq!(StatementKind::of("CALL p()"), StatementKind::Dml);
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
        log.write("CREATE TABLE t (x int);");
        log.write("INSERT INTO t VALUES (1)");
        log.write("SELECT * FROM t");
        let file = log.file(&jiff::ZonedDateTime::now());
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("CREATE TABLE t (x int);\n"), "{text}");
        assert!(!text.contains("INSERT"));
        assert!(text.contains("SELECT * FROM t;\n"));
        assert_eq!(text.matches("-- ").count(), 2);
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
        .write("SELECT 2");
    }
}
