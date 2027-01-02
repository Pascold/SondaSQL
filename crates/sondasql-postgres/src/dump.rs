//! What an SQL export of PostgreSQL needs besides the objects: the
//! sequences of serial and identity columns with their names and counters,
//! row level security, disabled triggers and privileges.

use std::collections::{BTreeMap, BTreeSet};

use sondasql_core::{ColumnInfo, Error};

use crate::sql::{quote_ident, quote_text};

/// Statements with the objects each one needs.
pub(crate) type Needing = Vec<(Vec<String>, String)>;

/// The sequences that belong to columns: those of the table `$2`, or of the
/// whole schema with an empty one.
const OWNED_SQL: &str = "SELECT t.relname::text, a.attname::text, (a.attidentity <> '')::text, \
     s.relname::text, format_type(q.seqtypid, NULL), q.seqstart::text, q.seqincrement::text, \
     q.seqmin::text, q.seqmax::text, q.seqcache::text, q.seqcycle::text, p.last_value::text, \
     (a.atttypid IN ('int2'::regtype, 'int4'::regtype, 'int8'::regtype))::text \
     FROM pg_sequence q JOIN pg_class s ON s.oid = q.seqrelid \
     JOIN pg_depend d ON d.classid = 'pg_class'::regclass AND d.objid = s.oid \
       AND d.refclassid = 'pg_class'::regclass AND d.refobjsubid > 0 AND d.deptype IN ('a', 'i') \
     JOIN pg_class t ON t.oid = d.refobjid JOIN pg_namespace n ON n.oid = t.relnamespace \
     JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = d.refobjsubid \
     LEFT JOIN pg_sequences p ON p.sequencename = s.relname \
       AND p.schemaname = (SELECT x.nspname FROM pg_namespace x WHERE x.oid = s.relnamespace) \
     WHERE n.nspname = $1 AND ($2 = '' OR t.relname = $2) ORDER BY t.relname, a.attnum";

/// The sequence of a serial or identity column.
#[derive(Debug, Clone, Default)]
struct Owned {
    table: String,
    column: String,
    identity: bool,
    name: String,
    data_type: String,
    start: i64,
    increment: i64,
    min: i64,
    max: i64,
    cache: i64,
    cycle: bool,
    /// The last number it gave, `None` for none yet.
    last: Option<i64>,
    /// The column holds whole numbers, which can be compared with it.
    whole: bool,
}

impl Owned {
    fn read(r: &[Option<String>]) -> Self {
        let text = |k: usize| r[k].clone().unwrap_or_default();
        let number = |k: usize| text(k).parse().unwrap_or_default();
        let yes = |k: usize| r[k].as_deref() == Some("true");
        Self {
            table: text(0),
            column: text(1),
            identity: yes(2),
            name: text(3),
            data_type: text(4),
            start: number(5),
            increment: number(6),
            min: number(7),
            max: number(8),
            cache: number(9),
            cycle: yes(10),
            last: r[11].as_deref().and_then(|n| n.parse().ok()),
            whole: yes(12),
        }
    }

    /// The name PostgreSQL gives it by itself.
    fn usual_name(&self) -> bool {
        self.name == format!("{}_{}_seq", self.table, self.column)
    }

    /// What differs from a sequence made without options.
    fn options(&self) -> Vec<String> {
        let (lowest, highest) = match self.data_type.as_str() {
            "smallint" => (i64::from(i16::MIN), i64::from(i16::MAX)),
            "integer" => (i64::from(i32::MIN), i64::from(i32::MAX)),
            _ => (i64::MIN, i64::MAX),
        };
        let up = self.increment > 0;
        let (min, max) = if up { (1, highest) } else { (lowest, -1) };
        let mut out = Vec::new();
        let mut add = |differs: bool, option: String| {
            if differs {
                out.push(option);
            }
        };
        add(
            self.start != if up { self.min } else { self.max },
            format!("START WITH {}", self.start),
        );
        add(
            self.increment != 1,
            format!("INCREMENT BY {}", self.increment),
        );
        add(self.min != min, format!("MINVALUE {}", self.min));
        add(self.max != max, format!("MAXVALUE {}", self.max));
        add(self.cache != 1, format!("CACHE {}", self.cache));
        add(self.cycle, "CYCLE".into());
        out
    }

