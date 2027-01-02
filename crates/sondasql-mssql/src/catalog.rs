//! The queries the driver reads structures with, and what it makes of
//! their rows. They name the database before `sys`, so they work from any
//! other, and use only what SQL Server 2016 has unless the version is asked.

use std::collections::BTreeMap;

use sondasql_core::namespace;
use sondasql_core::{
    CodeSettings, DbObject, DumpExtras, Error, ObjectKind, PageQuery, DETAIL_AGGREGATE,
};

use crate::ddl::{CheckDef, ColumnDef, IndexDef, IndexKind, KeyDef, TableDef};
use crate::sql::{qualified, quote, text_literal};
use crate::{MsConnection, Texts};

/// Every database, also those that cannot be opened: they say why when they
/// are.
pub(crate) const DATABASES_SQL: &str = "SELECT name FROM sys.databases ORDER BY name";

/// `{db}`, `{schema}` and `{name}` of a query as a quoted name and texts.
fn with(sql: &str, database: &str, schema: &str, name: &str) -> String {
    let mut out = String::with_capacity(sql.len() + 200);
    let mut rest = sql;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find('}').map_or(rest.len(), |e| e + 1);
        match &rest[..end] {
            "{db}" => out.push_str(&quote(database)),
            "{schema}" => out.push_str(&text_literal(schema)),
            "{name}" => out.push_str(&text_literal(name)),
            other => out.push_str(other),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The schemas of a database, without those of the server and of its fixed
/// roles; `dbo` first.
pub(crate) fn schemas_sql(database: &str) -> String {
    with(
        "SELECT name FROM {db}.sys.schemas \
         WHERE schema_id < 16384 AND name NOT IN (N'sys', N'INFORMATION_SCHEMA', N'guest') \
         ORDER BY CASE name WHEN N'dbo' THEN 0 ELSE 1 END, name",
        database,
        "",
        "",
    )
}

pub(crate) fn objects_sql(database: &str, schema: &str) -> String {
    with(
        "SELECT o.name COLLATE DATABASE_DEFAULT, RTRIM(o.type) COLLATE DATABASE_DEFAULT \
         FROM {db}.sys.objects o JOIN {db}.sys.schemas s ON s.schema_id = o.schema_id \
         WHERE s.name = {schema} AND o.is_ms_shipped = 0 \
         AND o.type IN ('U', 'V', 'P', 'PC', 'FN', 'IF', 'TF', 'FS', 'FT', 'AF', 'TR', 'TA', 'SO') \
         UNION ALL SELECT t.name COLLATE DATABASE_DEFAULT, \
         CASE WHEN t.is_table_type = 1 THEN 'TABLE TYPE' ELSE 'TYPE' END \
         FROM {db}.sys.types t JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
         WHERE s.name = {schema} AND t.is_user_defined = 1 ORDER BY 1",
        database,
        schema,
        "",
    )
}

pub(crate) fn objects(rows: Vec<Texts>) -> Vec<DbObject> {
    rows.into_iter()
        .filter_map(|mut r| {
            let (kind, detail) = match r[1].as_deref()? {
                "U" => (ObjectKind::Table, ""),
                "V" => (ObjectKind::View, ""),
                "P" | "PC" => (ObjectKind::Procedure, ""),
                "AF" => (ObjectKind::Function, DETAIL_AGGREGATE),
                "FN" | "IF" | "TF" | "FS" | "FT" => (ObjectKind::Function, ""),
                "TR" | "TA" => (ObjectKind::Trigger, ""),
                "SO" => (ObjectKind::Sequence, ""),
                "TABLE TYPE" => (ObjectKind::Type, "composite"),
                "TYPE" => (ObjectKind::Type, "domain"),
                _ => return None,
            };
            Some(DbObject {
                name: r[0].take()?,
                kind,
                detail: detail.into(),
            })
        })
        .collect()
}

/// The columns of the tables and views of a schema, for completion.
pub(crate) fn names_sql(database: &str, schema: &str) -> String {
    with(
        "SELECT o.name, c.name FROM {db}.sys.objects o \
         JOIN {db}.sys.schemas s ON s.schema_id = o.schema_id \
         JOIN {db}.sys.columns c ON c.object_id = o.object_id \
         WHERE s.name = {schema} AND o.is_ms_shipped = 0 AND o.type IN ('U', 'V') \
         ORDER BY o.name, c.column_id",
        database,
        schema,
        "",
    )
}

/// `{graph}` is the column SQL Server 2017 brought. `{of}` names the
/// objects: tables and views, or the tables behind table types.
const COLUMNS_SQL: &str = "SELECT x.name, c.name, t.name, ts.name, t.is_user_defined, \
     c.max_length, c.precision, c.scale, c.is_nullable, \
     CONVERT(nvarchar(50), ic.seed_value), CONVERT(nvarchar(50), ic.increment_value), \
     cc.definition, cc.is_persisted, dc.definition, dc.name, dc.is_system_named, \
     CASE WHEN c.collation_name <> CONVERT(nvarchar(128), DATABASEPROPERTYEX({name}, 'Collation')) \
       THEN c.collation_name END, \
     c.generated_always_type, c.is_hidden, c.is_sparse, c.is_column_set, c.is_rowguidcol, \
     mc.masking_function, xs.name, xc.name, c.is_xml_document, \
     CONVERT(nvarchar(4000), ep.value), c.is_filestream \
     FROM {of} \
     JOIN {db}.sys.columns c ON c.object_id = x.object_id{graph} \
     JOIN {db}.sys.types t ON t.user_type_id = c.user_type_id \
     JOIN {db}.sys.schemas ts ON ts.schema_id = t.schema_id \
     LEFT JOIN {db}.sys.identity_columns ic ON ic.object_id = c.object_id AND ic.column_id = c.column_id \
     LEFT JOIN {db}.sys.computed_columns cc ON cc.object_id = c.object_id AND cc.column_id = c.column_id \
     LEFT JOIN {db}.sys.default_constraints dc ON dc.object_id = c.default_object_id \
     LEFT JOIN {db}.sys.masked_columns mc ON mc.object_id = c.object_id AND mc.column_id = c.column_id \
       AND mc.is_masked = 1 \
     LEFT JOIN {db}.sys.xml_schema_collections xc ON xc.xml_collection_id = c.xml_collection_id \
       AND c.xml_collection_id > 1 \
     LEFT JOIN {db}.sys.schemas xs ON xs.schema_id = xc.schema_id \
     LEFT JOIN {db}.sys.extended_properties ep ON ep.class = 1 AND ep.major_id = c.object_id \
       AND ep.minor_id = c.column_id AND ep.name = N'MS_Description' \
     ORDER BY x.name, c.column_id";

/// A type with its length as a statement writes it.
fn type_sql(r: &Texts) -> String {
    let text = |k: usize| r[k].as_deref().unwrap_or_default();
    let (name, schema) = (text(2), text(3));
    if text(4) == "1" && schema != "sys" {
        return qualified(schema, name);
    }
    let length: i64 = text(5).parse().unwrap_or_default();
    let sized = |width: i64| {
        if length < 0 {
            format!("{name}(max)")
        } else {
            format!("{name}({})", length / width)
        }
    };
    match name {
        "varchar" | "char" | "varbinary" | "binary" => sized(1),
        "nvarchar" | "nchar" => sized(2),
        "decimal" | "numeric" => format!("{name}({},{})", text(6), text(7)),
        "datetime2" | "datetimeoffset" | "time" => format!("{name}({})", text(7)),
        // Four bytes a number, or two, after eight of a header.
        "vector" => match text(7) {
            "1" => format!("vector({}, float16)", (length - 8) / 2),
            _ => format!("vector({})", (length - 8) / 4),
        },
        "xml" if !text(24).is_empty() => format!(
            "xml({}{})",
            if text(25) == "1" { "DOCUMENT " } else { "" },
            qualified(text(23), text(24))
        ),
        _ => name.to_owned(),
    }
}

fn column(r: &Texts) -> ColumnDef {
    let text = |k: usize| r[k].clone().unwrap_or_default();
    let yes = |k: usize| r[k].as_deref() == Some("1");
    let mut options = Vec::new();
    if yes(27) {
        options.push("FILESTREAM".to_owned());
    }
    if yes(19) {
        options.push("SPARSE".to_owned());
    }
    if yes(20) {
        options.push("COLUMN_SET FOR ALL_SPARSE_COLUMNS".to_owned());
    }
    if let Some(mask) = &r[22] {
        options.push(format!(
            "MASKED WITH (FUNCTION = '{}')",
            mask.replace('\'', "''")
        ));
    }
    if yes(21) {
        options.push("ROWGUIDCOL".to_owned());
    }
    let words = match r[17].as_deref() {
        Some("1") => "ROW START",
        Some("2") => "ROW END",
        Some("7") => "TRANSACTION_ID START",
        Some("8") => "TRANSACTION_ID END",
        Some("9") => "SEQUENCE_NUMBER START",
        Some("10") => "SEQUENCE_NUMBER END",
        _ => "",
    };
    let generated = if words.is_empty() {
        String::new()
    } else {
        format!(
            "GENERATED ALWAYS AS {words}{}",
            if yes(18) { " HIDDEN" } else { "" }
        )
    };
    ColumnDef {
        name: text(1),
        data_type: type_sql(r),
        nullable: yes(8),
        identity: r[9].clone().zip(r[10].clone()),
        computed: r[11].clone(),
        persisted: yes(12),
        default: r[13]
            .clone()
            .map(|value| (value, r[14].clone().filter(|_| !yes(15)))),
        collation: r[16].clone().filter(|_| !yes(4)),
        generated,
        options: options.join(" "),
        comment: text(26),
    }
}

const INDEXES_SQL: &str = "SELECT x.name, i.index_id, i.name, i.type, i.is_primary_key, i.is_unique, \
     i.is_unique_constraint, i.filter_definition, i.fill_factor, i.is_padded, i.ignore_dup_key, \
     i.is_disabled, i.allow_row_locks, i.allow_page_locks, kc.is_system_named, \
     c.name, ic.key_ordinal, ic.is_descending_key, ic.is_included_column, \
     (SELECT TOP (1) p.data_compression_desc FROM {db}.sys.partitions p \
       WHERE p.object_id = i.object_id AND p.index_id = i.index_id), \
     xi.xml_index_type, xi.secondary_type_desc, px.name, \
     st.tessellation_scheme, st.bounding_box_xmin, st.bounding_box_ymin, \
     st.bounding_box_xmax, st.bounding_box_ymax, x.type, hi.bucket_count \
     FROM {of} \
     JOIN {db}.sys.indexes i ON i.object_id = x.object_id AND i.type > 0 AND i.is_hypothetical = 0 \
     LEFT JOIN {db}.sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
       AND (ic.key_ordinal > 0 OR ic.is_included_column = 1 OR i.type NOT IN (1, 2)) \
     LEFT JOIN {db}.sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
     LEFT JOIN {db}.sys.key_constraints kc ON kc.parent_object_id = i.object_id \
       AND kc.unique_index_id = i.index_id \
     LEFT JOIN {db}.sys.xml_indexes xi ON xi.object_id = i.object_id AND xi.index_id = i.index_id \
     LEFT JOIN {db}.sys.indexes px ON px.object_id = xi.object_id AND px.index_id = xi.using_xml_index_id \
     LEFT JOIN {db}.sys.hash_indexes hi ON hi.object_id = i.object_id AND hi.index_id = i.index_id \
     LEFT JOIN {db}.sys.spatial_index_tessellations st ON st.object_id = i.object_id \
       AND st.index_id = i.index_id \
     ORDER BY x.name, CASE WHEN i.is_primary_key = 1 THEN 0 ELSE 1 END, i.index_id, \
       ic.is_included_column, ic.key_ordinal, ic.index_column_id";

/// The indexes in the rows of [`INDEXES_SQL`], each with its table, and
/// whether the server named it.
fn indexes(rows: &[Texts]) -> Vec<(String, IndexDef, bool)> {
    let mut out: Vec<(String, IndexDef, bool)> = Vec::new();
    let mut last = None;
    for r in rows {
        let text = |k: usize| r[k].clone().unwrap_or_default();
        let yes = |k: usize| r[k].as_deref() == Some("1");
        let id = (text(0), text(1));
        if last.as_ref() != Some(&id) {
            last = Some(id);
            let storage: u8 = text(3).parse().unwrap_or_default();
            let mut options = Vec::new();
            if yes(9) {
                options.push("PAD_INDEX = ON".to_owned());
            }
            if !matches!(text(8).as_str(), "" | "0" | "100") {
                options.push(format!("FILLFACTOR = {}", text(8)));
            }
            if yes(10) {
                options.push("IGNORE_DUP_KEY = ON".to_owned());
            }
            if matches!(storage, 1 | 2) {
                for (k, word) in [(12, "ALLOW_ROW_LOCKS"), (13, "ALLOW_PAGE_LOCKS")] {
                    if r[k].as_deref() == Some("0") {
                        options.push(format!("{word} = OFF"));
                    }
                }
            }
            if matches!(text(19).as_str(), "ROW" | "PAGE" | "COLUMNSTORE_ARCHIVE") {
                options.push(format!("DATA_COMPRESSION = {}", text(19)));
            }
            if let Some(buckets) = &r[29] {
                options.push(format!("BUCKET_COUNT = {buckets}"));
            }
            let special = match storage {
                3 if text(20) == "0" => "PRIMARY".to_owned(),
                3 => format!("USING XML INDEX {} FOR {}", quote(&text(22)), text(21)),
                4 if r[24].is_some() => format!(
                    "USING {} WITH (BOUNDING_BOX = ({}, {}, {}, {}))",
                    text(23),
                    text(24),
                    text(25),
                    text(26),
                    text(27)
                ),
                4 => format!("USING {}", text(23)),
                _ => String::new(),
            };
            let index = IndexDef {
                name: text(2),
                kind: if yes(4) {
                    IndexKind::Primary
                } else if yes(6) {
                    IndexKind::Constraint
                } else {
                    IndexKind::Index
                },
                unique: yes(5),
                storage,
                filter: text(7),
                options,
                special,
                disabled: yes(11),
                ..IndexDef::default()
            };
            out.push((text(0), index, yes(14)));
        }
        if let (Some((_, index, _)), Some(name)) = (out.last_mut(), &r[15]) {
            if yes(18) || index.storage == 5 || index.storage == 6 {
                index.included.push(name.clone());
            } else {
                index.keys.push((name.clone(), yes(17)));
            }
        }
    }
    out
}

/// `{end}` is `parent` for the keys a table has, `referenced` for those
/// that point at it.
const FOREIGN_KEYS_SQL: &str = "SELECT ps.name, pt.name, f.name, pc.name, rs.name, rt.name, rc.name, \
     REPLACE(f.update_referential_action_desc, '_', ' '), \
     REPLACE(f.delete_referential_action_desc, '_', ' '), \
     f.is_system_named, f.is_disabled, f.is_not_trusted, f.object_id \
     FROM {db}.sys.foreign_keys f \
     JOIN {db}.sys.objects pt ON pt.object_id = f.parent_object_id \
     JOIN {db}.sys.schemas ps ON ps.schema_id = pt.schema_id \
     JOIN {db}.sys.objects rt ON rt.object_id = f.referenced_object_id \
     JOIN {db}.sys.schemas rs ON rs.schema_id = rt.schema_id \
     JOIN {db}.sys.foreign_key_columns k ON k.constraint_object_id = f.object_id \
     JOIN {db}.sys.columns pc ON pc.object_id = k.parent_object_id AND pc.column_id = k.parent_column_id \
     JOIN {db}.sys.columns rc ON rc.object_id = k.referenced_object_id \
       AND rc.column_id = k.referenced_column_id \
     WHERE ";

const CHECKS_SQL: &str =
    "SELECT k.name, k.definition, k.is_system_named, k.is_disabled, k.is_not_trusted \
     FROM {db}.sys.check_constraints k JOIN {db}.sys.objects o ON o.object_id = k.parent_object_id \
     JOIN {db}.sys.schemas s ON s.schema_id = o.schema_id \
     WHERE s.name = {schema} AND o.name = {name} ORDER BY k.name";

const TABLE_SQL: &str = "SELECT CONVERT(nvarchar(4000), ep.value), \
     (SELECT c.name FROM {db}.sys.periods p JOIN {db}.sys.columns c ON c.object_id = p.object_id \
       AND c.column_id = p.start_column_id WHERE p.object_id = t.object_id), \
     (SELECT c.name FROM {db}.sys.periods p JOIN {db}.sys.columns c ON c.object_id = p.object_id \
       AND c.column_id = p.end_column_id WHERE p.object_id = t.object_id), \
     hs.name, h.name, t.is_memory_optimized, t.durability_desc, \
     (SELECT TOP (1) p.data_compression_desc FROM {db}.sys.partitions p \
       WHERE p.object_id = t.object_id AND p.index_id = 0){graph} \
     FROM {db}.sys.tables t JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
     LEFT JOIN {db}.sys.tables h ON h.object_id = t.history_table_id \
     LEFT JOIN {db}.sys.schemas hs ON hs.schema_id = h.schema_id \
     LEFT JOIN {db}.sys.extended_properties ep ON ep.class = 1 AND ep.major_id = t.object_id \
       AND ep.minor_id = 0 AND ep.name = N'MS_Description' \
     WHERE s.name = {schema} AND t.name = {name}";

const MODULE_SQL: &str = "SELECT m.definition, RTRIM(o.type), ps.name, po.name \
     FROM {db}.sys.objects o JOIN {db}.sys.schemas s ON s.schema_id = o.schema_id \
     LEFT JOIN {db}.sys.sql_modules m ON m.object_id = o.object_id \
     LEFT JOIN {db}.sys.objects po ON po.object_id = o.parent_object_id AND o.parent_object_id > 0 \
     LEFT JOIN {db}.sys.schemas ps ON ps.schema_id = po.schema_id \
     WHERE s.name = {schema} AND o.name = {name} AND o.type IN ({types})";

const SEQUENCE_SQL: &str = "SELECT t.name, ts.name, t.is_user_defined, q.precision, \
     CONVERT(nvarchar(50), q.start_value), CONVERT(nvarchar(50), q.increment), \
     CONVERT(nvarchar(50), q.minimum_value), CONVERT(nvarchar(50), q.maximum_value), \
     q.is_cycling, q.is_cached, q.cache_size, CONVERT(nvarchar(50), q.current_value), {last} \
     FROM {db}.sys.sequences q JOIN {db}.sys.schemas s ON s.schema_id = q.schema_id \
     JOIN {db}.sys.types t ON t.user_type_id = q.user_type_id \
     JOIN {db}.sys.schemas ts ON ts.schema_id = t.schema_id \
     WHERE s.name = {schema} AND q.name = {name}";

const TYPE_SQL: &str = "SELECT t.is_table_type, b.name, t.max_length, t.precision, t.scale, \
     t.is_nullable, a.name, y.assembly_class, tt.type_table_object_id, tt.is_memory_optimized \
     FROM {db}.sys.types t JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
     LEFT JOIN {db}.sys.types b ON b.user_type_id = t.system_type_id \
     LEFT JOIN {db}.sys.table_types tt ON tt.user_type_id = t.user_type_id \
     LEFT JOIN {db}.sys.assembly_types y ON y.user_type_id = t.user_type_id \
     LEFT JOIN {db}.sys.assemblies a ON a.assembly_id = y.assembly_id \
     WHERE s.name = {schema} AND t.name = {name} AND t.is_user_defined = 1";

/// How a page of a table without a primary key is kept in order.
const LOCATOR_SQL: &str = "SELECT RTRIM(o.type), \
     (SELECT SUM(p.rows) FROM {db}.sys.partitions p WHERE p.object_id = o.object_id AND p.index_id IN (0, 1)), \
     i.type, c.name, ic.is_descending_key FROM {db}.sys.objects o \
     JOIN {db}.sys.schemas s ON s.schema_id = o.schema_id \
     LEFT JOIN {db}.sys.indexes i ON i.object_id = o.object_id AND i.index_id IN (0, 1) \
     LEFT JOIN {db}.sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
       AND i.type = 1 AND ic.key_ordinal > 0 \
     LEFT JOIN {db}.sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
     WHERE s.name = {schema} AND o.name = {name} ORDER BY ic.key_ordinal";

/// Rows up to which a heap is sorted by where its rows are. The server
/// has to read all of them for it.
const SORTED_HEAP: u64 = 500_000;

/// The tables (and views) of a schema, or one of them, as `x`.
fn of(table: Option<&str>) -> String {
    format!(
        "(SELECT o.object_id, o.name, o.type FROM {{db}}.sys.objects o \
         JOIN {{db}}.sys.schemas s ON s.schema_id = o.schema_id WHERE s.name = {{schema}} AND {}) x",
        match table {
            Some(table) => format!(
                "o.name = {} AND o.type IN ('U', 'V', 'IF', 'TF')",
                escaped(&text_literal(table))
            ),
            None => "o.type = 'U' AND o.is_ms_shipped = 0".into(),
        }
    )
}

/// Keeps [`with`] from reading a brace of a name.
fn escaped(literal: &str) -> String {
    literal.replace('{', "' + NCHAR(123) + N'")
}

const ENCRYPTED: &str = "the definition is encrypted, or this user may not see it";

impl MsConnection {
    /// Why the database `name` cannot be read, if that is its own state.
    pub(crate) async fn closed_database(&mut self, name: &str, error: Error) -> Error {
        if self.tds.broken {
            return error;
        }
        let state = self
            .rows(&format!(
                "SELECT state_desc, HAS_DBACCESS(name) FROM sys.databases WHERE name = {}",
                text_literal(name)
            ))
            .await
            .unwrap_or_default();
        let text = |k: usize| state.first().and_then(|r| r[k].as_deref());
        match (text(0), text(1)) {
            (Some(state), _) if state != "ONLINE" => Error::Other(format!(
                "the database {name} cannot be opened: it is {state}"
            )),
            (Some(_), Some("0")) => {
                Error::Other(format!("this user has no access to the database {name}"))
            }
            _ => error,
        }
    }

    pub(crate) async fn all_columns(
        &mut self,
        database: &str,
        schema: &str,
        table: Option<&str>,
    ) -> Result<Vec<(String, ColumnDef)>, Error> {
        self.columns_of(database, schema, &of(table)).await
    }

    async fn columns_of(
        &mut self,
        database: &str,
        schema: &str,
        of: &str,
    ) -> Result<Vec<(String, ColumnDef)>, Error> {
        // The columns the server adds to graph tables.
        let graph = if self.major >= 14 {
            " AND c.graph_type IS NULL"
        } else {
            ""
        };
        let sql = COLUMNS_SQL.replace("{of}", of).replace("{graph}", graph);
        let rows = self.rows(&with(&sql, database, schema, database)).await?;
        Ok(rows
            .iter()
            .map(|r| (r[0].clone().unwrap_or_default(), column(r)))
            .collect())
    }

    pub(crate) async fn columns(
        &mut self,
        database: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<ColumnDef>, Error> {
        let columns = self.all_columns(database, schema, Some(table)).await?;
        Ok(columns.into_iter().map(|(_, c)| c).collect())
    }

    async fn index_rows(
        &mut self,
        database: &str,
        schema: &str,
        of: &str,
    ) -> Result<Vec<(String, IndexDef, bool)>, Error> {
        let sql = INDEXES_SQL.replace("{of}", of);
        let rows = self.rows(&with(&sql, database, schema, "")).await?;
        Ok(indexes(&rows))
    }

    pub(crate) async fn indexes(
        &mut self,
        database: &str,
        schema: &str,
        table: Option<&str>,
    ) -> Result<Vec<(String, IndexDef)>, Error> {
        let found = self.index_rows(database, schema, &of(table)).await?;
        Ok(found.into_iter().map(|(t, i, _)| (t, i)).collect())
    }

    /// Foreign keys with the schema and name of the table that has them: of
    /// one table, of a schema, or (`incoming`) those that point at a table.
    pub(crate) async fn foreign_keys(
        &mut self,
        database: &str,
        schema: &str,
        table: Option<&str>,
        incoming: bool,
    ) -> Result<Vec<((String, String), KeyDef)>, Error> {
        let side = if incoming { "r" } else { "p" };
        let mut sql = format!("{FOREIGN_KEYS_SQL}{side}s.name = {{schema}}");
        if table.is_some() {
            sql.push_str(&format!(" AND {side}t.name = {{name}}"));
        }
        sql.push_str(" ORDER BY ps.name, pt.name, f.name, k.constraint_column_id");
        let sql = with(&sql, database, schema, table.unwrap_or_default());
        let mut out: Vec<((String, String), KeyDef)> = Vec::new();
        let mut last = None;
        for r in self.rows(&sql).await? {
            let text = |k: usize| r[k].clone().unwrap_or_default();
            let yes = |k: usize| r[k].as_deref() == Some("1");
            if last.as_ref() != Some(&r[12]) {
                last = Some(r[12].clone());
                let key = KeyDef {
                    name: text(2),
                    ref_schema: text(4),
                    ref_table: text(5),
                    on_update: text(7),
                    on_delete: text(8),
                    named_by_server: yes(9),
                    disabled: yes(10),
                    not_trusted: yes(11),
                    ..KeyDef::default()
                };
                out.push(((text(0), text(1)), key));
            }
            if let Some((_, key)) = out.last_mut() {
                key.columns.push(text(3));
                key.ref_columns.push(text(6));
            }
        }
        Ok(out)
    }

    async fn table(
        &mut self,
        database: &str,
        schema: &str,
        name: &str,
        dump: bool,
    ) -> Result<TableDef, Error> {
        let graph = if self.major >= 14 {
            ", t.is_node, t.is_edge"
        } else {
            ", 0, 0"
        };
        let sql = with(&TABLE_SQL.replace("{graph}", graph), database, schema, name);
        let Some(r) = self.rows(&sql).await?.pop() else {
            return Err(Error::Other(format!("no table {name} in {schema}")));
        };
        let text = |k: usize| r[k].clone().unwrap_or_default();
        let yes = |k: usize| r[k].as_deref() == Some("1");
        let mut options = Vec::new();
        if let (Some(history_schema), Some(history)) = (&r[3], &r[4]) {
            options.push(format!(
                "SYSTEM_VERSIONING = ON (HISTORY_TABLE = {})",
                qualified(history_schema, history)
            ));
        }
        if yes(5) {
            options.push(format!("MEMORY_OPTIMIZED = ON, DURABILITY = {}", text(6)));
        }
        if matches!(text(7).as_str(), "ROW" | "PAGE") {
            options.push(format!("DATA_COMPRESSION = {}", text(7)));
        }
        let columns = self.columns(database, schema, name).await?;
        let indexes = self
            .index_rows(database, schema, &of(Some(name)))
            .await?
            .into_iter()
            .map(|(_, index, by_server)| IndexDef {
                name: if dump && by_server {
                    String::new()
                } else {
                    index.name.clone()
                },
                ..index
            })
            .collect();
        let checks = self
            .rows(&with(CHECKS_SQL, database, schema, name))
            .await?
            .into_iter()
            .map(|r| {
                let yes = |k: usize| r[k].as_deref() == Some("1");
                CheckDef {
                    name: r[0].clone().unwrap_or_default(),
                    definition: r[1].clone().unwrap_or_default(),
                    named_by_server: yes(2),
                    disabled: yes(3),
                    not_trusted: yes(4),
                }
            })
            .collect();
        let keys = self
            .foreign_keys(database, schema, Some(name), false)
            .await?;
        Ok(TableDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            columns,
            indexes,
            checks,
            keys: keys.into_iter().map(|(_, key)| key).collect(),
            period: r[1].clone().zip(r[2].clone()),
            options,
            graph: match (yes(8), yes(9)) {
                (true, _) => " AS NODE".into(),
                (_, true) => " AS EDGE".into(),
                _ => String::new(),
            },
            comment: text(0),
        })
    }

    /// The statement that makes an object. What a `dump` has more: the
    /// counter of a sequence, and new names for constraints the server
    /// named.
    pub(crate) async fn create(
        &mut self,
        database: &str,
        schema: &str,
        name: &str,
        kind: ObjectKind,
        dump: bool,
    ) -> Result<String, Error> {
        match kind {
            ObjectKind::Table => Ok(self.table(database, schema, name, dump).await?.create(dump)),
            ObjectKind::Sequence => self.sequence(database, schema, name, dump).await,
            ObjectKind::Type => self.type_statement(database, schema, name).await,
            _ => self.module(database, schema, name, kind, dump).await,
        }
    }

    async fn module(
        &mut self,
        database: &str,
        schema: &str,
        name: &str,
        kind: ObjectKind,
        dump: bool,
    ) -> Result<String, Error> {
        let types = match kind {
            ObjectKind::View => "'V'",
            ObjectKind::Procedure => "'P', 'PC'",
            ObjectKind::Function => "'FN', 'IF', 'TF', 'FS', 'FT', 'AF'",
            _ => "'TR', 'TA'",
        };
        let sql = with(
            &MODULE_SQL.replace("{types}", types),
            database,
            schema,
            name,
        );
        let Some(mut r) = self.rows(&sql).await?.pop() else {
            return Err(Error::Other(format!("no object {name} in {schema}")));
        };
        let Some(definition) = r[0].take() else {
            let clr = matches!(r[1].as_deref(), Some("PC" | "FS" | "FT" | "AF" | "TA"));
            let why = if clr {
                "it is code of an assembly"
            } else {
                ENCRYPTED
            };
            // One of them does not keep the rest from being exported.
            return if dump {
                Ok(format!(
                    "-- {} is left out: {why}",
                    sondasql_core::sql::in_comment(name)
                ))
            } else {
                Err(Error::Other(format!("{name}: {why}")))
            };
        };
        let mut sql = crate::objects::with_name(&definition, schema, name);
        if kind == ObjectKind::View {
            let target = qualified(schema, name);
            for (_, index) in self.indexes(database, schema, Some(name)).await? {
                sql.push_str(&format!("\nGO\n{}", index.create(&target)));
            }
        }
        Ok(sql)
    }

    async fn sequence(
        &mut self,
        database: &str,
        schema: &str,
        name: &str,
        dump: bool,
    ) -> Result<String, Error> {
        // Before 2017 it is not known whether the first number is given.
        let last = if self.major >= 14 {
            "CONVERT(nvarchar(50), q.last_used_value)"
        } else {
            "CASE WHEN q.current_value <> q.start_value THEN CONVERT(nvarchar(50), q.current_value) END"
        };
        let sql = with(
            &SEQUENCE_SQL.replace("{last}", last),
            database,
            schema,
            name,
        );
        let Some(r) = self.rows(&sql).await?.pop() else {
            return Err(Error::Other(format!("no sequence {name} in {schema}")));
        };
        let text = |k: usize| r[k].clone().unwrap_or_default();
        let yes = |k: usize| r[k].as_deref() == Some("1");
        let data_type = if yes(2) {
            qualified(&text(1), &text(0))
        } else if matches!(text(0).as_str(), "decimal" | "numeric") {
            format!("{}({},0)", text(0), text(3))
        } else {
            text(0)
        };
        let target = qualified(schema, name);
        let mut out = format!(
            "CREATE SEQUENCE {target} AS {data_type} START WITH {} INCREMENT BY {} \
             MINVALUE {} MAXVALUE {} {} {}",
            text(4),
            text(5),
            text(6),
            text(7),
            if yes(8) { "CYCLE" } else { "NO CYCLE" },
            match (yes(9), &r[10]) {
                (false, _) => "NO CACHE".to_owned(),
                (true, Some(size)) => format!("CACHE {size}"),
                (true, None) => "CACHE".to_owned(),
            }
        );
        if dump && r[12].is_some() {
            // Going on after the last number; the first `NEXT VALUE` of a new
            // sequence gives its start.
            let number = |k: usize| text(k).parse::<i128>().ok();
            let (last, step) = (number(12), number(5).filter(|step| *step != 0));
            // `RESTART` changes the start as well, so the numbers are taken
            // where they can be counted.
            let taken = last
                .zip(step)
                .zip(number(4))
                .and_then(|((last, step), start)| {
                    let way = last - start;
                    (way % step == 0 && way / step >= 0).then(|| way / step + 1)
                });
            if let Some(taken) = taken.filter(|n| i64::try_from(*n).is_ok()) {
                out.push_str(&format!(
                    ";\nDECLARE @first sql_variant;\n\
                     EXEC sys.sp_sequence_get_range @sequence_name = {}, @range_size = {taken}, \
                     @range_first_value = @first OUTPUT",
                    text_literal(&target)
                ));
                return Ok(out);
            }
            let next = last.zip(step).map(|(last, step)| last + step);
            let inside = |n: i128| {
                let end = |k: usize| text(k).parse::<i128>().ok();
                end(6).is_none_or(|min| n >= min) && end(7).is_none_or(|max| n <= max)
            };
            if let Some(next) = next.filter(|n| inside(*n)) {
                out.push_str(&format!(";\nALTER SEQUENCE {target} RESTART WITH {next}"));
            }
        }
        Ok(out)
    }

    async fn type_statement(
        &mut self,
        database: &str,
        schema: &str,
        name: &str,
    ) -> Result<String, Error> {
        let sql = with(TYPE_SQL, database, schema, name);
        let Some(r) = self.rows(&sql).await?.pop() else {
            return Err(Error::Other(format!("no type {name} in {schema}")));
        };
        let text = |k: usize| r[k].clone().unwrap_or_default();
        let target = qualified(schema, name);
        if let (Some(assembly), Some(class)) = (&r[6], &r[7]) {
            return Ok(format!(
                "CREATE TYPE {target} EXTERNAL NAME {}",
                qualified(assembly, class)
            ));
        }
        if text(0) != "1" {
            // The columns [`type_sql`] reads a type from.
            let mut of_type: Texts = vec![None; 28];
            for (to, from) in [(2, 1), (5, 2), (6, 3), (7, 4)] {
                of_type[to] = r[from].clone();
            }
            return Ok(format!(
                "CREATE TYPE {target} FROM {}{}",
                type_sql(&of_type),
                if text(5) == "1" { " NULL" } else { " NOT NULL" }
            ));
        }
        let of = format!(
            "(SELECT o.object_id, o.name, o.type FROM {{db}}.sys.all_objects o WHERE o.object_id = {}) x",
            text(8)
        );
        let columns = self.columns_of(database, schema, &of).await?;
        let mut parts: Vec<String> = columns.iter().map(|(_, c)| c.sql(false)).collect();
        for (_, mut index, _) in self.index_rows(database, schema, &of).await? {
            if index.kind == IndexKind::Index {
                parts.push(format!(
                    "INDEX {} {}{} ({})",
                    quote(&index.name),
                    if index.unique { "UNIQUE " } else { "" },
                    index.method(),
                    index
                        .keys
                        .iter()
                        .map(|(k, down)| format!(
                            "{}{}",
                            quote(k),
                            if *down { " DESC" } else { "" }
                        ))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            } else {
                index.name.clear();
                parts.push(index.constraint());
            }
        }
        let checks = format!(
            "SELECT definition FROM {{db}}.sys.check_constraints WHERE parent_object_id = {}",
            text(8)
        );
        for check in self.rows(&with(&checks, database, schema, name)).await? {
            parts.push(format!(
                "CHECK {}",
                crate::ddl::in_parentheses(check[0].as_deref().unwrap_or_default())
            ));
        }
        Ok(format!(
            "CREATE TYPE {target} AS TABLE (\n  {}\n){}",
            parts.join(",\n  "),
            if text(9) == "1" {
                "\nWITH (MEMORY_OPTIMIZED = ON)"
            } else {
                ""
            }
        ))
    }

    /// What the rows of a page are sorted by when the table has no primary
    /// key: `OFFSET` needs an order, and one that is not certain would
    /// repeat rows or leave some out.
    pub(crate) async fn identify(&mut self, query: &PageQuery) -> Option<String> {
        if !query.key.is_empty() {
            return None;
        }
        let (database, schema) = self.place(&query.database);
        let sql = with(LOCATOR_SQL, &database, &schema, &query.table);
        let rows = self.rows(&sql).await.unwrap_or_default();
        self.partial.clear();
        let first = rows.first()?;
        if first[0].as_deref() != Some("U") {
            return None;
        }
        let keys: Vec<String> = rows
            .iter()
            .filter_map(|r| {
                let down = r[4].as_deref() == Some("1");
                Some(format!(
                    "{}{}",
                    quote(r[3].as_deref()?),
                    if down { " DESC" } else { "" }
                ))
            })
            .collect();
        let count: u64 = first[1].as_deref().and_then(|n| n.parse().ok())?;
        let rowstore = matches!(first[2].as_deref(), Some("0" | "1"));
        let mut order = keys;
        if rowstore && count <= SORTED_HEAP {
            order.push("%%physloc%%".into());
        }
        (!order.is_empty()).then(|| order.join(", "))
    }

    pub(crate) async fn extras(
        &mut self,
        database: &str,
        schema: &str,
    ) -> Result<DumpExtras, Error> {
        let mut extras = DumpExtras::default();
        let run = |sql: &str| with(sql, database, schema, "");
        if schema != crate::sql::DBO {
            extras.before.push(crate::sql::make_schema(schema));
        }
        // Collections of XML schemas that columns are checked with. Their
        // text can only be asked for in the database itself.
        self.switch(&namespace::join(database, schema)).await?;
        let collections = self
            .rows(&run(
                "SELECT s.name, x.name, CONVERT(nvarchar(max), XML_SCHEMA_NAMESPACE(s.name, x.name)) \
                 FROM sys.xml_schema_collections x JOIN sys.schemas s ON s.schema_id = x.schema_id \
                 WHERE x.xml_collection_id > 1 AND EXISTS (SELECT 1 FROM sys.columns c \
                 JOIN sys.objects o ON o.object_id = c.object_id \
                 WHERE c.xml_collection_id = x.xml_collection_id \
                 AND SCHEMA_NAME(o.schema_id) = {schema}) ORDER BY 1, 2",
            ))
            .await?;
        for r in collections {
            let (Some(of), Some(name), Some(text)) = (&r[0], &r[1], &r[2]) else {
                continue;
            };
            extras.before.push(format!(
                "IF NOT EXISTS (SELECT 1 FROM sys.xml_schema_collections WHERE name = {} \
                 AND schema_id = SCHEMA_ID({})) CREATE XML SCHEMA COLLECTION {} AS {}",
                text_literal(name),
                text_literal(of),
                qualified(of, name),
                text_literal(text)
            ));
        }
        // The server fills the history of a table itself.
        for r in self
            .rows(&run(
                "SELECT t.name FROM {db}.sys.tables t JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
                 WHERE s.name = {schema} AND t.temporal_type = 1",
            ))
            .await?
        {
            extras.skip.extend(r.into_iter().flatten());
        }
        extras.counters = self.counters(&run(
            "SELECT t.name, CONVERT(nvarchar(50), i.last_value), CONVERT(nvarchar(50), i.increment_value) \
             FROM {db}.sys.identity_columns i JOIN {db}.sys.tables t ON t.object_id = i.object_id \
             JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
             WHERE s.name = {schema} AND i.last_value IS NOT NULL AND t.is_memory_optimized = 0",
        ), schema).await?;
        for r in
            self.rows(&run("SELECT g.name, t.name FROM {db}.sys.triggers g \
                 JOIN {db}.sys.objects t ON t.object_id = g.parent_id \
                 JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
                 WHERE s.name = {schema} AND g.is_disabled = 1 ORDER BY g.name"))
                .await?
        {
            if let (Some(trigger), Some(table)) = (&r[0], &r[1]) {
                extras.protection.push((
                    vec![table.clone(), trigger.clone()],
                    format!(
                        "DISABLE TRIGGER {} ON {}",
                        qualified(schema, trigger),
                        qualified(schema, table)
                    ),
                ));
            }
        }
        self.policies(&mut extras, &run(
            "SELECT p.name, p.is_enabled, p.is_schema_bound, \
             d.predicate_type_desc, d.predicate_definition, d.operation_desc, ts.name, t.name \
             FROM {db}.sys.security_policies p JOIN {db}.sys.schemas s ON s.schema_id = p.schema_id \
             JOIN {db}.sys.security_predicates d ON d.object_id = p.object_id \
             JOIN {db}.sys.objects t ON t.object_id = d.target_object_id \
             JOIN {db}.sys.schemas ts ON ts.schema_id = t.schema_id \
             WHERE s.name = {schema} ORDER BY p.name, d.security_predicate_id",
        ), schema).await?;
        let privileges = self
            .rows(&run(
                "SELECT x.need, x.target, x.col, r.name, p.state_desc, \
                 p.permission_name FROM {db}.sys.database_permissions p \
                 JOIN {db}.sys.database_principals r ON r.principal_id = p.grantee_principal_id \
                 JOIN (SELECT 1 AS class, o.object_id AS major, 0 AS minor, o.name AS need, \
                     N'OBJECT::' + QUOTENAME(s.name) + N'.' + QUOTENAME(o.name) AS target, \
                     CONVERT(nvarchar(260), NULL) AS col \
                   FROM {db}.sys.objects o JOIN {db}.sys.schemas s ON s.schema_id = o.schema_id \
                   WHERE s.name = {schema} AND o.is_ms_shipped = 0 \
                   UNION ALL SELECT 1, o.object_id, c.column_id, o.name, \
                     N'OBJECT::' + QUOTENAME(s.name) + N'.' + QUOTENAME(o.name), QUOTENAME(c.name) \
                   FROM {db}.sys.objects o JOIN {db}.sys.schemas s ON s.schema_id = o.schema_id \
                   JOIN {db}.sys.columns c ON c.object_id = o.object_id \
                   WHERE s.name = {schema} AND o.is_ms_shipped = 0 \
                   UNION ALL SELECT 3, s.schema_id, 0, N'', N'SCHEMA::' + QUOTENAME(s.name), NULL \
                   FROM {db}.sys.schemas s WHERE s.name = {schema} \
                   UNION ALL SELECT 6, t.user_type_id, 0, t.name, \
                     N'TYPE::' + QUOTENAME(s.name) + N'.' + QUOTENAME(t.name), NULL \
                   FROM {db}.sys.types t JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
                   WHERE s.name = {schema} AND t.is_user_defined = 1) x \
                 ON x.class = p.class AND x.major = p.major_id AND x.minor = p.minor_id \
                 WHERE p.state IN ('G', 'W', 'D') \
                 ORDER BY x.class DESC, x.target, x.col, r.name, p.permission_name",
            ))
            .await?;
        extras.privileges = privileges.iter().filter_map(privilege).collect();
        for r in self
            .rows(&run(
                "SELECT o.name, RTRIM(o.type), m.uses_ansi_nulls, m.uses_quoted_identifier \
                 FROM {db}.sys.sql_modules m JOIN {db}.sys.objects o ON o.object_id = m.object_id \
                 JOIN {db}.sys.schemas s ON s.schema_id = o.schema_id \
                 WHERE s.name = {schema} AND o.is_ms_shipped = 0 AND o.type <> 'V' \
                 AND (m.uses_ansi_nulls = 0 OR m.uses_quoted_identifier = 0)",
            ))
            .await?
        {
            let Some(object) = objects(vec![r[..2].to_vec()]).pop() else {
                continue;
            };
            let list: Vec<&str> = [(2, "ANSI_NULLS"), (3, "QUOTED_IDENTIFIER")]
                .into_iter()
                .filter(|(k, _)| r[*k].as_deref() == Some("0"))
                .map(|(_, word)| word)
                .collect();
            extras.settings.push(CodeSettings {
                kind: object.kind,
                name: object.name,
                before: format!("SET {} OFF", list.join(", ")),
                after: format!("SET {} ON", list.join(", ")),
            });
        }
        Ok(extras)
    }

    /// The numbers identity columns go on with after the rows are in.
    async fn counters(
        &mut self,
        sql: &str,
        schema: &str,
    ) -> Result<BTreeMap<String, Vec<String>>, Error> {
        let mut out = BTreeMap::new();
        for r in self.rows(sql).await? {
            let (Some(table), Some(Ok(last)), Some(Ok(step))) = (
                r[0].clone(),
                r[1].as_deref().map(str::parse::<i128>),
                r[2].as_deref().map(str::parse::<i128>),
            ) else {
                continue;
            };
            let target = qualified(schema, &table);
            let name = text_literal(&target);
            // A table that never had a row starts with the number itself.
            let statement = format!(
                "IF EXISTS (SELECT 1 FROM {target}) DBCC CHECKIDENT ({name}, RESEED, {last}) WITH NO_INFOMSGS \
                 ELSE DBCC CHECKIDENT ({name}, RESEED, {}) WITH NO_INFOMSGS",
                last + step
            );
            out.insert(table, vec![statement]);
        }
        Ok(out)
    }

    /// Row level security.
    async fn policies(
        &mut self,
        extras: &mut DumpExtras,
        sql: &str,
        schema: &str,
    ) -> Result<(), Error> {
        let mut last: Option<String> = None;
        let mut state = String::new();
        for r in self.rows(sql).await? {
            let text = |k: usize| r[k].clone().unwrap_or_default();
            let predicate = format!(
                "\n  ADD {} PREDICATE {} ON {}{}",
                text(3),
                text(4)
                    .trim_start_matches('(')
                    .strip_suffix(')')
                    .unwrap_or(&text(4)),
                qualified(&text(6), &text(7)),
                r[5].as_ref().map_or_else(String::new, |o| format!(" {o}"))
            );
            if last.as_ref() == r[0].as_ref() {
                if let Some((needs, statement)) = extras.protection.last_mut() {
                    needs.push(text(7));
                    statement.truncate(statement.len() - state.len());
                    statement.push_str(&format!(",{predicate}{state}"));
                }
                continue;
            }
            last = r[0].clone();
            state = format!(
                "\n  WITH (STATE = {}, SCHEMABINDING = {})",
                if text(1) == "1" { "ON" } else { "OFF" },
                if text(2) == "1" { "ON" } else { "OFF" }
            );
            extras.protection.push((
                vec![text(7)],
                format!(
                    "CREATE SECURITY POLICY {}{predicate}{state}",
                    qualified(schema, &text(0))
                ),
            ));
        }
        Ok(())
    }
}

/// `GRANT` or `DENY`, if there is such a user where it runs.
fn privilege(r: &Texts) -> Option<(Vec<String>, String)> {
    let (need, target, role) = (r[0].as_deref()?, r[1].as_deref()?, r[3].as_deref()?);
    let column = r[2]
        .as_ref()
        .map_or_else(String::new, |c| format!(" ({c})"));
    let state = r[4].as_deref()?;
    let word = if state == "DENY" { "DENY" } else { "GRANT" };
    let pass = if state == "GRANT_WITH_GRANT_OPTION" {
        " WITH GRANT OPTION"
    } else {
        ""
    };
    Some((
        vec![need.to_owned()]
            .into_iter()
            .filter(|n| !n.is_empty())
            .collect(),
        format!(
            "IF DATABASE_PRINCIPAL_ID({}) IS NOT NULL {word} {} ON {target}{column} TO {}{pass}",
            text_literal(role),
            r[5].as_deref()?,
            quote(role)
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_of(name: &str, length: &str, precision: &str, scale: &str) -> String {
        let mut r: Texts = vec![None; 28];
        for (k, text) in [
            (2, name),
            (3, "sys"),
            (4, "0"),
            (5, length),
            (6, precision),
            (7, scale),
        ] {
            r[k] = Some(text.to_owned());
        }
        type_sql(&r)
    }

    #[test]
    fn types_with_their_length() {
        for (name, length, precision, scale, expected) in [
            ("nvarchar", "100", "0", "0", "nvarchar(50)"),
            ("nvarchar", "-1", "0", "0", "nvarchar(max)"),
            ("varbinary", "8", "0", "0", "varbinary(8)"),
            ("decimal", "9", "12", "4", "decimal(12,4)"),
            ("datetime2", "8", "27", "7", "datetime2(7)"),
            ("vector", "20", "0", "0", "vector(3)"),
            ("int", "4", "10", "0", "int"),
            ("sysname", "256", "0", "0", "sysname"),
        ] {
            assert_eq!(type_of(name, length, precision, scale), expected);
        }
    }

    #[test]
    fn names_go_into_queries_as_texts() {
        let sql = with("{db}.sys.x = {schema} {name} {other", "a]b", "it's", "{db}");
        assert_eq!(sql, "[a]]b].sys.x = N'it''s' N'{db}' {other");
        let one = with(&of(Some("a{db}")), "d", "s", "");
        assert!(one.contains("N'a' + NCHAR(123) + N'db}'"), "{one}");
    }

    #[test]
    fn privileges_of_users_that_exist() {
        let row: Texts = [
            "t",
            "OBJECT::[dbo].[t]",
            "[a]",
            "it's",
            "GRANT_WITH_GRANT_OPTION",
            "SELECT",
        ]
        .iter()
        .map(|t| Some((*t).to_owned()))
        .collect();
        assert_eq!(
            privilege(&row).unwrap(),
            (
                vec!["t".to_owned()],
                "IF DATABASE_PRINCIPAL_ID(N'it''s') IS NOT NULL GRANT SELECT ON \
                 OBJECT::[dbo].[t] ([a]) TO [it's] WITH GRANT OPTION"
                    .to_owned()
            )
        );
    }
}
