//! Statements for edited rows: `UPDATE`, `INSERT` and `DELETE` of one row
//! each, found by its primary key.

use std::collections::{BTreeMap, BTreeSet};

use crate::table_guess::ColumnKind;
use crate::{ResultSet, Value};

/// A round length for texts of up to `chars` characters.
pub fn roomy(chars: usize) -> usize {
    let round = [50, 100, 255, 500, 1000].into_iter().find(|n| *n >= chars);
    round.unwrap_or(chars)
}

/// How a database writes names and values in SQL.
pub trait Dialect: Send + Sync {
    /// `name` as a quoted identifier.
    fn quote_identifier(&self, name: &str) -> String;

    /// `value` as an SQL literal.
    fn literal(&self, value: &Value) -> String;

    /// The end of a `SELECT` that keeps others from changing its rows until
    /// the transaction ends.
    fn lock_rows(&self) -> &'static str {
        " FOR UPDATE"
    }

    /// A `SELECT` that reads `columns` of `target` where `condition` and
    /// keeps others from changing these rows until the transaction ends.
    fn locking_select(&self, columns: &str, target: &str, condition: &str) -> String {
        format!(
            "SELECT {columns} FROM {target} WHERE {condition}{}",
            self.lock_rows()
        )
    }

    /// What ends a statement in a script.
    fn statement_end(&self) -> &'static str {
        ";"
    }

    /// How many rows one `INSERT` can take.
    fn rows_per_insert(&self) -> usize {
        usize::MAX
    }

    /// Tables in a dump are named with their schema, as the database has no
    /// setting for the one a script works in.
    fn dump_names_schema(&self) -> bool {
        false
    }

    /// The statements before and after an `INSERT` into `written` (empty:
    /// all columns), if the server takes values for its counter only then.
    fn identity_insert(
        &self,
        _database: &str,
        _table: &str,
        _columns: &[crate::ColumnInfo],
        _written: &[String],
    ) -> Option<(String, String)> {
        None
    }

    /// The statement that drops a database.
    fn drop_database(&self, database: &str) -> String {
        format!("DROP DATABASE {}", self.quote_identifier(database))
    }

    /// The start and the end of a `SELECT` of the first `rows` rows.
    fn first_rows(&self, rows: u32) -> (String, String) {
        (String::new(), format!("\nLIMIT {rows}"))
    }

    /// The server can search with regular expressions.
    fn search_regex(&self) -> bool {
        true
    }

    /// `name` in `database` (a namespace where databases have schemas),
    /// quoted for a statement.
    fn qualify(&self, database: &str, name: &str) -> String {
        format!(
            "{}.{}",
            self.quote_identifier(database),
            self.quote_identifier(name)
        )
    }

    /// What comes between the columns and `VALUES` of an `INSERT`, so
    /// values reach identity columns (`OVERRIDING SYSTEM VALUE`).
    fn insert_overriding(&self) -> &'static str {
        ""
    }

    /// What follows the table in an `INSERT` of a row with nothing but
    /// default values.
    fn insert_defaults(&self) -> &'static str {
        "DEFAULT VALUES"
    }

    /// What follows the rows of an `INSERT` of `mode`, such as
    /// `ON CONFLICT DO NOTHING`.
    fn insert_suffix(&self, _mode: crate::csv_import::InsertMode) -> &'static str {
        ""
    }

    /// The `CREATE` statement of a table as a dump writes it at once, and
    /// the statements it writes after all rows (foreign keys, counters).
    fn defer_in_dump(&self, create: &str) -> (String, Vec<String>) {
        (create.to_owned(), Vec::new())
    }

    /// The statement a dump writes before making an object again.
    fn drop_if_exists(&self, kind: crate::ObjectKind, name: &str) -> String {
        let word = match kind {
            crate::ObjectKind::Table => "TABLE",
            crate::ObjectKind::View => "VIEW",
            crate::ObjectKind::Procedure => "PROCEDURE",
            crate::ObjectKind::Function => "FUNCTION",
            crate::ObjectKind::Trigger => "TRIGGER",
            crate::ObjectKind::Event => "EVENT",
            crate::ObjectKind::Sequence => "SEQUENCE",
            crate::ObjectKind::Type => "TYPE",
            crate::ObjectKind::Extension => "EXTENSION",
        };
        format!("DROP {word} IF EXISTS {}", self.quote_identifier(name))
    }

    /// The same for an object of `database`, for databases whose dumps name
    /// the schema.
    fn drop_in_dump(&self, _database: &str, kind: crate::ObjectKind, name: &str) -> String {
        self.drop_if_exists(kind, name)
    }

    /// The statement that deletes every row of a table.
    fn empty_table(&self, database: &str, table: &str) -> String {
        format!("TRUNCATE TABLE {}", self.qualify(database, table))
    }

    /// The statement that drops an object of `kind`.
    fn drop_object(&self, kind: crate::ObjectKind, database: &str, name: &str) -> String {
        let word = match kind {
            crate::ObjectKind::Table => "TABLE",
            crate::ObjectKind::View => "VIEW",
            crate::ObjectKind::Procedure => "PROCEDURE",
            crate::ObjectKind::Function => "FUNCTION",
            crate::ObjectKind::Trigger => "TRIGGER",
            crate::ObjectKind::Event => "EVENT",
            crate::ObjectKind::Sequence => "SEQUENCE",
            crate::ObjectKind::Type => "TYPE",
            crate::ObjectKind::Extension => "EXTENSION",
        };
        format!("DROP {word} {}", self.qualify(database, name))
    }

    /// The statements a dump writes to make its database and use it, if
    /// the database type has them.
    fn create_and_use(&self, database: &str) -> Option<String> {
        let name = self.quote_identifier(database);
        Some(format!(
            "CREATE DATABASE IF NOT EXISTS {name};
USE {name};
"
        ))
    }

    /// How scripts are split into statements and colored.
    fn syntax(&self) -> crate::sql::SqlSyntax {
        crate::sql::SqlSyntax::MySql
    }

    /// The words that show the plan of a statement (Ctrl+E).
    fn explain(&self) -> &'static str {
        "EXPLAIN"
    }

    /// Appended to `UPDATE` and `DELETE`, so a statement can never change
    /// more than one row (`LIMIT 1` in MariaDB and MySQL).
    fn single_row_suffix(&self) -> &'static str {
        ""
    }

    /// Written at the start of a dump, for example to switch off foreign key
    /// checks while it loads.
    fn dump_prologue(&self) -> String {
        String::new()
    }

    /// How to tell whether two connections reach the same place: a
    /// statement that takes a lock with the number `key`, and one that
    /// tells another connection, with 1, that it is taken. `None` where a
    /// connection is a file.
    fn lock_probe(&self, _key: u64) -> Option<(String, String)> {
        None
    }

    /// A query for the collations that the tables and routines of
    /// `database` use, as rows of name, collation, and 1 for a routine.
    /// `None` where servers do not differ in them.
    fn collations_used(&self, _database: &str) -> Option<String> {
        None
    }

    /// Queries for the code in `database` that can name a collation, such as
    /// that of views, as rows of name, code, and 1 for what is copied with
    /// the routines. An older server may not know each of them.
    fn code_with_collations(&self, _database: &str) -> Vec<String> {
        Vec::new()
    }

    /// A query that fails on a server without this collation.
    fn collation_probe(&self, _collation: &str) -> String {
        String::new()
    }

    /// Collations to use on a server that does not have `collation`, the
    /// most similar first; the server may not have all of them.
    fn similar_collations(&self, _collation: &str) -> Vec<String> {
        Vec::new()
    }

    /// What the connection of a dump runs before it reads.
    fn dump_session(&self) -> &'static [&'static str] {
        &[]
    }

    /// Written before the views and routines of a dump.
    fn dump_code_prologue(&self) -> String {
        String::new()
    }

    /// Defaults and checks of tables may call functions of the database.
    fn tables_use_functions(&self) -> bool {
        false
    }

    /// Written at the end of a dump.
    fn dump_epilogue(&self) -> String {
        String::new()
    }

    /// The name of a routine as the comment above it in a dump shows it.
    fn routine_label(&self, name: &str) -> String {
        self.quote_identifier(name)
    }

    /// The value `text` stands for in a column of `type_name`: bytes as this
    /// program writes them (`0x…`) in a binary column, else the text, which
    /// the server converts.
    fn typed_value(&self, type_name: &str, text: String) -> Value {
        typed_bytes(is_binary_type(type_name), text)
    }

    /// The `CREATE` statement of a procedure or function as the database's
    /// client reads it in a script.
    fn routine_in_script(&self, create: &str) -> String {
        format!("{create};\n")
    }

    /// How an `INSERT` of `mode` starts, up to the table name; `None` if
    /// the database has no such statement.
    fn insert_prefix(&self, mode: crate::csv_import::InsertMode) -> Option<&'static str> {
        match mode {
            crate::csv_import::InsertMode::Insert => Some("INSERT INTO"),
            _ => None,
        }
    }

    /// The statement that renames a table in its database.
    fn rename_table(&self, database: &str, table: &str, name: &str) -> String {
        format!(
            "ALTER TABLE {} RENAME TO {}",
            self.qualify(database, table),
            self.qualify(database, name)
        )
    }

    /// The statements that make the table `name` like `table`, with its
    /// rows if `data`: of `columns` (the ones that are not generated), or
    /// all if empty.
    fn copy_table(
        &self,
        database: &str,
        table: &str,
        name: &str,
        data: bool,
        _columns: &[String],
    ) -> Vec<String> {
        let condition = if data { "" } else { " WHERE 1 = 0" };
        vec![format!(
            "CREATE TABLE {} AS SELECT * FROM {}{condition}",
            self.qualify(database, name),
            self.qualify(database, table)
        )]
    }

    /// Like [`Dialect::copy_table`], with the `CREATE` statement of
    /// `table` at hand.
    fn copy_table_like(
        &self,
        database: &str,
        table: &str,
        name: &str,
        data: bool,
        columns: &[String],
        _create: &str,
    ) -> Vec<String> {
        self.copy_table(database, table, name, data, columns)
    }

    /// The statements that run a maintenance task on `tables` of
    /// `database`, one after another; empty where the database has none of
    /// that kind.
    fn maintenance(
        &self,
        _database: &str,
        _tables: &[String],
        _task: &crate::maintenance::Maintenance,
    ) -> Vec<String> {
        Vec::new()
    }

    /// The maintenance tasks the database has.
    fn maintenance_kinds(&self) -> &'static [crate::maintenance::MaintenanceKind] {
        &[]
    }

    /// The options a maintenance task takes, such as `QUICK` or
    /// `EXTENDED`; empty where it takes none.
    fn maintenance_options(
        &self,
        _kind: crate::maintenance::MaintenanceKind,
    ) -> &'static [&'static str] {
        &[]
    }

    /// The statement that lists the columns of the tables of `database` as
    /// table, column and data type, in order, for searching text.
    fn search_columns(&self, _database: &str) -> Option<String> {
        None
    }

    /// The condition that `column` (quoted) matches `text`.
    fn search_match(
        &self,
        column: &str,
        text: &str,
        matching: crate::search::SearchMatch,
    ) -> String {
        use crate::search::{like_pattern, SearchMatch};
        let literal = |text: String| self.literal(&Value::Text(text));
        match matching {
            SearchMatch::Exact => format!("{column} = {}", literal(text.to_owned())),
            SearchMatch::Regex => format!("{column} REGEXP {}", literal(text.to_owned())),
            SearchMatch::Contains | SearchMatch::StartsWith => format!(
                "{column} LIKE {} ESCAPE '!'",
                literal(like_pattern(text, matching))
            ),
        }
    }

    /// A view, routine or trigger as its editor shows it, read from its
    /// `CREATE` statement; `None` where the editor is not available.
    fn parse_object(
        &self,
        _kind: crate::ObjectKind,
        _create: &str,
    ) -> Option<crate::objects::ObjectDesign> {
        None
    }

    /// The statements that make `design` in `database`, or change
    /// `original` into it.
    fn object_statements(
        &self,
        _database: &str,
        _original: Option<&crate::objects::ObjectDesign>,
        _design: &crate::objects::ObjectDesign,
    ) -> crate::objects::ObjectStatements {
        crate::objects::ObjectStatements::default()
    }

    /// A new object of `kind` to fill in, in this database's SQL; triggers
    /// on `table`.
    fn new_object(&self, kind: crate::ObjectKind, table: &str) -> crate::objects::ObjectDesign {
        crate::objects::new_object(kind, table)
    }

    /// Accounts, grants and the statements that change them, where the
    /// database has a user manager.
    fn users(&self) -> Option<&'static dyn crate::users::UserDialect> {
        None
    }

    /// The statement that lists the connections of the server, if the
    /// database has one.
    fn process_list(&self) -> Option<&'static str> {
        None
    }

    /// The statement that stops the running statement of the connection
    /// `id` (`query_only`) or the whole connection.
    fn kill(&self, _id: u64, _query_only: bool) -> Option<String> {
        None
    }

    /// A table as the designer edits it, read from its `CREATE` statement;
    /// `None` where the designer is not available.
    fn parse_table(&self, _create: &str) -> Option<crate::design::TableDesign> {
        None
    }

    /// The statements that make `design` in `database`: `CREATE TABLE`
    /// without `original`, otherwise what changes `original` into it.
    fn table_statements(
        &self,
        _database: &str,
        _original: Option<&crate::design::TableDesign>,
        _design: &crate::design::TableDesign,
    ) -> Vec<String> {
        Vec::new()
    }

    /// What keeps the change of `original` into `design` from being saved
    /// in this database, besides [`crate::design::problems`].
    fn table_problems(
        &self,
        _original: &crate::design::TableDesign,
        _design: &crate::design::TableDesign,
    ) -> Vec<crate::design::DesignProblem> {
        Vec::new()
    }

    /// Columns and tables keep a comment.
    fn comments(&self) -> bool {
        true
    }

    /// Data types the designer offers.
    fn data_types(&self) -> &'static [&'static str] {
        &[]
    }

    /// The type and its length for each column of a new table that takes
    /// values of these kinds.
    fn types_for(&self, kinds: &[ColumnKind]) -> Vec<(String, String)> {
        let of = |kind: &ColumnKind| match *kind {
            ColumnKind::Integer { big: false } => ("integer", String::new()),
            ColumnKind::Integer { big: true } => ("bigint", String::new()),
            ColumnKind::Decimal { whole, places } => {
                ("decimal", format!("{},{places}", whole + places))
            }
            ColumnKind::Float => ("double precision", String::new()),
            ColumnKind::Date => ("date", String::new()),
            ColumnKind::DateTime { .. } => ("timestamp", String::new()),
            ColumnKind::Time { .. } => ("time", String::new()),
            ColumnKind::Text { chars } => ("varchar", roomy(chars).to_string()),
        };
        let types = kinds.iter().map(of);
        types
            .map(|(name, length)| (name.to_owned(), length))
            .collect()
    }

    /// What both connections of a comparison of rows run first, so that they
    /// write the same value the same way.
    fn compare_session(&self) -> &'static [&'static str] {
        self.dump_session()
    }

    /// What goes before and after the statements for rows with columns of
    /// these types, where the values need settings of their own.
    fn around_rows(&self, _types: &[String]) -> (&'static str, &'static str) {
        ("", "")
    }

    /// The statements that set the counters of `columns` past the rows that
    /// came with values of their own, where the database does not.
    fn count_on(
        &self,
        _database: &str,
        _table: &str,
        _columns: &[crate::ColumnInfo],
    ) -> Vec<String> {
        Vec::new()
    }

    /// The statements that list the storage engines and the collations
    /// (`Collation`, `Charset` columns) of the server.
    fn table_option_lists(&self) -> Option<(&'static str, &'static str)> {
        None
    }

    /// The statement that lists the collations a column can have
    /// (`Collation`, `Charset` columns).
    fn collation_list(&self) -> Option<&'static str> {
        self.table_option_lists().map(|(_, collations)| collations)
    }

    /// What a column that counts by itself is called.
    fn counter_name(&self) -> &'static str {
        "AUTO_INCREMENT"
    }

    /// The kinds of indexes the designer offers.
    fn index_kinds(&self) -> &'static [crate::design::IndexKind] {
        use crate::design::IndexKind::*;
        &[Primary, Unique, Index, Fulltext, Spatial]
    }

    /// What a foreign key can do when the row it points to changes or goes.
    fn foreign_key_actions(&self) -> &'static [&'static str] {
        &["RESTRICT", "CASCADE", "SET NULL", "NO ACTION"]
    }

    /// Whether the columns of a table that is there can change places.
    fn moves_columns(&self) -> bool {
        true
    }

    /// The statements that list the variables and the status counters of
    /// the server, as name and value, if the database has them.
    fn server_variables(&self) -> Option<(&'static str, &'static str)> {
        None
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

/// The cells an update changes, or the row a deletion removes, as they were loaded. They are read again
/// before the update runs: if someone else changed them meanwhile, saving
/// would undo that unseen.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EditCheck {
    /// The statement it is for, counted from 0.
    pub index: usize,
    /// Reads the cells and locks their row.
    pub sql: String,
    pub values: Vec<Value>,
}

