//! Table maintenance: analyze, check, optimize and repair tables, as the
//! server does them (see [`crate::edit::Dialect::maintenance`]).

use serde::{Deserialize, Serialize};

/// A maintenance task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MaintenanceKind {
    /// Reads the key distribution again, for the optimizer.
    Analyze,
    /// Looks for errors.
    Check,
    /// Rebuilds the table and gives back unused space.
    Optimize,
    /// Repairs a broken table (MyISAM, Aria, Archive, CSV).
    Repair,
}

impl MaintenanceKind {
    pub const ALL: [MaintenanceKind; 4] =
        [Self::Analyze, Self::Check, Self::Optimize, Self::Repair];

    /// The SQL word of the task.
    pub fn word(self) -> &'static str {
        match self {
            Self::Analyze => "ANALYZE",
            Self::Check => "CHECK",
            Self::Optimize => "OPTIMIZE",
            Self::Repair => "REPAIR",
        }
    }
}

/// A task with its option, as the user chose them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Maintenance {
    pub kind: MaintenanceKind,
    /// One of [`crate::edit::Dialect::maintenance_options`]; `None` for
    /// the server's default.
    #[serde(default)]
    pub option: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_as_json() {
        let task: Maintenance =
            serde_json::from_str(r#"{"kind":"check","option":"QUICK"}"#).unwrap();
        assert_eq!(task.kind, MaintenanceKind::Check);
        assert_eq!(task.option.as_deref(), Some("QUICK"));
        let task: Maintenance = serde_json::from_str(r#"{"kind":"optimize"}"#).unwrap();
        assert_eq!(task.option, None);
        assert_eq!(MaintenanceKind::Repair.word(), "REPAIR");
    }
}