    /// Goes on after the last number, or after the last one in the rows if
    /// that is further.
    fn counter(&self) -> Option<String> {
        let table = quote_ident(&self.table);
        let column = quote_ident(&self.column);
        let sequence = format!(
            "pg_get_serial_sequence({}, {})",
            quote_text(&table),
            quote_text(&self.column)
        );
        if !self.whole {
            return self
                .last
                .map(|last| format!("SELECT setval({sequence}, {last}, true)"));
        }
        let up = self.increment > 0;
        let (last, further, nearer, end) = if up {
            (format!("max({column})"), "greatest", "least", self.max)
        } else {
            (format!("min({column})"), "least", "greatest", self.min)
        };
        Some(match self.last {
            Some(n) => format!(
                "SELECT setval({sequence}, {nearer}({further}({last}, {n}), {end}), true) FROM {table}"
            ),
            // It has not given a number: only rows can move it.
            None => format!(
                "SELECT setval({sequence}, {nearer}({last}, {end}), true) FROM {table} HAVING {last} {} {}",
                if up { ">=" } else { "<=" },
                self.start
            ),
        })
    }
}

async fn owned(
    client: &crate::Server,
    schema: &str,
    table: &str,
    address: &str,
) -> Result<Vec<Owned>, Error> {
    let rows = crate::texts(client, OWNED_SQL, &[schema, table], address).await?;
    Ok(rows.iter().map(|r| Owned::read(r)).collect())
}

/// The counters of the serial and identity columns, by table.
pub(crate) async fn counters(
    client: &crate::Server,
    schema: &str,
    address: &str,
) -> Result<BTreeMap<String, Vec<String>>, Error> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for sequence in owned(client, schema, "", address).await? {
        if let Some(statement) = sequence.counter() {
            out.entry(sequence.table).or_default().push(statement);
        }
    }
    Ok(out)
}

/// Gives the serial and identity `columns` of a table the sequences they
/// have, with their names and options. Returns the statements before and
/// after its `CREATE TABLE`.
pub(crate) async fn own_sequences(
    client: &crate::Server,
    schema: &str,
    table: &str,
    address: &str,
    columns: &mut [ColumnInfo],
) -> Result<(Vec<String>, Vec<String>), Error> {
    let owned = owned(client, schema, table, address).await?;
    Ok(place_sequences(&owned, columns))
}

fn place_sequences(owned: &[Owned], columns: &mut [ColumnInfo]) -> (Vec<String>, Vec<String>) {
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for sequence in owned {
        let Some(column) = columns.iter_mut().find(|c| c.name == sequence.column) else {
            continue;
        };
        let mut options = sequence.options();
        let name = quote_ident(&sequence.name);
        if sequence.identity {
            if !sequence.usual_name() {
                options.insert(0, format!("SEQUENCE NAME {name}"));
            }
            if column.extra.ends_with("AS IDENTITY") && !options.is_empty() {
                column.extra.push_str(&format!(" ({})", options.join(" ")));
            }
            continue;
        }
        let plain = sequence.usual_name()
            && options.is_empty()
            && sequence.data_type == column.data_type
            && !column.nullable;
        if column.extra == "serial" && plain {
            continue;
        }
        if column.extra == "serial" {
            // The default names the sequence.
            column.extra.clear();
        }
        options.insert(
            0,
            format!("CREATE SEQUENCE {name} AS {}", sequence.data_type),
        );
        before.push(options.join(" "));
        after.push(format!(
            "ALTER SEQUENCE {name} OWNED BY {}.{}",
            quote_ident(&sequence.table),
            quote_ident(&sequence.column)
        ));
    }
    (before, after)
}

const POLICIES_SQL: &str = "SELECT tablename::text, policyname::text, permissive, cmd, \
     (SELECT string_agg(r::text, E'\\x1f' ORDER BY r) FROM unnest(roles) r), qual, with_check \
     FROM pg_policies WHERE schemaname = $1 ORDER BY tablename, policyname";

