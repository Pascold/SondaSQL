//! Views, procedures, functions, triggers and events of MariaDB and MySQL for their
//! editor: read from `SHOW CREATE`, written as `CREATE` statements.

use sondasql_core::objects::{ObjectCheck, ObjectDesign, ObjectStatements, Parameter};
use sondasql_core::ObjectKind;

use crate::design::{quote_text, unquote_ident, unquote_string, Tokens};
use crate::sql::quote_ident;

/// A name at `i`, maybe with its database (`db`.`name`): the name and the
/// next index.
fn qualified_name(t: &Tokens, i: usize) -> (String, usize) {
    if t.text(i + 1) == "." {
        (unquote_ident(t.text(i + 2)), i + 3)
    } else {
        (unquote_ident(t.text(i)), i + 1)
    }
}

/// The text from token `i` to the end, without trailing whitespace.
fn rest<'a>(create: &'a str, t: &Tokens, i: usize) -> &'a str {
    create[t.start(i).min(create.len())..].trim_end()
}

/// Reads the `CREATE` statement of a view, routine, trigger or event; `None` for
/// what the editor does not handle (MariaDB's aggregate functions, views
/// with a column list).
pub(crate) fn parse(kind: ObjectKind, create: &str) -> Option<ObjectDesign> {
    let word = match kind {
        ObjectKind::View => "VIEW",
        ObjectKind::Procedure => "PROCEDURE",
        ObjectKind::Function => "FUNCTION",
        ObjectKind::Trigger => "TRIGGER",
        ObjectKind::Event => "EVENT",
        ObjectKind::Table | ObjectKind::Sequence | ObjectKind::Type | ObjectKind::Extension => {
            return None
        }
    };
    let t = Tokens::new(create);
    if t.upper(0) != "CREATE" {
        return None;
    }
    let mut d = ObjectDesign {
        kind,
        ..ObjectDesign::default()
    };
    let mut i = 1;
    loop {
        if i >= t.len() {
            return None;
        }
        match t.upper(i).as_str() {
            "OR" if t.upper(i + 1) == "REPLACE" => i += 2,
            "ALGORITHM" => {
                let at = if t.text(i + 1) == "=" { i + 2 } else { i + 1 };
                d.algorithm = t.upper(at);
                i = at + 1;
            }
            "DEFINER" => {
                let start = if t.text(i + 1) == "=" { i + 2 } else { i + 1 };
                let mut end = start;
                while end < t.len()
                    && !matches!(
                        t.upper(end).as_str(),
                        "SQL"
                            | "VIEW"
                            | "PROCEDURE"
                            | "FUNCTION"
                            | "TRIGGER"
                            | "EVENT"
                            | "AGGREGATE"
                    )
                {
                    end += 1;
                }
                d.definer = t.raw(start, end).to_owned();
                i = end;
            }
            "SQL" if t.upper(i + 1) == "SECURITY" => {
                d.security = t.upper(i + 2);
                i += 3;
            }
            w if w == word => {
                i += 1;
                break;
            }
            _ => return None,
        }
    }
    if t.upper(i) == "IF" && t.upper(i + 1) == "NOT" && t.upper(i + 2) == "EXISTS" {
        i += 3;
    }
    let (name, next) = qualified_name(&t, i);
    d.name = name;
    i = next;

    match kind {
        ObjectKind::View => {
            if t.upper(i) != "AS" {
                return None;
            }
            let body_start = i + 1;
            let mut body_end = t.len();
            let n = t.len();
            let last = |k: usize| t.upper(n.wrapping_sub(k));
            if n >= 4 && last(2) == "CHECK" && last(1) == "OPTION" {
                if last(4) == "WITH" && matches!(last(3).as_str(), "CASCADED" | "LOCAL") {
                    d.check_option = last(3);
                    body_end = n - 4;
                } else if last(3) == "WITH" {
                    d.check_option = "CASCADED".into();
                    body_end = n - 3;
                }
            }
            d.body = create[t.start(body_start)..t.start(body_end)]
                .trim_end()
                .to_owned();
        }
        ObjectKind::Procedure | ObjectKind::Function => {
            if t.text(i) != "(" {
                return None;
            }
            let end = t.group_end(i);
            for (from, to) in t.split_commas(i + 1, end - 1) {
                let mut k = from;
                let mut mode = String::new();
                if kind == ObjectKind::Procedure {
                    mode = "IN".into();
                    if matches!(t.upper(k).as_str(), "IN" | "OUT" | "INOUT") {
                        mode = t.upper(k);
                        k += 1;
                    }
                }
                d.parameters.push(Parameter {
                    mode,
                    name: unquote_ident(t.text(k)),
                    data_type: t.raw(k + 1, to).to_owned(),
                });
            }
            i = end;
            if kind == ObjectKind::Function {
                if t.upper(i) != "RETURNS" {
                    return None;
                }
                let start = i + 1;
                let mut k = start + 1;
                if t.text(k) == "(" {
                    k = t.group_end(k);
                }
                loop {
                    match t.upper(k).as_str() {
                        "UNSIGNED" | "SIGNED" | "ZEROFILL" => k += 1,
                        "CHARSET" | "COLLATE" => k += 2,
                        "CHARACTER" if t.upper(k + 1) == "SET" => k += 3,
                        _ => break,
                    }
                }
                d.returns = t.raw(start, k).to_owned();
                i = k;
            }
            loop {
                match (t.upper(i).as_str(), t.upper(i + 1).as_str()) {
                    ("COMMENT", _) => {
                        d.comment = unquote_string(t.text(i + 1));
                        i += 2;
                    }
                    ("LANGUAGE", "SQL") => i += 2,
                    ("NOT", "DETERMINISTIC") => {
                        d.deterministic = false;
                        i += 2;
                    }
                    ("DETERMINISTIC", _) => {
                        d.deterministic = true;
                        i += 1;
                    }
                    ("CONTAINS", "SQL") | ("NO", "SQL") => {
                        d.data_access = format!("{} SQL", t.upper(i));
                        i += 2;
                    }
                    ("READS" | "MODIFIES", "SQL") if t.upper(i + 2) == "DATA" => {
                        d.data_access = format!("{} SQL DATA", t.upper(i));
                        i += 3;
                    }
                    ("SQL", "SECURITY") => {
                        d.security = t.upper(i + 2);
                        i += 3;
                    }
                    _ => break,
                }
            }
            d.body = rest(create, &t, i).to_owned();
        }
        ObjectKind::Trigger => {
            d.timing = t.upper(i);
            d.event = t.upper(i + 1);
            if t.upper(i + 2) != "ON" {
                return None;
            }
            let (table, next) = qualified_name(&t, i + 3);
            d.table = table;
            i = next;
            if t.upper(i) != "FOR" || t.upper(i + 1) != "EACH" || t.upper(i + 2) != "ROW" {
                return None;
            }
            i += 3;
            if matches!(t.upper(i).as_str(), "FOLLOWS" | "PRECEDES") {
                i += 2;
            }
            d.body = rest(create, &t, i).to_owned();
        }
        ObjectKind::Event => {
            if t.upper(i) != "ON" || t.upper(i + 1) != "SCHEDULE" {
                return None;
            }
            let start = i + 2;
            let mut k = start;
            while k < t.len()
                && !(t.upper(k) == "ON" && t.upper(k + 1) == "COMPLETION")
                && !matches!(t.upper(k).as_str(), "ENABLE" | "DISABLE" | "COMMENT" | "DO")
            {
                k += 1;
            }
            d.schedule = t.raw(start, k).to_owned();
            i = k;
            loop {
                match (t.upper(i).as_str(), t.upper(i + 1).as_str()) {
                    ("ON", "COMPLETION") if t.upper(i + 2) == "NOT" => {
                        d.preserve = false;
                        i += 4;
                    }
                    ("ON", "COMPLETION") => {
                        d.preserve = true;
                        i += 3;
                    }
                    ("ENABLE", _) => {
                        d.status = "ENABLE".into();
                        i += 1;
                    }
                    ("DISABLE", "ON") => {
                        d.status = format!("DISABLE ON {}", t.upper(i + 2));
                        i += 3;
                    }
                    ("DISABLE", _) => {
                        d.status = "DISABLE".into();
                        i += 1;
                    }
                    ("COMMENT", _) => {
                        d.comment = unquote_string(t.text(i + 1));
                        i += 2;
                    }
                    ("DO", _) => {
                        i += 1;
                        break;
                    }
                    _ => return None,
                }
            }
            d.body = rest(create, &t, i).to_owned();
        }
        ObjectKind::Table | ObjectKind::Sequence | ObjectKind::Type | ObjectKind::Extension => {
            return None
        }
    }
    Some(d)
}

