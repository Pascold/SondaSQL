//! Views, procedures, functions and triggers as their editor shows them:
//! the parts of the `CREATE` statement in fields and the body as text. A
//! driver reads them from the server's `CREATE` statement and writes the
//! statements that make or change them (see
//! [`crate::edit::Dialect::parse_object`]).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::design::DesignProblem;
use crate::ObjectKind;

/// A view, routine, trigger or event. Fields that do not belong to its kind
/// stay empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ObjectDesign {
    pub kind: ObjectKind,
    pub name: String,
    /// The account as written, such as `` `root`@`%` ``; empty for the
    /// current one.
    pub definer: String,
    /// `DEFINER` or `INVOKER`; empty for the server's default.
    pub security: String,
    /// Views: `UNDEFINED`, `MERGE` or `TEMPTABLE`; empty for the default.
    pub algorithm: String,
    /// Views: `CASCADED` or `LOCAL`; empty without `WITH CHECK OPTION`.
    pub check_option: String,
    /// Procedures and functions.
    pub parameters: Vec<Parameter>,
    /// Functions: the type of the result, such as `int` or `varchar(20)`.
    pub returns: String,
    pub deterministic: bool,
    /// `CONTAINS SQL`, `NO SQL`, `READS SQL DATA` or `MODIFIES SQL DATA`;
    /// empty for the default.
    pub data_access: String,
    pub comment: String,
    /// Triggers: `BEFORE` or `AFTER`.
    pub timing: String,
    /// Triggers: `INSERT`, `UPDATE` or `DELETE`.
    pub event: String,
    /// Triggers: the table.
    pub table: String,
    /// Events: what follows `ON SCHEDULE`, such as `EVERY 1 DAY STARTS …`
    /// or `AT CURRENT_TIMESTAMP + INTERVAL 1 HOUR`.
    pub schedule: String,
    /// Events: kept after their last run (`ON COMPLETION PRESERVE`).
    pub preserve: bool,
    /// Events: `ENABLE`, `DISABLE` or `DISABLE ON SLAVE`; empty for the
    /// default (enabled).
    pub status: String,
    /// The `SELECT` of a view, the body of a routine, trigger or event.
    pub body: String,
    /// PostgreSQL routines: the language of the body, such as `plpgsql`
    /// or `sql`; empty where the database has one language.
    pub language: String,
}

/// A parameter of a procedure or function.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Parameter {
    /// Procedures: `IN`, `OUT` or `INOUT`.
    pub mode: String,
    pub name: String,
    pub data_type: String,
}

/// What saving runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectStatements {
    pub statements: Vec<String>,
    /// The first statement drops the object before the new one is made:
    /// if making it fails, the old `CREATE` statement brings it back.
    pub drops_first: bool,
    /// Run before an object is dropped, so that a mistake in the new one or
    /// a missing privilege shows while the old one is still there.
    pub check: Option<ObjectCheck>,
    /// Run before everything else, and after it, whether it failed or not.
    pub before: Vec<String>,
    pub after: Vec<String>,
}

/// Makes an object under a name of its own and drops it again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectCheck {
    /// What the object needs, such as a table for a trigger. Without the
    /// privileges for it there is no check.
    pub prepare: Option<String>,
    pub make: String,
    /// Run in any case.
    pub clean: String,
}

/// A new object of `kind` to fill in; triggers on `table`.
pub fn new_object(kind: ObjectKind, table: &str) -> ObjectDesign {
    let mut design = ObjectDesign {
        kind,
        ..ObjectDesign::default()
    };
    match kind {
        ObjectKind::View | ObjectKind::Table => {
            design.kind = ObjectKind::View;
            design.body = "SELECT\n  1".into();
        }
        ObjectKind::Procedure => design.body = "BEGIN\n  \nEND".into(),
        ObjectKind::Function => {
            design.returns = "int".into();
            design.body = "BEGIN\n  RETURN 0;\nEND".into();
        }
        ObjectKind::Trigger => {
            design.timing = "BEFORE".into();
            design.event = "INSERT".into();
            design.table = table.to_owned();
            design.body = "BEGIN\n  \nEND".into();
        }
        ObjectKind::Event => {
            design.schedule = "EVERY 1 DAY".into();
            design.status = "ENABLE".into();
            design.body = "BEGIN\n  \nEND".into();
        }
        // Made by a statement in the query editor.
        ObjectKind::Sequence | ObjectKind::Type | ObjectKind::Extension => {}
    }
    design
}

