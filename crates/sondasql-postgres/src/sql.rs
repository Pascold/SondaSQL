//! How PostgreSQL writes names, values and the statements SondaSQL makes,
//! and the catalog queries the driver reads structures with.

use sondasql_core::csv_import::InsertMode;
use sondasql_core::design::TableDesign;
use sondasql_core::edit::Dialect;
use sondasql_core::maintenance::{Maintenance, MaintenanceKind};
use sondasql_core::objects::{ObjectDesign, ObjectStatements};
use sondasql_core::sql::SqlSyntax;
use sondasql_core::table_guess::ColumnKind;
use sondasql_core::{ColumnInfo, Error, ObjectKind, PageQuery, Value};

use crate::namespace;

/// `name` in double quotes, inner quotes doubled.
pub(crate) fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A routine as the tree names it, `name(argument types)`, with only the
/// name quoted: `"twice"(text)`. Any other name is quoted whole.
fn routine_label(name: &str) -> String {
    if let Some(inner) = name.strip_suffix(')') {
        let mut depth = 0;
        for (at, c) in inner.char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' if depth > 0 => depth -= 1,
                '(' if at > 0 => return format!("{}{}", quote_ident(&name[..at]), &name[at..]),
                _ => {}
            }
        }
    }
    quote_ident(name)
}

pub(crate) fn quote_text(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// A value from a cell. A backslash is written so that it means the same
/// whatever `standard_conforming_strings` is, or a value could end its
/// string early.
fn text_literal(text: &str) -> String {
    if text.contains('\\') {
        format!("E{}", quote_text(&text.replace('\\', "\\\\")))
    } else {
        quote_text(text)
    }
}

pub(crate) fn literal(value: &Value) -> String {
    match value {
        Value::Null => "NULL".into(),
        Value::Int(v) => v.to_string(),
        Value::UInt(v) => v.to_string(),
        Value::Float(v) if v.is_finite() => format!("{v:?}"),
        Value::Float(v) if v.is_nan() => "'NaN'::float8".into(),
        Value::Float(v) if *v > 0.0 => "'Infinity'::float8".into(),
        Value::Float(_) => "'-Infinity'::float8".into(),
        Value::Decimal(s) if is_number(s) => s.clone(),
        Value::Bytes(bytes) => {
            let mut text = String::with_capacity(12 + bytes.len() * 2);
            text.push_str("E'\\\\x");
            for byte in bytes {
                text.push_str(&format!("{byte:02x}"));
            }
            text.push_str("'::bytea");
            text
        }
        Value::Decimal(s)
        | Value::Text(s)
        | Value::Date(s)
        | Value::Time(s)
        | Value::DateTime(s) => text_literal(s),
    }
}

fn is_number(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
        && digits.matches('.').count() <= 1
}

/// The schema of a namespace, `public` for a database without one.
pub(crate) fn schema_of(namespace: &str) -> String {
    namespace::split(namespace)
        .1
        .unwrap_or_else(|| "public".to_owned())
}

/// `SELECT` of one page, with one row more than the page holds.
pub(crate) fn page_sql(query: &PageQuery) -> String {
    let mut sql = format!(
        "SELECT {} FROM {}{}",
        sondasql_core::column_list(query.dump.as_deref(), quote_ident),
        if query.dump.is_some() { "ONLY " } else { "" },
        PostgresDialect.qualify(&query.database, &query.table)
    );
    if let Some(filter) = query.filter.as_deref().map(str::trim) {
        if !filter.is_empty() {
            sql.push_str(&format!("\nWHERE (\n{filter}\n)"));
        }
    }
    sql.push_str(&query.order_by(quote_ident));
    sql.push_str(&format!(
        "\nLIMIT {} OFFSET {}",
        query.limit.saturating_add(1),
        query.offset
    ));
    sql
}

pub(crate) const COLUMNS_SQL: &str =
    "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), \
     CASE WHEN a.attnotnull THEN 'NO' ELSE 'YES' END, pg_get_expr(d.adbin, d.adrelid), \
     a.attidentity::text, a.attgenerated::text, \
     CASE WHEN a.attcollation <> t.typcollation THEN co.collname::text END, \
     col_description(c.oid, a.attnum), \
     pg_get_serial_sequence(quote_ident(n.nspname) || '.' || quote_ident(c.relname), a.attname) \
     FROM pg_attribute a \
     JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
     JOIN pg_type t ON t.oid = a.atttypid \
     LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
     LEFT JOIN pg_collation co ON co.oid = a.attcollation \
     WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped \
     ORDER BY a.attnum";

/// A row of [`COLUMNS_SQL`].
pub(crate) fn column(r: Vec<Option<String>>) -> ColumnInfo {
    let generated = match r[5].as_deref() {
        Some("s") => Some("STORED"),
        Some("v") => Some("VIRTUAL"),
        _ => None,
    };
    let identity = match r[4].as_deref() {
        Some("a") => "GENERATED ALWAYS AS IDENTITY",
        Some("d") => "GENERATED BY DEFAULT AS IDENTITY",
        _ => "",
    };
    let mut extra = identity.to_owned();
    let mut default = r[3].clone();
    if let Some(kind) = generated {
        extra = format!(
            "GENERATED ALWAYS AS ({}) {kind}",
            default.take().unwrap_or_default()
        );
    } else if r[8].is_some()
        && default
            .as_deref()
            .is_some_and(|d| d.starts_with("nextval("))
    {
        extra = "serial".into();
    }
    ColumnInfo {
        name: r[0].clone().unwrap_or_default(),
        data_type: r[1].clone().unwrap_or_default(),
        nullable: r[2].as_deref() == Some("YES"),
        default,
        extra,
        collation: r[6].clone(),
        comment: r[7].clone().unwrap_or_default(),
    }
}

pub(crate) const INDEXES_SQL: &str = "SELECT i.relname::text, ix.indisprimary::text, \
     ix.indisunique::text, am.amname::text, \
     (SELECT string_agg(COALESCE((SELECT a.attname::text FROM pg_attribute a \
       WHERE a.attrelid = ix.indrelid AND a.attnum = ix.indkey[k - 1] AND a.attnum <> 0), \
       pg_get_indexdef(ix.indexrelid, k, true)) || \
       CASE WHEN (ix.indoption[k - 1] & 1) = 1 THEN ' DESC' ELSE '' END, E'\\x1f' ORDER BY k) \
      FROM generate_series(1, ix.indnkeyatts) k) \
     FROM pg_index ix JOIN pg_class i ON i.oid = ix.indexrelid \
     JOIN pg_class t ON t.oid = ix.indrelid JOIN pg_namespace n ON n.oid = t.relnamespace \
     JOIN pg_am am ON am.oid = i.relam \
     WHERE n.nspname = $1 AND t.relname = $2 ORDER BY ix.indisprimary DESC, i.relname";

/// A key on a partitioned table has one more constraint for each partition,
/// which are left out; those of a partition itself stay.
pub(crate) const FOREIGN_KEYS_SQL: &str = "SELECT con.conname::text, \
     (SELECT string_agg(a.attname::text, E'\\x1f' ORDER BY k.o) \
      FROM unnest(con.conkey) WITH ORDINALITY k(n, o) \
      JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.n), \
     fn.nspname::text, ft.relname::text, \
     (SELECT string_agg(a.attname::text, E'\\x1f' ORDER BY k.o) \
      FROM unnest(con.confkey) WITH ORDINALITY k(n, o) \
      JOIN pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = k.n), \
     con.confupdtype::text, con.confdeltype::text \
     FROM pg_constraint con JOIN pg_class t ON t.oid = con.conrelid \
     JOIN pg_namespace n ON n.oid = t.relnamespace \
     JOIN pg_class ft ON ft.oid = con.confrelid JOIN pg_namespace fn ON fn.oid = ft.relnamespace \
     WHERE con.contype = 'f' AND n.nspname = $1 AND t.relname = $2 \
       AND NOT EXISTS (SELECT 1 FROM pg_constraint whole \
         WHERE whole.oid = con.conparentid AND whole.conrelid = con.conrelid) \
     ORDER BY con.conname";

/// Foreign keys of other tables that point at a table: the other table
/// and its columns where [`FOREIGN_KEYS_SQL`] has the referenced ones.
pub(crate) const REFERENCES_SQL: &str = "SELECT con.conname::text, \
     (SELECT string_agg(a.attname::text, E'\\x1f' ORDER BY k.o) \
      FROM unnest(con.conkey) WITH ORDINALITY k(n, o) \
      JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.n), \
     n.nspname::text, t.relname::text, \
     (SELECT string_agg(a.attname::text, E'\\x1f' ORDER BY k.o) \
      FROM unnest(con.confkey) WITH ORDINALITY k(n, o) \
      JOIN pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = k.n), \
     con.confupdtype::text, con.confdeltype::text \
     FROM pg_constraint con JOIN pg_class t ON t.oid = con.conrelid \
     JOIN pg_namespace n ON n.oid = t.relnamespace \
     JOIN pg_class ft ON ft.oid = con.confrelid JOIN pg_namespace fn ON fn.oid = ft.relnamespace \
     WHERE con.contype = 'f' AND fn.nspname = $1 AND ft.relname = $2 \
     ORDER BY n.nspname, t.relname, con.conname";

/// The columns of every table of a schema, for the relation diagram; a table
/// without columns has one row. Partitions show as the table they are of.
pub(crate) const DIAGRAM_COLUMNS_SQL: &str = "SELECT c.relname::text, a.attname::text, \
     format_type(a.atttypid, a.atttypmod), (NOT a.attnotnull)::text \
     FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
     LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
     WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'f') AND NOT c.relispartition \
     ORDER BY c.relname, a.attnum";