const ROW_SECURITY_SQL: &str = "SELECT c.relname::text, c.relrowsecurity::text, \
     c.relforcerowsecurity::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE n.nspname = $1 AND c.relkind IN ('r', 'p') \
     AND (c.relrowsecurity OR c.relforcerowsecurity) ORDER BY c.relname";

/// Triggers that do not fire as usual, with their name in the tree.
const TRIGGER_STATES_SQL: &str = "SELECT * FROM (SELECT c.relname::text, t.tgname::text, \
     t.tgname::text || CASE WHEN count(*) OVER (PARTITION BY t.tgname) > 1 \
       THEN ' ON ' || c.relname::text ELSE '' END, t.tgenabled::text AS state FROM pg_trigger t \
     JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE n.nspname = $1 AND NOT t.tgisinternal AND t.tgparentid = 0) x \
     WHERE x.state <> 'O' ORDER BY 1, 2";

/// A block that runs `statement`, an SQL expression with the names of the
/// `roles` that exist as `r`, if there is one.
fn for_roles(roles: &[&str], statement: &str) -> String {
    let names: Vec<String> = roles.iter().map(|r| quote_text(r)).collect();
    format!(
        "DO $sondasql$ DECLARE r text; BEGIN SELECT string_agg(quote_ident(rolname), ', ') INTO r \
         FROM pg_roles WHERE rolname IN ({}); IF r IS NOT NULL THEN EXECUTE {statement}; END IF; \
         END $sondasql$",
        names.join(", ")
    )
}

fn policy(r: &[Option<String>]) -> Option<(Vec<String>, String)> {
    let (table, name) = (r[0].as_deref()?, r[1].as_deref()?);
    let start = format!(
        "CREATE POLICY {} ON {} AS {} FOR {} TO ",
        quote_ident(name),
        quote_ident(table),
        r[2].as_deref()?,
        r[3].as_deref()?
    );
    let mut end = String::new();
    if let Some(using) = &r[5] {
        end.push_str(&format!(" USING ({using})"));
    }
    if let Some(check) = &r[6] {
        end.push_str(&format!(" WITH CHECK ({check})"));
    }
    let roles: Vec<&str> = r[4]
        .as_deref()
        .unwrap_or("public")
        .split('\u{1f}')
        .collect();
    let statement = if roles.contains(&"public") {
        format!("{start}PUBLIC{end}")
    } else {
        for_roles(
            &roles,
            &format!("{} || r || {}", quote_text(&start), quote_text(&end)),
        )
    };
    Some((vec![table.to_owned()], statement))
}

/// Policies and row level security, and triggers that are off. They come
/// after the rows and counters, which would feel them.
pub(crate) async fn protection(
    client: &crate::Server,
    schema: &str,
    address: &str,
) -> Result<Needing, Error> {
    let mut out: Needing = crate::texts(client, POLICIES_SQL, &[schema], address)
        .await?
        .iter()
        .filter_map(|r| policy(r))
        .collect();
    for r in crate::texts(client, ROW_SECURITY_SQL, &[schema], address).await? {
        let table = r[0].clone().unwrap_or_default();
        for (on, word) in [(&r[1], "ENABLE"), (&r[2], "FORCE")] {
            if on.as_deref() == Some("true") {
                out.push((
                    vec![table.clone()],
                    format!(
                        "ALTER TABLE {} {word} ROW LEVEL SECURITY",
                        quote_ident(&table)
                    ),
                ));
            }
        }
    }
    for r in crate::texts(client, TRIGGER_STATES_SQL, &[schema], address).await? {
        let (Some(table), Some(trigger), Some(shown)) = (&r[0], &r[1], &r[2]) else {
            continue;
        };
        let word = match r[3].as_deref() {
            Some("R") => "ENABLE REPLICA",
            Some("A") => "ENABLE ALWAYS",
            _ => "DISABLE",
        };
        out.push((
            vec![table.clone(), shown.clone()],
            format!(
                "ALTER TABLE {} {word} TRIGGER {}",
                quote_ident(table),
                quote_ident(trigger)
            ),
        ));
    }
    Ok(out)
}

