//! Views and triggers of SQLite for their editor: read from the `CREATE`
//! statement SQLite keeps, and written back.

use sondasql_core::objects::{ObjectDesign, ObjectStatements};
use sondasql_core::sql::tokens::{tokenize_with, TokenKind};
use sondasql_core::sql::SqlSyntax;
use sondasql_core::ObjectKind;

use crate::sql::quote_ident;

/// Significant tokens of a statement: their text and kind, without
/// whitespace and comments, with their byte ranges.
struct Words<'a> {
    text: &'a str,
    tokens: Vec<(usize, usize, TokenKind)>,
}

impl<'a> Words<'a> {
    fn new(text: &'a str) -> Self {
        let tokens = tokenize_with(text, SqlSyntax::Sqlite)
            .into_iter()
            .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
            .map(|t| (t.start, t.end, t.kind))
            .collect();
        Self { text, tokens }
    }

    fn word(&self, k: usize) -> &'a str {
        self.tokens
            .get(k)
            .map_or("", |(start, end, _)| &self.text[*start..*end])
    }

    fn is(&self, k: usize, word: &str) -> bool {
        self.word(k).eq_ignore_ascii_case(word)
    }

    /// A name, unquoted.
    fn name(&self, k: usize) -> String {
        unquote(self.word(k))
    }

    /// Index after a name that may be `schema.name`, and the name.
    fn qualified(&self, k: usize) -> (usize, String) {
        if self.word(k + 1) == "." {
            (k + 3, self.name(k + 2))
        } else {
            (k + 1, self.name(k))
        }
    }

    fn start(&self, k: usize) -> usize {
        self.tokens.get(k).map_or(self.text.len(), |t| t.0)
    }
}

pub(crate) fn unquote(word: &str) -> String {
    let mut chars = word.chars();
    match (chars.next(), word.chars().last()) {
        (Some('"'), Some('"')) | (Some('`'), Some('`')) if word.len() >= 2 => {
            let q = &word[..1];
            word[1..word.len() - 1].replace(&q.repeat(2), q)
        }
        (Some('['), Some(']')) if word.len() >= 2 => word[1..word.len() - 1].to_owned(),
        (Some('\''), Some('\'')) if word.len() >= 2 => word[1..word.len() - 1].replace("''", "'"),
        _ => word.to_owned(),
    }
}

/// After `CREATE [TEMP] VIEW|TRIGGER [IF NOT EXISTS]`: the index of the
/// name.
fn name_at(words: &Words<'_>, kind: &str) -> Option<usize> {
    let mut k = 0;
    if !words.is(k, "CREATE") {
        return None;
    }
    k += 1;
    if words.is(k, "TEMP") || words.is(k, "TEMPORARY") {
        k += 1;
    }
    if !words.is(k, kind) {
        return None;
    }
    k += 1;
    if words.is(k, "IF") && words.is(k + 1, "NOT") && words.is(k + 2, "EXISTS") {
        k += 3;
    }
    Some(k)
}

