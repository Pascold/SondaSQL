//! A table as the table designer edits it: columns, indexes, foreign keys
//! and options. A driver reads it from the `CREATE` statement of a table
//! and writes the statements that make a new one or change an old one
//! (see [`crate::edit::Dialect::parse_table`]).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// A whole table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TableDesign {
    pub name: String,
    pub columns: Vec<ColumnDesign>,
    pub indexes: Vec<IndexDesign>,
    pub foreign_keys: Vec<ForeignKeyDesign>,
    pub options: TableOptions,
    /// Parts of the table the designer does not edit, such as `CHECK`
    /// constraints, as the server wrote them; a new table keeps them.
    pub other_definitions: Vec<String>,
    /// The statements that make the triggers of the table, where a change
    /// that rebuilds it makes them again (SQLite).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<String>,
}

/// Options after the column list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TableOptions {
    /// Empty for the server's default.
    pub engine: String,
    pub charset: String,
    pub collation: String,
    pub comment: String,
    /// Other options as written (`ROW_FORMAT=…`, partitions); a new table
    /// keeps them, a change leaves them alone.
    pub other: String,
}

/// A column. `original` is its name in the table as loaded, `None` for a
/// new column.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ColumnDesign {
    pub original: Option<String>,
    pub name: String,
    /// Lower case, without length: `varchar`, `decimal`, `enum`.
    pub data_type: String,
    /// What goes in the parentheses: `50`, `10,2`, `'a','b'`; empty for none.
    pub length: String,
    pub unsigned: bool,
    pub zerofill: bool,
    pub charset: String,
    pub collation: String,
    pub nullable: bool,
    pub default: DefaultValue,
    pub auto_increment: bool,
    /// `ON UPDATE` expression, such as `CURRENT_TIMESTAMP`; empty for none.
    pub on_update: String,
    pub comment: String,
    /// The rest of the definition as written, such as `GENERATED ALWAYS AS
    /// (…) VIRTUAL` or `INVISIBLE`.
    pub extra: String,
}

/// The default of a column.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum DefaultValue {
    #[default]
    None,
    Null,
    /// A value, quoted when written.
    Text(String),
    /// An expression written as it is: `CURRENT_TIMESTAMP`, `0`, `(uuid())`.
    Expression(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IndexKind {
    Primary,
    Unique,
    #[default]
    Index,
    Fulltext,
    Spatial,
}

/// An index; `original` is its name as loaded (`PRIMARY` for the primary
/// key), `None` for a new one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IndexDesign {
    pub original: Option<String>,
    pub kind: IndexKind,
    /// Empty for the primary key.
    pub name: String,
    pub columns: Vec<IndexColumn>,
    /// The rest as written, such as `USING BTREE` or `COMMENT '…'`.
    pub extra: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IndexColumn {
    /// A column name, or an expression in parentheses.
    pub name: String,
    /// Prefix length, such as `10`; empty for the whole value.
    pub length: String,
    pub descending: bool,
}

/// A foreign key; `original` is its name as loaded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ForeignKeyDesign {
    pub original: Option<String>,
    pub name: String,
    pub columns: Vec<String>,
    /// Empty for the database of the table.
    pub ref_database: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    /// `RESTRICT`, `CASCADE`, `SET NULL`, `NO ACTION`; empty for the default.
    pub on_delete: String,
    pub on_update: String,
}

/// Something that keeps a design from being saved: a text key with its
/// placeholders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DesignProblem {
    pub key: &'static str,
    pub args: BTreeMap<&'static str, String>,
}

impl DesignProblem {
    pub fn new(key: &'static str, args: &[(&'static str, &str)]) -> Self {
        Self {
            key,
            args: args.iter().map(|(k, v)| (*k, (*v).to_owned())).collect(),
        }
    }
}