/// The statement for `edit` on `database`.`table`.
pub fn statement(dialect: &dyn Dialect, database: &str, table: &str, edit: &RowEdit) -> String {
    let target = dialect.qualify(database, table);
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
            format!("INSERT INTO {target} {}", dialect.insert_defaults())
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

/// The columns that find a row of a table: its primary key. A key over a
/// column prefix (`name(10)`) does not identify a row, so it counts as
/// none, and so does a table without a primary key.
pub fn primary_key(structure: &crate::TableStructure) -> Option<Vec<String>> {
    let index = structure.indexes.iter().find(|index| index.primary)?;
    index
        .columns
        .iter()
        .all(|column| !column.contains('('))
        .then(|| index.columns.clone())
}

/// Changes to the rows of a result that are not saved yet. Rows are
/// counted as shown: the loaded rows first, then the new ones.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Edits {
    /// New values of loaded rows, by (row, column).
    pub changed: BTreeMap<(usize, usize), Value>,
    /// Loaded rows to delete.
    pub deleted: BTreeSet<usize>,
    /// New rows; `None` keeps the column's default.
    pub inserted: Vec<Vec<Option<Value>>>,
}

/// What a cell shows with the pending changes.
#[derive(Debug, PartialEq)]
pub enum Shown<'a> {
    Value(&'a Value),
    /// A new row's column left to its default.
    Default,
}