fn qualified(database: &str, name: &str) -> String {
    format!("{}.{}", quote_ident(database), quote_ident(name))
}

/// The `CREATE` statement of `d`; a view `OR REPLACE` if `replace`.
pub(crate) fn create(database: &str, d: &ObjectDesign, replace: bool) -> String {
    let mut s = String::from("CREATE");
    if replace {
        s.push_str(" OR REPLACE");
    }
    let definer = d.definer.trim();
    match d.kind {
        ObjectKind::View | ObjectKind::Table => {
            if !d.algorithm.is_empty() {
                s.push_str(&format!(" ALGORITHM = {}", d.algorithm));
            }
            if !definer.is_empty() {
                s.push_str(&format!(" DEFINER = {definer}"));
            }
            if !d.security.is_empty() {
                s.push_str(&format!(" SQL SECURITY {}", d.security));
            }
            s.push_str(&format!(
                " VIEW {} AS\n{}",
                qualified(database, &d.name),
                d.body.trim()
            ));
            if !d.check_option.is_empty() {
                s.push_str(&format!("\nWITH {} CHECK OPTION", d.check_option));
            }
        }
        ObjectKind::Procedure | ObjectKind::Function => {
            if !definer.is_empty() {
                s.push_str(&format!(" DEFINER = {definer}"));
            }
            let function = d.kind == ObjectKind::Function;
            let parameters: Vec<String> = d
                .parameters
                .iter()
                .map(|p| {
                    let name = quote_ident(p.name.trim());
                    let data_type = p.data_type.trim();
                    if function || p.mode.is_empty() {
                        format!("{name} {data_type}")
                    } else {
                        format!("{} {name} {data_type}", p.mode)
                    }
                })
                .collect();
            s.push_str(&format!(
                " {} {}({})",
                if function { "FUNCTION" } else { "PROCEDURE" },
                qualified(database, &d.name),
                parameters.join(", ")
            ));
            if function {
                s.push_str(&format!("\nRETURNS {}", d.returns.trim()));
            }
            if !d.comment.is_empty() {
                s.push_str(&format!("\nCOMMENT {}", quote_text(&d.comment)));
            }
            if d.deterministic {
                s.push_str("\nDETERMINISTIC");
            }
            if !d.data_access.is_empty() {
                s.push_str(&format!("\n{}", d.data_access));
            }
            if !d.security.is_empty() {
                s.push_str(&format!("\nSQL SECURITY {}", d.security));
            }
            s.push('\n');
            s.push_str(d.body.trim());
        }
        ObjectKind::Trigger => {
            if !definer.is_empty() {
                s.push_str(&format!(" DEFINER = {definer}"));
            }
            s.push_str(&format!(
                " TRIGGER {} {} {} ON {} FOR EACH ROW\n{}",
                qualified(database, &d.name),
                d.timing,
                d.event,
                qualified(database, &d.table),
                d.body.trim()
            ));
        }
        ObjectKind::Event => {
            if !definer.is_empty() {
                s.push_str(&format!(" DEFINER = {definer}"));
            }
            s.push_str(&format!(" EVENT {}", qualified(database, &d.name)));
            s.push_str(&event_clauses(d, None, false));
        }
        // Not made by the object editor.
        ObjectKind::Sequence | ObjectKind::Type | ObjectKind::Extension => {}
    }
    s
}

