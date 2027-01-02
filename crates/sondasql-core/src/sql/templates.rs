//! Statements written for the user from the tree: ready queries on a table
//! (`SELECT`, `INSERT`, `UPDATE`, `DELETE`) and the operations on
//! databases, tables and views, shown before they run.

use serde::{Deserialize, Serialize};

use crate::edit::Dialect;
use crate::ColumnInfo;

/// Rows the `SELECT` of a table reads.
pub const SELECT_LIMIT: u32 = 100;

/// A ready query on a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QueryKind {
    Select,
    Insert,
    Update,
    Delete,
}

/// A value to replace: `0` for numbers, `''` for everything else.
fn placeholder(column: &ColumnInfo) -> &'static str {
    let base = column
        .data_type
        .split(['(', ' '])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match base.as_str() {
        "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint" | "decimal"
        | "numeric" | "float" | "double" | "real" | "bit" | "year" => "0",
        _ => "''",
    }
}

/// `-- name type extra`, as a note next to a value.
fn note(column: &ColumnInfo) -> String {
    let mut note = format!("-- {} {}", column.name, column.data_type);
    if !column.extra.is_empty() {
        note.push(' ');
        note.push_str(&column.extra);
    }
    super::in_comment(&note)
}

/// A value for `INSERT`: `DEFAULT` where the server fills one in.
fn insert_value(column: &ColumnInfo) -> &'static str {
    let extra = column.extra.to_ascii_lowercase();
    if extra.contains("auto_increment") || extra.contains("generated") || column.default.is_some() {
        "DEFAULT"
    } else if column.nullable {
        "NULL"
    } else {
        placeholder(column)
    }
}

/// `a = 0 AND b = ''` over the key, or a condition to write.
fn condition(dialect: &dyn Dialect, columns: &[ColumnInfo], key: Option<&[String]>) -> String {
    match key {
        Some(key) if !key.is_empty() => key
            .iter()
            .map(|name| {
                let value = columns
                    .iter()
                    .find(|c| &c.name == name)
                    .map_or("0", placeholder);
                format!("{} = {value}", dialect.quote_identifier(name))
            })
            .collect::<Vec<_>>()
            .join("\n  AND "),
        _ => "/* condition */".into(),
    }
}

