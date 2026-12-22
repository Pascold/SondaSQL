//! Views, functions, procedures and triggers of PostgreSQL for their
//! editor: read from what the server shows (`pg_get_viewdef`,
//! `pg_get_functiondef`, `pg_get_triggerdef`) and written back. Routines
//! keep their attributes the editor has no field for (`STRICT`, `COST`,
//! `SET …`) in the definer field, which PostgreSQL does not use.

use sondasql_core::objects::{ObjectDesign, ObjectStatements, Parameter};
use sondasql_core::sql::tokens::{tokenize_with, TokenKind};
use sondasql_core::sql::SqlSyntax;
use sondasql_core::ObjectKind;

use crate::design::unquote;
use crate::sql::quote_ident;

const MATERIALIZED: &str = "MATERIALIZED";

struct Tokens<'a> {
    text: &'a str,
    list: Vec<(usize, usize, TokenKind)>,
}

impl<'a> Tokens<'a> {
    fn new(text: &'a str) -> Self {
        let list = tokenize_with(text, SqlSyntax::Postgres)
            .into_iter()
            .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
            .map(|t| (t.start, t.end, t.kind))
            .collect();
        Self { text, list }
    }

    fn text(&self, k: usize) -> &'a str {
        self.list.get(k).map_or("", |(s, e, _)| &self.text[*s..*e])
    }

    fn is(&self, k: usize, word: &str) -> bool {
        self.text(k).eq_ignore_ascii_case(word)
    }

    fn start(&self, k: usize) -> usize {
        self.list.get(k).map_or(self.text.len(), |t| t.0)
    }

    fn close(&self, open: usize) -> usize {
        let mut depth = 0;
        let mut k = open;
        while k < self.list.len() {
            match self.text(k) {
                "(" => depth += 1,
                ")" => {
                    depth -= 1;
                    if depth == 0 {
                        return k + 1;
                    }
                }
                _ => {}
            }
            k += 1;
        }
        self.list.len()
    }

    fn qualified(&self, k: usize) -> (usize, String) {
        if self.text(k + 1) == "." {
            (k + 3, unquote(self.text(k + 2)))
        } else {
            (k + 1, unquote(self.text(k)))
        }
    }
}

/// Index after `CREATE [OR REPLACE] [MATERIALIZED] <word>`.
fn after_create(tokens: &Tokens<'_>, word: &str) -> Option<(usize, bool)> {
    let mut k = 1;
    if tokens.is(k, "OR") && tokens.is(k + 1, "REPLACE") {
        k += 2;
    }
    let materialized = tokens.is(k, MATERIALIZED);
    if materialized {
        k += 1;
    }
    (tokens.is(0, "CREATE") && tokens.is(k, word)).then_some((k + 1, materialized))
}

/// Whether the parameter at `k` is only a type, as in `f(integer)`. The
/// server quotes a name that is also a word of a type.
fn unnamed(tokens: &Tokens<'_>, k: usize, to: usize) -> bool {
    let next = tokens.text(k + 1).to_ascii_lowercase();
    if k + 1 >= to || [".", "[", "(", "=", "default"].contains(&next.as_str()) {
        return true;
    }
    match tokens.text(k).to_ascii_lowercase().as_str() {
        "character" | "bit" => next == "varying",
        "double" => next == "precision",
        "time" | "timestamp" => next == "with" || next == "without",
        "interval" => true,
        _ => false,
    }
}

fn parameters(text: &str) -> Vec<Parameter> {
    let tokens = Tokens::new(text);
    let mut out = Vec::new();
    let mut start = 0;
    let mut depth = 0;
    let mut pieces = Vec::new();
    for k in 0..tokens.list.len() {
        match tokens.text(k) {
            "(" => depth += 1,
            ")" => depth -= 1,
            "," if depth == 0 => {
                pieces.push((start, k));
                start = k + 1;
            }
            _ => {}
        }
    }
    if start < tokens.list.len() {
        pieces.push((start, tokens.list.len()));
    }
    for (from, to) in pieces.into_iter().filter(|(from, to)| from < to) {
        let mut k = from;
        let mut mode = String::new();
        if ["IN", "OUT", "INOUT", "VARIADIC"]
            .iter()
            .any(|m| tokens.is(k, m))
        {
            mode = tokens.text(k).to_ascii_uppercase();
            k += 1;
        }
        let mut name = String::new();
        if !unnamed(&tokens, k, to) {
            name = unquote(tokens.text(k));
            k += 1;
        }
        let end = tokens.start(to - 1) + tokens.text(to - 1).len();
        let data_type = text
            .get(tokens.start(k)..end)
            .unwrap_or_default()
            .trim()
            .to_owned();
        out.push(Parameter {
            mode,
            name,
            data_type,
        });
    }
    out
}

