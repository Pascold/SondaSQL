//! Statements for edited rows: `UPDATE`, `INSERT` and `DELETE` of one row
//! each, found by its primary key.

use crate::Value;

/// How a database writes names and values in SQL.
pub trait Dialect: Send + Sync {
    /// `name` as a quoted identifier.
    fn quote_identifier(&self, name: &str) -> String;

    /// `value` as an SQL literal.
    fn literal(&self, value: &Value) -> String;

    /// Appended to `UPDATE` and `DELETE`, so a statement can never change
    /// more than one row (`LIMIT 1` in MariaDB and MySQL).
    fn single_row_suffix(&self) -> &'static str {
        ""
    }
}

/// One change to one row. Keys are the primary key columns with the
/// row's values as they were loaded.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RowEdit {
    Update {
        key: Vec<(String, Value)>,
        set: Vec<(String, Value)>,
    },
    /// Columns that are left out get their default.
    Insert {
        values: Vec<(String, Value)>,
    },
    Delete {
        key: Vec<(String, Value)>,
    },
}

/// The statement for `edit` on `database`.`table`.
pub fn statement(dialect: &dyn Dialect, database: &str, table: &str, edit: &RowEdit) -> String {
    let target = format!(
        "{}.{}",
        dialect.quote_identifier(database),
        dialect.quote_identifier(table)
    );
    match edit {
        RowEdit::Update { key, set } => {
            let assignments: Vec<String> = set
                .iter()
                .map(|(column, value)| {
                    format!(
                        "{} = {}",
                        dialect.quote_identifier(column),
                        dialect.literal(value)
                    )
                })
                .collect();
            format!(
                "UPDATE {target} SET {} WHERE {}{}",
                assignments.join(", "),
                condition(dialect, key),
                dialect.single_row_suffix()
            )
        }
        RowEdit::Insert { values } if values.is_empty() => {
            format!("INSERT INTO {target} () VALUES ()")
        }
        RowEdit::Insert { values } => {
            let columns: Vec<String> = values
                .iter()
                .map(|(column, _)| dialect.quote_identifier(column))
                .collect();
            let literals: Vec<String> = values
                .iter()
                .map(|(_, value)| dialect.literal(value))
                .collect();
            format!(
                "INSERT INTO {target} ({}) VALUES ({})",
                columns.join(", "),
                literals.join(", ")
            )
        }
        RowEdit::Delete { key } => format!(
            "DELETE FROM {target} WHERE {}{}",
            condition(dialect, key),
            dialect.single_row_suffix()
        ),
    }
}

fn condition(dialect: &dyn Dialect, key: &[(String, Value)]) -> String {
    let parts: Vec<String> = key
        .iter()
        .map(|(column, value)| {
            let column = dialect.quote_identifier(column);
            if value.is_null() {
                format!("{column} IS NULL")
            } else {
                format!("{column} = {}", dialect.literal(value))
            }
        })
        .collect();
    parts.join(" AND ")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Plain;

    impl Dialect for Plain {
        fn quote_identifier(&self, name: &str) -> String {
            format!("\"{name}\"")
        }

        fn literal(&self, value: &Value) -> String {
            match value {
                Value::Null => "NULL".into(),
                Value::Text(s) => format!("'{s}'"),
                other => other.to_text(),
            }
        }

        fn single_row_suffix(&self) -> &'static str {
            " LIMIT 1"
        }
    }

    fn key() -> Vec<(String, Value)> {
        vec![
            ("id".into(), Value::Int(7)),
            ("lang".into(), Value::Text("pl".into())),
        ]
    }

    #[test]
    fn update() {
        let edit = RowEdit::Update {
            key: key(),
            set: vec![
                ("name".into(), Value::Text("Zoë".into())),
                ("note".into(), Value::Null),
            ],
        };
        assert_eq!(
            statement(&Plain, "db", "t", &edit),
            "UPDATE \"db\".\"t\" SET \"name\" = 'Zoë', \"note\" = NULL \
             WHERE \"id\" = 7 AND \"lang\" = 'pl' LIMIT 1"
        );
    }

    #[test]
    fn insert_and_delete() {
        let insert = RowEdit::Insert {
            values: vec![("name".into(), Value::Text("a".into()))],
        };
        assert_eq!(
            statement(&Plain, "db", "t", &insert),
            "INSERT INTO \"db\".\"t\" (\"name\") VALUES ('a')"
        );
        let defaults = RowEdit::Insert { values: vec![] };
        assert_eq!(
            statement(&Plain, "db", "t", &defaults),
            "INSERT INTO \"db\".\"t\" () VALUES ()"
        );
        let delete = RowEdit::Delete {
            key: vec![("id".into(), Value::Null)],
        };
        assert_eq!(
            statement(&Plain, "db", "t", &delete),
            "DELETE FROM \"db\".\"t\" WHERE \"id\" IS NULL LIMIT 1"
        );
    }

    #[test]
    fn edits_as_json() {
        let edit = RowEdit::Update {
            key: key(),
            set: vec![("note".into(), Value::Null)],
        };
        let json = serde_json::to_value(&edit).unwrap();
        assert_eq!(json["kind"], "update");
        assert_eq!(json["key"][0][0], "id");
        assert_eq!(json["key"][0][1]["value"], "7");
        let back: RowEdit = serde_json::from_value(json).unwrap();
        assert_eq!(back, edit);
    }
}