impl Edits {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.deleted.is_empty() && self.inserted.is_empty()
    }

    /// Puts the saved changes into `result`, as the rows are now in the
    /// table, and forgets them: changed values, without the deleted rows,
    /// with the new rows last. A value left to its default is not known
    /// here and shows as NULL.
    pub fn apply(&mut self, result: &mut ResultSet) {
        for ((row, column), value) in std::mem::take(&mut self.changed) {
            if let Some(cell) = result.rows.get_mut(row).and_then(|r| r.get_mut(column)) {
                *cell = value;
            }
        }
        let deleted = std::mem::take(&mut self.deleted);
        let mut row = 0;
        result.rows.retain(|_| {
            row += 1;
            !deleted.contains(&(row - 1))
        });
        for new in std::mem::take(&mut self.inserted) {
            result
                .rows
                .push(new.into_iter().map(|v| v.unwrap_or(Value::Null)).collect());
        }
    }

    /// Rows that will be updated, inserted or deleted.
    pub fn row_count(&self) -> usize {
        let updated: BTreeSet<usize> = self
            .changed
            .keys()
            .map(|(row, _)| *row)
            .filter(|row| !self.deleted.contains(row))
            .collect();
        updated.len() + self.deleted.len() + self.inserted.len()
    }

    /// Adds an empty row: every column keeps its default (an
    /// `AUTO_INCREMENT` key, for example) until a cell is edited.
    pub fn add_row(&mut self, columns: usize) {
        self.inserted.push(vec![None; columns]);
    }

    /// Deletes loaded rows (or undoes their deletion) and drops new ones.
    pub fn toggle_delete(&mut self, loaded: usize, rows: &[usize]) {
        let mut new_rows: Vec<usize> = Vec::new();
        for &row in rows {
            if row < loaded {
                if !self.deleted.remove(&row) {
                    self.deleted.insert(row);
                }
            } else {
                new_rows.push(row - loaded);
            }
        }
        // From the back, so the other indexes stay valid.
        new_rows.sort_unstable();
        new_rows.dedup();
        for index in new_rows.into_iter().rev() {
            if index < self.inserted.len() {
                self.inserted.remove(index);
            }
        }
    }

    /// What cell (`row`, `column`) of `result` shows, or `None` if there is
    /// no such cell.
    pub fn shown<'a>(
        &'a self,
        result: &'a ResultSet,
        row: usize,
        column: usize,
    ) -> Option<Shown<'a>> {
        let loaded = result.rows.len();
        if row < loaded {
            let value = self
                .changed
                .get(&(row, column))
                .or_else(|| result.rows[row].get(column))?;
            Some(Shown::Value(value))
        } else {
            match self.inserted.get(row - loaded)?.get(column)? {
                Some(value) => Some(Shown::Value(value)),
                None => Some(Shown::Default),
            }
        }
    }

    /// Whether text can be typed into a cell: not in deleted rows, not for
    /// geometry, which the server keeps in its own binary format, and not
    /// for bytes too long to type. Binary values are typed as `0x…` hex.
    pub fn editable(&self, result: &ResultSet, row: usize, column: usize) -> bool {
        !self.deleted.contains(&row)
            && row < result.rows.len() + self.inserted.len()
            && result
                .columns
                .get(column)
                .is_some_and(|c| !c.read_only && !c.type_name.eq_ignore_ascii_case("GEOMETRY"))
            && !matches!(
                result.rows.get(row).and_then(|r| r.get(column)),
                Some(Value::Bytes(bytes)) if bytes.len() > MAX_TYPED_BYTES
            )
    }

    /// The value of `text` typed into cell (`row`, `column`). In a binary
    /// column (or one that holds bytes) `0x…` hex is the bytes it spells;
    /// any other text is kept as text, which the server converts.
    pub fn typed(&self, result: &ResultSet, row: usize, column: usize, text: String) -> Value {
        let binary = result
            .columns
            .get(column)
            .is_some_and(|c| is_binary_type(&c.type_name))
            || matches!(
                result.rows.get(row).and_then(|r| r.get(column)),
                Some(Value::Bytes(_))
            );
        typed_bytes(binary, text)
    }

    /// Sets a cell: `None` is DEFAULT for a new row and the loaded value
    /// for a loaded one. A value equal to the loaded one is no change.
    pub fn set(&mut self, result: &ResultSet, row: usize, column: usize, value: Option<Value>) {
        let loaded = result.rows.len();
        if row < loaded {
            let Some(original) = result.rows[row].get(column) else {
                return;
            };
            match value {
                Some(value) if !same(&value, original) => {
                    self.changed.insert((row, column), value);
                }
                _ => {
                    self.changed.remove(&(row, column));
                }
            }
        } else if let Some(cell) = self
            .inserted
            .get_mut(row - loaded)
            .and_then(|cells| cells.get_mut(column))
        {
            *cell = value;
        }
    }

    /// The pending changes as row edits: deletions first (so a new row may
    /// reuse a deleted key), then updates, then new rows. Fails with the
    /// name of a key column that is not in the result.
    pub fn row_edits(
        &self,
        result: &ResultSet,
        key: &[String],
        dialect: &dyn Dialect,
    ) -> Result<Vec<RowEdit>, String> {
        let typed = |column: usize, value: &Value| match value {
            Value::Text(text) => {
                dialect.typed_value(&result.columns[column].type_name, text.clone())
            }
            other => other.clone(),
        };
        let columns: Vec<&str> = result.columns.iter().map(|c| c.name.as_str()).collect();
        let key_indexes: Vec<usize> = key
            .iter()
            .map(|name| {
                columns
                    .iter()
                    .position(|c| c == name)
                    .ok_or_else(|| name.clone())
            })
            .collect::<Result<_, _>>()?;
        let key_of = |row: usize| -> Vec<(String, Value)> {
            key_indexes
                .iter()
                .map(|&i| (columns[i].to_owned(), result.rows[row][i].clone()))
                .collect()
        };

        let mut edits = Vec::new();
        for &row in &self.deleted {
            edits.push(RowEdit::Delete { key: key_of(row) });
        }
        let mut updates: BTreeMap<usize, Vec<(String, Value)>> = BTreeMap::new();
        for (&(row, column), value) in &self.changed {
            if !self.deleted.contains(&row) {
                updates
                    .entry(row)
                    .or_default()
                    .push((columns[column].to_owned(), typed(column, value)));
            }
        }
        for (row, set) in updates {
            edits.push(RowEdit::Update {
                key: key_of(row),
                set,
            });
        }
        for cells in &self.inserted {
            let values = cells
                .iter()
                .enumerate()
                .filter_map(|(i, cell)| cell.as_ref().map(|v| (columns[i].to_owned(), typed(i, v))))
                .collect();
            edits.push(RowEdit::Insert { values });
        }
        Ok(edits)
    }
}