/// The text between a `$tag$` and its end.
fn dollar_body(quoted: &str) -> String {
    let Some(end) = quoted[1..].find('$') else {
        return quoted.to_owned();
    };
    let tag = &quoted[..end + 2];
    quoted
        .strip_prefix(tag)
        .and_then(|rest| rest.strip_suffix(tag))
        .map_or_else(
            || quoted.to_owned(),
            |body| body.trim_matches('\n').to_owned(),
        )
}

fn parse_routine(kind: ObjectKind, create: &str) -> Option<ObjectDesign> {
    let tokens = Tokens::new(create);
    let word = if kind == ObjectKind::Procedure {
        "PROCEDURE"
    } else {
        "FUNCTION"
    };
    let (k, _) = after_create(&tokens, word)?;
    let (k, name) = tokens.qualified(k);
    if tokens.text(k) != "(" {
        return None;
    }
    let end = tokens.close(k);
    let list = create.get(tokens.start(k + 1)..tokens.start(end - 1));
    let parameters = parameters(list.unwrap_or_default());
    let mut design = ObjectDesign {
        kind,
        name,
        parameters,
        ..ObjectDesign::default()
    };
    let mut other = Vec::new();
    let mut k = end;
    while k < tokens.list.len() {
        let word = tokens.text(k).to_ascii_uppercase();
        match word.as_str() {
            "RETURNS" => {
                let start = k + 1;
                k = start;
                while k < tokens.list.len() && !tokens.is(k, "LANGUAGE") && !tokens.is(k, "AS") {
                    if tokens.text(k) == "(" {
                        k = tokens.close(k);
                    } else {
                        k += 1;
                    }
                }
                design.returns = create[tokens.start(start)..tokens.start(k)]
                    .trim()
                    .to_owned();
            }
            "LANGUAGE" => {
                design.language = tokens.text(k + 1).to_owned();
                k += 2;
            }
            "IMMUTABLE" | "STABLE" | "VOLATILE" => {
                design.deterministic = word == "IMMUTABLE";
                design.data_access = word;
                k += 1;
            }
            "SECURITY" => {
                design.security = tokens.text(k + 1).to_ascii_uppercase();
                k += 2;
            }
            "EXTERNAL" if tokens.is(k + 1, "SECURITY") => {
                design.security = tokens.text(k + 2).to_ascii_uppercase();
                k += 3;
            }
            "AS" => {
                let body = tokens.text(k + 1);
                design.body = if body.starts_with('$') {
                    dollar_body(body)
                } else {
                    create[tokens.start(k + 1)..].trim().to_owned()
                };
                k = tokens.list.len();
            }
            "BEGIN" => {
                // A body in SQL (`BEGIN ATOMIC … END`).
                design.body = create[tokens.start(k)..].trim().to_owned();
                k = tokens.list.len();
            }
            _ => {
                // Attributes without a field: `STRICT`, `COST 100`,
                // `PARALLEL SAFE`, `SET search_path = …`.
                let start = k;
                k += 1;
                while k < tokens.list.len()
                    && ![
                        "RETURNS",
                        "LANGUAGE",
                        "IMMUTABLE",
                        "STABLE",
                        "VOLATILE",
                        "SECURITY",
                        "EXTERNAL",
                        "AS",
                        "BEGIN",
                        "STRICT",
                        "CALLED",
                        "COST",
                        "ROWS",
                        "PARALLEL",
                        "SET",
                        "LEAKPROOF",
                        "NOT",
                        "SUPPORT",
                        "WINDOW",
                    ]
                    .iter()
                    .any(|w| tokens.is(k, w))
                {
                    if tokens.text(k) == "(" {
                        k = tokens.close(k);
                    } else {
                        k += 1;
                    }
                }
                other.push(
                    create[tokens.start(start)..tokens.start(k)]
                        .trim()
                        .to_owned(),
                );
            }
        }
    }
    design.definer = other.join(" ");
    Some(design)
}

