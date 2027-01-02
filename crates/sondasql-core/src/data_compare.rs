//! Compares the rows of two tables, of one server or of two, and writes the
//! statements that make the second table hold what the first one does.
//!
//! Rows are found by their primary key, a unique index or columns that the
//! user chose. A piece of one table is read in the
//! order of its key, and the other one is asked for the same keys, so the
//! servers need not sort alike and neither table sits in memory.

use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::dump::{after_last, ExportProgress};
use crate::edit::{primary_key, statement, Dialect, RowEdit};
use crate::sql::SqlSyntax;
use crate::{ColumnInfo, Connection, PageQuery, QueryOutcome, ResultSet, TableStructure, Value};

/// Rows read at once.
const CHUNK: u64 = 1000;
/// Rows that differ which are shown.
const SHOWN_ROWS: usize = 500;
/// Characters shown of a value.
const SHOWN_CHARS: usize = 200;
/// Bytes of statements handed over; a file gets all of them.
const SCRIPT_BYTES: usize = 1024 * 1024;

const NULL_KEY: &str = "a row has NULL in the columns that match the rows";

/// What is compared, and which differences count.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareJob {
    pub database: String,
    pub table: String,
    /// The table that the statements change.
    pub to_database: String,
    pub to_table: String,
    /// The columns that say which rows belong together; with none, the
    /// primary key or a unique index that both tables have.
    #[serde(default)]
    pub key: Vec<String>,
    /// Columns whose changes do not count, such as the time of the last
    /// change.
    #[serde(default)]
    pub ignore: Vec<String>,
    /// Write statements that delete the rows only the changed table has.
    #[serde(default)]
    pub delete_extra: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RowChange {
    /// Only the first table has the row.
    Added,
    Changed,
    /// Only the second table has it.
    Removed,
}

/// A cell of a row that differs; `None` is NULL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CellChange {
    pub column: String,
    /// What the second table holds.
    pub from: Option<String>,
    /// What the first one holds.
    pub to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowDifference {
    pub change: RowChange,
    pub key: Vec<String>,
    /// The cells that differ of a changed row, else its other cells.
    pub cells: Vec<CellChange>,
}

/// A compared column and in how many rows it differs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnChanges {
    pub name: String,
    pub rows: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataComparison {
    pub key: Vec<String>,
    /// The key is the primary key of the changed table.
    pub primary: bool,
    /// Columns of its primary key that are left out, as the server numbers
    /// them and the rows are found by others.
    pub numbered: Vec<String>,
    /// The other columns that both tables have.
    pub columns: Vec<ColumnChanges>,
    /// Columns that only one of the tables has: the first, the second.
    pub only_here: Vec<String>,
    pub only_there: Vec<String>,
    pub same: u64,
    pub added: u64,
    pub changed: u64,
    pub removed: u64,
    /// The first rows that differ.
    pub rows: Vec<RowDifference>,
    pub statements: u64,
    /// The statements, or nothing if they are too many to show.
    pub script: String,
    /// `script` has all of them.
    pub complete: bool,
}

/// One of the two tables, with the columns that both have: those of the key
/// first, in the same order on both sides.
struct Side<'a> {
    connection: &'a mut dyn Connection,
    database: &'a str,
    table: &'a str,
    columns: Vec<ColumnInfo>,
    /// How many of them are the key.
    key: usize,
}

/// Where the next piece of a table starts.
#[derive(Default)]
struct Place {
    after: Option<String>,
    read: u64,
    ended: bool,
}

/// The text two servers write the same value as: `1.50` is `1.5`.
fn plain(value: &Value) -> Option<String> {
    let text = match value {
        Value::Null => return None,
        other => other.to_text(),
    };
    let places = matches!(
        value,
        Value::Decimal(_) | Value::Time(_) | Value::DateTime(_)
    );
    Some(if places && text.contains('.') {
        // Not in `2024-01-01 10:00:00.50+00`, where both write it alike.
        let short = text.trim_end_matches('0').trim_end_matches('.');
        short.to_owned()
    } else {
        text
    })
}

fn same(a: &Value, b: &Value) -> bool {
    a == b || plain(a) == plain(b)
}

fn shown(value: &Value) -> Option<String> {
    (!value.is_null()).then(|| value.to_cell_text(SHOWN_CHARS))
}

type Key = Vec<String>;