impl Edits {
    /// The checks for the updates and deletions of [`Edits::row_edits`],
    /// with the same numbers: an update looks at the cells it changes, a
    /// deletion at the whole row. Cells in `unsure` are left out: their shown values were
    /// typed and saved, and the server may write them in another way.
    pub fn checks(
        &self,
        result: &ResultSet,
        key: &[String],
        unsure: &BTreeSet<(usize, usize)>,
        dialect: &dyn Dialect,
        database: &str,
        table: &str,
    ) -> Vec<EditCheck> {
        let position = |name: &String| result.columns.iter().position(|c| c.name == *name);
        let Some(key) = key.iter().map(position).collect::<Option<Vec<usize>>>() else {
            return Vec::new();
        };
        let mut updates: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &(row, column) in self.changed.keys() {
            if !self.deleted.contains(&row) {
                updates.entry(row).or_default().push(column);
            }
        }
        // The deletions come before the updates.
        let all: Vec<usize> = (0..result.columns.len()).collect();
        let deletions = self.deleted.iter().map(|&row| (row, all.clone()));
        let named = |row: usize, column: usize| {
            let name = result.columns[column].name.clone();
            (name, result.rows[row][column].clone())
        };
        deletions
            .chain(updates)
            .enumerate()
            .filter_map(|(index, (row, columns))| {
                let cells: Vec<(String, Value)> = columns
                    .into_iter()
                    .filter(|column| !unsure.contains(&(row, *column)))
                    .map(|column| named(row, column))
                    .collect();
                if cells.is_empty() {
                    return None;
                }
                let names: Vec<String> = cells
                    .iter()
                    .map(|(name, _)| dialect.quote_identifier(name))
                    .collect();
                let found: Vec<(String, Value)> = key.iter().map(|&k| named(row, k)).collect();
                Some(EditCheck {
                    index,
                    sql: dialect.locking_select(
                        &names.join(", "),
                        &dialect.qualify(database, table),
                        &condition(dialect, &found),
                    ),
                    values: cells.into_iter().map(|(_, value)| value).collect(),
                })
            })
            .collect()
    }