/// The unique indexes of a schema that are on columns and all rows.
pub(crate) const DIAGRAM_UNIQUE_SQL: &str = "SELECT t.relname::text, i.relname::text, \
     ix.indisprimary::text, \
     (SELECT string_agg(a.attname::text, E'\\x1f' ORDER BY k) \
      FROM generate_series(1, ix.indnkeyatts) k \
      JOIN pg_attribute a ON a.attrelid = ix.indrelid AND a.attnum = ix.indkey[k - 1]) \
     FROM pg_index ix JOIN pg_class i ON i.oid = ix.indexrelid \
     JOIN pg_class t ON t.oid = ix.indrelid JOIN pg_namespace n ON n.oid = t.relnamespace \
     WHERE n.nspname = $1 AND ix.indisunique AND ix.indpred IS NULL AND ix.indexprs IS NULL \
     ORDER BY t.relname, i.relname";

/// The foreign keys of a schema. Those PostgreSQL adds for each partition
/// are left out.
pub(crate) const DIAGRAM_KEYS_SQL: &str = "SELECT con.conname::text, \
     (SELECT string_agg(a.attname::text, E'\\x1f' ORDER BY k.o) \
      FROM unnest(con.conkey) WITH ORDINALITY k(n, o) \
      JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.n), \
     fn.nspname::text, ft.relname::text, \
     (SELECT string_agg(a.attname::text, E'\\x1f' ORDER BY k.o) \
      FROM unnest(con.confkey) WITH ORDINALITY k(n, o) \
      JOIN pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = k.n), \
     con.confupdtype::text, con.confdeltype::text, t.relname::text \
     FROM pg_constraint con JOIN pg_class t ON t.oid = con.conrelid \
     JOIN pg_namespace n ON n.oid = t.relnamespace \
     JOIN pg_class ft ON ft.oid = con.confrelid JOIN pg_namespace fn ON fn.oid = ft.relnamespace \
     WHERE con.contype = 'f' AND con.conparentid = 0 AND n.nspname = $1 \
     ORDER BY t.relname, con.conname";

/// The rule of a foreign key action letter.
pub(crate) fn action(code: Option<&str>) -> String {
    match code {
        Some("r") => "RESTRICT",
        Some("c") => "CASCADE",
        Some("n") => "SET NULL",
        Some("d") => "SET DEFAULT",
        _ => "NO ACTION",
    }
    .to_owned()
}

pub(crate) const VIEW_SQL: &str = "SELECT 'CREATE ' || \
     CASE c.relkind WHEN 'm' THEN 'MATERIALIZED VIEW ' ELSE 'OR REPLACE VIEW ' END || \
     quote_ident(n.nspname) || '.' || quote_ident(c.relname) || \
     coalesce(' WITH (' || (SELECT string_agg(quote_ident(o.option_name) || '=' || quote_literal(o.option_value), ', ') FROM pg_options_to_table(c.reloptions) o) || ')', '') || ' AS' || E'\\n' || \
     regexp_replace(pg_get_viewdef(c.oid, true), ';\\s*$', '') \
     FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('v', 'm')";

/// The name of a routine in the tree: its name and the types of its
/// arguments, as `add(integer, integer)`, so each overload is one object.
const SIGNATURE: &str = "p.proname || '(' || oidvectortypes(p.proargtypes) || ')'";

/// `CREATE` of the routine `$2`: a signature (see [`SIGNATURE`]) names one
/// overload; a bare name, the first one.
/// An aggregate has none to ask for: NULL comes, and its number.
pub(crate) const ROUTINE_SQL: &str =
    "SELECT CASE p.prokind WHEN 'a' THEN NULL ELSE pg_get_functiondef(p.oid) END, \
     p.oid::text FROM pg_proc p \
     JOIN pg_namespace n ON n.oid = p.pronamespace \
     WHERE n.nspname = $1 AND ((p.proname || '(' || oidvectortypes(p.proargtypes) || ')') = $2 \
       OR p.proname = $2::text) \
     ORDER BY p.proname = $2::text, p.oid LIMIT 1";