/// Lines `value, -- note`, the last one without the comma.
fn noted_lines(items: &[(String, String)]) -> String {
    let last = items.len().saturating_sub(1);
    items
        .iter()
        .enumerate()
        .map(|(k, (value, note))| {
            let comma = if k < last { "," } else { "" };
            format!("  {value}{comma} {note}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A ready query on `table` (in the database the editor runs in).
pub fn query(
    dialect: &dyn Dialect,
    database: Option<&str>,
    table: &str,
    columns: &[ColumnInfo],
    key: Option<&[String]>,
    kind: QueryKind,
) -> String {
    let q = |name: &str| dialect.quote_identifier(name);
    let table = match database.filter(|_| dialect.dump_names_schema()) {
        Some(database) => dialect.qualify(database, table),
        None => q(table),
    };
    match kind {
        QueryKind::Select => {
            let list = if columns.is_empty() {
                "  *".to_owned()
            } else {
                columns
                    .iter()
                    .map(|c| format!("  {}", q(&c.name)))
                    .collect::<Vec<_>>()
                    .join(",\n")
            };
            let (first, last) = dialect.first_rows(SELECT_LIMIT);
            let first = first.trim_end();
            let space = if first.is_empty() { "" } else { " " };
            format!("SELECT{space}{first}\n{list}\nFROM {table}{last};\n")
        }
        QueryKind::Insert => {
            // SQL Server takes no value, not even DEFAULT, for what it fills.
            let filled: Vec<ColumnInfo> = columns
                .iter()
                .filter(|c| {
                    dialect.syntax() != super::SqlSyntax::TSql
                        || !(c.is_generated() || c.extra.starts_with("identity("))
                })
                .cloned()
                .collect();
            let columns = &filled;
            let names = columns
                .iter()
                .map(|c| q(&c.name))
                .collect::<Vec<_>>()
                .join(", ");
            let values: Vec<(String, String)> = columns
                .iter()
                .map(|c| (insert_value(c).to_owned(), note(c)))
                .collect();
            format!(
                "INSERT INTO {table} ({names})\nVALUES (\n{}\n);\n",
                noted_lines(&values)
            )
        }
        QueryKind::Update => {
            let keyed = |c: &&ColumnInfo| key.is_some_and(|key| key.contains(&c.name));
            let set: Vec<(String, String)> = columns
                .iter()
                .filter(|c| !keyed(c))
                .filter(|c| {
                    dialect.syntax() != super::SqlSyntax::TSql
                        || !(c.is_generated() || c.extra.starts_with("identity("))
                })
                .map(|c| (format!("{} = {}", q(&c.name), placeholder(c)), note(c)))
                .collect();
            format!(
                "UPDATE {table}\nSET\n{}\nWHERE {};\n",
                noted_lines(&set),
                condition(dialect, columns, key)
            )
        }
        QueryKind::Delete => format!(
            "DELETE FROM {table}\nWHERE {};\n",
            condition(dialect, columns, key)
        ),
    }
}

/// An operation on a database, table or view from the tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Operation {
    CreateDatabase {
        database: String,
    },
    DropDatabase {
        database: String,
    },
    /// Removes every row and starts `AUTO_INCREMENT` again.
    EmptyTable {
        database: String,
        table: String,
    },
    DropTable {
        database: String,
        table: String,
    },
    DropView {
        database: String,
        view: String,
    },
    RenameTable {
        database: String,
        table: String,
        name: String,
    },
    /// A new table `name` like `table`, with its rows if `data`.
    CopyTable {
        database: String,
        table: String,
        name: String,
        data: bool,
        /// The columns whose values are copied (not generated ones); all
        /// if empty.
        #[serde(default)]
        columns: Vec<String>,
        /// The `CREATE` statement of `table`, for databases that copy a
        /// table by it (SQLite); empty if not known.
        #[serde(default)]
        create: String,
    },
    DropRoutine {
        database: String,
        name: String,
        function: bool,
    },
    DropTrigger {
        database: String,
        name: String,
    },
    DropEvent {
        database: String,
        name: String,
    },
    /// Drops a sequence, a type or an extension.
    DropObject {
        database: String,
        name: String,
        object: crate::ObjectKind,
    },
    /// Reads the rows of a materialized view again.
    RefreshView {
        database: String,
        view: String,
    },
}

impl Operation {
    /// The statements that do it.
    pub fn statements(&self, dialect: &dyn Dialect) -> Vec<String> {
        let q = |name: &str| dialect.quote_identifier(name);
        let qualified = |database: &str, name: &str| dialect.qualify(database, name);
        match self {
            Self::CreateDatabase { database } => vec![format!("CREATE DATABASE {}", q(database))],
            Self::DropDatabase { database } => vec![dialect.drop_database(database)],
            Self::EmptyTable { database, table } => vec![dialect.empty_table(database, table)],
            Self::DropTable { database, table } => {
                vec![format!("DROP TABLE {}", qualified(database, table))]
            }
            // A view may be a materialized one.
            Self::DropView { database, view } => {
                vec![dialect.drop_object(crate::ObjectKind::View, database, view)]
            }
            Self::RenameTable {
                database,
                table,
                name,
            } => vec![dialect.rename_table(database, table, name)],
            Self::CopyTable {
                database,
                table,
                name,
                data,
                columns,
                create,
            } => {
                if create.is_empty() {
                    dialect.copy_table(database, table, name, *data, columns)
                } else {
                    dialect.copy_table_like(database, table, name, *data, columns, create)
                }
            }
            Self::DropRoutine {
                database,
                name,
                function,
            } => {
                let kind = if *function {
                    crate::ObjectKind::Function
                } else {
                    crate::ObjectKind::Procedure
                };
                vec![dialect.drop_object(kind, database, name)]
            }
            Self::DropTrigger { database, name } => {
                vec![dialect.drop_object(crate::ObjectKind::Trigger, database, name)]
            }
            Self::DropEvent { database, name } => {
                vec![dialect.drop_object(crate::ObjectKind::Event, database, name)]
            }
            Self::DropObject {
                database,
                name,
                object,
            } => vec![dialect.drop_object(*object, database, name)],
            Self::RefreshView { database, view } => {
                vec![format!(
                    "REFRESH MATERIALIZED VIEW {}",
                    qualified(database, view)
                )]
            }
        }
    }

    /// The name the user types to confirm an operation that loses data;
    /// `None` when it loses nothing.
    pub fn confirmation(&self) -> Option<&str> {
        match self {
            Self::DropDatabase { database } => Some(database),
            Self::EmptyTable { table, .. } | Self::DropTable { table, .. } => Some(table),
            // Views, routines and triggers hold no data, and the rest keep
            // everything.
            Self::CreateDatabase { .. }
            | Self::DropView { .. }
            | Self::RenameTable { .. }
            | Self::CopyTable { .. }
            | Self::DropRoutine { .. }
            | Self::DropTrigger { .. }
            | Self::DropEvent { .. }
            | Self::DropObject { .. }
            | Self::RefreshView { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;

    struct Plain;
    impl Dialect for Plain {
        fn quote_identifier(&self, name: &str) -> String {
            format!("`{name}`")
        }
        fn literal(&self, _value: &Value) -> String {
            String::new()
        }
    }

    #[test]
    fn a_column_name_never_ends_its_note() {
        let odd = column("a\nDROP TABLE t;", "int", true, None, "");
        assert!(!note(&odd).contains('\n'));
    }

    fn column(
        name: &str,
        data_type: &str,
        nullable: bool,
        default: Option<&str>,
        extra: &str,
    ) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
            nullable,
            default: default.map(Into::into),
            extra: extra.into(),
            collation: None,
            comment: String::new(),
        }
    }

    fn columns() -> Vec<ColumnInfo> {
        vec![
            column("id", "int(11)", false, None, "auto_increment"),
            column("name", "varchar(50)", false, None, ""),
            column("note", "text", true, None, ""),
            column("price", "decimal(10,2)", false, Some("0.00"), ""),
        ]
    }

    #[test]
    fn ready_queries() {
        let key = vec!["id".to_owned()];
        let key = Some(key.as_slice());
        assert_eq!(
            query(&Plain, None, "items", &columns(), key, QueryKind::Select),
            "SELECT\n  `id`,\n  `name`,\n  `note`,\n  `price`\nFROM `items`\nLIMIT 100;\n"
        );
        assert_eq!(
            query(&Plain, None, "items", &columns(), key, QueryKind::Insert),
            "INSERT INTO `items` (`id`, `name`, `note`, `price`)\nVALUES (\n  \
             DEFAULT, -- id int(11) auto_increment\n  \
             '', -- name varchar(50)\n  \
             NULL, -- note text\n  \
             DEFAULT -- price decimal(10,2)\n);\n"
        );
        assert_eq!(
            query(&Plain, None, "items", &columns(), key, QueryKind::Update),
            "UPDATE `items`\nSET\n  \
             `name` = '', -- name varchar(50)\n  \
             `note` = '', -- note text\n  \
             `price` = 0 -- price decimal(10,2)\nWHERE `id` = 0;\n"
        );
        assert_eq!(
            query(&Plain, None, "items", &columns(), None, QueryKind::Delete),
            "DELETE FROM `items`\nWHERE /* condition */;\n"
        );
        assert_eq!(
            query(&Plain, None, "v", &[], None, QueryKind::Select),
            "SELECT\n  *\nFROM `v`\nLIMIT 100;\n"
        );
    }

    #[test]
    fn operations() {
        let drop = Operation::DropTable {
            database: "shop".into(),
            table: "items".into(),
        };
        assert_eq!(drop.statements(&Plain), ["DROP TABLE `shop`.`items`"]);
        assert_eq!(drop.confirmation(), Some("items"));
        let create = Operation::CreateDatabase {
            database: "new".into(),
        };
        assert_eq!(create.statements(&Plain), ["CREATE DATABASE `new`"]);
        assert_eq!(create.confirmation(), None);
        let empty: Operation =
            serde_json::from_str(r#"{"kind":"emptyTable","database":"shop","table":"items"}"#)
                .unwrap();
        assert_eq!(empty.statements(&Plain), ["TRUNCATE TABLE `shop`.`items`"]);
        let rename = Operation::RenameTable {
            database: "shop".into(),
            table: "items".into(),
            name: "goods".into(),
        };
        assert_eq!(
            rename.statements(&Plain),
            ["ALTER TABLE `shop`.`items` RENAME TO `shop`.`goods`"]
        );
        assert_eq!(rename.confirmation(), None);
        let copy = Operation::CopyTable {
            database: "shop".into(),
            table: "items".into(),
            name: "items_copy".into(),
            data: false,
            columns: Vec::new(),
            create: String::new(),
        };
        assert_eq!(
            copy.statements(&Plain),
            ["CREATE TABLE `shop`.`items_copy` AS SELECT * FROM `shop`.`items` WHERE 1 = 0"]
        );
        let routine: Operation = serde_json::from_str(
            r#"{"kind":"dropRoutine","database":"shop","name":"total","function":true}"#,
        )
        .unwrap();
        assert_eq!(routine.statements(&Plain), ["DROP FUNCTION `shop`.`total`"]);
    }
}
