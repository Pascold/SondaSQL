//! Tables, sequences and types as the catalog describes them, and the
//! statements that make them again: SQL Server has none that shows them.

use sondasql_core::namespace;
use sondasql_core::{ColumnInfo, ForeignKeyInfo, IndexInfo};

use crate::sql::{qualified, quote, text_literal};

/// A column.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ColumnDef {
    pub name: String,
    /// The type as a statement writes it, such as `nvarchar(50)`.
    pub data_type: String,
    pub nullable: bool,
    /// Seed and increment.
    pub identity: Option<(String, String)>,
    /// The expression of a computed column.
    pub computed: Option<String>,
    pub persisted: bool,
    /// The default and the name of its constraint, unless the server chose
    /// that.
    pub default: Option<(String, Option<String>)>,
    /// Only if it is not that of the database.
    pub collation: Option<String>,
    /// `GENERATED ALWAYS AS ROW START` and such words.
    pub generated: String,
    /// `SPARSE`, `ROWGUIDCOL`, `MASKED WITH (…)`, each where it goes.
    pub options: String,
    pub comment: String,
}

impl ColumnDef {
    fn rowversion(&self) -> bool {
        self.data_type == "timestamp" || self.data_type == "rowversion"
    }

    pub(crate) fn info(&self) -> ColumnInfo {
        let mut extra = if let Some(expression) = &self.computed {
            let kind = if self.persisted { "STORED" } else { "VIRTUAL" };
            format!("GENERATED ALWAYS AS {} {kind}", in_parentheses(expression))
        } else if let Some((seed, step)) = &self.identity {
            format!("identity({seed},{step})")
        } else if self.rowversion() {
            "rowversion".to_owned()
        } else {
            self.generated.clone()
        };
        if !self.options.is_empty() {
            extra = format!("{extra} {}", self.options).trim_start().to_owned();
        }
        ColumnInfo {
            name: self.name.clone(),
            data_type: self.data_type.clone(),
            nullable: self.nullable,
            default: self.default.as_ref().map(|(value, _)| value.clone()),
            extra,
            collation: self.collation.clone(),
            comment: self.comment.clone(),
        }
    }

    /// As `CREATE TABLE` writes it. A table type has no names of
    /// constraints.
    pub(crate) fn sql(&self, names: bool) -> String {
        let mut out = quote(&self.name);
        if let Some(expression) = &self.computed {
            out.push_str(&format!(" AS {}", in_parentheses(expression)));
            if self.persisted {
                out.push_str(" PERSISTED");
                if !self.nullable {
                    out.push_str(" NOT NULL");
                }
            }
            return out;
        }
        out.push_str(&format!(" {}", self.data_type));
        if let Some(collation) = &self.collation {
            out.push_str(&format!(" COLLATE {collation}"));
        }
        if !self.options.is_empty() {
            out.push_str(&format!(" {}", self.options));
        }
        if !self.generated.is_empty() {
            out.push_str(&format!(" {}", self.generated));
        }
        if let Some((seed, step)) = &self.identity {
            out.push_str(&format!(" IDENTITY({seed},{step})"));
        }
        out.push_str(if self.nullable { " NULL" } else { " NOT NULL" });
        if let Some((value, name)) = &self.default {
            if let Some(name) = name.as_ref().filter(|_| names) {
                out.push_str(&format!(" CONSTRAINT {}", quote(name)));
            }
            out.push_str(&format!(" DEFAULT {value}"));
        }
        out
    }
}