fn key_of(row: &[Value], length: usize) -> Result<Key, String> {
    row[..length]
        .iter()
        .map(|value| match value {
            Value::Float(_) => Err("rows cannot be matched by floating point numbers".to_owned()),
            _ => plain(value).ok_or_else(|| NULL_KEY.to_owned()),
        })
        .collect()
}

/// The key as a server that ignores capitals and spaces at the end sees it.
fn folded(key: &Key) -> Key {
    let fold = |part: &String| part.trim_end_matches(' ').to_lowercase();
    key.iter().map(fold).collect()
}

/// Rows of one side by their key.
struct Rows {
    rows: Vec<Vec<Value>>,
    exact: HashMap<Key, usize>,
    folded: HashMap<Key, usize>,
}

impl Rows {
    fn of(result: ResultSet, key: usize) -> Result<Self, String> {
        let (mut exact, mut other) = (HashMap::new(), HashMap::new());
        for (at, row) in result.rows.iter().enumerate() {
            let key = key_of(row, key)?;
            other.insert(folded(&key), at);
            exact.insert(key, at);
        }
        Ok(Self {
            rows: result.rows,
            exact,
            folded: other,
        })
    }
}

impl Side<'_> {
    fn name(&self, column: usize) -> &str {
        &self.columns[column].name
    }

    async fn select(
        &mut self,
        filter: Option<String>,
        offset: u64,
        limit: u64,
        only_key: bool,
    ) -> Result<crate::Page, String> {
        let names = |count: usize| -> Vec<String> {
            let columns = self.columns[..count].iter();
            columns.map(|c| c.name.clone()).collect()
        };
        let count = if only_key {
            self.key
        } else {
            self.columns.len()
        };
        let query = PageQuery {
            database: self.database.to_owned(),
            table: self.table.to_owned(),
            filter,
            order: None,
            key: names(self.key),
            dump: Some(names(count)),
            offset,
            limit,
        };
        let page = self.connection.select_page(&query).await;
        page.map_err(|e| e.to_string())
    }

    /// The next rows in the order of the key.
    async fn next(
        &mut self,
        dialect: &dyn Dialect,
        place: &mut Place,
        only_key: bool,
    ) -> Result<ResultSet, String> {
        let offset = if place.after.is_some() { 0 } else { place.read };
        let page = self
            .select(place.after.clone(), offset, CHUNK, only_key)
            .await?;
        let key: Vec<String> = self.columns[..self.key]
            .iter()
            .map(|c| c.name.clone())
            .collect();
        place.read += page.rows.rows.len() as u64;
        place.after = after_last(dialect, &page.rows, &key);
        place.ended = !page.has_more;
        Ok(page.rows)
    }

    /// The rows with the keys of `rows`.
    async fn find(
        &mut self,
        dialect: &dyn Dialect,
        rows: &[&[Value]],
        only_key: bool,
    ) -> Result<Rows, String> {
        if rows.is_empty() {
            return Rows::of(ResultSet::default(), self.key);
        }
        let columns: Vec<String> = self.columns[..self.key]
            .iter()
            .map(|c| dialect.quote_identifier(&c.name))
            .collect();
        let row = |row: &&[Value]| -> String {
            let values: Vec<String> = row[..self.key].iter().map(|v| dialect.literal(v)).collect();
            values.join(", ")
        };
        let filter = if self.key == 1 {
            let values: Vec<String> = rows.iter().map(row).collect();
            format!("{} IN ({})", columns[0], values.join(", "))
        } else if dialect.syntax() == SqlSyntax::TSql {
            // SQL Server compares no lists.
            let one = |row: &&[Value]| -> String {
                let parts: Vec<String> = columns
                    .iter()
                    .zip(row.iter())
                    .map(|(column, value)| format!("{column} = {}", dialect.literal(value)))
                    .collect();
                format!("({})", parts.join(" AND "))
            };
            let all: Vec<String> = rows.iter().map(one).collect();
            all.join(" OR ")
        } else {
            let values: Vec<String> = rows.iter().map(|r| format!("({})", row(r))).collect();
            // SQLite takes a list of rows only as a table.
            let word = if dialect.syntax() == SqlSyntax::Sqlite {
                "VALUES "
            } else {
                ""
            };
            format!("({}) IN ({word}{})", columns.join(", "), values.join(", "))
        };
        // A server that ignores capitals never finds more than there are.
        let page = self
            .select(Some(filter), 0, rows.len() as u64, only_key)
            .await?;
        Rows::of(page.rows, self.key)
    }
}