/// `CREATE AGGREGATE` of the function with the number `$1`, which PostgreSQL
/// does not write itself. Names outside of `pg_catalog` get their schema,
/// but in a dump (`bare`) not those of the schema of the aggregate.
pub(crate) fn aggregate_sql(bare: bool) -> String {
    let own = if bare {
        "WHEN s.oid = p.pronamespace THEN '' "
    } else {
        ""
    };
    let schema = format!(
        "CASE WHEN s.nspname = 'pg_catalog' THEN '' {own}ELSE quote_ident(s.nspname) || '.' END"
    );
    let named = |oid: &str| {
        format!(
            "(SELECT {schema} || quote_ident(f.proname) FROM pg_proc f \
             JOIN pg_namespace s ON s.oid = f.pronamespace WHERE f.oid = {oid})"
        )
    };
    let typed = |oid: &str| {
        format!(
            "(SELECT CASE WHEN s.nspname = 'pg_catalog' THEN format_type(t.oid, NULL) \
             ELSE {schema} || quote_ident(b.typname) || CASE WHEN b.oid <> t.oid THEN '[]' ELSE '' END END \
             FROM pg_type t JOIN pg_type b ON b.oid = \
               CASE WHEN t.typcategory = 'A' AND t.typelem <> 0 THEN t.typelem ELSE t.oid END \
             JOIN pg_namespace s ON s.oid = b.typnamespace WHERE t.oid = {oid})"
        )
    };
    let arguments = |which: &str| {
        format!(
            "(SELECT string_agg(CASE WHEN p.provariadic <> 0 AND x.n = p.pronargs THEN 'VARIADIC ' ELSE '' END \
             || coalesce(quote_ident(nullif(p.proargnames[x.n], '')) || ' ', '') || {}, ', ' ORDER BY x.n) \
             FROM unnest(p.proargtypes) WITH ORDINALITY x(t, n) WHERE {which})",
            typed("x.t")
        )
    };
    let function = |word: &str, column: &str| {
        format!(
            "CASE WHEN a.{column} <> 0 THEN '{word} = ' || {} END",
            named(&format!("a.{column}"))
        )
    };
    // The moving variants repeat the words with an `M`.
    let last = |m: &str, name: &str| {
        let usual = "CASE a.aggkind WHEN 'n' THEN 'r' ELSE 'w' END";
        format!(
            "{}, CASE WHEN a.{name}extra THEN '{m}FINALFUNC_EXTRA' END, \
             CASE WHEN a.{name}fn <> 0 AND a.{name}modify::text <> {usual} THEN '{m}FINALFUNC_MODIFY = ' \
             || CASE a.{name}modify WHEN 'r' THEN 'READ_ONLY' WHEN 's' THEN 'SHAREABLE' ELSE 'READ_WRITE' END END",
            function(&format!("{m}FINALFUNC"), &format!("{name}fn"))
        )
    };
    let parts = [
        format!("'SFUNC = ' || {}", named("a.aggtransfn")),
        format!("'STYPE = ' || {}", typed("a.aggtranstype")),
        "'SSPACE = ' || nullif(a.aggtransspace, 0)".into(),
        last("", "aggfinal"),
        function("COMBINEFUNC", "aggcombinefn"),
        function("SERIALFUNC", "aggserialfn"),
        function("DESERIALFUNC", "aggdeserialfn"),
        "'INITCOND = ' || quote_literal(a.agginitval)".into(),
        function("MSFUNC", "aggmtransfn"),
        function("MINVFUNC", "aggminvtransfn"),
        format!("'MSTYPE = ' || {}", typed("nullif(a.aggmtranstype, 0)")),
        "'MSSPACE = ' || nullif(a.aggmtransspace, 0)".into(),
        last("M", "aggmfinal"),
        "'MINITCOND = ' || quote_literal(a.aggminitval)".into(),
        format!(
            "(SELECT 'SORTOP = OPERATOR(' || CASE s.nspname WHEN 'pg_catalog' THEN 'pg_catalog.' ELSE {schema} END \
             || o.oprname || ')' FROM pg_operator o JOIN pg_namespace s ON s.oid = o.oprnamespace \
             WHERE o.oid = a.aggsortop)"
        ),
        "CASE p.proparallel WHEN 's' THEN 'PARALLEL = SAFE' WHEN 'r' THEN 'PARALLEL = RESTRICTED' END".into(),
        "CASE a.aggkind WHEN 'h' THEN 'HYPOTHETICAL' END".into(),
    ];
    // An ordered-set aggregate has direct arguments and sorted ones; a last
    // VARIADIC one stands for both.
    let sorted = "x.n > least(a.aggnumdirectargs, p.pronargs - 1)";
    format!(
        "SELECT 'CREATE ' || CASE WHEN current_setting('server_version_num')::int >= 120000 \
         THEN 'OR REPLACE ' ELSE '' END || 'AGGREGATE ' || {} || '(' || \
         CASE WHEN a.aggkind = 'n' THEN coalesce({}, '*') \
         ELSE concat_ws(' ', {}, 'ORDER BY', {}) END \
         || E') (\n  ' || concat_ws(E',\n  ', {}) || E'\n)' \
         FROM pg_proc p JOIN pg_aggregate a ON a.aggfnoid = p.oid WHERE p.oid = $1::text::oid",
        named("p.oid"),
        arguments("true"),
        arguments("x.n <= a.aggnumdirectargs"),
        arguments(sorted),
        parts.join(", ")
    )
}

/// What a dump adds to a view: its comment, and the indexes of a
/// materialized one.
pub(crate) const VIEW_EXTRAS_SQL: &str = "SELECT x.s FROM (\
     SELECT 1 AS o, 'COMMENT ON ' || CASE c.relkind WHEN 'm' THEN 'MATERIALIZED ' ELSE '' END \
     || 'VIEW ' || quote_ident(c.relname) || ' IS ' || quote_literal(obj_description(c.oid, 'pg_class')) AS s \
     FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('v', 'm') \
     UNION ALL SELECT 2, pg_get_indexdef(ix.indexrelid, 0, true) FROM pg_index ix \
     JOIN pg_class c ON c.oid = ix.indrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind = 'm') x \
     WHERE x.s IS NOT NULL ORDER BY x.o, x.s";

/// Tables and the partitions (or heirs) they have in the same schema, with
/// the bounds of a partition.
pub(crate) const PARTS_SQL: &str = "SELECT p.relname::text, c.relname::text, \
     pg_get_expr(c.relpartbound, c.oid) FROM pg_inherits i \
     JOIN pg_class c ON c.oid = i.inhrelid JOIN pg_class p ON p.oid = i.inhparent \
     JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE n.nspname = $1 AND p.relnamespace = c.relnamespace AND c.relkind IN ('r', 'p', 'f') \
     ORDER BY p.relname, i.inhseqno, c.relname";

/// A trigger by the name [`OBJECTS_SQL`] gives it. Those of partitions come
/// with the trigger of the partitioned table.
pub(crate) const TRIGGER_SQL: &str = "SELECT pg_get_triggerdef(t.oid, true) FROM pg_trigger t \
     JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE n.nspname = $1 AND (t.tgname::text || ' ON ' || c.relname::text = $2 OR t.tgname = $2::text) \
       AND NOT t.tgisinternal AND t.tgparentid = 0 \
     ORDER BY t.tgname = $2::text, t.oid LIMIT 1";

/// The objects of a schema: name, kind and detail. Objects of extensions
/// stay out, and so do sequences a column owns (serial and identity
/// columns make them) and the functions a range type makes. Triggers of the
/// same name on several tables are named with their table, `name ON table`.
pub(crate) const OBJECTS_SQL: &str = "SELECT c.relname::text, \
     CASE WHEN c.relkind IN ('v', 'm') THEN 'view' ELSE 'table' END, \
     CASE c.relkind WHEN 'm' THEN 'materialized' ELSE '' END \
     FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'f', 'v', 'm') \
     UNION ALL \
     SELECT DISTINCT p.proname::text || '(' || oidvectortypes(p.proargtypes) || ')', \
     CASE p.prokind WHEN 'p' THEN 'procedure' ELSE 'function' END, \
     CASE p.prokind WHEN 'a' THEN 'aggregate' ELSE '' END \
     FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
     LEFT JOIN pg_depend d ON d.classid = 'pg_proc'::regclass AND d.objid = p.oid AND d.deptype IN ('e', 'i') \
     WHERE n.nspname = $1 AND p.prokind IN ('f', 'p', 'a') AND d.objid IS NULL \
     UNION ALL \
     SELECT t.tgname::text || CASE WHEN count(*) OVER (PARTITION BY t.tgname) > 1 \
       THEN ' ON ' || c.relname::text ELSE '' END, 'trigger', '' FROM pg_trigger t \
     JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE n.nspname = $1 AND NOT t.tgisinternal AND t.tgparentid = 0 \
     UNION ALL \
     SELECT c.relname::text, 'sequence', '' FROM pg_class c \
     JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE n.nspname = $1 AND c.relkind = 'S' AND NOT EXISTS (SELECT 1 FROM pg_depend d \
       WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype IN ('a', 'i', 'e')) \
     UNION ALL \
     SELECT t.typname::text, 'type', \
     CASE t.typtype WHEN 'e' THEN 'enum' WHEN 'd' THEN 'domain' WHEN 'r' THEN 'range' ELSE 'composite' END \
     FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
     WHERE n.nspname = $1 AND (t.typtype IN ('e', 'd', 'r') \
       OR (t.typtype = 'c' AND EXISTS (SELECT 1 FROM pg_class c WHERE c.oid = t.typrelid AND c.relkind = 'c'))) \
     AND NOT EXISTS (SELECT 1 FROM pg_depend d \
       WHERE d.classid = 'pg_type'::regclass AND d.objid = t.oid AND d.deptype = 'e') \
     UNION ALL \
     SELECT e.extname::text, 'extension', e.extversion::text FROM pg_extension e \
     JOIN pg_namespace n ON n.oid = e.extnamespace WHERE n.nspname = $1";