/// The privileges on the objects of a schema: kind, the object a statement
/// needs, its name in SQL, the column, who has it (empty for everyone),
/// whether they may pass it on, and what. Without the last ones it says
/// that not even everyone has the usual privilege.
const PRIVILEGES_SQL: &str = "WITH acl AS (\
     SELECT 0 AS o, 'SCHEMA' AS k, '' AS need, '' AS target, NULL::text AS col, n.nspowner AS own, n.nspacl AS a \
     FROM pg_namespace n WHERE n.nspname = $1 \
     UNION ALL SELECT 1, 'TABLE', c.relname::text, quote_ident(c.relname), NULL, c.relowner, c.relacl \
     FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'f', 'v', 'm') \
     UNION ALL SELECT 2, 'TABLE', c.relname::text, quote_ident(c.relname), quote_ident(t.attname), c.relowner, t.attacl \
     FROM pg_attribute t JOIN pg_class c ON c.oid = t.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'f', 'v', 'm') AND t.attnum > 0 AND NOT t.attisdropped \
     UNION ALL SELECT 3, 'SEQUENCE', coalesce((SELECT t.relname FROM pg_depend d JOIN pg_class t ON t.oid = d.refobjid \
       WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.refclassid = 'pg_class'::regclass \
       AND d.refobjsubid > 0 AND d.deptype IN ('a', 'i') LIMIT 1), c.relname)::text, quote_ident(c.relname), NULL, c.relowner, c.relacl \
     FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind = 'S' \
     UNION ALL SELECT 4, CASE p.prokind WHEN 'p' THEN 'PROCEDURE' ELSE 'FUNCTION' END, \
       p.proname::text || '(' || oidvectortypes(p.proargtypes) || ')', \
       quote_ident(p.proname) || '(' || CASE p.prokind WHEN 'a' THEN oidvectortypes(p.proargtypes) \
         ELSE pg_get_function_identity_arguments(p.oid) END || ')', NULL, p.proowner, p.proacl \
     FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1 AND p.prokind IN ('f', 'p', 'a') \
     UNION ALL SELECT 5, 'TYPE', t.typname::text, quote_ident(t.typname), NULL, t.typowner, t.typacl \
     FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace WHERE n.nspname = $1 AND t.typtype IN ('e', 'd', 'r', 'c')) \
     SELECT x.k, x.need, x.target, x.col, x.role, x.pass, x.what FROM (\
     SELECT acl.*, coalesce(r.rolname::text, '') AS role, g.is_grantable::text AS pass, g.privilege_type AS what \
     FROM acl CROSS JOIN LATERAL aclexplode(acl.a) g LEFT JOIN pg_roles r ON r.oid = g.grantee \
     WHERE g.grantee <> acl.own AND (g.grantee = 0 OR r.oid IS NOT NULL) AND NOT (acl.o = 0 AND g.grantee = 0) \
     UNION ALL SELECT acl.*, '', NULL, NULL FROM acl WHERE acl.o IN (4, 5) AND acl.a IS NOT NULL \
     AND NOT EXISTS (SELECT 1 FROM aclexplode(acl.a) g WHERE g.grantee = 0)) x \
     ORDER BY x.o, x.target, x.col NULLS FIRST, x.role, x.pass, x.what";

/// `GRANT` and `REVOKE` for everyone but the owner. A role that does not
/// exist where the script runs is left out.
pub(crate) async fn privileges(
    client: &crate::Server,
    schema: &str,
    address: &str,
) -> Result<Needing, Error> {
    let rows = crate::texts(client, PRIVILEGES_SQL, &[schema], address).await?;
    Ok(grants(&rows))
}

/// PostgreSQL 17 brought this privilege; earlier versions refuse it.
const NEWEST: &str = "MAINTAIN";