/// What follows the name of an event in `CREATE EVENT` and `ALTER EVENT`.
/// `rename` is the new name of an event that is altered; an altered event
/// always gets its comment, so an empty one clears the old.
fn event_clauses(d: &ObjectDesign, rename: Option<String>, altered: bool) -> String {
    let mut s = format!(" ON SCHEDULE {}", d.schedule.trim());
    s.push_str(if d.preserve {
        "\nON COMPLETION PRESERVE"
    } else {
        "\nON COMPLETION NOT PRESERVE"
    });
    if let Some(name) = rename {
        s.push_str(&format!("\nRENAME TO {name}"));
    }
    let status = if d.status.is_empty() {
        "ENABLE"
    } else {
        &d.status
    };
    s.push_str(&format!("\n{status}"));
    if !d.comment.is_empty() || altered {
        s.push_str(&format!("\nCOMMENT {}", quote_text(&d.comment)));
    }
    s.push_str(&format!("\nDO {}", d.body.trim()));
    s
}

/// `ALTER EVENT`, which changes an event in place, also its name.
fn alter_event(database: &str, original: &ObjectDesign, d: &ObjectDesign) -> String {
    let mut s = String::from("ALTER");
    let definer = d.definer.trim();
    if !definer.is_empty() {
        s.push_str(&format!(" DEFINER = {definer}"));
    }
    s.push_str(&format!(" EVENT {}", qualified(database, &original.name)));
    let rename = (original.name != d.name).then(|| qualified(database, &d.name));
    s.push_str(&event_clauses(d, rename, true));
    s
}

