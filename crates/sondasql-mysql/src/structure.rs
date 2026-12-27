//! Columns, indexes, foreign keys and `CREATE` statements, read from
//! `information_schema` and `SHOW CREATE`.

use std::collections::{BTreeMap, HashMap};

use sondasql_core::diagram::TableParts;
use sondasql_core::{ColumnInfo, ForeignKeyInfo, IndexInfo, ObjectKind};

pub(crate) const COLUMNS_SQL: &str =
    "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, \
     EXTRA, COLLATION_NAME, COLUMN_COMMENT FROM information_schema.COLUMNS \
     WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION";

/// Every column of a database, for name completion.
pub(crate) const DATABASE_COLUMNS_SQL: &str =
    "SELECT TABLE_NAME, COLUMN_NAME FROM information_schema.COLUMNS \
     WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME, ORDINAL_POSITION";

/// `COLUMN_NAME` is empty for expression indexes of MySQL 8, which keep
/// the expression in `EXPRESSION`; MariaDB has no such column, so the
/// expression is not read and shown as `(expression)`.
pub(crate) const INDEXES_SQL: &str =
    "SELECT INDEX_NAME, NON_UNIQUE, COLUMN_NAME, INDEX_TYPE, SUB_PART \
     FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
     ORDER BY INDEX_NAME = 'PRIMARY' DESC, INDEX_NAME, SEQ_IN_INDEX";

pub(crate) const FOREIGN_KEYS_SQL: &str = "SELECT k.CONSTRAINT_NAME, k.COLUMN_NAME, \
     k.REFERENCED_TABLE_SCHEMA, k.REFERENCED_TABLE_NAME, k.REFERENCED_COLUMN_NAME, \
     r.UPDATE_RULE, r.DELETE_RULE \
     FROM information_schema.KEY_COLUMN_USAGE k \
     JOIN information_schema.REFERENTIAL_CONSTRAINTS r \
       ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME \
      AND r.TABLE_NAME = k.TABLE_NAME \
     WHERE k.TABLE_SCHEMA = ? AND k.TABLE_NAME = ? AND k.REFERENCED_TABLE_NAME IS NOT NULL \
     ORDER BY k.CONSTRAINT_NAME, k.ORDINAL_POSITION";

/// Foreign keys of other tables that point at a table: the other table
/// and its columns where [`FOREIGN_KEYS_SQL`] has the referenced ones.
pub(crate) const REFERENCES_SQL: &str = "SELECT k.CONSTRAINT_NAME, k.COLUMN_NAME, \
     k.TABLE_SCHEMA, k.TABLE_NAME, k.REFERENCED_COLUMN_NAME, \
     r.UPDATE_RULE, r.DELETE_RULE \
     FROM information_schema.KEY_COLUMN_USAGE k \
     JOIN information_schema.REFERENTIAL_CONSTRAINTS r \
       ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME \
      AND r.TABLE_NAME = k.TABLE_NAME \
     WHERE k.REFERENCED_TABLE_SCHEMA = ? AND k.REFERENCED_TABLE_NAME = ? \
     ORDER BY k.TABLE_SCHEMA, k.TABLE_NAME, k.CONSTRAINT_NAME, k.ORDINAL_POSITION";

/// Every column of a database, for the relation diagram.
pub(crate) const DIAGRAM_COLUMNS_SQL: &str =
    "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE \
     FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? \
     ORDER BY TABLE_NAME, ORDINAL_POSITION";

/// The columns of the unique indexes of a database.
pub(crate) const DIAGRAM_UNIQUE_SQL: &str =
    "SELECT TABLE_NAME, INDEX_NAME, NON_UNIQUE, COLUMN_NAME, INDEX_TYPE, SUB_PART \
     FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = ? AND NON_UNIQUE = 0 \
     ORDER BY TABLE_NAME, INDEX_NAME, SEQ_IN_INDEX";

/// The columns of the foreign keys of a database. Their rules are read on
/// their own ([`DIAGRAM_RULES_SQL`]): joining the two is slow with many
/// tables.
pub(crate) const DIAGRAM_KEYS_SQL: &str = "SELECT TABLE_NAME, CONSTRAINT_NAME, COLUMN_NAME, \
     REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
     FROM information_schema.KEY_COLUMN_USAGE \
     WHERE TABLE_SCHEMA = ? AND REFERENCED_TABLE_NAME IS NOT NULL \
     ORDER BY TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION";

pub(crate) const DIAGRAM_RULES_SQL: &str =
    "SELECT TABLE_NAME, CONSTRAINT_NAME, UPDATE_RULE, DELETE_RULE \
     FROM information_schema.REFERENTIAL_CONSTRAINTS WHERE CONSTRAINT_SCHEMA = ?";