    /// Where the cells of `unsure` and those saved now are after
    /// [`Edits::apply`], for a result of `rows` rows and `columns` columns.
    pub fn unsure_after(
        &self,
        unsure: &BTreeSet<(usize, usize)>,
        rows: usize,
        columns: usize,
    ) -> BTreeSet<(usize, usize)> {
        let moved = |row: usize| row - self.deleted.range(..row).count();
        let kept = rows - self.deleted.len();
        unsure
            .iter()
            .chain(self.changed.keys())
            .filter(|(row, _)| !self.deleted.contains(row))
            .map(|&(row, column)| (moved(row), column))
            .chain(
                (0..self.inserted.len()).flat_map(|new| (0..columns).map(move |c| (kept + new, c))),
            )
            .collect()
    }
}

/// Longest byte string that can be edited as hex in a cell.
const MAX_TYPED_BYTES: usize = 64 * 1024;

/// Types whose values are bytes, as drivers and servers name them:
/// `BLOB`, `varbinary(16)`.
pub fn is_binary_type(type_name: &str) -> bool {
    let name = type_name.split('(').next().unwrap_or_default().trim();
    [
        "BINARY",
        "VARBINARY",
        "BLOB",
        "TINYBLOB",
        "MEDIUMBLOB",
        "LONGBLOB",
        "BYTEA",
        "BIT",
        "IMAGE",
    ]
    .iter()
    .any(|t| name.eq_ignore_ascii_case(t))
}