pub(crate) fn in_parentheses(expression: &str) -> String {
    let expression = expression.trim();
    if expression.starts_with('(') && crate::sql::closes_at_end(expression) {
        expression.to_owned()
    } else {
        format!("({expression})")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum IndexKind {
    Primary,
    /// A `UNIQUE` constraint.
    Constraint,
    #[default]
    Index,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IndexDef {
    /// Empty for a constraint the server named, in a dump.
    pub name: String,
    pub kind: IndexKind,
    pub unique: bool,
    /// As in `sys.indexes`: 1 clustered, 2 not, 3 XML, 4 spatial, 5 and 6
    /// columnstore, 7 hash.
    pub storage: u8,
    /// Columns, and whether they go down.
    pub keys: Vec<(String, bool)>,
    pub included: Vec<String>,
    pub filter: String,
    /// What goes into `WITH (…)`.
    pub options: Vec<String>,
    /// XML: `PRIMARY`, or `USING XML INDEX … FOR …`; spatial: what follows
    /// the column.
    pub special: String,
    pub disabled: bool,
}

impl IndexDef {
    pub(crate) fn method(&self) -> &'static str {
        match self.storage {
            1 => "CLUSTERED",
            2 => "NONCLUSTERED",
            3 => "XML",
            4 => "SPATIAL",
            5 => "CLUSTERED COLUMNSTORE",
            6 => "NONCLUSTERED COLUMNSTORE",
            7 => "NONCLUSTERED HASH",
            _ => "INDEX",
        }
    }

    fn rowstore(&self) -> bool {
        matches!(self.storage, 1 | 2)
    }

    /// What it has besides its key, as the designer and the structure show
    /// it.
    fn rest(&self) -> String {
        let mut out = String::new();
        if !self.included.is_empty() && self.storage != 5 && self.storage != 6 {
            out.push_str(&format!(" INCLUDE ({})", names(&self.included)));
        }
        if !self.filter.is_empty() {
            out.push_str(&format!(" WHERE {}", self.filter));
        }
        if !self.options.is_empty() {
            out.push_str(&format!(" WITH ({})", self.options.join(", ")));
        }
        out
    }

    pub(crate) fn info(&self) -> IndexInfo {
        let mut method = self.method().to_owned();
        if self.rowstore() {
            method.push_str(&self.rest());
        }
        if self.disabled {
            method.push_str(" DISABLED");
        }
        let columns = if self.keys.is_empty() {
            self.included.clone()
        } else {
            self.keys.iter().map(|(name, _)| name.clone()).collect()
        };
        IndexInfo {
            name: self.name.clone(),
            primary: self.kind == IndexKind::Primary,
            unique: self.unique,
            method,
            columns,
        }
    }

    fn key_list(&self) -> String {
        self.keys
            .iter()
            .map(|(name, down)| format!("{}{}", quote(name), if *down { " DESC" } else { "" }))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The key as a constraint in `CREATE TABLE`.
    pub(crate) fn constraint(&self) -> String {
        let name = if self.name.is_empty() {
            String::new()
        } else {
            format!("CONSTRAINT {} ", quote(&self.name))
        };
        let word = if self.kind == IndexKind::Primary {
            "PRIMARY KEY"
        } else {
            "UNIQUE"
        };
        format!(
            "{name}{word} {} ({}){}",
            self.method(),
            self.key_list(),
            self.rest()
        )
    }

    /// `CREATE INDEX` on `target`, a quoted name.
    pub(crate) fn create(&self, target: &str) -> String {
        let name = quote(&self.name);
        match self.storage {
            3 if self.special == "PRIMARY" => {
                format!(
                    "CREATE PRIMARY XML INDEX {name} ON {target} ({})",
                    self.key_list()
                )
            }
            3 => format!(
                "CREATE XML INDEX {name} ON {target} ({}) {}",
                self.key_list(),
                self.special
            ),
            4 => format!(
                "CREATE SPATIAL INDEX {name} ON {target} ({}) {}",
                self.key_list(),
                self.special
            ),
            5 => format!(
                "CREATE CLUSTERED COLUMNSTORE INDEX {name} ON {target}{}",
                self.rest()
            ),
            6 => format!(
                "CREATE NONCLUSTERED COLUMNSTORE INDEX {name} ON {target} ({}){}",
                names(&self.included),
                self.rest()
            ),
            _ => format!(
                "CREATE {}{} INDEX {name} ON {target} ({}){}",
                if self.unique { "UNIQUE " } else { "" },
                self.method(),
                self.key_list(),
                self.rest()
            ),
        }
    }
}

pub(crate) fn names(list: &[String]) -> String {
    list.iter().map(|n| quote(n)).collect::<Vec<_>>().join(", ")
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct KeyDef {
    pub name: String,
    pub columns: Vec<String>,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
    /// The server chose the name.
    pub named_by_server: bool,
    pub disabled: bool,
    pub not_trusted: bool,
}

impl KeyDef {
    pub(crate) fn info(&self, database: &str) -> ForeignKeyInfo {
        ForeignKeyInfo {
            name: self.name.clone(),
            columns: self.columns.clone(),
            referenced_database: namespace::join(database, &self.ref_schema),
            referenced_table: self.ref_table.clone(),
            referenced_columns: self.ref_columns.clone(),
            on_update: self.on_update.clone(),
            on_delete: self.on_delete.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CheckDef {
    pub name: String,
    pub definition: String,
    pub named_by_server: bool,
    pub disabled: bool,
    pub not_trusted: bool,
}

/// A table with all its parts.
#[derive(Debug, Clone, Default)]
pub(crate) struct TableDef {
    pub schema: String,
    pub name: String,
    pub columns: Vec<ColumnDef>,
    pub indexes: Vec<IndexDef>,
    pub checks: Vec<CheckDef>,
    pub keys: Vec<KeyDef>,
    /// The columns of `PERIOD FOR SYSTEM_TIME`.
    pub period: Option<(String, String)>,
    /// What goes into `WITH (…)` after the columns.
    pub options: Vec<String>,
    /// ` AS NODE` or ` AS EDGE`.
    pub graph: String,
    pub comment: String,
}

/// A description, which SQL Server keeps as an extended property.
pub(crate) fn describe(schema: &str, table: &str, column: Option<&str>, text: &str) -> String {
    let column = column.map_or_else(String::new, |c| format!(", N'COLUMN', {}", text_literal(c)));
    format!(
        "EXEC sys.sp_addextendedproperty N'MS_Description', {}, N'SCHEMA', {}, N'TABLE', {}{column}",
        text_literal(text),
        text_literal(schema),
        text_literal(table)
    )
}

impl TableDef {
    /// The statements that make the table. In a `dump` constraints with a
    /// name the server chose get a new one.
    pub(crate) fn create(&self, dump: bool) -> String {
        let target = qualified(&self.schema, &self.name);
        let constraint = |name: &str, by_server: bool| {
            if dump && by_server {
                String::new()
            } else {
                format!("CONSTRAINT {} ", quote(name))
            }
        };
        let mut parts: Vec<String> = self.columns.iter().map(|c| c.sql(true)).collect();
        if let Some((from, to)) = &self.period {
            parts.push(format!(
                "PERIOD FOR SYSTEM_TIME ({}, {})",
                quote(from),
                quote(to)
            ));
        }
        let (constraints, indexes): (Vec<_>, Vec<_>) = self
            .indexes
            .iter()
            .partition(|i| i.kind != IndexKind::Index);
        parts.extend(constraints.iter().map(|i| i.constraint()));
        // A check that old rows break comes after them.
        let (late, checks): (Vec<_>, Vec<_>) = self
            .checks
            .iter()
            .partition(|c| c.disabled || c.not_trusted);
        for check in checks {
            parts.push(format!(
                "{}CHECK {}",
                constraint(&check.name, check.named_by_server),
                in_parentheses(&check.definition)
            ));
        }
        let options = if self.options.is_empty() {
            String::new()
        } else {
            format!("\nWITH ({})", self.options.join(", "))
        };
        let mut out = vec![format!(
            "CREATE TABLE {target} (\n  {}\n){}{options}",
            parts.join(",\n  "),
            self.graph
        )];
        for index in indexes {
            out.push(index.create(&target));
            if index.disabled {
                out.push(format!(
                    "ALTER INDEX {} ON {target} DISABLE",
                    quote(&index.name)
                ));
            }
        }
        if !self.comment.is_empty() {
            out.push(describe(&self.schema, &self.name, None, &self.comment));
        }
        for column in self.columns.iter().filter(|c| !c.comment.is_empty()) {
            out.push(describe(
                &self.schema,
                &self.name,
                Some(&column.name),
                &column.comment,
            ));
        }
        for check in late {
            out.push(format!(
                "ALTER TABLE {target} WITH NOCHECK ADD {}CHECK {}",
                constraint(&check.name, check.named_by_server && !check.disabled),
                in_parentheses(&check.definition)
            ));
            if check.disabled {
                out.push(format!(
                    "ALTER TABLE {target} NOCHECK CONSTRAINT {}",
                    quote(&check.name)
                ));
            }
        }
        for key in &self.keys {
            let untrusted = key.disabled || key.not_trusted;
            out.push(format!(
                "ALTER TABLE {target} {}ADD {}{}",
                if untrusted { "WITH NOCHECK " } else { "" },
                constraint(&key.name, key.named_by_server && !key.disabled),
                foreign_key(key)
            ));
            if key.disabled {
                out.push(format!(
                    "ALTER TABLE {target} NOCHECK CONSTRAINT {}",
                    quote(&key.name)
                ));
            }
        }
        out.join(";\n")
    }
}

/// `FOREIGN KEY … REFERENCES …` with its rules.
pub(crate) fn foreign_key(key: &KeyDef) -> String {
    let mut sql = format!(
        "FOREIGN KEY ({}) REFERENCES {} ({})",
        names(&key.columns),
        qualified(&key.ref_schema, &key.ref_table),
        names(&key.ref_columns)
    );
    for (word, rule) in [("DELETE", &key.on_delete), ("UPDATE", &key.on_update)] {
        let rule = rule.trim();
        if !rule.is_empty() && !rule.eq_ignore_ascii_case("NO ACTION") {
            sql.push_str(&format!(" ON {word} {rule}"));
        }
    }
    sql
}

/// The statements of a table as a dump writes them at once, and those for
/// after the rows: foreign keys, and checks that rows may break.
pub(crate) fn defer_in_dump(create: &str) -> (String, Vec<String>) {
    let (later, now): (Vec<String>, Vec<String>) = sondasql_core::sql::tsql::statements(create)
        .into_iter()
        .partition(|s| s.starts_with("ALTER TABLE "));
    (now.join(";\n"), later)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, data_type: &str) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            data_type: data_type.into(),
            ..ColumnDef::default()
        }
    }

    fn orders() -> TableDef {
        TableDef {
            schema: "sales".into(),
            name: "or]ders".into(),
            columns: vec![
                ColumnDef {
                    identity: Some(("1".into(), "5".into())),
                    ..column("id", "int")
                },
                ColumnDef {
                    nullable: true,
                    default: Some(("(N'a;b')".into(), Some("DF_note".into()))),
                    collation: Some("Polish_CI_AS".into()),
                    comment: "it's".into(),
                    ..column("note", "nvarchar(50)")
                },
                ColumnDef {
                    computed: Some("([id]*(2))".into()),
                    persisted: true,
                    ..column("twice", "int")
                },
            ],
            indexes: vec![
                IndexDef {
                    name: "PK_orders".into(),
                    kind: IndexKind::Primary,
                    unique: true,
                    storage: 1,
                    keys: vec![("id".into(), false)],
                    ..IndexDef::default()
                },
                IndexDef {
                    name: "ix".into(),
                    unique: true,
                    storage: 2,
                    keys: vec![("note".into(), true)],
                    included: vec!["twice".into()],
                    filter: "([note] IS NOT NULL)".into(),
                    options: vec!["FILLFACTOR = 80".into()],
                    ..IndexDef::default()
                },
            ],
            checks: vec![CheckDef {
                name: "CK__1".into(),
                definition: "([id]>(0))".into(),
                named_by_server: true,
                ..CheckDef::default()
            }],
            keys: vec![KeyDef {
                name: "FK_c".into(),
                columns: vec!["id".into()],
                ref_schema: "dbo".into(),
                ref_table: "c".into(),
                ref_columns: vec!["id".into()],
                on_delete: "CASCADE".into(),
                on_update: "NO ACTION".into(),
                ..KeyDef::default()
            }],
            ..TableDef::default()
        }
    }

    #[test]
    fn a_table_with_everything() {
        let sql = orders().create(true);
        assert_eq!(
            sql,
            "CREATE TABLE [sales].[or]]ders] (\n  [id] int IDENTITY(1,5) NOT NULL,\n  \
             [note] nvarchar(50) COLLATE Polish_CI_AS NULL CONSTRAINT [DF_note] DEFAULT (N'a;b'),\n  \
             [twice] AS ([id]*(2)) PERSISTED NOT NULL,\n  \
             CONSTRAINT [PK_orders] PRIMARY KEY CLUSTERED ([id]),\n  \
             CHECK ([id]>(0))\n);\n\
             CREATE UNIQUE NONCLUSTERED INDEX [ix] ON [sales].[or]]ders] ([note] DESC) \
             INCLUDE ([twice]) WHERE ([note] IS NOT NULL) WITH (FILLFACTOR = 80);\n\
             EXEC sys.sp_addextendedproperty N'MS_Description', N'it''s', N'SCHEMA', N'sales', \
             N'TABLE', N'or]ders', N'COLUMN', N'note';\n\
             ALTER TABLE [sales].[or]]ders] ADD CONSTRAINT [FK_c] FOREIGN KEY ([id]) \
             REFERENCES [dbo].[c] ([id]) ON DELETE CASCADE"
        );
        let (now, later) = defer_in_dump(&sql);
        assert!(now.ends_with("N'note'"), "{now}");
        assert_eq!(later.len(), 1);
        // What is shown keeps the name.
        assert!(orders()
            .create(false)
            .contains("CONSTRAINT [CK__1] CHECK ([id]>(0))"));
    }

    #[test]
    fn columns_that_cannot_be_written() {
        let table = orders();
        assert!(table.columns[2].info().is_generated());
        assert!(column("v", "timestamp").info().is_generated());
        let period = ColumnDef {
            generated: "GENERATED ALWAYS AS ROW START".into(),
            ..column("v", "datetime2(7)")
        };
        assert!(period.info().is_generated());
        assert!(!table.columns[0].info().is_generated());
        assert_eq!(table.columns[0].info().extra, "identity(1,5)");
    }

    #[test]
    fn a_check_rows_may_break_comes_later() {
        let mut table = orders();
        table.checks[0].disabled = true;
        let (now, later) = defer_in_dump(&table.create(true));
        assert!(!now.contains("CHECK"));
        assert_eq!(later.len(), 3);
        assert!(later[0].contains("WITH NOCHECK ADD CONSTRAINT [CK__1] CHECK"));
        assert!(later[1].ends_with("NOCHECK CONSTRAINT [CK__1]"));
    }

    #[test]
    fn parentheses_are_not_doubled() {
        assert_eq!(in_parentheses("(a)"), "(a)");
        assert_eq!(in_parentheses("(a)+(b)"), "((a)+(b))");
        assert_eq!(in_parentheses("(N')')"), "(N')')");
    }
}