/// Table, column, type and whether it can be `NULL`.
pub(crate) type DiagramColumnRow = (String, String, String, String);
/// A table and an [`IndexRow`].
pub(crate) type DiagramUniqueRow = (String, String, i64, Option<String>, String, Option<i64>);
/// A table and a [`ForeignKeyRow`] without its rules.
pub(crate) type DiagramKeyRow = (String, String, String, String, String, String);

/// Adds the columns, unique indexes and foreign keys to their tables; rows
/// of others (views) are left out.
pub(crate) fn fill_tables(
    tables: &mut BTreeMap<String, TableParts>,
    columns: Vec<DiagramColumnRow>,
    unique: Vec<DiagramUniqueRow>,
    keys: Vec<DiagramKeyRow>,
    rules: Vec<(String, String, String, String)>,
) {
    for (table, name, data_type, nullable) in columns {
        if let Some(parts) = tables.get_mut(&table) {
            let nullable = nullable.eq_ignore_ascii_case("YES");
            parts.columns.push((name, data_type, nullable));
        }
    }
    let mut by_table: BTreeMap<String, Vec<IndexRow>> = BTreeMap::new();
    for (table, name, non_unique, column, method, prefix) in unique {
        let rows = by_table.entry(table).or_default();
        rows.push((name, non_unique, column, method, prefix));
    }
    for (table, rows) in by_table {
        if let Some(parts) = tables.get_mut(&table) {
            parts.unique = indexes(rows);
        }
    }
    let rules: HashMap<(String, String), (String, String)> = rules
        .into_iter()
        .map(|(table, name, on_update, on_delete)| ((table, name), (on_update, on_delete)))
        .collect();
    let mut by_table: BTreeMap<String, Vec<ForeignKeyRow>> = BTreeMap::new();
    for (table, name, column, database, other, referenced) in keys {
        let (on_update, on_delete) = rules
            .get(&(table.clone(), name.clone()))
            .cloned()
            .unwrap_or_default();
        by_table.entry(table).or_default().push((
            name, column, database, other, referenced, on_update, on_delete,
        ));
    }
    for (table, rows) in by_table {
        if let Some(parts) = tables.get_mut(&table) {
            parts.keys = foreign_keys(rows);
        }
    }
}

/// A row of [`COLUMNS_SQL`].
pub(crate) type ColumnRow = (
    String,
    String,
    String,
    Option<String>,
    String,
    Option<String>,
    String,
);

pub(crate) fn column(row: ColumnRow) -> ColumnInfo {
    let (name, data_type, nullable, default, extra, collation, comment) = row;
    ColumnInfo {
        name,
        data_type,
        nullable: nullable.eq_ignore_ascii_case("YES"),
        default,
        extra,
        collation,
        comment,
    }
}

/// A row of [`INDEXES_SQL`]: name, non-unique, column, method and the
/// length of a prefix index.
pub(crate) type IndexRow = (String, i64, Option<String>, String, Option<i64>);

/// One index per name, its columns in order. The rows come sorted.
pub(crate) fn indexes(rows: Vec<IndexRow>) -> Vec<IndexInfo> {
    let mut indexes: Vec<IndexInfo> = Vec::new();
    for (name, non_unique, column, method, prefix) in rows {
        let column = match (column.filter(|c| !c.is_empty()), prefix) {
            (Some(column), Some(length)) => format!("{column}({length})"),
            (Some(column), None) => column,
            (None, _) => "(expression)".to_owned(),
        };
        match indexes.last_mut() {
            Some(index) if index.name == name => index.columns.push(column),
            _ => indexes.push(IndexInfo {
                primary: name == "PRIMARY",
                unique: non_unique == 0,
                name,
                method,
                columns: vec![column],
            }),
        }
    }
    indexes
}

/// A row of [`FOREIGN_KEYS_SQL`].
pub(crate) type ForeignKeyRow = (String, String, String, String, String, String, String);

/// One foreign key per name, its columns in order. The rows come sorted.
pub(crate) fn foreign_keys(rows: Vec<ForeignKeyRow>) -> Vec<ForeignKeyInfo> {
    let mut keys: Vec<ForeignKeyInfo> = Vec::new();
    for (name, column, database, table, referenced, on_update, on_delete) in rows {
        match keys.last_mut() {
            Some(key) if key.name == name => {
                key.columns.push(column);
                key.referenced_columns.push(referenced);
            }
            _ => keys.push(ForeignKeyInfo {
                name,
                columns: vec![column],
                referenced_database: database,
                referenced_table: table,
                referenced_columns: vec![referenced],
                on_update,
                on_delete,
            }),
        }
    }
    keys
}