/// What has to be fixed before `design` can be saved.
pub fn problems(design: &TableDesign) -> Vec<DesignProblem> {
    let mut out = Vec::new();
    if design.name.trim().is_empty() {
        out.push(DesignProblem::new("design.problem_table_name", &[]));
    }
    if design.columns.is_empty() {
        out.push(DesignProblem::new("design.problem_no_columns", &[]));
    }
    let mut names = BTreeSet::new();
    for (k, column) in design.columns.iter().enumerate() {
        let number = (k + 1).to_string();
        let name = column.name.trim();
        if name.is_empty() {
            out.push(DesignProblem::new(
                "design.problem_column_name",
                &[("number", &number)],
            ));
        } else if !names.insert(name.to_lowercase()) {
            out.push(DesignProblem::new(
                "design.problem_column_twice",
                &[("name", name)],
            ));
        }
        if column.data_type.trim().is_empty() {
            out.push(DesignProblem::new(
                "design.problem_column_type",
                &[("name", if name.is_empty() { &number } else { name })],
            ));
        }
    }
    let primaries = design
        .indexes
        .iter()
        .filter(|i| i.kind == IndexKind::Primary)
        .count();
    if primaries > 1 {
        out.push(DesignProblem::new("design.problem_two_primary", &[]));
    }
    let known = |name: &str| name.starts_with('(') || names.contains(&name.trim().to_lowercase());
    let mut index_names = BTreeSet::new();
    for index in &design.indexes {
        let shown = if index.kind == IndexKind::Primary {
            "PRIMARY".to_owned()
        } else {
            index.name.trim().to_owned()
        };
        if index.kind != IndexKind::Primary
            && !shown.is_empty()
            && !index_names.insert(shown.to_lowercase())
        {
            out.push(DesignProblem::new(
                "design.problem_index_twice",
                &[("name", &shown)],
            ));
        }
        if index.columns.is_empty() {
            out.push(DesignProblem::new(
                "design.problem_index_columns",
                &[("name", &shown)],
            ));
        }
        for column in &index.columns {
            if !known(&column.name) {
                out.push(DesignProblem::new(
                    "design.problem_index_unknown",
                    &[("name", &shown), ("column", &column.name)],
                ));
            }
        }
    }
    for key in &design.foreign_keys {
        let shown = key.name.trim();
        if key.columns.is_empty() || key.ref_table.trim().is_empty() || key.ref_columns.is_empty() {
            out.push(DesignProblem::new(
                "design.problem_fk_incomplete",
                &[("name", shown)],
            ));
        } else if key.columns.len() != key.ref_columns.len() {
            out.push(DesignProblem::new(
                "design.problem_fk_count",
                &[("name", shown)],
            ));
        }
        for column in &key.columns {
            if !known(column) {
                out.push(DesignProblem::new(
                    "design.problem_fk_unknown",
                    &[("name", shown), ("column", column)],
                ));
            }
        }
    }
    out
}

/// Old column name → new name, for the columns that were renamed.
pub fn renames(design: &TableDesign) -> BTreeMap<String, String> {
    design
        .columns
        .iter()
        .filter_map(|c| {
            c.original
                .as_ref()
                .filter(|o| **o != c.name)
                .map(|o| (o.clone(), c.name.clone()))
        })
        .collect()
}

