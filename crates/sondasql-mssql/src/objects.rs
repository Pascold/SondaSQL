//! Views, procedures, functions and triggers of SQL Server for their
//! editor. The server keeps them as they were written; what the editor has
//! no field for (`WITH SCHEMABINDING`, the columns of a view) is kept in the
//! definer field, and comments before `CREATE` in that of the schedule,
//! which SQL Server does not use.

use sondasql_core::objects::{ObjectDesign, ObjectStatements, Parameter};
use sondasql_core::sql::{split::split_with, SqlSyntax};
use sondasql_core::ObjectKind;

use crate::sql::qualified;
use crate::words::Words;

/// The index of the word after `CREATE [OR ALTER]`, which says the kind.
fn kind_at(words: &Words<'_>) -> Option<usize> {
    if words.is(0, "ALTER") {
        return Some(1);
    }
    if !words.is(0, "CREATE") {
        return None;
    }
    Some(if words.is(1, "OR") && words.is(2, "ALTER") {
        3
    } else {
        1
    })
}

/// The definition with the name the object has now: the server keeps the
/// old one when it is renamed.
pub(crate) fn with_name(definition: &str, schema: &str, name: &str) -> String {
    let words = Words::new(definition);
    let Some(k) = kind_at(&words) else {
        return definition.to_owned();
    };
    let (end, old_schema, old_name) = words.name(k + 1);
    if old_name == name && old_schema.as_deref() == Some(schema) {
        return definition.to_owned();
    }
    format!(
        "{}{}{}",
        &definition[..words.start(k + 1)],
        qualified(schema, name),
        &definition[words.end(end - 1)..]
    )
}

/// The `AS` that ends the head of a module, from `k`: not that of a
/// parameter (`@a AS int`) or of `EXECUTE AS`.
fn body_at(words: &Words<'_>, mut k: usize) -> usize {
    while k < words.len() {
        if words.text(k) == "(" {
            k = words.close(k);
            continue;
        }
        let after = k.checked_sub(1);
        let other = after
            .is_some_and(|b| words.text(b).starts_with('@') || words.any(b, &["EXECUTE", "EXEC"]));
        if words.is(k, "AS") && !other {
            return k;
        }
        k += 1;
    }
    k
}

fn parameters(words: &Words<'_>, from: usize, to: usize) -> Vec<Parameter> {
    words
        .items(from, to)
        .into_iter()
        .map(|(from, mut to)| {
            let name = words.text(from).to_owned();
            let mut k = from + 1;
            if words.is(k, "AS") {
                k += 1;
            }
            let mut mode = String::new();
            if words.any(to - 1, &["OUTPUT", "OUT", "READONLY"]) {
                mode = words.text(to - 1).to_ascii_uppercase();
                if mode == "OUT" {
                    mode = "OUTPUT".into();
                }
                to -= 1;
            }
            Parameter {
                mode,
                name,
                data_type: words.span(k, to).to_owned(),
            }
        })
        .collect()
}