/// The statements as they come: to a file, and as long as there are not too
/// many, also as text.
struct Script<'a> {
    file: Option<&'a mut (dyn Write + Send)>,
    text: String,
    complete: bool,
    count: u64,
    before: String,
    /// What ends a statement.
    end: &'static str,
}

impl Script<'_> {
    fn write(&mut self, text: &str) -> Result<(), String> {
        if let Some(file) = &mut self.file {
            file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        }
        if self.complete {
            if self.text.len() + text.len() > SCRIPT_BYTES {
                self.complete = false;
                self.text = String::new();
            } else {
                self.text.push_str(text);
            }
        }
        Ok(())
    }

    fn add(&mut self, statement: &str) -> Result<(), String> {
        if self.count == 0 {
            let before = std::mem::take(&mut self.before);
            self.write(&before)?;
        }
        self.count += 1;
        self.write(&format!("{statement}{}\n", self.end))
    }
}

struct Comparer<'a> {
    from: Side<'a>,
    to: Side<'a>,
    dialect: &'a dyn Dialect,
    job: &'a CompareJob,
    /// For each column, whether its changes do not count.
    ignored: Vec<bool>,
    script: Script<'a>,
    result: DataComparison,
    progress: &'a mut (dyn FnMut(ExportProgress) + Send),
    cancelled: &'a AtomicBool,
    read: u64,
}