/// `source` as a change of `target`: the design that makes `target` look
/// like `source` (a table of another database or server), under the name
/// of `target`. Columns, indexes and foreign keys with the same name are
/// changed in place; the others are added or dropped.
pub fn aligned(source: &TableDesign, target: &TableDesign) -> TableDesign {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let mut design = source.clone();
    design.name = target.name.clone();
    for column in &mut design.columns {
        column.original = target
            .columns
            .iter()
            .find(|c| same(&c.name, &column.name))
            .map(|c| c.name.clone());
    }
    for index in &mut design.indexes {
        index.original = target
            .indexes
            .iter()
            .find(|i| {
                (index.kind == IndexKind::Primary && i.kind == IndexKind::Primary)
                    || (index.kind != IndexKind::Primary && same(&i.name, &index.name))
            })
            .map(|i| i.original.clone().unwrap_or_else(|| i.name.clone()));
    }
    for key in &mut design.foreign_keys {
        key.original = target
            .foreign_keys
            .iter()
            .find(|k| same(&k.name, &key.name))
            .map(|k| k.name.clone());
    }
    // Triggers belong to the table that is changed.
    design.triggers = target.triggers.clone();
    design
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str) -> ColumnDesign {
        ColumnDesign {
            name: name.into(),
            data_type: "int".into(),
            ..ColumnDesign::default()
        }
    }

    #[test]
    fn a_source_is_aligned_with_its_target() {
        let loaded = |c: ColumnDesign| ColumnDesign {
            original: Some(c.name.clone()),
            ..c
        };
        let source = TableDesign {
            name: "orders".into(),
            columns: vec![
                loaded(column("id")),
                loaded(column("Total")),
                loaded(column("note")),
            ],
            indexes: vec![IndexDesign {
                original: Some("PRIMARY".into()),
                kind: IndexKind::Primary,
                ..IndexDesign::default()
            }],
            ..TableDesign::default()
        };
        let target = TableDesign {
            name: "orders_copy".into(),
            columns: vec![
                loaded(column("id")),
                loaded(column("total")),
                loaded(column("old")),
            ],
            indexes: vec![IndexDesign {
                original: Some("PRIMARY".into()),
                kind: IndexKind::Primary,
                ..IndexDesign::default()
            }],
            triggers: vec!["CREATE TRIGGER t …".into()],
            ..TableDesign::default()
        };
        let design = aligned(&source, &target);
        assert_eq!(design.name, "orders_copy");
        let originals: Vec<Option<&str>> = design
            .columns
            .iter()
            .map(|c| c.original.as_deref())
            .collect();
        // `Total` is `total` renamed; `note` is new; `old` is dropped.
        assert_eq!(originals, [Some("id"), Some("total"), None]);
        assert_eq!(design.indexes[0].original.as_deref(), Some("PRIMARY"));
        assert_eq!(design.triggers, target.triggers);
    }

    #[test]
    fn problems_of_a_design() {
        let mut design = TableDesign {
            name: "t".into(),
            columns: vec![column("id"), column("ID"), ColumnDesign::default()],
            indexes: vec![
                IndexDesign {
                    kind: IndexKind::Primary,
                    columns: vec![IndexColumn {
                        name: "id".into(),
                        ..IndexColumn::default()
                    }],
                    ..IndexDesign::default()
                },
                IndexDesign {
                    name: "k".into(),
                    columns: vec![IndexColumn {
                        name: "nope".into(),
                        ..IndexColumn::default()
                    }],
                    ..IndexDesign::default()
                },
            ],
            ..TableDesign::default()
        };
        let keys: Vec<&str> = problems(&design).iter().map(|p| p.key).collect();
        assert_eq!(
            keys,
            [
                "design.problem_column_twice",
                "design.problem_column_name",
                "design.problem_column_type",
                "design.problem_index_unknown",
            ]
        );
        design.columns.truncate(1);
        design.indexes.truncate(1);
        assert!(problems(&design).is_empty());
        design.name.clear();
        assert_eq!(problems(&design)[0].key, "design.problem_table_name");
    }

    /// Every problem has its text in both languages.
    #[test]
    fn problems_have_texts() {
        let source = include_str!("design.rs");
        for (pos, _) in source.match_indices("\"design.problem_") {
            let key = &source[pos + 1..pos + 1 + source[pos + 1..].find('"').unwrap()];
            if key.ends_with('_') {
                continue;
            }
            for language in [crate::config::Language::En, crate::config::Language::Pl] {
                assert!(crate::i18n::text(language, key).is_some(), "{key}");
            }
        }
    }

    #[test]
    fn renamed_columns() {
        let mut renamed = column("title");
        renamed.original = Some("name".into());
        let mut kept = column("id");
        kept.original = Some("id".into());
        let design = TableDesign {
            columns: vec![kept, renamed, column("new")],
            ..TableDesign::default()
        };
        assert_eq!(
            renames(&design),
            BTreeMap::from([("name".into(), "title".into())])
        );
    }

    #[test]
    fn defaults_as_json() {
        let json = serde_json::to_string(&DefaultValue::Text("a".into())).unwrap();
        assert_eq!(json, r#"{"kind":"text","value":"a"}"#);
        let back: DefaultValue = serde_json::from_str(r#"{"kind":"none"}"#).unwrap();
        assert_eq!(back, DefaultValue::None);
    }
}