/// `CREATE SEQUENCE` of a sequence, and where it stands now.
pub(crate) const SEQUENCE_SQL: &str = "SELECT 'CREATE SEQUENCE ' || quote_ident(s.schemaname) || '.' \
     || quote_ident(s.sequencename) || ' AS ' || format_type(s.data_type, NULL) \
     || ' INCREMENT BY ' || s.increment_by || ' MINVALUE ' || s.min_value \
     || ' MAXVALUE ' || s.max_value || ' START WITH ' || s.start_value || ' CACHE ' || s.cache_size \
     || CASE WHEN s.cycle THEN ' CYCLE' ELSE ' NO CYCLE' END \
     || CASE WHEN s.last_value IS NULL THEN '' ELSE ';' || E'\\n' || 'SELECT setval(' \
       || quote_literal(quote_ident(s.schemaname) || '.' || quote_ident(s.sequencename)) \
       || ', ' || s.last_value || ', true)' END \
     FROM pg_sequences s WHERE s.schemaname = $1 AND s.sequencename = $2";

/// `CREATE TYPE` (or `CREATE DOMAIN`) of an enum, a domain, a composite
/// type or a range.
pub(crate) const TYPE_SQL: &str = "SELECT CASE t.typtype \
     WHEN 'e' THEN 'CREATE TYPE ' || q.name || ' AS ENUM (' || coalesce((SELECT string_agg(quote_literal(e.enumlabel), ', ' \
       ORDER BY e.enumsortorder) FROM pg_enum e WHERE e.enumtypid = t.oid), '') || ')' \
     WHEN 'd' THEN 'CREATE DOMAIN ' || q.name || ' AS ' || format_type(t.typbasetype, t.typtypmod) \
       || coalesce(' COLLATE ' || (SELECT quote_ident(co.collname) FROM pg_collation co \
         WHERE co.oid = t.typcollation AND t.typcollation <> (SELECT b.typcollation FROM pg_type b WHERE b.oid = t.typbasetype)), '') \
       || coalesce(' DEFAULT ' || t.typdefault, '') || CASE WHEN t.typnotnull THEN ' NOT NULL' ELSE '' END \
       || coalesce((SELECT string_agg(' CONSTRAINT ' || quote_ident(c.conname) || ' ' || pg_get_constraintdef(c.oid, true), '' \
         ORDER BY c.conname) FROM pg_constraint c WHERE c.contypid = t.oid AND c.contype = 'c'), '') \
     WHEN 'r' THEN 'CREATE TYPE ' || q.name || ' AS RANGE (SUBTYPE = ' \
       || (SELECT format_type(r.rngsubtype, NULL) || CASE WHEN r.rngsubdiff <> 0 \
         THEN ', SUBTYPE_DIFF = ' || r.rngsubdiff::regproc::text ELSE '' END FROM pg_range r WHERE r.rngtypid = t.oid) || ')' \
     ELSE 'CREATE TYPE ' || q.name || ' AS (' || E'\\n  ' || coalesce((SELECT string_agg(quote_ident(a.attname) || ' ' \
       || format_type(a.atttypid, a.atttypmod), ',' || E'\\n  ' ORDER BY a.attnum) FROM pg_attribute a \
       WHERE a.attrelid = t.typrelid AND a.attnum > 0 AND NOT a.attisdropped), '') || E'\\n' || ')' END \
     FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace, \
     LATERAL (SELECT quote_ident(n.nspname) || '.' || quote_ident(t.typname) AS name) q \
     WHERE n.nspname = $1 AND t.typname = $2";

/// `CREATE EXTENSION` of an extension in a schema.
pub(crate) const EXTENSION_SQL: &str =
    "SELECT 'CREATE EXTENSION IF NOT EXISTS ' || quote_ident(e.extname) \
     || ' WITH SCHEMA ' || quote_ident(n.nspname) FROM pg_extension e \
     JOIN pg_namespace n ON n.oid = e.extnamespace WHERE n.nspname = $1 AND e.extname = $2";

/// The extensions whose types, functions or operator classes the tables
/// of a schema use: in their columns (also as arrays), defaults, checks
/// and indexes.
pub(crate) const EXTENSIONS_USED_SQL: &str = "WITH used AS ( \
       SELECT d.refclassid, d.refobjid FROM pg_depend d \
       JOIN pg_class c ON d.classid = 'pg_class'::regclass AND d.objid = c.oid \
       JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 \
       UNION SELECT d.refclassid, d.refobjid FROM pg_depend d \
       JOIN pg_attrdef a ON d.classid = 'pg_attrdef'::regclass AND d.objid = a.oid \
       JOIN pg_class c ON c.oid = a.adrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 \
       UNION SELECT d.refclassid, d.refobjid FROM pg_depend d \
       JOIN pg_constraint k ON d.classid = 'pg_constraint'::regclass AND d.objid = k.oid \
       JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 \
     ), referred AS ( \
       SELECT refclassid, refobjid FROM used \
       UNION SELECT 'pg_type'::regclass::oid, t.typelem FROM used \
       JOIN pg_type t ON used.refclassid = 'pg_type'::regclass AND t.oid = used.refobjid WHERE t.typelem <> 0 \
     ) \
     SELECT DISTINCT e.extname::text FROM referred r \
     JOIN pg_depend x ON x.classid = r.refclassid AND x.objid = r.refobjid AND x.deptype = 'e' \
     JOIN pg_extension e ON e.oid = x.refobjid ORDER BY 1";

/// The dimensions of the hypertables of TimescaleDB in a schema: table,
/// column, kind, time interval, integer interval and partitions.
pub(crate) const HYPERTABLES_SQL: &str = "SELECT d.hypertable_name::text, d.column_name::text, \
     d.dimension_type::text, d.time_interval::text, d.integer_interval::text, d.num_partitions::text \
     FROM timescaledb_information.dimensions d WHERE d.hypertable_schema = $1 \
     ORDER BY d.hypertable_name, d.dimension_number";

/// The statements that make tables hypertables again, by table, from the
/// rows of [`HYPERTABLES_SQL`]. Their indexes come with the dump, so
/// TimescaleDB makes none.
pub(crate) fn hypertables(
    dimensions: &[Vec<Option<String>>],
) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut out: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for d in dimensions {
        let (Some(table), Some(column)) = (d[0].as_deref(), d[1].as_deref()) else {
            continue;
        };
        let target = quote_text(&quote_ident(table));
        let interval = match (d[3].as_deref(), d[4].as_deref()) {
            (Some(time), _) => Some(format!("INTERVAL {}", quote_text(time))),
            (None, Some(number)) => Some(number.to_owned()),
            _ => None,
        };
        let statements = out.entry(table.to_owned()).or_default();
        let statement = if statements.is_empty() {
            format!(
                "SELECT create_hypertable({target}, {}{}, create_default_indexes => FALSE, if_not_exists => TRUE)",
                quote_text(column),
                interval
                    .map(|i| format!(", chunk_time_interval => {i}"))
                    .unwrap_or_default()
            )
        } else if let Some(partitions) =
            d[5].as_deref().filter(|_| d[2].as_deref() == Some("Space"))
        {
            format!(
                "SELECT add_dimension({target}, {}, number_partitions => {partitions}, if_not_exists => TRUE)",
                quote_text(column)
            )
        } else {
            format!(
                "SELECT add_dimension({target}, {}{}, if_not_exists => TRUE)",
                quote_text(column),
                interval
                    .map(|i| format!(", chunk_time_interval => {i}"))
                    .unwrap_or_default()
            )
        };
        statements.push(statement);
    }
    out
}