impl Comparer<'_> {
    fn report(&mut self, rows: usize, done: usize) -> Result<(), String> {
        if self.cancelled.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        self.read += rows as u64;
        (self.progress)(ExportProgress {
            object: self.from.table.to_owned(),
            done,
            total: 2,
            rows: self.read,
        });
        Ok(())
    }

    fn show(&mut self, change: RowChange, row: &[Value], cells: impl FnOnce() -> Vec<CellChange>) {
        if self.result.rows.len() < SHOWN_ROWS {
            let key = row[..self.from.key].iter();
            self.result.rows.push(RowDifference {
                change,
                key: key.map(|v| shown(v).unwrap_or_default()).collect(),
                cells: cells(),
            });
        }
    }

    fn write(&mut self, edit: &RowEdit) -> Result<(), String> {
        let sql = statement(self.dialect, self.to.database, self.to.table, edit);
        self.script.add(&sql)
    }

    /// The key of `row` of the second table, by the names there.
    fn key(&self, row: &[Value]) -> Vec<(String, Value)> {
        let names = self.to.columns[..self.to.key].iter();
        let names = names.map(|c| c.name.clone());
        names.zip(row.iter().cloned()).collect()
    }

    /// Finds the rows that only the second table has. They go first: a row
    /// that comes may need their place in a unique index.
    async fn removed(&mut self) -> Result<(), String> {
        let mut place = Place::default();
        while !place.ended {
            let rows = self.to.next(self.dialect, &mut place, true).await?.rows;
            let wanted: Vec<&[Value]> = rows.iter().map(Vec::as_slice).collect();
            let here = self.from.find(self.dialect, &wanted, true).await?;
            let mut gone: Vec<usize> = Vec::new();
            // Keys that differ in capitals are one row, unless the second
            // table has the other key too.
            let mut alike: Vec<(usize, usize)> = Vec::new();
            for (at, row) in rows.iter().enumerate() {
                let key = key_of(row, self.to.key)?;
                if here.exact.contains_key(&key) {
                    continue;
                }
                match here.folded.get(&folded(&key)) {
                    Some(other) => alike.push((at, *other)),
                    None => gone.push(at),
                }
            }
            if !alike.is_empty() {
                let others: Vec<&[Value]> = alike
                    .iter()
                    .map(|(_, o)| here.rows[*o].as_slice())
                    .collect();
                let there = self.to.find(self.dialect, &others, true).await?;
                for (at, other) in alike {
                    if there
                        .exact
                        .contains_key(&key_of(&here.rows[other], self.to.key)?)
                    {
                        gone.push(at);
                    }
                }
                gone.sort_unstable();
            }
            self.remove(gone.iter().map(|at| rows[*at].as_slice()).collect())
                .await?;
            self.report(rows.len(), 0)?;
        }
        Ok(())
    }

    async fn remove(&mut self, keys: Vec<&[Value]>) -> Result<(), String> {
        self.result.removed += keys.len() as u64;
        // The other cells are read only for the rows that are shown.
        let shown_rows = SHOWN_ROWS.saturating_sub(self.result.rows.len());
        let first = &keys[..keys.len().min(shown_rows)];
        let whole = self.to.find(self.dialect, first, false).await?;
        for row in &whole.rows {
            let columns = &self.to.columns;
            let cells: Vec<CellChange> = (self.to.key..columns.len())
                .map(|k| CellChange {
                    column: columns[k].name.clone(),
                    from: shown(&row[k]),
                    to: None,
                })
                .collect();
            self.show(RowChange::Removed, row, || cells);
        }
        if self.job.delete_extra {
            for key in keys {
                let key = self.key(key);
                self.write(&RowEdit::Delete { key })?;
            }
        }
        Ok(())
    }

    /// Finds the rows of the first table that the second one does not have,
    /// or not the same.
    async fn changed(&mut self) -> Result<(), String> {
        let length = self.from.key;
        let mut place = Place::default();
        while !place.ended {
            let rows = self.from.next(self.dialect, &mut place, false).await?.rows;
            let wanted: Vec<&[Value]> = rows.iter().map(Vec::as_slice).collect();
            let there = self.to.find(self.dialect, &wanted, false).await?;
            let mut keys = Vec::with_capacity(rows.len());
            let mut taken = vec![false; there.rows.len()];
            for row in &rows {
                let key = key_of(row, length)?;
                let found = there.exact.get(&key).copied();
                if let Some(at) = found {
                    taken[at] = true;
                }
                keys.push((key, found));
            }
            for (row, (key, exact)) in rows.iter().zip(keys) {
                let alike = || {
                    let at = there.folded.get(&folded(&key)).copied();
                    at.filter(|at| !taken[*at])
                };
                let mut found = exact.or_else(alike);
                if let (None, Some(at)) = (exact, found) {
                    // The first table may tell apart what the second one
                    // does not: the row there was then found missing here.
                    let other = there.rows[at].as_slice();
                    let here = self.from.find(self.dialect, &[other], true).await?;
                    if here.rows.is_empty() {
                        if self.job.delete_extra {
                            found = None;
                        } else {
                            self.result.removed -= 1;
                        }
                    }
                }
                match found {
                    None => self.add(row)?,
                    Some(at) => {
                        taken[at] = true;
                        self.change(row, &there.rows[at])?;
                    }
                }
            }
            self.report(rows.len(), 1)?;
        }
        Ok(())
    }

    fn add(&mut self, row: &[Value]) -> Result<(), String> {
        self.result.added += 1;
        let columns = &self.to.columns;
        let cells: Vec<CellChange> = (self.from.key..row.len())
            .map(|k| CellChange {
                column: columns[k].name.clone(),
                from: None,
                to: shown(&row[k]),
            })
            .collect();
        let quoted: Vec<String> = columns
            .iter()
            .map(|c| self.dialect.quote_identifier(&c.name))
            .collect();
        let values: Vec<String> = row.iter().map(|v| self.dialect.literal(v)).collect();
        let identity = columns
            .iter()
            .any(|c| c.extra.to_ascii_uppercase().contains("IDENTITY"));
        let overriding = if identity {
            self.dialect.insert_overriding()
        } else {
            ""
        };
        let sql = format!(
            "INSERT INTO {} ({}){overriding} VALUES ({})",
            self.dialect.qualify(self.to.database, self.to.table),
            quoted.join(", "),
            values.join(", ")
        );
        self.show(RowChange::Added, row, || cells);
        self.script.add(&sql)
    }

    fn change(&mut self, row: &[Value], there: &[Value]) -> Result<(), String> {
        let mut set = Vec::new();
        let mut cells = Vec::new();
        for (k, (new, old)) in row.iter().zip(there).enumerate() {
            if same(new, old) {
                continue;
            }
            if let Some(at) = k.checked_sub(self.from.key) {
                self.result.columns[at].rows += 1;
            }
            if self.ignored[k] {
                continue;
            }
            let column = self.to.name(k).to_owned();
            cells.push(CellChange {
                column: column.clone(),
                from: shown(old),
                to: shown(new),
            });
            set.push((column, new.clone()));
        }
        if set.is_empty() {
            self.result.same += 1;
            return Ok(());
        }
        self.result.changed += 1;
        self.show(RowChange::Changed, there, || cells);
        let key = self.key(there);
        self.write(&RowEdit::Update { key, set })
    }
}