fn drop(database: &str, d: &ObjectDesign) -> String {
    let word = match d.kind {
        ObjectKind::View | ObjectKind::Table => "VIEW",
        ObjectKind::Procedure => "PROCEDURE",
        ObjectKind::Function => "FUNCTION",
        ObjectKind::Trigger => "TRIGGER",
        ObjectKind::Event => "EVENT",
        ObjectKind::Sequence => "SEQUENCE",
        ObjectKind::Type | ObjectKind::Extension => "TABLE",
    };
    format!("DROP {word} {}", qualified(database, &d.name))
}

/// What makes `design`, or changes `original` into it. A view is replaced
/// in place; a routine or trigger is dropped and made again, or made
/// under its new name before the old one is dropped.
pub(crate) fn statements(
    database: &str,
    original: Option<&ObjectDesign>,
    design: &ObjectDesign,
) -> ObjectStatements {
    let Some(original) = original else {
        return ObjectStatements {
            statements: vec![create(database, design, false)],
            ..ObjectStatements::default()
        };
    };
    if original == design {
        return ObjectStatements::default();
    }
    let renamed = original.name != design.name;
    let (before, after) = keep_sql_mode(database, original);
    let mut planned = ObjectStatements {
        before,
        after,
        ..ObjectStatements::default()
    };
    match (design.kind, renamed) {
        (ObjectKind::Event, _) => {
            planned.statements = vec![alter_event(database, original, design)];
        }
        (ObjectKind::View, false) => planned.statements = vec![create(database, design, true)],
        (_, true) => {
            planned.statements = vec![create(database, design, false), drop(database, original)];
        }
        (_, false) => {
            planned.statements = vec![drop(database, original), create(database, design, false)];
            planned.drops_first = true;
            planned.check = Some(check(database, design));
        }
    }
    planned
}

/// Routines, triggers and events keep the `sql_mode` they were made with.
/// Saving makes them in that mode again: another one can change what they
/// do, or not read them at all.
fn keep_sql_mode(database: &str, original: &ObjectDesign) -> (Vec<String>, Vec<String>) {
    let text = |s: &str| crate::sql::literal(&sondasql_core::Value::Text(s.to_owned()));
    let (table, column) = match original.kind {
        ObjectKind::Procedure | ObjectKind::Function => ("ROUTINES", "ROUTINE"),
        ObjectKind::Trigger => ("TRIGGERS", "TRIGGER"),
        ObjectKind::Event => ("EVENTS", "EVENT"),
        _ => return (Vec::new(), Vec::new()),
    };
    let of_kind = match original.kind {
        ObjectKind::Procedure => " AND ROUTINE_TYPE = 'PROCEDURE'",
        ObjectKind::Function => " AND ROUTINE_TYPE = 'FUNCTION'",
        _ => "",
    };
    (
        vec![
            "SET @sondasql_sql_mode = @@SESSION.sql_mode".into(),
            format!(
                "SET SESSION sql_mode = COALESCE((SELECT SQL_MODE FROM information_schema.{table} \
                 WHERE {column}_SCHEMA = {} AND {column}_NAME = {}{of_kind} LIMIT 1), \
                 @@SESSION.sql_mode)",
                text(database),
                text(&original.name)
            ),
        ],
        vec!["SET SESSION sql_mode = @sondasql_sql_mode".into()],
    )
}

