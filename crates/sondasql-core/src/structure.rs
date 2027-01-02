//! The Structure tab's lists: columns, indexes and foreign keys of an
//! object as rows, so they can be shown, selected and copied like data.

use crate::config::Language;
use crate::i18n;
use crate::{Column, ColumnInfo, ForeignKeyInfo, IndexInfo, ResultSet, TableStructure, Value};

/// Columns, indexes and foreign keys of `structure`, with column names and
/// words in `language`. `database` is the object's own database: foreign
/// keys name another one only when they point there.
pub fn lists(structure: &TableStructure, database: &str, language: Language) -> [ResultSet; 3] {
    let t = |key: &str| i18n::text(language, key).unwrap_or(key).to_owned();
    [
        columns(&structure.columns, &t),
        indexes(&structure.indexes, &t),
        foreign_keys(&structure.foreign_keys, database, &t),
    ]
}

fn text(value: &str) -> Value {
    Value::Text(value.to_owned())
}

fn list(headers: &[&str], rows: Vec<Vec<Value>>, t: &dyn Fn(&str) -> String) -> ResultSet {
    ResultSet {
        columns: headers
            .iter()
            .map(|key| Column {
                name: t(key),
                type_name: String::new(),
                source: None,
                read_only: false,
            })
            .collect(),
        rows,
    }
}

fn columns(columns: &[ColumnInfo], t: &dyn Fn(&str) -> String) -> ResultSet {
    list(
        &[
            "structure.name",
            "structure.type",
            "structure.nullable",
            "structure.default",
            "structure.extra",
            "structure.collation",
            "structure.comment",
        ],
        columns
            .iter()
            .map(|column| {
                vec![
                    text(&column.name),
                    text(&column.data_type),
                    text(&t(if column.nullable {
                        "structure.yes"
                    } else {
                        "structure.no"
                    })),
                    default_value(column),
                    text(&column.extra),
                    column.collation.as_deref().map_or(Value::Null, text),
                    text(&column.comment),
                ]
            })
            .collect(),
        t,
    )
}

/// The default as one text for both servers: MariaDB says `NULL` for a
/// nullable column without a default, MySQL gives no value. A column that
/// cannot be NULL and has no default shows nothing.
fn default_value(column: &ColumnInfo) -> Value {
    match column.default.as_deref() {
        Some(default) => text(default),
        None if column.nullable => text("NULL"),
        None => text(""),
    }
}

fn index_kind(index: &IndexInfo, t: &dyn Fn(&str) -> String) -> String {
    if index.primary {
        t("structure.primary")
    } else if index.method.eq_ignore_ascii_case("FULLTEXT") {
        "FULLTEXT".into()
    } else if index.method.eq_ignore_ascii_case("SPATIAL") {
        "SPATIAL".into()
    } else if index.unique {
        t("structure.unique")
    } else {
        t("structure.index")
    }
}

fn indexes(indexes: &[IndexInfo], t: &dyn Fn(&str) -> String) -> ResultSet {
    list(
        &[
            "structure.name",
            "structure.kind",
            "structure.columns",
            "structure.method",
        ],
        indexes
            .iter()
            .map(|index| {
                vec![
                    text(&index.name),
                    text(&index_kind(index, t)),
                    text(&index.columns.join(", ")),
                    text(&index.method),
                ]
            })
            .collect(),
        t,
    )
}

/// `table (a, b)`, with the database only when it is another one.
fn reference(key: &ForeignKeyInfo, database: &str) -> String {
    let table = if key.referenced_database == database {
        key.referenced_table.clone()
    } else {
        format!("{}.{}", key.referenced_database, key.referenced_table)
    };
    format!("{table} ({})", key.referenced_columns.join(", "))
}

fn foreign_keys(keys: &[ForeignKeyInfo], database: &str, t: &dyn Fn(&str) -> String) -> ResultSet {
    list(
        &[
            "structure.name",
            "structure.columns",
            "structure.references",
            "structure.on_update",
            "structure.on_delete",
        ],
        keys.iter()
            .map(|key| {
                vec![
                    text(&key.name),
                    text(&key.columns.join(", ")),
                    text(&reference(key, database)),
                    text(&key.on_update),
                    text(&key.on_delete),
                ]
            })
            .collect(),
        t,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn structure() -> TableStructure {
        TableStructure {
            columns: vec![
                ColumnInfo {
                    name: "id".into(),
                    data_type: "int(11)".into(),
                    nullable: false,
                    default: None,
                    extra: "auto_increment".into(),
                    collation: None,
                    comment: String::new(),
                },
                ColumnInfo {
                    name: "note".into(),
                    data_type: "text".into(),
                    nullable: true,
                    default: None,
                    extra: String::new(),
                    collation: Some("utf8mb4_general_ci".into()),
                    comment: "free text".into(),
                },
            ],
            indexes: vec![
                IndexInfo {
                    name: "PRIMARY".into(),
                    primary: true,
                    unique: true,
                    method: "BTREE".into(),
                    columns: vec!["id".into()],
                },
                IndexInfo {
                    name: "ft".into(),
                    primary: false,
                    unique: false,
                    method: "FULLTEXT".into(),
                    columns: vec!["note".into()],
                },
            ],
            foreign_keys: vec![ForeignKeyInfo {
                name: "fk".into(),
                columns: vec!["a".into(), "b".into()],
                referenced_database: "other".into(),
                referenced_table: "t".into(),
                referenced_columns: vec!["x".into(), "y".into()],
                on_update: "CASCADE".into(),
                on_delete: "RESTRICT".into(),
            }],
            referenced_by: Vec::new(),
            create_statement: String::new(),
            triggers: Vec::new(),
        }
    }

    #[test]
    fn lists_in_a_language() {
        let [columns, indexes, keys] = lists(&structure(), "db", Language::Pl);
        assert_eq!(columns.columns[0].name, "Nazwa");
        assert_eq!(columns.rows[0][2], text("nie"));
        assert_eq!(columns.rows[0][3], text(""), "not nullable, no default");
        assert_eq!(columns.rows[1][3], text("NULL"), "nullable, no default");
        assert_eq!(columns.rows[0][5], Value::Null);
        assert_eq!(indexes.rows[0][1], text("KLUCZ GŁÓWNY"));
        assert_eq!(indexes.rows[1][1], text("FULLTEXT"));
        assert_eq!(keys.rows[0][2], text("other.t (x, y)"));
        let [columns, ..] = lists(&structure(), "db", Language::En);
        assert_eq!(columns.columns[0].name, "Name");
        assert_eq!(columns.rows[1][2], text("yes"));
    }
}