/// The bytes `0x…` hex spells for a `binary` column, else the text.
pub fn typed_bytes(binary: bool, text: String) -> Value {
    let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
    match hex.filter(|_| binary).map(crate::from_hex) {
        Some(Ok(bytes)) => Value::Bytes(bytes),
        _ => Value::Text(text),
    }
}

/// Typed text equals a loaded value when it reads the same; NULL only
/// equals NULL.
pub fn same(new: &Value, original: &Value) -> bool {
    match (new, original) {
        (Value::Null, Value::Null) => true,
        (Value::Null, _) | (_, Value::Null) => false,
        (new, original) => new.to_text() == original.to_text(),
    }
}

/// How a cell of the Data tab filters its table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FilterKind {
    /// Rows with the same value (NULL: rows with NULL).
    Equal,
    /// Rows with another value (NULL: rows with a value).
    NotEqual,
}

/// The `WHERE` condition that keeps the rows whose `column` is (or is not)
/// `value`.
pub fn filter_condition(
    dialect: &dyn Dialect,
    column: &str,
    value: &Value,
    kind: FilterKind,
) -> String {
    let column = dialect.quote_identifier(column);
    match (value, kind) {
        (Value::Null, FilterKind::Equal) => format!("{column} IS NULL"),
        (Value::Null, FilterKind::NotEqual) => format!("{column} IS NOT NULL"),
        (value, FilterKind::Equal) => format!("{column} = {}", dialect.literal(value)),
        // `<>` alone would also drop the rows with NULL.
        (value, FilterKind::NotEqual) => format!(
            "({column} <> {} OR {column} IS NULL)",
            dialect.literal(value)
        ),
    }
}

/// The condition of a filter typed under a column name of the Data tab:
/// `text` holds it, `=5` or `= abc` equals, `<>x`, `!=x`, `>3`, `>=3`,
/// `<3`, `<=3` compare, `1..9` is a range, `!text` does not hold it,
/// `NULL` and `!NULL` test for NULL. Numbers are compared as numbers.
/// Empty text is no condition.
pub fn column_filter(dialect: &dyn Dialect, column: &str, text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let name = dialect.quote_identifier(column);
    let value = |text: &str| {
        let text = text.trim();
        let number = !text.is_empty()
            && text.parse::<f64>().is_ok_and(f64::is_finite)
            && !text.starts_with('+')
            && !(text.len() > 1 && text.starts_with('0') && !text.starts_with("0."));
        if number {
            text.to_owned()
        } else {
            dialect.literal(&Value::Text(text.to_owned()))
        }
    };
    let upper = text.to_ascii_uppercase();
    match upper.as_str() {
        "NULL" | "IS NULL" => return Some(format!("{name} IS NULL")),
        "!NULL" | "NOT NULL" | "IS NOT NULL" => return Some(format!("{name} IS NOT NULL")),
        _ => {}
    }
    for op in [">=", "<=", "<>", "!=", ">", "<", "="] {
        if let Some(rest) = text.strip_prefix(op) {
            let op = if op == "!=" { "<>" } else { op };
            return Some(format!("{name} {op} {}", value(rest)));
        }
    }
    if let Some((low, high)) = text.split_once("..") {
        if !low.trim().is_empty() && !high.trim().is_empty() {
            return Some(format!("{name} BETWEEN {} AND {}", value(low), value(high)));
        }
    }
    if let Some(rest) = text.strip_prefix('!') {
        let rest = rest.trim();
        if !rest.is_empty() {
            let holds = dialect.search_match(&name, rest, crate::search::SearchMatch::Contains);
            return Some(format!("NOT ({holds}) OR {name} IS NULL"));
        }
    }
    Some(dialect.search_match(&name, text, crate::search::SearchMatch::Contains))
}

/// The filters typed under the column names, joined with `AND`.
pub fn column_filters(dialect: &dyn Dialect, filters: &[(String, String)]) -> String {
    let conditions: Vec<String> = filters
        .iter()
        .filter_map(|(column, text)| column_filter(dialect, column, text))
        .map(|condition| {
            if condition.contains(" OR ") {
                format!("({condition})")
            } else {
                condition
            }
        })
        .collect();
    conditions.join(" AND ")
}

/// Adds `condition` to the filter of a Data tab.
pub fn add_condition(filter: &str, condition: &str) -> String {
    let filter = filter.trim();
    if filter.is_empty() {
        condition.to_owned()
    } else {
        format!("({filter}) AND {condition}")
    }
}

#[cfg(test)]
mod filter_tests {
    use super::*;

    pub(super) struct Quoting;
    impl Dialect for Quoting {
        fn quote_identifier(&self, name: &str) -> String {
            format!("`{name}`")
        }
        fn literal(&self, value: &Value) -> String {
            match value {
                Value::Int(v) => v.to_string(),
                other => format!("'{}'", other.to_text()),
            }
        }
    }