pub(crate) fn parse(kind: ObjectKind, create: &str) -> Option<ObjectDesign> {
    // The indexes of a view follow in batches of their own.
    let batch = split_with(create, SqlSyntax::TSql).into_iter().next()?.text;
    let create = batch.as_str();
    let words = Words::new(create);
    let at = kind_at(&words)?;
    let fits = match kind {
        ObjectKind::View => words.is(at, "VIEW"),
        ObjectKind::Procedure => words.any(at, &["PROC", "PROCEDURE"]),
        ObjectKind::Function => words.is(at, "FUNCTION"),
        ObjectKind::Trigger => words.is(at, "TRIGGER"),
        _ => false,
    };
    if !fits {
        return None;
    }
    let (k, _, name) = words.name(at + 1);
    let mut design = ObjectDesign {
        kind,
        name,
        schedule: create[..words.start(0)].to_owned(),
        ..ObjectDesign::default()
    };
    let rest_of = |k: usize| create[words.end(k).min(create.len())..].trim().to_owned();
    match kind {
        ObjectKind::View => {
            let body = body_at(&words, k);
            design.definer = words.span(k, body).to_owned();
            design.body = rest_of(body);
        }
        ObjectKind::Procedure => {
            let body = body_at(&words, k);
            let mut end = k;
            while end < body && !words.any(end, &["WITH", "FOR"]) {
                end = if words.text(end) == "(" {
                    words.close(end)
                } else {
                    end + 1
                };
            }
            design.parameters = if words.text(k) == "(" {
                parameters(&words, k + 1, words.close(k) - 1)
            } else {
                parameters(&words, k, end)
            };
            design.definer = words.span(end, body).to_owned();
            design.body = rest_of(body);
        }
        ObjectKind::Function => {
            if words.text(k) != "(" {
                return None;
            }
            let close = words.close(k);
            design.parameters = parameters(&words, k + 1, close - 1);
            if !words.is(close, "RETURNS") {
                return None;
            }
            let mut end = close + 1;
            while end < words.len() && !words.any(end, &["WITH", "AS", "BEGIN", "RETURN"]) {
                end = if words.text(end) == "(" {
                    words.close(end)
                } else {
                    end + 1
                };
            }
            design.returns = words.span(close + 1, end).to_owned();
            // `AS` may be left out.
            let mut body = end;
            while body < words.len() && !words.any(body, &["BEGIN", "RETURN", "EXTERNAL"]) {
                if words.is(body, "AS") && !words.any(body - 1, &["EXECUTE", "EXEC"]) {
                    break;
                }
                body += 1;
            }
            design.definer = words.span(end, body).to_owned();
            design.body = if words.is(body, "AS") {
                rest_of(body)
            } else {
                create[words.start(body)..].trim().to_owned()
            };
        }
        _ => {
            // `ON t [WITH …] {FOR | AFTER | INSTEAD OF} events [NOT FOR
            // REPLICATION] AS`
            let (mut k, _, table) = words.name(k + 1);
            design.table = table;
            let start = k;
            while k < words.len() && !words.any(k, &["FOR", "AFTER", "INSTEAD"]) {
                k += 1;
            }
            design.definer = words.span(start, k).to_owned();
            design.timing = if words.is(k, "INSTEAD") {
                k += 1;
                "INSTEAD OF".into()
            } else {
                "AFTER".into()
            };
            let body = body_at(&words, k + 1);
            design.event = words.span(k + 1, body).to_owned();
            design.body = rest_of(body);
        }
    }
    Some(design)
}

pub(crate) fn new_object(kind: ObjectKind, table: &str) -> ObjectDesign {
    let base = ObjectDesign {
        kind,
        ..ObjectDesign::default()
    };
    match kind {
        ObjectKind::Procedure => ObjectDesign {
            body: "BEGIN\n  SET NOCOUNT ON;\n  \nEND".into(),
            ..base
        },
        ObjectKind::Function => ObjectDesign {
            returns: "int".into(),
            body: "BEGIN\n  RETURN 0;\nEND".into(),
            ..base
        },
        ObjectKind::Trigger => ObjectDesign {
            timing: "AFTER".into(),
            event: "INSERT".into(),
            table: table.to_owned(),
            body: "BEGIN\n  SET NOCOUNT ON;\n  \nEND".into(),
            ..base
        },
        _ => ObjectDesign {
            kind: ObjectKind::View,
            body: "SELECT\n  1 AS [one]".into(),
            ..base
        },
    }
}

fn parameter_list(parameters: &[Parameter]) -> String {
    parameters
        .iter()
        .map(|p| {
            let name = p.name.trim();
            let at = if name.starts_with('@') { "" } else { "@" };
            let mode = match p.mode.trim() {
                "" | "IN" => "",
                "OUT" | "INOUT" => " OUTPUT",
                "READONLY" => " READONLY",
                _ => " OUTPUT",
            };
            format!("{at}{name} {}{mode}", p.data_type.trim())
        })
        .collect::<Vec<_>>()
        .join(",\n  ")
}