pub(crate) fn parse(kind: ObjectKind, create: &str) -> Option<ObjectDesign> {
    let create = create.trim().trim_end_matches(';').trim_end();
    let tokens = Tokens::new(create);
    match kind {
        ObjectKind::View => {
            let (k, materialized) = after_create(&tokens, "VIEW")?;
            let (k, name) = tokens.qualified(k);
            let mut k = k;
            while k < tokens.list.len() && !tokens.is(k, "AS") {
                k += 1;
            }
            Some(ObjectDesign {
                kind,
                name,
                algorithm: if materialized {
                    MATERIALIZED.into()
                } else {
                    String::new()
                },
                body: create[tokens.start(k + 1)..].trim().to_owned(),
                ..ObjectDesign::default()
            })
        }
        ObjectKind::Procedure | ObjectKind::Function => parse_routine(kind, create),
        ObjectKind::Trigger => {
            let (k, _) = after_create(&tokens, "TRIGGER")?;
            let (mut k, name) = tokens.qualified(k);
            let timing = if tokens.is(k, "INSTEAD") {
                k += 2;
                "INSTEAD OF".to_owned()
            } else {
                k += 1;
                tokens.text(k - 1).to_ascii_uppercase()
            };
            let event_start = tokens.start(k);
            while k < tokens.list.len() && !tokens.is(k, "ON") {
                k += 1;
            }
            let event = create[event_start..tokens.start(k)].trim().to_owned();
            let (k, table) = tokens.qualified(k + 1);
            Some(ObjectDesign {
                kind,
                name,
                timing,
                event,
                table,
                body: create[tokens.start(k)..].trim().to_owned(),
                ..ObjectDesign::default()
            })
        }
        _ => None,
    }
}

pub(crate) fn new_object(kind: ObjectKind, table: &str) -> ObjectDesign {
    let base = ObjectDesign {
        kind,
        ..ObjectDesign::default()
    };
    match kind {
        ObjectKind::Procedure => ObjectDesign {
            language: "plpgsql".into(),
            body: "BEGIN\n  \nEND;".into(),
            ..base
        },
        ObjectKind::Function => ObjectDesign {
            language: "plpgsql".into(),
            returns: "integer".into(),
            data_access: "VOLATILE".into(),
            body: "BEGIN\n  RETURN 0;\nEND;".into(),
            ..base
        },
        ObjectKind::Trigger => ObjectDesign {
            timing: "BEFORE".into(),
            event: "INSERT".into(),
            table: table.to_owned(),
            body: "FOR EACH ROW EXECUTE FUNCTION my_trigger_function()".into(),
            ..base
        },
        _ => ObjectDesign {
            kind: ObjectKind::View,
            body: "SELECT\n  1".into(),
            ..base
        },
    }
}

fn qualified(schema: &str, name: &str) -> String {
    format!("{}.{}", quote_ident(schema), quote_ident(name.trim()))
}

/// A `$tag$` the body does not hold.
fn dollar_tag(body: &str) -> String {
    let mut tag = "$body$".to_owned();
    let mut n = 1;
    while body.contains(&tag) {
        tag = format!("$body{n}$");
        n += 1;
    }
    tag
}