pub(crate) fn parse(kind: ObjectKind, create: &str) -> Option<ObjectDesign> {
    let create = create.trim().trim_end_matches(';');
    let words = Words::new(create);
    match kind {
        ObjectKind::View => {
            let (mut k, name) = words.qualified(name_at(&words, "VIEW")?);
            // A column list comes back in the body's place.
            let mut columns = String::new();
            if words.word(k) == "(" {
                let open = k;
                let mut depth = 0;
                while k < words.tokens.len() {
                    match words.word(k) {
                        "(" => depth += 1,
                        ")" => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    k += 1;
                }
                columns = create[words.start(open)..words.start(k + 1)]
                    .trim()
                    .to_owned();
                k += 1;
            }
            if !words.is(k, "AS") {
                return None;
            }
            let body = create[words.start(k + 1)..].trim().to_owned();
            Some(ObjectDesign {
                kind,
                name,
                // The column list is kept with the definer, which SQLite
                // does not have.
                definer: columns,
                body,
                ..ObjectDesign::default()
            })
        }
        ObjectKind::Trigger => {
            let (mut k, name) = words.qualified(name_at(&words, "TRIGGER")?);
            let timing = if words.is(k, "BEFORE") || words.is(k, "AFTER") {
                k += 1;
                words.word(k - 1).to_ascii_uppercase()
            } else if words.is(k, "INSTEAD") && words.is(k + 1, "OF") {
                k += 2;
                "INSTEAD OF".to_owned()
            } else {
                "BEFORE".to_owned()
            };
            let event_start = words.start(k);
            while k < words.tokens.len() && !words.is(k, "ON") {
                k += 1;
            }
            // Keywords in capitals, column names as written.
            let event = create[event_start..words.start(k)]
                .split_whitespace()
                .map(|w| match w.to_ascii_uppercase().as_str() {
                    upper @ ("INSERT" | "UPDATE" | "DELETE" | "OF") => upper.to_owned(),
                    _ => w.to_owned(),
                })
                .collect::<Vec<_>>()
                .join(" ");
            let (mut k, table) = words.qualified(k + 1);
            if words.is(k, "FOR") && words.is(k + 1, "EACH") && words.is(k + 2, "ROW") {
                k += 3;
            }
            let body = create[words.start(k)..].trim().to_owned();
            Some(ObjectDesign {
                kind,
                name,
                timing,
                event,
                table,
                body,
                ..ObjectDesign::default()
            })
        }
        _ => None,
    }
}

pub(crate) fn new_object(kind: ObjectKind, table: &str) -> ObjectDesign {
    match kind {
        ObjectKind::Trigger => ObjectDesign {
            kind,
            timing: "BEFORE".into(),
            event: "INSERT".into(),
            table: table.to_owned(),
            body: "BEGIN\n  SELECT 1;\nEND".into(),
            ..ObjectDesign::default()
        },
        _ => ObjectDesign {
            kind: ObjectKind::View,
            body: "SELECT\n  1".into(),
            ..ObjectDesign::default()
        },
    }
}

fn create(database: &str, design: &ObjectDesign) -> String {
    let database = if database.is_empty() {
        "main"
    } else {
        database
    };
    let name = format!(
        "{}.{}",
        quote_ident(database),
        quote_ident(design.name.trim())
    );
    match design.kind {
        ObjectKind::Trigger => format!(
            "CREATE TRIGGER {name} {} {} ON {}\n{}",
            design.timing.trim(),
            design.event.trim(),
            quote_ident(design.table.trim()),
            design.body.trim()
        ),
        _ => {
            let columns = design.definer.trim();
            let columns = if columns.is_empty() {
                String::new()
            } else {
                format!(" {columns}")
            };
            format!("CREATE VIEW {name}{columns} AS\n{}", design.body.trim())
        }
    }
}

fn drop(database: &str, kind: ObjectKind, name: &str) -> String {
    let database = if database.is_empty() {
        "main"
    } else {
        database
    };
    let word = if kind == ObjectKind::Trigger {
        "TRIGGER"
    } else {
        "VIEW"
    };
    format!(
        "DROP {word} IF EXISTS {}.{}",
        quote_ident(database),
        quote_ident(name)
    )
}

/// SQLite has no `ALTER VIEW` or `ALTER TRIGGER`: a changed object is
/// dropped and made again; a renamed one is made under its new name
/// before the old one goes.
pub(crate) fn statements(
    database: &str,
    original: Option<&ObjectDesign>,
    design: &ObjectDesign,
) -> ObjectStatements {
    let made = create(database, design);
    match original {
        None => ObjectStatements {
            statements: vec![made],
            ..ObjectStatements::default()
        },
        Some(original) if original.name == design.name.trim() => ObjectStatements {
            statements: vec![drop(database, design.kind, &original.name), made],
            drops_first: true,
            ..ObjectStatements::default()
        },
        Some(original) => ObjectStatements {
            statements: vec![made, drop(database, design.kind, &original.name)],
            ..ObjectStatements::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_round_trip() {
        let view = parse(
            ObjectKind::View,
            "CREATE VIEW IF NOT EXISTS \"big orders\" (id, total) AS SELECT id, sum(n) FROM o GROUP BY id",
        )
        .unwrap();
        assert_eq!(view.name, "big orders");
        assert_eq!(view.definer, "(id, total)");
        assert_eq!(view.body, "SELECT id, sum(n) FROM o GROUP BY id");
        let changed = statements("main", Some(&view), &view);
        assert!(changed.drops_first);
        assert_eq!(
            changed.statements,
            [
                "DROP VIEW IF EXISTS \"main\".\"big orders\"",
                "CREATE VIEW \"main\".\"big orders\" (id, total) AS\nSELECT id, sum(n) FROM o GROUP BY id"
            ]
        );
    }

    #[test]
    fn triggers_round_trip() {
        let sql = "CREATE TRIGGER main.t_log AFTER UPDATE OF price, qty ON \"items\" FOR EACH ROW \
                   WHEN new.price > 0 BEGIN\n  INSERT INTO log VALUES (new.id);\nEND";
        let trigger = parse(ObjectKind::Trigger, sql).unwrap();
        assert_eq!(trigger.name, "t_log");
        assert_eq!(trigger.timing, "AFTER");
        assert_eq!(trigger.event, "UPDATE OF price, qty");
        assert_eq!(trigger.table, "items");
        assert!(trigger.body.starts_with("WHEN new.price > 0 BEGIN"));
        let mut renamed = trigger.clone();
        renamed.name = "t_log2".into();
        let out = statements("main", Some(&trigger), &renamed);
        assert!(!out.drops_first);
        assert!(out.statements[0].starts_with(
            "CREATE TRIGGER \"main\".\"t_log2\" AFTER UPDATE OF price, qty ON \"items\"\nWHEN"
        ));
        assert_eq!(
            out.statements[1],
            "DROP TRIGGER IF EXISTS \"main\".\"t_log\""
        );
        let plain = parse(
            ObjectKind::Trigger,
            "CREATE TRIGGER x DELETE ON t BEGIN SELECT 1; END",
        )
        .unwrap();
        assert_eq!(
            (plain.timing.as_str(), plain.event.as_str()),
            ("BEFORE", "DELETE")
        );
    }
}