fn create(schema: &str, design: &ObjectDesign, replace: bool) -> String {
    let start = format!(
        "{}CREATE {}",
        design.schedule,
        if replace { "OR ALTER " } else { "" }
    );
    let name = qualified(schema, design.name.trim());
    let options = match design.definer.trim() {
        "" => String::new(),
        text => format!("\n{text}"),
    };
    let body = design.body.trim();
    let list = parameter_list(&design.parameters);
    match design.kind {
        ObjectKind::Procedure => {
            let list = if list.is_empty() {
                String::new()
            } else {
                format!("\n  {list}")
            };
            format!("{start}PROCEDURE {name}{list}{options}\nAS\n{body}")
        }
        ObjectKind::Function => {
            let list = if list.is_empty() {
                String::new()
            } else {
                format!("\n  {list}\n")
            };
            format!(
                "{start}FUNCTION {name} ({list})\nRETURNS {}{options}\nAS\n{body}",
                design.returns.trim()
            )
        }
        ObjectKind::Trigger => format!(
            "{start}TRIGGER {name}\nON {}{options}\n{} {}\nAS\n{body}",
            qualified(schema, design.table.trim()),
            design.timing.trim(),
            design.event.trim()
        ),
        _ => format!("{start}VIEW {name}{options}\nAS\n{body}"),
    }
}

fn drop(schema: &str, design: &ObjectDesign) -> String {
    let word = match design.kind {
        ObjectKind::Procedure => "PROCEDURE",
        ObjectKind::Function => "FUNCTION",
        ObjectKind::Trigger => "TRIGGER",
        _ => "VIEW",
    };
    format!("DROP {word} {}", qualified(schema, &design.name))
}

/// What a function returns: a value, a table or one it fills.
fn function_kind(design: &ObjectDesign) -> u8 {
    let words = Words::new(&design.returns);
    match (words.is(0, "TABLE"), words.text(0).starts_with('@')) {
        (true, _) => 1,
        (_, true) => 2,
        _ => 0,
    }
}