/// A block that drops the function (or procedure) `name` of the schema
/// `schema_sql` (an SQL expression): the one overload a signature names
/// (see [`SIGNATURE`]), or every one of a bare name, whatever their
/// arguments, which PostgreSQL needs when there are several.
fn drop_routines(schema_sql: &str, name: &str, procedure: bool) -> String {
    // Aggregates go before the functions they are made of.
    let (kinds, word) = if procedure {
        ("'p'", "'PROCEDURE '")
    } else {
        (
            "'f', 'a'",
            "CASE r.k WHEN 'a' THEN 'ROUTINE ' ELSE 'FUNCTION ' END",
        )
    };
    let name = quote_text(name);
    format!(
        "DO $sondasql$ DECLARE r record; BEGIN \
         FOR r IN SELECT p.oid::regprocedure AS f, p.prokind AS k FROM pg_proc p \
         JOIN pg_namespace n ON n.oid = p.pronamespace \
         WHERE n.nspname = {schema_sql} AND (p.proname = {name} OR {SIGNATURE} = {name}) \
         AND p.prokind IN ({kinds}) ORDER BY p.prokind LOOP \
         EXECUTE 'DROP ' || {word} || r.f; END LOOP; END $sondasql$"
    )
}

/// The condition that finds the trigger `g` of the table `c` by its name in
/// the tree: `name`, or `name ON table` where several tables have one.
fn trigger_named(name: &str) -> String {
    let name = quote_text(name);
    format!(
        "(g.tgname = {name} OR g.tgname::text || ' ON ' || c.relname::text = {name}) \
         AND NOT g.tgisinternal AND g.tgparentid = 0"
    )
}

/// A block that drops the type `name` of the schema `schema_sql`, with
/// `DROP DOMAIN` for a domain.
fn drop_type(schema_sql: &str, name: &str, target: &str) -> String {
    let target = target.replace('\'', "''");
    format!(
        "DO $sondasql$ BEGIN IF EXISTS (SELECT 1 FROM pg_type t \
         JOIN pg_namespace n ON n.oid = t.typnamespace \
         WHERE n.nspname = {schema_sql} AND t.typname = {} AND t.typtype = 'd') \
         THEN EXECUTE 'DROP DOMAIN {target}'; \
         ELSE EXECUTE 'DROP TYPE {target}'; END IF; END $sondasql$",
        quote_text(name)
    )
}

/// A block that drops `name` of the first schema of the search path if it
/// is there, with the `words` before the name and those after it. A bare
/// name would also find one of the schema `public`.
fn drop_here(words: &str, name: &str, after: &str) -> String {
    format!(
        "DO $sondasql$ BEGIN EXECUTE format('DROP {words} IF EXISTS %I.%I{after}', \
         current_schema(), {}); END $sondasql$",
        quote_text(name)
    )
}

const CONSTRAINTS_SQL: &str ="SELECT con.conname::text, pg_get_constraintdef(con.oid, true), \
     con.contype::text, (con.conparentid <> 0)::text FROM pg_constraint con JOIN pg_class t ON t.oid = con.conrelid \
     JOIN pg_namespace n ON n.oid = t.relnamespace \
     WHERE n.nspname = $1 AND t.relname = $2 AND con.contype IN ('p', 'u', 'c', 'x', 'f') \
     AND NOT EXISTS (SELECT 1 FROM pg_constraint w WHERE w.oid = con.conparentid AND w.conrelid = con.conrelid) \
     ORDER BY CASE con.contype WHEN 'p' THEN 0 WHEN 'u' THEN 1 WHEN 'c' THEN 2 WHEN 'x' THEN 3 ELSE 4 END, \
     con.conname";

const TABLE_INDEXES_SQL: &str = "SELECT pg_get_indexdef(ix.indexrelid) FROM pg_index ix \
     JOIN pg_class i ON i.oid = ix.indexrelid \
     JOIN pg_class t ON t.oid = ix.indrelid JOIN pg_namespace n ON n.oid = t.relnamespace \
     WHERE n.nspname = $1 AND t.relname = $2 \
     AND NOT EXISTS (SELECT 1 FROM pg_constraint c WHERE c.conindid = ix.indexrelid) \
     ORDER BY i.relname";

/// The same with the names the search path finds left alone.
const TABLE_INDEXES_SHORT_SQL: &str =
    "SELECT pg_get_indexdef(ix.indexrelid, 0, true) FROM pg_index ix \
     JOIN pg_class i ON i.oid = ix.indexrelid \
     JOIN pg_class t ON t.oid = ix.indrelid JOIN pg_namespace n ON n.oid = t.relnamespace \
     WHERE n.nspname = $1 AND t.relname = $2 \
     AND NOT EXISTS (SELECT 1 FROM pg_constraint c WHERE c.conindid = ix.indexrelid) \
     ORDER BY i.relname";

const TABLE_COMMENT_SQL: &str = "SELECT obj_description(t.oid, 'pg_class') FROM pg_class t \
     JOIN pg_namespace n ON n.oid = t.relnamespace WHERE n.nspname = $1 AND t.relname = $2";

/// How a table is kept: what it is partitioned by, `t` if it is unlogged,
/// its storage options, `t` if it is a partition, and the statement that
/// makes it one.
const TABLE_STORAGE_SQL: &str = "SELECT CASE WHEN c.relkind = 'p' THEN pg_get_partkeydef(c.oid) END, \
     (c.relpersistence = 'u')::text, (SELECT string_agg(quote_ident(o.option_name) || '=' || quote_literal(o.option_value), ', ') FROM pg_options_to_table(c.reloptions) o), c.relispartition::text, \
     (SELECT 'ALTER TABLE ' || i.inhparent::regclass || ' ATTACH PARTITION ' || c.oid::regclass || ' ' \
       || pg_get_expr(c.relpartbound, c.oid) FROM pg_inherits i WHERE i.inhrelid = c.oid AND c.relispartition) \
     FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relname = $2";

/// The serial type of an integer type.
fn serial(data_type: &str) -> Option<&'static str> {
    match data_type {
        "integer" => Some("serial"),
        "bigint" => Some("bigserial"),
        "smallint" => Some("smallserial"),
        _ => None,
    }
}

/// One column as `CREATE TABLE` writes it.
pub(crate) fn column_definition(column: &ColumnInfo) -> String {
    let mut out = quote_ident(&column.name);
    let serial_type = (column.extra == "serial")
        .then(|| serial(&column.data_type))
        .flatten();
    out.push(' ');
    out.push_str(serial_type.unwrap_or(&column.data_type));
    if let Some(collation) = &column.collation {
        out.push_str(&format!(" COLLATE {}", quote_ident(collation)));
    }
    if column.extra.starts_with("GENERATED") {
        out.push(' ');
        out.push_str(&column.extra);
    } else if serial_type.is_none() {
        if let Some(default) = &column.default {
            out.push_str(&format!(" DEFAULT {default}"));
        }
    }
    if !column.nullable && serial_type.is_none() {
        out.push_str(" NOT NULL");
    }
    out
}