fn grants(rows: &[Vec<Option<String>>]) -> Needing {
    // Privileges of one role on one object go together.
    let mut together: Vec<(Vec<Option<String>>, BTreeSet<String>)> = Vec::new();
    for r in rows {
        let new = r[6].as_deref() == Some(NEWEST);
        let mut key = r[..6].to_vec();
        key.push(new.then(String::new));
        let what = r[6].clone();
        // The newest one may stand between two others of the same role.
        let same = together.iter_mut().rev().take(2).find(|(k, _)| *k == key);
        match same {
            Some((_, all)) => all.extend(what),
            None => together.push((key, what.into_iter().collect())),
        }
    }
    let mut out = Needing::new();
    for (key, all) in together {
        let text = |k: usize| key[k].as_deref().unwrap_or_default();
        let (kind, need, target, role) = (text(0), text(1), text(2), text(4));
        if all.is_empty() {
            out.push((
                vec![need.to_owned()],
                format!("REVOKE ALL ON {kind} {target} FROM PUBLIC"),
            ));
            continue;
        }
        let what: Vec<String> = all
            .into_iter()
            .map(|p| match &key[3] {
                Some(column) => format!("{p} ({column})"),
                None => p,
            })
            .collect();
        let start = format!("GRANT {} ON {kind} ", what.join(", "));
        let pass = if text(5) == "true" {
            " WITH GRANT OPTION"
        } else {
            ""
        };
        let newest = key[6].is_some();
        let statement = if role.is_empty() && !newest {
            format!("{start}{target} TO PUBLIC{pass}")
        } else {
            // A schema gets the name it has there.
            let target = if kind == "SCHEMA" {
                "quote_ident(current_schema())".to_owned()
            } else {
                quote_text(target)
            };
            let start = quote_text(&start);
            if role.is_empty() {
                format!(
                    "DO $sondasql$ BEGIN IF current_setting('server_version_num')::int >= 170000 \
                     THEN EXECUTE {start} || {target} || ' TO PUBLIC'; END IF; END $sondasql$"
                )
            } else {
                let execute = format!("{start} || {target} || ' TO ' || r || {}", quote_text(pass));
                let block = for_roles(&[role], &execute);
                if newest {
                    block.replacen(
                        "IF r IS NOT NULL",
                        "IF r IS NOT NULL AND current_setting('server_version_num')::int >= 170000",
                        1,
                    )
                } else {
                    block
                }
            }
        };
        let needs = if kind == "SCHEMA" {
            Vec::new()
        } else {
            vec![need.to_owned()]
        };
        out.push((needs, statement));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sequence(name: &str) -> Owned {
        Owned {
            table: "orders".into(),
            column: "id".into(),
            name: name.into(),
            data_type: "integer".into(),
            start: 1,
            increment: 1,
            min: 1,
            max: i64::from(i32::MAX),
            cache: 1,
            whole: true,
            ..Owned::default()
        }
    }

    fn column(extra: &str) -> ColumnInfo {
        ColumnInfo {
            name: "id".into(),
            data_type: "integer".into(),
            nullable: false,
            default: Some("nextval('numbers'::regclass)".into()),
            extra: extra.into(),
            collation: None,
            comment: String::new(),
        }
    }

    #[test]
    fn sequences_keep_their_names_and_options() {
        let mut columns = [column("serial")];
        let (before, after) = place_sequences(&[sequence("orders_id_seq")], &mut columns);
        assert!(before.is_empty() && after.is_empty());
        assert_eq!(columns[0].extra, "serial");

        let (before, after) = place_sequences(&[sequence("numbers")], &mut columns);
        assert_eq!(before, ["CREATE SEQUENCE \"numbers\" AS integer"]);
        assert_eq!(
            after,
            ["ALTER SEQUENCE \"numbers\" OWNED BY \"orders\".\"id\""]
        );
        assert_eq!(columns[0].extra, "");

        let mut columns = [column("GENERATED ALWAYS AS IDENTITY")];
        let odd = Owned {
            identity: true,
            start: 100,
            increment: 10,
            cycle: true,
            ..sequence("numbers")
        };
        let (before, after) = place_sequences(&[odd], &mut columns);
        assert!(before.is_empty() && after.is_empty());
        assert_eq!(
            columns[0].extra,
            "GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"numbers\" START WITH 100 INCREMENT BY 10 CYCLE)"
        );
        let down = Owned {
            start: -1,
            increment: -1,
            min: i64::from(i32::MIN),
            max: -1,
            ..sequence("orders_id_seq")
        };
        assert_eq!(down.options(), ["INCREMENT BY -1"]);
    }

    #[test]
    fn counters_go_on_where_they_were() {
        let mut s = sequence("orders_id_seq");
        assert_eq!(
            s.counter().unwrap(),
            "SELECT setval(pg_get_serial_sequence('\"orders\"', 'id'), least(max(\"id\"), 2147483647), true) \
             FROM \"orders\" HAVING max(\"id\") >= 1"
        );
        s.last = Some(41);
        assert_eq!(
            s.counter().unwrap(),
            "SELECT setval(pg_get_serial_sequence('\"orders\"', 'id'), \
             least(greatest(max(\"id\"), 41), 2147483647), true) FROM \"orders\""
        );
        s.whole = false;
        assert_eq!(
            s.counter().unwrap(),
            "SELECT setval(pg_get_serial_sequence('\"orders\"', 'id'), 41, true)"
        );
    }

    fn row(cells: [&str; 7]) -> Vec<Option<String>> {
        cells
            .iter()
            .map(|c| (*c != "-").then(|| (*c).to_owned()))
            .collect()
    }

    #[test]
    fn privileges_of_one_role_go_together() {
        let out = grants(&[
            row(["SCHEMA", "", "", "-", "ann", "false", "USAGE"]),
            row(["TABLE", "t", "\"t\"", "-", "", "false", "SELECT"]),
            row(["TABLE", "t", "\"t\"", "-", "ann", "false", "INSERT"]),
            row(["TABLE", "t", "\"t\"", "-", "ann", "false", "MAINTAIN"]),
            row(["TABLE", "t", "\"t\"", "-", "ann", "false", "SELECT"]),
            row(["TABLE", "t", "\"t\"", "\"a\"", "o'n", "true", "UPDATE"]),
            row(["FUNCTION", "f()", "f()", "-", "", "-", "-"]),
        ]);
        let text: Vec<&str> = out.iter().map(|(_, s)| s.as_str()).collect();
        assert!(out[0].0.is_empty());
        assert!(text[0].contains("'GRANT USAGE ON SCHEMA ' || quote_ident(current_schema())"));
        assert_eq!(text[1], "GRANT SELECT ON TABLE \"t\" TO PUBLIC");
        assert_eq!(out[1].0, ["t"]);
        let all = text.join("\n");
        assert!(all.contains("'GRANT INSERT, SELECT ON TABLE '"), "{all}");
        assert!(
            all.contains(">= 170000 THEN EXECUTE 'GRANT MAINTAIN ON TABLE '"),
            "{all}"
        );
        assert!(all.contains("GRANT UPDATE (\"a\") ON TABLE"), "{all}");
        assert!(
            all.contains("' WITH GRANT OPTION'") && all.contains("('o''n')"),
            "{all}"
        );
        assert_eq!(
            *text.last().unwrap(),
            "REVOKE ALL ON FUNCTION f() FROM PUBLIC"
        );
    }

    #[test]
    fn policies_name_only_roles_that_exist() {
        let everyone = policy(&row([
            "t",
            "p",
            "PERMISSIVE",
            "ALL",
            "public",
            "a > 0",
            "-",
        ]));
        assert_eq!(
            everyone.unwrap().1,
            "CREATE POLICY \"p\" ON \"t\" AS PERMISSIVE FOR ALL TO PUBLIC USING (a > 0)"
        );
        let some = policy(&row([
            "t",
            "p",
            "RESTRICTIVE",
            "INSERT",
            "ann\u{1f}bob",
            "-",
            "b = 'x'",
        ]));
        let some = some.unwrap().1;
        assert!(some.contains("rolname IN ('ann', 'bob')"), "{some}");
        assert!(some.contains("' WITH CHECK (b = ''x'')'"), "{some}");
    }
}