/// Makes `design` under another name. A trigger is made on an empty copy
/// of its table, so it never fires.
fn check(database: &str, design: &ObjectDesign) -> ObjectCheck {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    format!("{design:?}").hash(&mut hasher);
    let name = format!("sondasql_check_{:016x}", hasher.finish());
    let copy = ObjectDesign {
        name: name.clone(),
        ..design.clone()
    };
    if design.kind != ObjectKind::Trigger {
        return ObjectCheck {
            prepare: None,
            make: create(database, &copy, false),
            clean: drop(database, &copy),
        };
    }
    let table = qualified(database, &name);
    ObjectCheck {
        prepare: Some(format!(
            "CREATE TABLE {table} LIKE {}",
            qualified(database, &design.table)
        )),
        make: create(
            database,
            &ObjectDesign {
                table: name,
                ..copy
            },
            false,
        ),
        clean: format!("DROP TABLE {table}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_is_read() {
        let create = "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER \
                      VIEW `v_big` AS select `t`.`id` AS `id` from `t` where `t`.`n` > 1 \
                      WITH CASCADED CHECK OPTION";
        let d = parse(ObjectKind::View, create).unwrap();
        assert_eq!(d.name, "v_big");
        assert_eq!(d.algorithm, "UNDEFINED");
        assert_eq!(d.definer, "`root`@`%`");
        assert_eq!(d.security, "DEFINER");
        assert_eq!(d.check_option, "CASCADED");
        assert_eq!(d.body, "select `t`.`id` AS `id` from `t` where `t`.`n` > 1");
        assert_eq!(
            create_view_again(&d),
            "CREATE OR REPLACE ALGORITHM = UNDEFINED DEFINER = `root`@`%` SQL SECURITY DEFINER \
             VIEW `db`.`v_big` AS\nselect `t`.`id` AS `id` from `t` where `t`.`n` > 1\n\
             WITH CASCADED CHECK OPTION"
        );
        let plain = parse(
            ObjectKind::View,
            "CREATE VIEW v AS SELECT 1 WITH CHECK OPTION",
        )
        .unwrap();
        assert_eq!(
            (plain.body.as_str(), plain.check_option.as_str()),
            ("SELECT 1", "CASCADED")
        );
    }

    fn create_view_again(d: &ObjectDesign) -> String {
        create("db", d, true)
    }

    #[test]
    fn a_procedure_is_read() {
        let create =
            "CREATE DEFINER=`root`@`localhost` PROCEDURE `add_item`(IN `p_name` varchar(50), \
                      OUT total DECIMAL(10,2), INOUT n int)\n    \
                      COMMENT 'It''s new'\n    MODIFIES SQL DATA\n    SQL SECURITY INVOKER\n\
                      BEGIN\n  INSERT INTO items (name) VALUES (p_name);\n  SELECT 1;\nEND";
        let d = parse(ObjectKind::Procedure, create).unwrap();
        assert_eq!(d.name, "add_item");
        assert_eq!(d.definer, "`root`@`localhost`");
        assert_eq!(
            d.parameters,
            [
                Parameter {
                    mode: "IN".into(),
                    name: "p_name".into(),
                    data_type: "varchar(50)".into()
                },
                Parameter {
                    mode: "OUT".into(),
                    name: "total".into(),
                    data_type: "DECIMAL(10,2)".into()
                },
                Parameter {
                    mode: "INOUT".into(),
                    name: "n".into(),
                    data_type: "int".into()
                },
            ]
        );
        assert_eq!(d.comment, "It's new");
        assert_eq!(d.data_access, "MODIFIES SQL DATA");
        assert_eq!(d.security, "INVOKER");
        assert!(d.body.starts_with("BEGIN\n  INSERT") && d.body.ends_with("END"));
        // Written and read again, it is the same.
        let written = super::create("db", &d, false);
        assert_eq!(parse(ObjectKind::Procedure, &written).unwrap(), d);
    }

    #[test]
    fn a_function_is_read() {
        let create = "CREATE DEFINER=`root`@`%` FUNCTION `label`(n INT, s varchar(20)) \
                      RETURNS varchar(30) CHARSET utf8mb4 COLLATE utf8mb4_general_ci\n    \
                      DETERMINISTIC\nRETURN CONCAT(s, n)";
        let d = parse(ObjectKind::Function, create).unwrap();
        assert_eq!(d.parameters.len(), 2);
        assert_eq!(d.parameters[0].mode, "");
        assert_eq!(
            d.returns,
            "varchar(30) CHARSET utf8mb4 COLLATE utf8mb4_general_ci"
        );
        assert!(d.deterministic);
        assert_eq!(d.body, "RETURN CONCAT(s, n)");
        let written = super::create("db", &d, false);
        assert_eq!(parse(ObjectKind::Function, &written).unwrap(), d);
    }

    #[test]
    fn a_trigger_is_read() {
        let create = "CREATE DEFINER=`root`@`%` trigger `db`.`before_item` before insert \
                      on items for each row FOLLOWS other\nSET NEW.name = TRIM(NEW.name)";
        let d = parse(ObjectKind::Trigger, create).unwrap();
        assert_eq!(d.name, "before_item");
        assert_eq!((d.timing.as_str(), d.event.as_str()), ("BEFORE", "INSERT"));
        assert_eq!(d.table, "items");
        assert_eq!(d.body, "SET NEW.name = TRIM(NEW.name)");
        assert_eq!(
            super::create("db", &d, false),
            "CREATE DEFINER = `root`@`%` TRIGGER `db`.`before_item` BEFORE INSERT ON `db`.`items` \
             FOR EACH ROW\nSET NEW.name = TRIM(NEW.name)"
        );
    }

    #[test]
    fn an_event_is_read_and_altered() {
        let create = "CREATE DEFINER=`root`@`%` EVENT `nightly` ON SCHEDULE EVERY 1 DAY \
                      STARTS '2026-12-08 02:00:00' ON COMPLETION PRESERVE DISABLE ON SLAVE \
                      COMMENT 'It''s nightly' DO DELETE FROM logs WHERE at < NOW() - INTERVAL 30 DAY";
        let d = parse(ObjectKind::Event, create).unwrap();
        assert_eq!(d.name, "nightly");
        assert_eq!(d.schedule, "EVERY 1 DAY STARTS '2026-12-08 02:00:00'");
        assert!(d.preserve);
        assert_eq!(d.status, "DISABLE ON SLAVE");
        assert_eq!(d.comment, "It's nightly");
        assert_eq!(
            d.body,
            "DELETE FROM logs WHERE at < NOW() - INTERVAL 30 DAY"
        );
        let written = super::create("db", &d, false);
        assert_eq!(parse(ObjectKind::Event, &written).unwrap(), d);

        let plain = parse(
            ObjectKind::Event,
            "CREATE EVENT e ON SCHEDULE AT CURRENT_TIMESTAMP + INTERVAL 1 HOUR \
             ON COMPLETION NOT PRESERVE ENABLE DO SELECT 1",
        )
        .unwrap();
        assert!(!plain.preserve);
        let mut changed = plain.clone();
        changed.name = "f".into();
        changed.status = "DISABLE".into();
        let plan = statements("db", Some(&plain), &changed);
        assert!(!plan.drops_first);
        assert_eq!(
            plan.statements,
            [
                "ALTER EVENT `db`.`e` ON SCHEDULE AT CURRENT_TIMESTAMP + INTERVAL 1 HOUR\n\
              ON COMPLETION NOT PRESERVE\nRENAME TO `db`.`f`\nDISABLE\nCOMMENT ''\nDO SELECT 1"
            ]
        );
    }

    #[test]
    fn what_saving_runs() {
        let view = parse(ObjectKind::View, "CREATE VIEW `v` AS select 1").unwrap();
        assert!(statements("db", Some(&view), &view).statements.is_empty());
        let mut changed = view.clone();
        changed.body = "select 2".into();
        assert_eq!(
            statements("db", Some(&view), &changed).statements,
            ["CREATE OR REPLACE VIEW `db`.`v` AS\nselect 2"]
        );
        changed.name = "w".into();
        assert_eq!(
            statements("db", Some(&view), &changed).statements,
            ["CREATE VIEW `db`.`w` AS\nselect 2", "DROP VIEW `db`.`v`"]
        );

        let routine = parse(ObjectKind::Procedure, "CREATE PROCEDURE p() SELECT 1").unwrap();
        let mut changed = routine.clone();
        changed.body = "SELECT 2".into();
        let plan = statements("db", Some(&routine), &changed);
        assert_eq!(
            plan.statements,
            [
                "DROP PROCEDURE `db`.`p`",
                "CREATE PROCEDURE `db`.`p`()\nSELECT 2"
            ]
        );
        assert!(plan.drops_first);
        let new = statements("db", None, &changed);
        assert_eq!(new.statements.len(), 1);
        assert!(!new.drops_first);
    }

    #[test]
    fn other_statements_are_not_read() {
        assert!(parse(
            ObjectKind::Function,
            "CREATE AGGREGATE FUNCTION f(x INT) RETURNS INT BEGIN END"
        )
        .is_none());
        assert!(parse(ObjectKind::View, "CREATE VIEW v (a) AS SELECT 1").is_none());
        assert!(parse(ObjectKind::Table, "CREATE TABLE t (a int)").is_none());
    }
}