/// What a comparison needs to know of a table.
struct Known {
    /// The columns that take values.
    columns: Vec<ColumnInfo>,
    primary: Vec<String>,
    /// The primary key and the unique indexes without NULL.
    unique: Vec<Vec<String>>,
}

async fn known(
    connection: &mut dyn Connection,
    dialect: &dyn Dialect,
    database: &str,
    table: &str,
) -> Result<Known, String> {
    let text = |e: crate::Error| e.to_string();
    connection.use_database(database).await.map_err(text)?;
    for sql in dialect.compare_session() {
        connection.execute(sql, 0).await.map_err(text)?;
    }
    let mut columns = connection
        .table_columns(database, table)
        .await
        .map_err(text)?;
    let indexes = connection
        .table_indexes(database, table)
        .await
        .map_err(text)?;
    columns.retain(|c| !c.is_generated());
    let structure = TableStructure {
        indexes,
        ..TableStructure::default()
    };
    let primary = primary_key(&structure).unwrap_or_default();
    // An index of expressions, or of the start of a text, names no column.
    let filled = |name: &String| columns.iter().any(|c| c.name == *name && !c.nullable);
    let others = structure
        .indexes
        .iter()
        .filter(|i| i.unique && !i.primary && i.columns.iter().all(filled))
        .map(|i| i.columns.clone());
    let unique = std::iter::once(primary.clone())
        .chain(others)
        .filter(|key| !key.is_empty())
        .collect();
    Ok(Known {
        columns,
        primary,
        unique,
    })
}

/// Whether the table has a row that `condition` finds.
async fn has(
    connection: &mut dyn Connection,
    dialect: &dyn Dialect,
    (database, table): (&str, &str),
    condition: &str,
) -> Result<bool, String> {
    let (first, last) = dialect.first_rows(1);
    let sql = format!(
        "SELECT {first}count(*) FROM {} {condition}{last}",
        dialect.qualify(database, table)
    );
    let outcomes = connection.execute(&sql, 1).await;
    let outcomes = outcomes.map_err(|e| e.to_string())?;
    let rows = outcomes.iter().filter_map(|o| match o {
        QueryOutcome::Rows { rows, .. } => rows.rows.first(),
        _ => None,
    });
    Ok(rows.flatten().any(|v| v.to_text() != "0"))
}

/// Whether two rows have the same `key`. Of an index that is only for some
/// of the rows, as of columns that the user chose, nobody knows.
async fn repeats(
    connection: &mut dyn Connection,
    dialect: &dyn Dialect,
    place: (&str, &str),
    key: &[String],
) -> Result<bool, String> {
    let names: Vec<String> = key.iter().map(|k| dialect.quote_identifier(k)).collect();
    let twice = format!("GROUP BY {} HAVING count(*) > 1", names.join(", "));
    has(connection, dialect, place, &twice).await
}

/// Refuses columns that the user chose if they do not tell the rows apart.
async fn check_key(
    connection: &mut dyn Connection,
    dialect: &dyn Dialect,
    place: (&str, &str),
    key: &[String],
) -> Result<(), String> {
    let empty: Vec<String> = key
        .iter()
        .map(|k| format!("{} IS NULL", dialect.quote_identifier(k)))
        .collect();
    let empty = format!("WHERE {}", empty.join(" OR "));
    if has(connection, dialect, place, &empty).await? {
        return Err(NULL_KEY.to_owned());
    }
    if repeats(connection, dialect, place, key).await? {
        return Err(format!(
            "several rows of the table {} have the same {}",
            place.1,
            key.join(", ")
        ));
    }
    Ok(())
}

/// The server numbers the rows by this column of the primary key.
fn numbered(dialect: &dyn Dialect, primary: &[String], column: &ColumnInfo) -> bool {
    let extra = column.extra.to_ascii_uppercase();
    let default = column.default.as_deref().unwrap_or_default();
    primary.contains(&column.name)
        && (extra.contains("AUTO_INCREMENT")
            || extra.contains("IDENTITY")
            || default.starts_with("nextval(")
            || dialect.syntax() == SqlSyntax::Sqlite
                && primary.len() == 1
                && column.data_type.eq_ignore_ascii_case("INTEGER"))
}

