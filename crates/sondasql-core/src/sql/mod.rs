//! SQL text handling: tokens for highlighting, splitting a script into
//! statements, running it, completing names, formatting it, and the
//! statements written for the user from the tree.

pub mod complete;
pub mod format;
pub mod params;
pub mod run;
pub mod split;
pub mod templates;
pub mod tokens;
pub mod tsql;

use serde::{Deserialize, Serialize};

/// `text` for a `-- comment`: a name can hold a line break, and what
/// follows it would run as a statement.
pub fn in_comment(text: &str) -> String {
    text.replace(char::is_control, " ")
}

/// The SQL a database reads, where it matters for splitting a script and
/// for tokens: quotes, comments and blocks with semicolons inside.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SqlSyntax {
    /// Backslash escapes in strings, `# comments`, `DELIMITER` lines.
    #[default]
    MySql,
    /// `$` quoted bodies, `E'…'` strings, `"names"`.
    Postgres,
    /// `"names"` and `[names]`, `BEGIN … END` blocks in triggers.
    Sqlite,
    /// Transact-SQL: `[names]`, `N'…'`, and a script is batches between
    /// `GO` lines instead of statements.
    TSql,
}