/// What has to be fixed before `design` can be saved.
pub fn problems(design: &ObjectDesign) -> Vec<DesignProblem> {
    let mut out = Vec::new();
    if design.name.trim().is_empty() {
        out.push(DesignProblem::new("objects.problem_name", &[]));
    }
    if design.body.trim().is_empty() {
        out.push(DesignProblem::new("objects.problem_body", &[]));
    }
    match design.kind {
        ObjectKind::Function if design.returns.trim().is_empty() => {
            out.push(DesignProblem::new("objects.problem_returns", &[]));
        }
        ObjectKind::Trigger if design.table.trim().is_empty() => {
            out.push(DesignProblem::new("objects.problem_table", &[]));
        }
        ObjectKind::Event if design.schedule.trim().is_empty() => {
            out.push(DesignProblem::new("objects.problem_schedule", &[]));
        }
        _ => {}
    }
    let mut names = BTreeSet::new();
    for (k, parameter) in design.parameters.iter().enumerate() {
        let number = (k + 1).to_string();
        let name = parameter.name.trim();
        if name.is_empty() {
            // PostgreSQL, whose routines have a language, does without.
            if design.language.trim().is_empty() {
                out.push(DesignProblem::new(
                    "objects.problem_parameter_name",
                    &[("number", &number)],
                ));
            }
        } else if !names.insert(name.to_lowercase()) {
            out.push(DesignProblem::new(
                "objects.problem_parameter_twice",
                &[("name", name)],
            ));
        }
        if parameter.data_type.trim().is_empty() {
            out.push(DesignProblem::new(
                "objects.problem_parameter_type",
                &[("name", if name.is_empty() { &number } else { name })],
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problems_have_texts() {
        let source = include_str!("objects.rs");
        for (pos, _) in source.match_indices("\"objects.problem_") {
            let key = &source[pos + 1..pos + 1 + source[pos + 1..].find('"').unwrap()];
            if key.ends_with('_') {
                continue;
            }
            for language in [crate::config::Language::En, crate::config::Language::Pl] {
                assert!(crate::i18n::text(language, key).is_some(), "{key}");
            }
        }
    }

    #[test]
    fn new_objects_are_complete_but_for_the_name() {
        for kind in [
            ObjectKind::View,
            ObjectKind::Procedure,
            ObjectKind::Function,
            ObjectKind::Trigger,
            ObjectKind::Event,
        ] {
            let mut design = new_object(kind, "orders");
            let keys: Vec<_> = problems(&design).iter().map(|p| p.key).collect();
            assert_eq!(keys, ["objects.problem_name"], "{kind:?}");
            design.name = "x".into();
            assert!(problems(&design).is_empty());
        }
        assert_eq!(new_object(ObjectKind::Trigger, "orders").table, "orders");
    }

    #[test]
    fn parameters_need_names_and_types() {
        let design = ObjectDesign {
            kind: ObjectKind::Procedure,
            name: "p".into(),
            body: "BEGIN END".into(),
            parameters: vec![
                Parameter {
                    mode: "IN".into(),
                    name: "a".into(),
                    data_type: "int".into(),
                },
                Parameter {
                    mode: "IN".into(),
                    name: "A".into(),
                    data_type: String::new(),
                },
            ],
            ..ObjectDesign::default()
        };
        let keys: Vec<_> = problems(&design).iter().map(|p| p.key).collect();
        assert_eq!(
            keys,
            [
                "objects.problem_parameter_twice",
                "objects.problem_parameter_type"
            ]
        );
    }
}