/// Compares the table of `job` in `from` with the one in `to`. The
/// statements, which change the second one, go to `file` too. Nothing is
/// changed here.
pub async fn run(
    from: &mut dyn Connection,
    to: &mut dyn Connection,
    dialect: &dyn Dialect,
    job: &CompareJob,
    file: Option<&mut (dyn Write + Send)>,
    progress: &mut (dyn FnMut(ExportProgress) + Send),
    cancelled: &AtomicBool,
) -> Result<DataComparison, String> {
    let exact = dialect.syntax() == SqlSyntax::Postgres;
    let alike = |a: &str, b: &str| {
        if exact {
            a == b
        } else {
            a.to_lowercase() == b.to_lowercase()
        }
    };
    let here = known(from, dialect, &job.database, &job.table).await?;
    let there = known(to, dialect, &job.to_database, &job.to_table).await?;
    let (ours, theirs) = (here.columns, there.columns);
    // The names of a key in the second table.
    let in_theirs = |key: &[String]| -> Option<Vec<String>> {
        let name = |k: &String| theirs.iter().find(|c| alike(k, &c.name));
        key.iter()
            .map(|k| name(k).map(|c| c.name.clone()))
            .collect()
    };
    let one_key = |a: &[String], b: &[String]| {
        a.len() == b.len() && a.iter().all(|k| b.iter().any(|other| alike(k, other)))
    };
    let places = (
        (job.database.as_str(), job.table.as_str()),
        (job.to_database.as_str(), job.to_table.as_str()),
    );
    let mut found = None;
    if job.key.is_empty() {
        for key in here.unique {
            let Some(other) = in_theirs(&key) else {
                continue;
            };
            if !there.unique.iter().any(|k| one_key(k, &key)) {
                continue;
            }
            let sure = one_key(&key, &here.primary) && one_key(&key, &there.primary);
            if sure
                || !(repeats(from, dialect, places.0, &key).await?
                    || repeats(to, dialect, places.1, &other).await?)
            {
                found = Some((key, other));
                break;
            }
        }
    } else {
        for name in &job.key {
            for (columns, table) in [(&ours, &job.table), (&theirs, &job.to_table)] {
                if !columns.iter().any(|c| alike(name, &c.name)) {
                    return Err(format!(
                        "the table {table} has no column {name} to match rows by"
                    ));
                }
            }
        }
        let other = in_theirs(&job.key).unwrap_or_default();
        check_key(from, dialect, places.0, &job.key).await?;
        check_key(to, dialect, places.1, &other).await?;
        found = Some((job.key.clone(), other));
    }
    let Some((key, their_key)) = found else {
        return Err(
            "the tables have no primary key or unique index in common: choose the columns to match the rows by"
                .into(),
        );
    };
    let primary = one_key(&their_key, &there.primary);
    // A row is another one there, so its number means nothing.
    let left_out = |c: &ColumnInfo| {
        // SQL Server never changes a number it gave.
        let fixed = dialect.syntax() == SqlSyntax::TSql && c.extra.starts_with("identity(");
        !their_key.contains(&c.name) && (fixed || !primary && numbered(dialect, &there.primary, c))
    };
    let of_key = |c: &ColumnInfo| key.iter().position(|k| alike(k, &c.name));
    let (mut here, mut there, mut only_here) = (Vec::new(), Vec::new(), Vec::new());
    let mut numbers = Vec::new();
    let mut ordered: Vec<&ColumnInfo> = ours.iter().collect();
    ordered.sort_by_key(|c| of_key(c).unwrap_or(usize::MAX));
    for column in ordered {
        match theirs.iter().find(|c| alike(&c.name, &column.name)) {
            Some(other) if left_out(other) => numbers.push(other.name.clone()),
            Some(other) => {
                here.push(column.clone());
                there.push(other.clone());
            }
            None => only_here.push(column.name.clone()),
        }
    }
    let known = |c: &&ColumnInfo| !ours.iter().any(|o| alike(&o.name, &c.name));
    let only_there = theirs
        .iter()
        .filter(known)
        .map(|c| c.name.clone())
        .collect();
    let length = key.len();
    let ignored = there
        .iter()
        .enumerate()
        .map(|(k, c)| k >= length && job.ignore.iter().any(|name| alike(name, &c.name)))
        .collect();
    let types: Vec<String> = there.iter().map(|c| c.data_type.clone()).collect();
    let (before, after) = dialect.around_rows(&types);
    let (mut before, mut after) = (before.to_owned(), after.to_owned());
    let written: Vec<String> = there.iter().map(|c| c.name.clone()).collect();
    if let Some((on, off)) =
        dialect.identity_insert(&job.to_database, &job.to_table, &there, &written)
    {
        let end = dialect.statement_end();
        before.push_str(&format!("{on}{end}\n"));
        after.insert_str(0, &format!("{off}{end}\n"));
    }
    let named = |c: &ColumnInfo| ColumnChanges {
        name: c.name.clone(),
        rows: 0,
    };
    let result = DataComparison {
        key: there[..length].iter().map(|c| c.name.clone()).collect(),
        primary,
        numbered: numbers,
        columns: there[length..].iter().map(named).collect(),
        only_here,
        only_there,
        ..DataComparison::default()
    };
    let counters = dialect.count_on(&job.to_database, &job.to_table, &there);

    let opened = [
        begin(from, &job.database).await,
        begin(to, &job.to_database).await,
    ];
    let mut comparer = Comparer {
        from: Side {
            connection: &mut *from,
            database: &job.database,
            table: &job.table,
            columns: here,
            key: length,
        },
        to: Side {
            connection: &mut *to,
            database: &job.to_database,
            table: &job.to_table,
            columns: there,
            key: length,
        },
        dialect,
        job,
        ignored,
        script: Script {
            file: file.map(|f| f as &mut (dyn Write + Send)),
            text: String::new(),
            complete: true,
            count: 0,
            before,
            end: dialect.statement_end(),
        },
        result,
        progress,
        cancelled,
        read: 0,
    };
    let done = async {
        comparer.report(0, 0)?;
        comparer.removed().await?;
        comparer.changed().await?;
        if comparer.result.added > 0 {
            for counter in &counters {
                comparer.script.add(counter)?;
            }
        }
        if comparer.script.count > 0 {
            comparer.script.write(&after)?;
        }
        if let Some(file) = &mut comparer.script.file {
            file.flush().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    .await;
    let Comparer { script, result, .. } = comparer;
    let result = DataComparison {
        statements: script.count,
        script: script.text,
        complete: script.complete,
        ..result
    };
    if opened[0] {
        end(from, &job.database).await;
    }
    if opened[1] {
        end(to, &job.to_database).await;
    }
    done.map(|()| result)
}

/// Starts a snapshot; `false` if there is none, so rows that others change
/// meanwhile may show twice or never.
async fn begin(connection: &mut dyn Connection, database: &str) -> bool {
    let snapshot = connection.begin_snapshot(database).await;
    if let Err(error) = &snapshot {
        tracing::warn!("the comparison reads without a snapshot: {error}");
    }
    snapshot.is_ok()
}

async fn end(connection: &mut dyn Connection, database: &str) {
    if let Err(error) = connection.end_snapshot(database).await {
        tracing::debug!("ending the snapshot of a comparison failed: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_the_same_however_they_are_written() {
        let decimal = |s: &str| Value::Decimal(s.into());
        let moment = |s: &str| Value::DateTime(s.into());
        assert!(same(&decimal("1.50"), &decimal("1.5")));
        assert!(same(&decimal("10"), &Value::Int(10)));
        assert!(same(&decimal("10.00"), &Value::UInt(10)));
        assert!(!same(&decimal("10"), &decimal("1")));
        assert!(same(
            &moment("2024-01-01 10:00:00.000"),
            &moment("2024-01-01 10:00:00")
        ));
        assert!(same(&Value::Null, &Value::Null));
        assert!(!same(&Value::Null, &Value::Text(String::new())));
        // A text is what it is.
        assert!(!same(
            &Value::Text("1.50".into()),
            &Value::Text("1.5".into())
        ));
    }

    #[test]
    fn keys_that_cannot_be_compared() {
        assert_eq!(key_of(&[Value::Int(1), Value::Null], 1).unwrap(), ["1"]);
        assert!(key_of(&[Value::Null], 1).is_err());
        assert!(key_of(&[Value::Float(0.1)], 1).is_err());
        assert_eq!(folded(&vec!["Żółć ".into()]), ["żółć"]);
    }
}