/// A table's `CREATE TABLE` statement, made from the catalog: PostgreSQL
/// has no statement that shows it. Foreign keys, indexes and comments
/// follow as statements of their own.
pub(crate) async fn create_table(
    client: &crate::Server,
    schema: &str,
    table: &str,
    address: &str,
    dump: bool,
) -> Result<String, Error> {
    let mut columns: Vec<ColumnInfo> = crate::texts(client, COLUMNS_SQL, &[schema, table], address)
        .await?
        .into_iter()
        .map(column)
        .collect();
    if columns.is_empty() {
        return Err(Error::Other(format!("no table {table} in {schema}")));
    }
    // A dump may go into another schema.
    let target = if dump {
        quote_ident(table)
    } else {
        format!("{}.{}", quote_ident(schema), quote_ident(table))
    };
    let storage = crate::texts(client, TABLE_STORAGE_SQL, &[schema, table], address)
        .await?
        .into_iter()
        .next()
        .unwrap_or_else(|| vec![None; 5]);
    if storage[3].as_deref() == Some("true") {
        // The numbers of a partition come from the partitioned table.
        for column in &mut columns {
            if column.extra.ends_with("AS IDENTITY") {
                column.extra.clear();
            }
        }
    }
    // A dump keeps the sequences of serial and identity columns as they are.
    let (mut statements, own) = if dump {
        crate::dump::own_sequences(client, schema, table, address, &mut columns).await?
    } else {
        Default::default()
    };
    let constraints = crate::texts(client, CONSTRAINTS_SQL, &[schema, table], address).await?;
    let mut parts: Vec<String> = columns.iter().map(column_definition).collect();
    let mut after = Vec::new();
    for c in &constraints {
        let name = quote_ident(c[0].as_deref().unwrap_or_default());
        let definition = c[1].clone().unwrap_or_default();
        if c[2].as_deref() == Some("f") {
            if dump && c[3].as_deref() == Some("true") {
                // It comes back with the one of the partitioned table.
                continue;
            }
            after.push(format!(
                "ALTER TABLE {target} ADD CONSTRAINT {name} {definition}"
            ));
        } else {
            parts.push(format!("CONSTRAINT {name} {definition}"));
        }
    }
    statements.push(format!(
        "CREATE TABLE {target} (\n  {}\n){}",
        parts.join(",\n  "),
        storage[0]
            .as_ref()
            .map(|key| format!(" PARTITION BY {key}"))
            .unwrap_or_default()
    ));
    statements.extend(own);
    if storage[1].as_deref() == Some("true") {
        statements.push(format!("ALTER TABLE {target} SET UNLOGGED"));
    }
    if let Some(options) = &storage[2] {
        statements.push(format!("ALTER TABLE {target} SET ({options})"));
    }
    statements.extend(after);
    let indexes = if dump {
        TABLE_INDEXES_SHORT_SQL
    } else {
        TABLE_INDEXES_SQL
    };
    statements.extend(
        crate::texts(client, indexes, &[schema, table], address)
            .await?
            .into_iter()
            .filter_map(|mut r| r.remove(0)),
    );
    let comment = crate::texts(client, TABLE_COMMENT_SQL, &[schema, table], address)
        .await?
        .into_iter()
        .next()
        .and_then(|mut r| r.remove(0));
    if let Some(comment) = comment {
        statements.push(format!(
            "COMMENT ON TABLE {target} IS {}",
            quote_text(&comment)
        ));
    }
    for column in columns.iter().filter(|c| !c.comment.is_empty()) {
        statements.push(format!(
            "COMMENT ON COLUMN {target}.{} IS {}",
            quote_ident(&column.name),
            quote_text(&column.comment)
        ));
    }
    if !dump {
        statements.extend(storage[4].clone());
    }
    Ok(statements.join(";\n"))
}

/// Names and values, and the statements of PostgreSQL.
#[derive(Debug, Default, Clone, Copy)]
pub struct PostgresDialect;