/// One reference per table and name, as [`foreign_keys`] groups them.
pub(crate) fn references(rows: Vec<ForeignKeyRow>) -> Vec<ForeignKeyInfo> {
    let mut keys: Vec<ForeignKeyInfo> = Vec::new();
    for (name, column, database, table, referenced, on_update, on_delete) in rows {
        match keys.last_mut() {
            Some(key)
                if key.name == name
                    && key.referenced_database == database
                    && key.referenced_table == table =>
            {
                key.columns.push(column);
                key.referenced_columns.push(referenced);
            }
            _ => keys.push(ForeignKeyInfo {
                name,
                columns: vec![column],
                referenced_database: database,
                referenced_table: table,
                referenced_columns: vec![referenced],
                on_update,
                on_delete,
            }),
        }
    }
    keys
}

/// The `SHOW CREATE` statement of an object and the name of the column
/// that holds the statement.
pub(crate) fn show_create(kind: ObjectKind, qualified_name: &str) -> (String, &'static str) {
    let (what, column) = match kind {
        ObjectKind::Table => ("TABLE", "Create Table"),
        ObjectKind::View => ("VIEW", "Create View"),
        ObjectKind::Procedure => ("PROCEDURE", "Create Procedure"),
        ObjectKind::Function => ("FUNCTION", "Create Function"),
        ObjectKind::Trigger => ("TRIGGER", "SQL Original Statement"),
        ObjectKind::Event => ("EVENT", "Create Event"),
        // MariaDB shows a sequence like a table; MySQL has none of these.
        ObjectKind::Sequence | ObjectKind::Type | ObjectKind::Extension => {
            ("TABLE", "Create Table")
        }
    };
    (format!("SHOW CREATE {what} {qualified_name}"), column)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_converted() {
        let info = column((
            "id".into(),
            "int(10) unsigned".into(),
            "NO".into(),
            None,
            "auto_increment".into(),
            None,
            "key".into(),
        ));
        assert_eq!(info.name, "id");
        assert!(!info.nullable);
        assert_eq!(info.default, None);
        assert!(
            column((
                "a".into(),
                "text".into(),
                "YES".into(),
                None,
                String::new(),
                None,
                String::new()
            ))
            .nullable
        );
    }

    #[test]
    fn index_rows_are_grouped() {
        let rows = vec![
            ("PRIMARY".into(), 0, Some("id".into()), "BTREE".into(), None),
            (
                "idx_name".into(),
                1,
                Some("last".into()),
                "BTREE".into(),
                None,
            ),
            (
                "idx_name".into(),
                1,
                Some("first".into()),
                "BTREE".into(),
                Some(20),
            ),
            (
                "uq_email".into(),
                0,
                Some("email".into()),
                "BTREE".into(),
                None,
            ),
            ("fx".into(), 1, None, "BTREE".into(), None),
        ];
        let indexes = indexes(rows);
        assert_eq!(indexes.len(), 4);
        assert!(indexes[0].primary && indexes[0].unique);
        assert_eq!(indexes[1].columns, ["last", "first(20)"]);
        assert!(!indexes[1].unique && !indexes[1].primary);
        assert!(indexes[2].unique);
        assert_eq!(indexes[3].columns, ["(expression)"]);
    }

    #[test]
    fn foreign_key_rows_are_grouped() {
        let row = |name: &str, column: &str, referenced: &str| {
            (
                name.to_owned(),
                column.to_owned(),
                "db".to_owned(),
                "parent".to_owned(),
                referenced.to_owned(),
                "CASCADE".to_owned(),
                "RESTRICT".to_owned(),
            )
        };
        let keys = foreign_keys(vec![
            row("fk_a", "a1", "p1"),
            row("fk_a", "a2", "p2"),
            row("fk_b", "b", "id"),
        ]);
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].columns, ["a1", "a2"]);
        assert_eq!(keys[0].referenced_columns, ["p1", "p2"]);
        assert_eq!(keys[0].on_update, "CASCADE");
        assert_eq!(keys[1].name, "fk_b");
    }

    #[test]
    fn show_create_statements() {
        assert_eq!(
            show_create(ObjectKind::View, "`db`.`v`"),
            ("SHOW CREATE VIEW `db`.`v`".to_owned(), "Create View")
        );
        assert_eq!(
            show_create(ObjectKind::Function, "`db`.`f`").1,
            "Create Function"
        );
    }
}