    #[test]
    fn conditions_from_a_cell() {
        let d = &Quoting;
        assert_eq!(
            filter_condition(d, "id", &Value::Int(4), FilterKind::Equal),
            "`id` = 4"
        );
        assert_eq!(
            filter_condition(d, "name", &Value::Text("x".into()), FilterKind::NotEqual),
            "(`name` <> 'x' OR `name` IS NULL)"
        );
        assert_eq!(
            filter_condition(d, "n", &Value::Null, FilterKind::Equal),
            "`n` IS NULL"
        );
        assert_eq!(
            filter_condition(d, "n", &Value::Null, FilterKind::NotEqual),
            "`n` IS NOT NULL"
        );
        assert_eq!(add_condition("  ", "`id` = 4"), "`id` = 4");
        assert_eq!(
            add_condition("a = 1 OR b = 2", "`id` = 4"),
            "(a = 1 OR b = 2) AND `id` = 4"
        );
    }

    #[test]
    fn filters_typed_under_column_names() {
        let d = &Quoting;
        let f = |text| column_filter(d, "c", text);
        assert_eq!(f("  "), None);
        assert_eq!(f("ab").unwrap(), "`c` LIKE '%ab%' ESCAPE '!'");
        assert_eq!(f("=5").unwrap(), "`c` = 5");
        assert_eq!(f("= abc").unwrap(), "`c` = 'abc'");
        assert_eq!(f("=007").unwrap(), "`c` = '007'");
        assert_eq!(f(">=2.5").unwrap(), "`c` >= 2.5");
        assert_eq!(f("!=x").unwrap(), "`c` <> 'x'");
        assert_eq!(f("<>x").unwrap(), "`c` <> 'x'");
        assert_eq!(f("1..9").unwrap(), "`c` BETWEEN 1 AND 9");
        assert_eq!(f("null").unwrap(), "`c` IS NULL");
        assert_eq!(f("!NULL").unwrap(), "`c` IS NOT NULL");
        assert_eq!(
            f("!50%").unwrap(),
            "NOT (`c` LIKE '%50!%%' ESCAPE '!') OR `c` IS NULL"
        );
        assert_eq!(
            column_filters(
                d,
                &[
                    ("a".into(), ">1".into()),
                    ("b".into(), String::new()),
                    ("c".into(), "!x".into()),
                ]
            ),
            "`a` > 1 AND (NOT (`c` LIKE '%x%' ESCAPE '!') OR `c` IS NULL)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Column;

    fn loaded() -> ResultSet {
        ResultSet {
            columns: ["id", "name", "data"]
                .map(|name| Column {
                    name: name.into(),
                    type_name: String::new(),
                    source: None,
                    read_only: false,
                })
                .to_vec(),
            rows: vec![
                vec![
                    Value::Int(1),
                    Value::Text("a".into()),
                    Value::Bytes(vec![1]),
                ],
                vec![Value::Int(2), Value::Null, Value::Null],
            ],
        }
    }

    #[test]
    fn saved_changes_go_into_the_rows() {
        let mut result = loaded();
        result
            .rows
            .push(vec![Value::Int(3), Value::Text("c".into()), Value::Null]);
        let mut edits = Edits::default();
        edits.set(&result, 2, 1, Some(Value::Text("changed".into())));
        edits.deleted.insert(1);
        edits
            .inserted
            .push(vec![Some(Value::Int(9)), None, Some(Value::Null)]);
        edits.apply(&mut result);
        assert!(edits.is_empty());
        assert_eq!(
            result.rows,
            [
                vec![
                    Value::Int(1),
                    Value::Text("a".into()),
                    Value::Bytes(vec![1])
                ],
                vec![Value::Int(3), Value::Text("changed".into()), Value::Null],
                vec![Value::Int(9), Value::Null, Value::Null],
            ]
        );
    }

    #[test]
    fn binary_values_are_typed_as_hex() {
        let mut result = loaded();
        let edits = Edits::default();
        // A cell that holds bytes.
        assert_eq!(
            edits.typed(&result, 0, 2, "0x00ff".into()),
            Value::Bytes(vec![0, 255])
        );
        assert_eq!(
            edits.typed(&result, 0, 2, "0X".into()),
            Value::Bytes(vec![])
        );
        // Not hex: the text as it is.
        assert_eq!(
            edits.typed(&result, 0, 2, "0xZZ".into()),
            Value::Text("0xZZ".into())
        );
        assert_eq!(
            edits.typed(&result, 0, 2, "abc".into()),
            Value::Text("abc".into())
        );
        // A NULL cell counts by the type of its column.
        assert_eq!(
            edits.typed(&result, 1, 2, "0x01".into()),
            Value::Text("0x01".into())
        );
        result.columns[2].type_name = "VARBINARY".into();
        assert_eq!(
            edits.typed(&result, 1, 2, "0x01".into()),
            Value::Bytes(vec![1])
        );
        // Text columns keep text that looks like hex.
        assert_eq!(
            edits.typed(&result, 0, 1, "0x01".into()),
            Value::Text("0x01".into())
        );
        // The loaded bytes typed again are no change.
        let mut edits = Edits::default();
        let same_bytes = edits.typed(&result, 0, 2, "0x01".into());
        edits.set(&result, 0, 2, Some(same_bytes));
        assert!(edits.is_empty());
        // Neither can very long bytes or geometry.
        result.rows[0][2] = Value::Bytes(vec![0; MAX_TYPED_BYTES + 1]);
        assert!(!edits.editable(&result, 0, 2));
        result.rows[0][2] = Value::Bytes(vec![1]);
        assert!(edits.editable(&result, 0, 2));
        result.columns[2].type_name = "GEOMETRY".into();
        // Nor what the server fills itself.
        result.columns[1].read_only = true;
        assert!(!edits.editable(&result, 0, 1));
        result.columns[1].read_only = false;
        assert!(!edits.editable(&result, 0, 2));
    }

    #[test]
    fn edits_track_cells_and_rows() {
        let result = loaded();
        let mut edits = Edits::default();
        assert!(edits.is_empty());
        edits.set(&result, 0, 1, Some(Value::Text("b".into())));
        // Typing the loaded value again is no change.
        edits.set(&result, 1, 0, Some(Value::Text("2".into())));
        edits.set(&result, 1, 1, Some(Value::Null));
        assert_eq!(edits.changed.len(), 1);
        assert_eq!(
            edits.shown(&result, 0, 1),
            Some(Shown::Value(&Value::Text("b".into())))
        );
        assert!(edits.editable(&result, 0, 2), "binary");
        edits.add_row(3);
        assert_eq!(edits.shown(&result, 2, 0), Some(Shown::Default));
        edits.set(&result, 2, 1, Some(Value::Text("new".into())));
        edits.toggle_delete(2, &[1]);
        assert!(!edits.editable(&result, 1, 1), "deleted");
        assert_eq!(edits.row_count(), 3);
        assert_eq!(edits.shown(&result, 9, 0), None);
        edits.toggle_delete(2, &[2, 2]);
        assert!(edits.inserted.is_empty());
        edits.toggle_delete(2, &[1]);
        assert_eq!(edits.row_count(), 1);
        edits.set(&result, 0, 1, None);
        assert!(edits.is_empty());
    }

    #[test]
    fn row_edits_follow_the_key() {
        let result = loaded();
        let mut edits = Edits::default();
        edits.set(&result, 0, 1, Some(Value::Text("b".into())));
        edits.toggle_delete(2, &[1]);
        edits.add_row(3);
        edits.set(&result, 2, 1, Some(Value::Text("c".into())));
        let key = vec!["id".to_owned()];
        assert_eq!(
            edits
                .row_edits(&result, &key, &super::filter_tests::Quoting)
                .unwrap(),
            vec![
                RowEdit::Delete {
                    key: vec![("id".into(), Value::Int(2))]
                },
                RowEdit::Update {
                    key: vec![("id".into(), Value::Int(1))],
                    set: vec![("name".into(), Value::Text("b".into()))]
                },
                RowEdit::Insert {
                    values: vec![("name".into(), Value::Text("c".into()))]
                },
            ]
        );
        assert_eq!(
            edits
                .row_edits(&result, &["nope".to_owned()], &super::filter_tests::Quoting)
                .unwrap_err(),
            "nope"
        );
    }

    #[test]
    fn a_deletion_checks_the_whole_row() {
        let column = |name: &str| Column {
            name: name.into(),
            type_name: "INT".into(),
            source: None,
            read_only: false,
        };
        let result = ResultSet {
            columns: vec![column("id"), column("a"), column("b")],
            rows: (0..3)
                .map(|n| vec![Value::Int(n), Value::Int(10 + n), Value::Null])
                .collect(),
        };
        let edits = Edits {
            changed: BTreeMap::from([((0, 1), Value::Int(5)), ((2, 1), Value::Int(5))]),
            deleted: BTreeSet::from([2]),
            inserted: Vec::new(),
        };
        let unsure = BTreeSet::from([(2, 1)]);
        let checks = edits.checks(&result, &["id".into()], &unsure, &Plain, "d", "t");
        let found: Vec<(usize, &str, usize)> = checks
            .iter()
            .map(|c| (c.index, c.sql.as_str(), c.values.len()))
            .collect();
        // The deletion is the first statement; its unsure cell is left out.
        assert_eq!(
            found,
            [
                (
                    0,
                    "SELECT \"id\", \"b\" FROM \"d\".\"t\" WHERE \"id\" = 2 FOR UPDATE",
                    2
                ),
                (
                    1,
                    "SELECT \"a\" FROM \"d\".\"t\" WHERE \"id\" = 0 FOR UPDATE",
                    1
                ),
            ]
        );
    }

    #[test]
    fn unsure_cells_move_with_their_rows() {
        let edits = Edits {
            changed: BTreeMap::from([((3, 1), Value::Null), ((0, 0), Value::Null)]),
            deleted: BTreeSet::from([0, 1]),
            inserted: vec![vec![None, None]],
        };
        // Rows 0 and 1 go, 2 and 3 become 0 and 1, the new one is 2.
        assert_eq!(
            edits.unsure_after(&BTreeSet::from([(1, 0), (2, 0)]), 4, 2),
            BTreeSet::from([(0, 0), (1, 1), (2, 0), (2, 1)])
        );
    }

    #[test]
    fn primary_keys() {
        use crate::{IndexInfo, TableStructure};
        let index = |primary, columns: &[&str]| IndexInfo {
            name: "PRIMARY".into(),
            primary,
            unique: true,
            method: "BTREE".into(),
            columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        };
        let structure = |indexes| TableStructure {
            indexes,
            ..TableStructure::default()
        };
        assert_eq!(
            primary_key(&structure(vec![index(true, &["id", "lang"])])),
            Some(vec!["id".to_owned(), "lang".to_owned()])
        );
        assert_eq!(
            primary_key(&structure(vec![index(true, &["name(10)"])])),
            None
        );
        assert_eq!(primary_key(&structure(vec![index(false, &["id"])])), None);
    }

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
            "INSERT INTO \"db\".\"t\" DEFAULT VALUES"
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