/// An object is changed in place and keeps its permissions. Under another
/// name, on another table, or when a function returns something of another
/// kind, the new one takes the place of the old one.
pub(crate) fn statements(
    schema: &str,
    original: Option<&ObjectDesign>,
    design: &ObjectDesign,
) -> ObjectStatements {
    let Some(original) = original else {
        return ObjectStatements {
            statements: vec![create(schema, design, false)],
            ..ObjectStatements::default()
        };
    };
    let same_name = original.name == design.name.trim();
    let in_place = same_name
        && original.table == design.table.trim()
        && function_kind(original) == function_kind(design);
    if in_place {
        return ObjectStatements {
            statements: vec![create(schema, design, true)],
            ..ObjectStatements::default()
        };
    }
    if same_name {
        return ObjectStatements {
            statements: vec![drop(schema, original), create(schema, design, false)],
            drops_first: true,
            ..ObjectStatements::default()
        };
    }
    // The old one only goes once the new one is there.
    ObjectStatements {
        statements: vec![create(schema, design, false), drop(schema, original)],
        ..ObjectStatements::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renamed_object_gets_its_name() {
        assert_eq!(
            with_name(
                "-- x\nCREATE  proc dbo.[old one] @a int AS SELECT 1",
                "dbo",
                "new"
            ),
            "-- x\nCREATE  proc [dbo].[new] @a int AS SELECT 1"
        );
        let same = "create view [dbo].[v] as select 1 a";
        assert_eq!(with_name(same, "dbo", "v"), same);
        assert_eq!(
            with_name("CREATE VIEW v AS SELECT 1 a", "s", "v"),
            "CREATE VIEW [s].[v] AS SELECT 1 a"
        );
    }

    fn round_trip(kind: ObjectKind, sql: &str) -> ObjectDesign {
        let design = parse(kind, sql).unwrap();
        let again = create("dbo", &design, true);
        assert_eq!(parse(kind, &again).unwrap(), design, "{again}");
        design
    }

    #[test]
    fn procedures() {
        let design = round_trip(
            ObjectKind::Procedure,
            "/* who */\nCREATE OR ALTER PROC dbo.p @a AS int = 5, @b decimal(10, 2) OUT, @t dbo.ids READONLY\n\
             WITH RECOMPILE, EXECUTE AS OWNER\nAS\nBEGIN SELECT 1 AS x; END",
        );
        assert_eq!(design.schedule, "/* who */\n");
        assert_eq!(design.definer, "WITH RECOMPILE, EXECUTE AS OWNER");
        assert_eq!(design.body, "BEGIN SELECT 1 AS x; END");
        let parameters: Vec<[&str; 3]> = design
            .parameters
            .iter()
            .map(|p| [p.mode.as_str(), p.name.as_str(), p.data_type.as_str()])
            .collect();
        assert_eq!(
            parameters,
            [
                ["", "@a", "int = 5"],
                ["OUTPUT", "@b", "decimal(10, 2)"],
                ["READONLY", "@t", "dbo.ids"],
            ]
        );
        assert!(
            round_trip(ObjectKind::Procedure, "CREATE PROCEDURE p AS SELECT 1")
                .parameters
                .is_empty()
        );
        let wrapped = round_trip(ObjectKind::Procedure, "CREATE PROC p (@a int) AS SELECT @a");
        assert_eq!(wrapped.parameters.len(), 1);
    }

    #[test]
    fn functions() {
        let scalar = round_trip(
            ObjectKind::Function,
            "CREATE FUNCTION dbo.f (@a int) RETURNS nvarchar(10) WITH SCHEMABINDING AS BEGIN RETURN N'x' END",
        );
        assert_eq!(scalar.returns, "nvarchar(10)");
        assert_eq!(scalar.definer, "WITH SCHEMABINDING");
        let inline = round_trip(
            ObjectKind::Function,
            "CREATE FUNCTION dbo.f() RETURNS TABLE RETURN (SELECT 1 AS a)",
        );
        assert_eq!(inline.body, "RETURN (SELECT 1 AS a)");
        let filled = round_trip(
            ObjectKind::Function,
            "CREATE FUNCTION f() RETURNS @t TABLE (a int) AS BEGIN RETURN END",
        );
        assert_eq!(filled.returns, "@t TABLE (a int)");
        // It cannot be changed into one of another kind in place.
        let change = statements("dbo", Some(&scalar), &inline);
        assert!(change.drops_first);
    }

    #[test]
    fn triggers_and_views() {
        let trigger = round_trip(
            ObjectKind::Trigger,
            "CREATE TRIGGER dbo.tr ON dbo.[t 1] FOR INSERT, UPDATE NOT FOR REPLICATION AS SET NOCOUNT ON",
        );
        assert_eq!(trigger.timing, "AFTER");
        assert_eq!(trigger.event, "INSERT, UPDATE NOT FOR REPLICATION");
        assert_eq!(trigger.table, "t 1");
        let view = round_trip(
            ObjectKind::View,
            "CREATE VIEW dbo.v (a, b) WITH SCHEMABINDING AS SELECT 1 AS x, 2 AS y WITH CHECK OPTION",
        );
        assert_eq!(view.definer, "(a, b) WITH SCHEMABINDING");
        assert_eq!(view.body, "SELECT 1 AS x, 2 AS y WITH CHECK OPTION");
        let indexed = parse(
            ObjectKind::View,
            "CREATE VIEW v AS SELECT 1 a\nGO\nCREATE UNIQUE CLUSTERED INDEX i ON v (a)",
        );
        assert_eq!(indexed.unwrap().body, "SELECT 1 a");
    }

    #[test]
    fn the_old_one_goes_last() {
        let old = parse(ObjectKind::View, "CREATE VIEW dbo.v AS SELECT 1 a").unwrap();
        let mut new = old.clone();
        assert_eq!(
            statements("dbo", Some(&old), &new).statements,
            ["CREATE OR ALTER VIEW [dbo].[v]\nAS\nSELECT 1 a"]
        );
        new.name = "w".into();
        let change = statements("dbo", Some(&old), &new);
        assert_eq!(change.statements[1], "DROP VIEW [dbo].[v]");
        assert!(!change.drops_first);
    }
}