fn parameter_list(parameters: &[Parameter], types_only: bool) -> String {
    parameters
        .iter()
        .filter(|p| !(types_only && p.mode == "OUT"))
        .map(|p| {
            let mut parts = Vec::new();
            if !p.mode.trim().is_empty() && !types_only {
                parts.push(p.mode.trim().to_owned());
            }
            if !p.name.trim().is_empty() && !types_only {
                parts.push(quote_ident(p.name.trim()));
            }
            let data_type = if types_only {
                // A default is no part of the signature.
                let lower = p.data_type.to_ascii_lowercase();
                let cut = [" default ", " = "]
                    .iter()
                    .filter_map(|w| lower.find(w))
                    .min()
                    .unwrap_or(p.data_type.len());
                p.data_type[..cut].trim().to_owned()
            } else {
                p.data_type.trim().to_owned()
            };
            parts.push(data_type);
            parts.join(" ")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn create(schema: &str, design: &ObjectDesign, replace: bool) -> String {
    let or_replace = if replace { "OR REPLACE " } else { "" };
    let name = qualified(schema, &design.name);
    match design.kind {
        ObjectKind::Procedure | ObjectKind::Function => {
            let word = if design.kind == ObjectKind::Procedure {
                "PROCEDURE"
            } else {
                "FUNCTION"
            };
            let mut sql = format!(
                "CREATE {or_replace}{word} {name}({})",
                parameter_list(&design.parameters, false)
            );
            if design.kind == ObjectKind::Function {
                sql.push_str(&format!("\n RETURNS {}", design.returns.trim()));
            }
            let language = if design.language.trim().is_empty() {
                "plpgsql"
            } else {
                design.language.trim()
            };
            sql.push_str(&format!("\n LANGUAGE {language}"));
            if design.kind == ObjectKind::Function && !design.data_access.trim().is_empty() {
                sql.push_str(&format!("\n {}", design.data_access.trim()));
            }
            if !design.security.trim().is_empty() {
                sql.push_str(&format!("\n SECURITY {}", design.security.trim()));
            }
            if !design.definer.trim().is_empty() {
                sql.push_str(&format!("\n {}", design.definer.trim()));
            }
            let body = design.body.trim_matches('\n');
            if body
                .trim_start()
                .to_ascii_uppercase()
                .starts_with("BEGIN ATOMIC")
            {
                sql.push_str(&format!("\n{body}"));
            } else {
                let tag = dollar_tag(body);
                sql.push_str(&format!("\nAS {tag}\n{body}\n{tag}"));
            }
            sql
        }
        ObjectKind::Trigger => format!(
            "CREATE {or_replace}TRIGGER {} {} {} ON {}\n{}",
            quote_ident(design.name.trim()),
            design.timing.trim(),
            design.event.trim(),
            qualified(schema, &design.table),
            design.body.trim()
        ),
        _ if design.algorithm == MATERIALIZED => {
            format!("CREATE MATERIALIZED VIEW {name} AS\n{}", design.body.trim())
        }
        _ => format!("CREATE {or_replace}VIEW {name} AS\n{}", design.body.trim()),
    }
}

fn drop(schema: &str, design: &ObjectDesign) -> String {
    let name = qualified(schema, &design.name);
    match design.kind {
        ObjectKind::Procedure => format!(
            "DROP PROCEDURE IF EXISTS {name}({})",
            parameter_list(&design.parameters, true)
        ),
        ObjectKind::Function => format!(
            "DROP FUNCTION IF EXISTS {name}({})",
            parameter_list(&design.parameters, true)
        ),
        ObjectKind::Trigger => format!(
            "DROP TRIGGER IF EXISTS {} ON {}",
            quote_ident(design.name.trim()),
            qualified(schema, &design.table)
        ),
        _ if design.algorithm == MATERIALIZED => format!("DROP MATERIALIZED VIEW IF EXISTS {name}"),
        _ => format!("DROP VIEW IF EXISTS {name}"),
    }
}

/// Views, routines and triggers are replaced in place when they keep their
/// name and signature; otherwise the old one is dropped.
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
    let same_signature = match design.kind {
        ObjectKind::Procedure | ObjectKind::Function => {
            parameter_list(&original.parameters, true) == parameter_list(&design.parameters, true)
                && original.returns.trim() == design.returns.trim()
        }
        // `CREATE OR REPLACE TRIGGER` came with PostgreSQL 14.
        ObjectKind::Trigger => false,
        _ => original.algorithm != MATERIALIZED && design.algorithm != MATERIALIZED,
    };
    if same_name && same_signature {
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
    ObjectStatements {
        statements: vec![create(schema, design, false), drop(schema, original)],
        ..ObjectStatements::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FUNCTION: &str = "CREATE OR REPLACE FUNCTION public.add(a integer, IN b integer DEFAULT 1)\n \
        RETURNS integer\n LANGUAGE plpgsql\n IMMUTABLE STRICT SECURITY DEFINER\n \
        SET search_path TO 'public'\nAS $function$\nBEGIN\n  RETURN a + b; -- $x$\nEND;\n$function$\n";

    #[test]
    fn parameters_without_a_name_stay_so() {
        for list in [
            "integer",
            "character varying, double precision, VARIADIC integer[]",
            "timestamp without time zone, a integer, OUT numeric(10,2)",
            "\"a b\" integer DEFAULT 1, text DEFAULT 'x, y'::text",
            "sales.kind, public.\"T x\"[], \"double\" text",
        ] {
            let create = format!(
                "CREATE OR REPLACE FUNCTION s.f({list})\n RETURNS integer\n LANGUAGE sql\n\
                 AS $function$SELECT 1$function$\n"
            );
            let design = parse(ObjectKind::Function, &create).unwrap();
            let written = parameter_list(&design.parameters, false);
            let plain = |text: &str| text.replace('"', "");
            assert_eq!(plain(&written), plain(list));
            assert!(!written.contains("\"integer\"") && !written.contains("\"character\""));
        }
    }

    #[test]
    fn a_cut_statement_is_no_panic() {
        for end in 0..=FUNCTION.len() {
            parse(ObjectKind::Function, &FUNCTION[..end]);
        }
    }

    #[test]
    fn functions_round_trip() {
        let design = parse(ObjectKind::Function, FUNCTION).unwrap();
        assert_eq!(design.name, "add");
        assert_eq!(design.parameters.len(), 2);
        assert_eq!(design.parameters[1].mode, "IN");
        assert_eq!(design.parameters[1].data_type, "integer DEFAULT 1");
        assert_eq!(design.returns, "integer");
        assert_eq!(design.language, "plpgsql");
        assert!(design.deterministic);
        assert_eq!(design.security, "DEFINER");
        assert_eq!(design.definer, "STRICT SET search_path TO 'public'");
        assert_eq!(design.body, "BEGIN\n  RETURN a + b; -- $x$\nEND;");
        let same = statements("public", Some(&design), &design);
        assert!(!same.drops_first);
        assert!(same.statements[0].starts_with("CREATE OR REPLACE FUNCTION \"public\".\"add\"(\"a\" integer, IN \"b\" integer DEFAULT 1)\n RETURNS integer\n LANGUAGE plpgsql\n IMMUTABLE\n SECURITY DEFINER\n STRICT SET search_path TO 'public'\nAS $body$\n"));
        let mut changed = design.clone();
        changed.returns = "bigint".into();
        let out = statements("public", Some(&design), &changed);
        assert!(out.drops_first);
        assert_eq!(
            out.statements[0],
            "DROP FUNCTION IF EXISTS \"public\".\"add\"(integer, integer)"
        );
    }

    #[test]
    fn views_and_triggers() {
        let view = parse(
            ObjectKind::View,
            "CREATE OR REPLACE VIEW sales.big AS\n SELECT 1 AS x",
        )
        .unwrap();
        assert_eq!(
            (view.name.as_str(), view.body.as_str()),
            ("big", "SELECT 1 AS x")
        );
        let matview = parse(
            ObjectKind::View,
            "CREATE MATERIALIZED VIEW s.m AS\n SELECT 2",
        )
        .unwrap();
        assert_eq!(matview.algorithm, MATERIALIZED);
        assert!(statements("s", Some(&matview), &matview).drops_first);
        let trigger = parse(
            ObjectKind::Trigger,
            "CREATE TRIGGER audit AFTER INSERT OR UPDATE OF total ON sales.orders FOR EACH ROW WHEN (new.total > 0) EXECUTE FUNCTION log_it()",
        )
        .unwrap();
        assert_eq!(trigger.timing, "AFTER");
        assert_eq!(trigger.event, "INSERT OR UPDATE OF total");
        assert_eq!(trigger.table, "orders");
        assert_eq!(
            trigger.body,
            "FOR EACH ROW WHEN (new.total > 0) EXECUTE FUNCTION log_it()"
        );
        let out = statements("sales", Some(&trigger), &trigger);
        assert!(out.drops_first);
        assert_eq!(
            out.statements[0],
            "DROP TRIGGER IF EXISTS \"audit\" ON \"sales\".\"orders\""
        );
        assert_eq!(
            out.statements[1],
            "CREATE TRIGGER \"audit\" AFTER INSERT OR UPDATE OF total ON \"sales\".\"orders\"\nFOR EACH ROW WHEN (new.total > 0) EXECUTE FUNCTION log_it()"
        );
    }
}