impl Dialect for PostgresDialect {
    /// The JSON plan: it becomes a tree in the query tab.
    fn explain(&self) -> &'static str {
        "EXPLAIN (FORMAT JSON)"
    }

    fn quote_identifier(&self, name: &str) -> String {
        quote_ident(name)
    }

    fn literal(&self, value: &Value) -> String {
        literal(value)
    }

    fn syntax(&self) -> SqlSyntax {
        SqlSyntax::Postgres
    }

    fn qualify(&self, database: &str, name: &str) -> String {
        match namespace::split(database).1 {
            Some(schema) => format!("{}.{}", quote_ident(&schema), quote_ident(name)),
            None => quote_ident(name),
        }
    }

    fn create_and_use(&self, _database: &str) -> Option<String> {
        None
    }

    fn insert_prefix(&self, mode: InsertMode) -> Option<&'static str> {
        match mode {
            InsertMode::Insert | InsertMode::Ignore => Some("INSERT INTO"),
            InsertMode::Replace => None,
        }
    }

    fn insert_suffix(&self, mode: InsertMode) -> &'static str {
        match mode {
            InsertMode::Ignore => " ON CONFLICT DO NOTHING",
            _ => "",
        }
    }

    fn insert_overriding(&self) -> &'static str {
        " OVERRIDING SYSTEM VALUE"
    }

    fn lock_probe(&self, key: u64) -> Option<(String, String)> {
        Some((
            format!("SELECT pg_advisory_lock({key})"),
            format!("SELECT (NOT pg_try_advisory_lock_shared({key}))::int"),
        ))
    }

    fn dump_prologue(&self) -> String {
        "SET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\n\
         SET check_function_bodies = off;\n"
            .into()
    }

    /// Values as every server reads them.
    fn dump_session(&self) -> &'static [&'static str] {
        &[
            "SET DateStyle TO ISO",
            "SET IntervalStyle TO postgres",
            "SET extra_float_digits TO 1",
        ]
    }

    fn tables_use_functions(&self) -> bool {
        true
    }

    fn defer_in_dump(&self, create: &str) -> (String, Vec<String>) {
        crate::design::defer_in_dump(create)
    }

    fn routine_label(&self, name: &str) -> String {
        routine_label(name)
    }

    fn routine_in_script(&self, create: &str) -> String {
        format!("{};\n", create.trim_end().trim_end_matches(';'))
    }

    fn empty_table(&self, database: &str, table: &str) -> String {
        format!("TRUNCATE TABLE {}", self.qualify(database, table))
    }

    fn drop_object(&self, kind: ObjectKind, database: &str, name: &str) -> String {
        let schema = schema_of(database);
        match kind {
            ObjectKind::Table => format!("DROP TABLE {}", self.qualify(database, name)),
            ObjectKind::Procedure => drop_routines(&quote_text(&schema), name, true),
            ObjectKind::Function => drop_routines(&quote_text(&schema), name, false),
            ObjectKind::Sequence => format!("DROP SEQUENCE {}", self.qualify(database, name)),
            ObjectKind::Type => drop_type(
                &quote_text(&schema),
                name,
                &self.qualify(database, name)),
            ObjectKind::Extension => format!("DROP EXTENSION {}", quote_ident(name)),
            // A trigger is dropped on its table, never on one of several.
            ObjectKind::Trigger => format!(
                "DO $sondasql$ DECLARE d text[]; BEGIN \
                 SELECT array_agg(format('DROP TRIGGER %I ON %I.%I', g.tgname, n.nspname, c.relname)) INTO d \
                 FROM pg_trigger g JOIN pg_class c ON c.oid = g.tgrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = {} AND {}; \
                 IF cardinality(d) > 1 THEN RAISE EXCEPTION 'several tables have a trigger of this name'; END IF; \
                 IF d IS NOT NULL THEN EXECUTE d[1]; END IF; END $sondasql$",
                quote_text(&schema),
                trigger_named(name)
            ),
            // A view may be a materialized one.
            ObjectKind::View | ObjectKind::Event => format!(
                "DO $sondasql$ BEGIN IF EXISTS (SELECT 1 FROM pg_matviews \
                 WHERE schemaname = {} AND matviewname = {}) \
                 THEN EXECUTE 'DROP MATERIALIZED VIEW {}'; \
                 ELSE EXECUTE 'DROP VIEW {}'; END IF; END $sondasql$",
                quote_text(&schema),
                quote_text(name),
                self.qualify(database, name).replace('\'', "''"),
                self.qualify(database, name).replace('\'', "''")
            ),
        }
    }

    fn drop_if_exists(&self, kind: ObjectKind, name: &str) -> String {
        match kind {
            // Tables and views that others depend on go with them; the dump
            // makes them again.
            ObjectKind::Table => drop_here("TABLE", name, " CASCADE"),
            ObjectKind::View => {
                let name = quote_text(name);
                format!(
                    "DO $sondasql$ BEGIN EXECUTE format(CASE WHEN EXISTS (SELECT 1 FROM pg_matviews \
                     WHERE schemaname = current_schema() AND matviewname = {name}) \
                     THEN 'DROP MATERIALIZED VIEW %I.%I CASCADE' ELSE 'DROP VIEW IF EXISTS %I.%I CASCADE' END, \
                     current_schema(), {name}); END $sondasql$"
                )
            }
            ObjectKind::Trigger => format!(
                "DO $sondasql$ DECLARE r record; BEGIN \
                 FOR r IN SELECT g.tgname AS g, c.oid::regclass AS t FROM pg_trigger g \
                 JOIN pg_class c ON c.oid = g.tgrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = current_schema() \
                 AND {} LOOP \
                 EXECUTE format('DROP TRIGGER %I ON %s', r.g, r.t); END LOOP; END $sondasql$",
                trigger_named(name)
            ),
            ObjectKind::Procedure => drop_routines("current_schema()", name, true),
            ObjectKind::Function | ObjectKind::Event => {
                drop_routines("current_schema()", name, false)
            }
            ObjectKind::Sequence => drop_here("SEQUENCE", name, ""),
            ObjectKind::Type => {
                let name = quote_text(name);
                format!(
                    "DO $sondasql$ BEGIN EXECUTE format(CASE WHEN EXISTS (SELECT 1 FROM pg_type t \
                     JOIN pg_namespace n ON n.oid = t.typnamespace \
                     WHERE n.nspname = current_schema() AND t.typname = {name} AND t.typtype = 'd') \
                     THEN 'DROP DOMAIN %I.%I' ELSE 'DROP TYPE IF EXISTS %I.%I' END, \
                     current_schema(), {name}); END $sondasql$"
                )
            }
            ObjectKind::Extension => format!("DROP EXTENSION IF EXISTS {}", quote_ident(name)),
        }
    }

    fn rename_table(&self, database: &str, table: &str, name: &str) -> String {
        format!(
            "ALTER TABLE {} RENAME TO {}",
            self.qualify(database, table),
            quote_ident(name)
        )
    }

    fn copy_table(
        &self,
        database: &str,
        table: &str,
        name: &str,
        data: bool,
        columns: &[String],
    ) -> Vec<String> {
        let target = self.qualify(database, name);
        let source = self.qualify(database, table);
        let mut out = vec![format!(
            "CREATE TABLE {target} (LIKE {source} INCLUDING ALL)"
        )];
        if data {
            let list = if columns.is_empty() {
                "*".to_owned()
            } else {
                columns
                    .iter()
                    .map(|c| quote_ident(c))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let into = if columns.is_empty() {
                String::new()
            } else {
                format!(" ({list})")
            };
            out.push(format!(
                "INSERT INTO {target}{into} OVERRIDING SYSTEM VALUE SELECT {list} FROM {source}"
            ));
        }
        out
    }

    fn maintenance_kinds(&self) -> &'static [MaintenanceKind] {
        &[
            MaintenanceKind::Analyze,
            MaintenanceKind::Optimize,
            MaintenanceKind::Repair,
        ]
    }

    fn maintenance_options(&self, kind: MaintenanceKind) -> &'static [&'static str] {
        match kind {
            MaintenanceKind::Analyze => &["VERBOSE"],
            MaintenanceKind::Optimize => &["FULL"],
            _ => &[],
        }
    }

    fn maintenance(&self, database: &str, tables: &[String], task: &Maintenance) -> Vec<String> {
        let list = tables
            .iter()
            .map(|t| self.qualify(database, t))
            .collect::<Vec<_>>()
            .join(", ");
        let option = task.option.as_deref();
        match task.kind {
            MaintenanceKind::Analyze if option == Some("VERBOSE") => {
                vec![format!("ANALYZE VERBOSE {list}")]
            }
            MaintenanceKind::Analyze => vec![format!("ANALYZE {list}")],
            MaintenanceKind::Optimize if option == Some("FULL") => {
                vec![format!("VACUUM (FULL, ANALYZE) {list}")]
            }
            MaintenanceKind::Optimize => vec![format!("VACUUM (ANALYZE) {list}")],
            MaintenanceKind::Repair => tables
                .iter()
                .map(|t| format!("REINDEX TABLE {}", self.qualify(database, t)))
                .collect(),
            MaintenanceKind::Check => Vec::new(),
        }
    }

    fn search_columns(&self, database: &str) -> Option<String> {
        Some(format!(
            "SELECT c.table_name::text, c.column_name::text, c.data_type::text \
             FROM information_schema.columns c JOIN information_schema.tables t \
             ON t.table_schema = c.table_schema AND t.table_name = c.table_name \
             WHERE c.table_schema = {} AND t.table_type = 'BASE TABLE' \
             ORDER BY c.table_name, c.ordinal_position",
            quote_text(&schema_of(database))
        ))
    }

    fn search_match(
        &self,
        column: &str,
        text: &str,
        matching: sondasql_core::search::SearchMatch,
    ) -> String {
        use sondasql_core::search::{like_pattern, SearchMatch};
        match matching {
            SearchMatch::Exact => format!("{column}::text = {}", quote_text(text)),
            SearchMatch::Regex => format!("{column}::text ~* {}", quote_text(text)),
            SearchMatch::Contains | SearchMatch::StartsWith => format!(
                "{column}::text ILIKE {} ESCAPE '!'",
                quote_text(&like_pattern(text, matching))
            ),
        }
    }

    fn new_object(&self, kind: ObjectKind, table: &str) -> ObjectDesign {
        crate::objects::new_object(kind, table)
    }

    fn parse_object(&self, kind: ObjectKind, create: &str) -> Option<ObjectDesign> {
        crate::objects::parse(kind, create)
    }

    fn object_statements(
        &self,
        database: &str,
        original: Option<&ObjectDesign>,
        design: &ObjectDesign,
    ) -> ObjectStatements {
        crate::objects::statements(&schema_of(database), original, design)
    }

    fn users(&self) -> Option<&'static dyn sondasql_core::users::UserDialect> {
        Some(&crate::users::PgUsers)
    }

    fn process_list(&self) -> Option<&'static str> {
        Some(
            "SELECT pid AS \"Id\", usename::text AS \"User\", client_addr::text AS \"Host\", \
             datname::text AS \"db\", CASE state WHEN 'idle' THEN 'Sleep' ELSE state END AS \"Command\", \
             (EXTRACT(EPOCH FROM now() - coalesce(query_start, backend_start)))::int AS \"Time\", \
             wait_event AS \"State\", query AS \"Info\" \
             FROM pg_stat_activity WHERE backend_type = 'client backend' ORDER BY pid",
        )
    }

    fn kill(&self, id: u64, query_only: bool) -> Option<String> {
        Some(if query_only {
            format!("SELECT pg_cancel_backend({id})")
        } else {
            format!("SELECT pg_terminate_backend({id})")
        })
    }

    fn parse_table(&self, create: &str) -> Option<TableDesign> {
        crate::design::parse(create)
    }

    fn table_statements(
        &self,
        database: &str,
        original: Option<&TableDesign>,
        design: &TableDesign,
    ) -> Vec<String> {
        crate::design::statements(&schema_of(database), original, design)
    }

    fn types_for(&self, kinds: &[ColumnKind]) -> Vec<(String, String)> {
        let of = |kind: &ColumnKind| match *kind {
            ColumnKind::Integer { big: false } => ("integer", String::new()),
            ColumnKind::Integer { big: true } => ("bigint", String::new()),
            ColumnKind::Decimal { whole, places } => {
                ("numeric", format!("{},{places}", whole + places))
            }
            ColumnKind::Float => ("double precision", String::new()),
            ColumnKind::Date => ("date", String::new()),
            ColumnKind::DateTime { .. } => ("timestamp", String::new()),
            ColumnKind::Time { .. } => ("time", String::new()),
            ColumnKind::Text { .. } => ("text", String::new()),
        };
        let types = kinds.iter().map(of);
        types
            .map(|(name, length)| (name.to_owned(), length))
            .collect()
    }

    /// Times with a zone are written in that of the session.
    fn compare_session(&self) -> &'static [&'static str] {
        &[
            "SET DateStyle TO ISO",
            "SET IntervalStyle TO postgres",
            "SET extra_float_digits TO 1",
            "SET TimeZone TO 'UTC'",
        ]
    }

    /// A counter that is further already stays there.
    fn count_on(&self, database: &str, table: &str, columns: &[ColumnInfo]) -> Vec<String> {
        let target = self.qualify(database, table);
        let counted = |c: &&ColumnInfo| {
            let default = c.default.as_deref().unwrap_or_default();
            default.starts_with("nextval(") || c.extra.to_ascii_uppercase().contains("IDENTITY")
        };
        let statement = |c: &ColumnInfo| {
            let sequence = format!(
                "pg_get_serial_sequence({}, {})",
                literal(&Value::Text(target.clone())),
                literal(&Value::Text(c.name.clone()))
            );
            format!(
                "SELECT setval({sequence}, greatest(max({}), nextval({sequence}) - 1)) FROM {target}",
                quote_ident(&c.name)
            )
        };
        columns.iter().filter(counted).map(statement).collect()
    }

    fn data_types(&self) -> &'static [&'static str] {
        &[
            "integer",
            "bigint",
            "smallint",
            "serial",
            "bigserial",
            "numeric",
            "real",
            "double precision",
            "boolean",
            "text",
            "character varying",
            "character",
            "date",
            "time",
            "timestamp",
            "timestamp with time zone",
            "interval",
            "uuid",
            "json",
            "jsonb",
            "bytea",
            "inet",
            "cidr",
            "macaddr",
            "money",
            "xml",
            "integer[]",
            "text[]",
        ]
    }

    fn server_variables(&self) -> Option<(&'static str, &'static str)> {
        Some((
            "SELECT name::text, setting::text FROM pg_settings ORDER BY name",
            "SELECT 'version', version() \
             UNION ALL SELECT 'started', pg_postmaster_start_time()::text \
             UNION ALL SELECT 'database_size', pg_size_pretty(pg_database_size(current_database())) \
             UNION ALL SELECT x.key, x.value FROM pg_stat_database d, \
             LATERAL (VALUES ('numbackends', d.numbackends::text), ('xact_commit', d.xact_commit::text), \
             ('xact_rollback', d.xact_rollback::text), ('blks_read', d.blks_read::text), \
             ('blks_hit', d.blks_hit::text), ('tup_returned', d.tup_returned::text), \
             ('tup_fetched', d.tup_fetched::text), ('tup_inserted', d.tup_inserted::text), \
             ('tup_updated', d.tup_updated::text), ('tup_deleted', d.tup_deleted::text), \
             ('deadlocks', d.deadlocks::text), ('temp_files', d.temp_files::text)) x(key, value) \
             WHERE d.datname = current_database()",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hypertables_are_made_again() {
        let text = |s: &str| Some(s.to_owned());
        let made = hypertables(&[
            vec![
                text("readings"),
                text("at"),
                text("Time"),
                text("7 days"),
                None,
                None,
            ],
            vec![
                text("readings"),
                text("device"),
                text("Space"),
                None,
                None,
                text("4"),
            ],
            vec![
                text("ticks"),
                text("n"),
                text("Time"),
                None,
                text("1000"),
                None,
            ],
        ]);
        assert_eq!(
            made["readings"],
            [
                "SELECT create_hypertable('\"readings\"', 'at', chunk_time_interval => INTERVAL '7 days', \
                 create_default_indexes => FALSE, if_not_exists => TRUE)",
                "SELECT add_dimension('\"readings\"', 'device', number_partitions => 4, if_not_exists => TRUE)",
            ]
        );
        assert_eq!(
            made["ticks"],
            [
                "SELECT create_hypertable('\"ticks\"', 'n', chunk_time_interval => 1000, \
              create_default_indexes => FALSE, if_not_exists => TRUE)"
            ]
        );
    }

    #[test]
    fn routine_labels_quote_only_the_name() {
        assert_eq!(routine_label("twice(text)"), "\"twice\"(text)");
        assert_eq!(routine_label("note()"), "\"note\"()");
        assert_eq!(
            routine_label("add(numeric, character varying)"),
            "\"add\"(numeric, character varying)"
        );
        assert_eq!(routine_label("odd (x)(integer)"), "\"odd (x)\"(integer)");
        assert_eq!(routine_label("twice"), "\"twice\"");
        assert_eq!(routine_label("(x)"), "\"(x)\"");
    }

    #[test]
    fn routines_are_dropped_with_their_arguments() {
        let drop = PostgresDialect.drop_object(ObjectKind::Function, "shop.sales", "add");
        assert!(drop.starts_with("DO $sondasql$"), "{drop}");
        assert!(
            drop.contains("n.nspname = 'sales' AND (p.proname = 'add' OR "),
            "{drop}"
        );
        assert!(drop.contains("AND p.prokind IN ('f', 'a')"));
        assert!(drop.contains("ELSE 'FUNCTION ' END || r.f"));
        // One overload by its signature.
        let drop =
            PostgresDialect.drop_object(ObjectKind::Function, "shop.sales", "add(integer, text)");
        assert!(drop.contains("|| ')' = 'add(integer, text)')"), "{drop}");
        let drop = PostgresDialect.drop_if_exists(ObjectKind::Procedure, "touch");
        assert!(drop.contains("n.nspname = current_schema()"), "{drop}");
        assert!(drop.contains("p.prokind IN ('p')"));
        assert_eq!(
            PostgresDialect.drop_object(ObjectKind::Sequence, "shop.sales", "counter"),
            "DROP SEQUENCE \"sales\".\"counter\""
        );
        assert_eq!(
            PostgresDialect.drop_object(ObjectKind::Extension, "shop.sales", "citext"),
            "DROP EXTENSION \"citext\""
        );
    }

    #[test]
    fn names_and_values() {
        assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(literal(&Value::Text("it's \\".into())), r"E'it''s \\'");
        assert_eq!(literal(&Value::Text("it's".into())), "'it''s'");
        assert_eq!(literal(&Value::Bytes(vec![0, 255])), r"E'\\x00ff'::bytea");
        assert_eq!(literal(&Value::Float(f64::NAN)), "'NaN'::float8");
        assert_eq!(
            PostgresDialect.qualify("shop.sales", "t"),
            "\"sales\".\"t\""
        );
        assert_eq!(PostgresDialect.qualify("shop", "t"), "\"t\"");
    }
}
