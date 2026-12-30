//! Compares the rows of two tables, of one server or of two, and writes the
//! statements that make the second table hold what the first one does.
//!
//! Rows are found by their primary key. A piece of one table is read in the
//! order of its key, and the other one is asked for the same keys, so the
//! servers need not sort alike and neither table sits in memory.

use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::dump::{after_last, ExportProgress};
use crate::edit::{primary_key, statement, Dialect, RowEdit};
use crate::sql::SqlSyntax;
use crate::{ColumnInfo, Connection, PageQuery, ResultSet, TableStructure, Value};

/// Rows read at once.
const CHUNK: u64 = 1000;
/// Rows that differ which are shown.
const SHOWN_ROWS: usize = 500;
/// Characters shown of a value.
const SHOWN_CHARS: usize = 200;
/// Bytes of statements handed over; a file gets all of them.
const SCRIPT_BYTES: usize = 1024 * 1024;

/// What is compared, and which differences count.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareJob {
    pub database: String,
    pub table: String,
    /// The table that the statements change.
    pub to_database: String,
    pub to_table: String,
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
            Value::Float(_) => {
                Err("a primary key of floating point numbers cannot be compared".to_owned())
            }
            _ => plain(value).ok_or_else(|| "a row has NULL in its primary key".to_owned()),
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
    before: &'static str,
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
            self.write(self.before)?;
        }
        self.count += 1;
        self.write(&format!("{statement};\n"))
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

/// The columns of a table that take values, and those of its primary key.
async fn columns_of(
    connection: &mut dyn Connection,
    database: &str,
    table: &str,
) -> Result<(Vec<ColumnInfo>, Vec<String>), String> {
    let text = |e: crate::Error| e.to_string();
    connection.use_database(database).await.map_err(text)?;
    let columns = connection
        .table_columns(database, table)
        .await
        .map_err(text)?;
    let indexes = connection
        .table_indexes(database, table)
        .await
        .map_err(text)?;
    let structure = TableStructure {
        indexes,
        ..TableStructure::default()
    };
    let key = primary_key(&structure)
        .filter(|key| !key.is_empty())
        .ok_or_else(|| format!("the table {table} has no primary key"))?;
    let taken = columns.into_iter().filter(|c| !c.is_generated()).collect();
    Ok((taken, key))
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
    let (ours, key) = columns_of(from, &job.database, &job.table).await?;
    let (theirs, their_key) = columns_of(to, &job.to_database, &job.to_table).await?;
    let one_key = key.len() == their_key.len()
        && key
            .iter()
            .all(|k| their_key.iter().any(|other| alike(k, other)));
    if !one_key {
        return Err(format!(
            "the primary keys differ: {} and {}",
            key.join(", "),
            their_key.join(", ")
        ));
    }
    let of_key = |c: &ColumnInfo| key.iter().position(|k| alike(k, &c.name));
    let (mut here, mut there, mut only_here) = (Vec::new(), Vec::new(), Vec::new());
    let mut ordered: Vec<&ColumnInfo> = ours.iter().collect();
    ordered.sort_by_key(|c| of_key(c).unwrap_or(usize::MAX));
    for column in ordered {
        match theirs.iter().find(|c| alike(&c.name, &column.name)) {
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
    let named = |c: &ColumnInfo| ColumnChanges {
        name: c.name.clone(),
        rows: 0,
    };
    let result = DataComparison {
        key: there[..length].iter().map(|c| c.name.clone()).collect(),
        columns: there[length..].iter().map(named).collect(),
        only_here,
        only_there,
        ..DataComparison::default()
    };
    let counters = dialect.count_on(&job.to_database, &job.to_table, &there);

    let opened = [
        begin(from, dialect, &job.database).await?,
        begin(to, dialect, &job.to_database).await?,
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
            comparer.script.write(after)?;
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

/// Prepares a connection for reading; `false` if rows that others change
/// meanwhile may show twice or never.
async fn begin(
    connection: &mut dyn Connection,
    dialect: &dyn Dialect,
    database: &str,
) -> Result<bool, String> {
    for sql in dialect.compare_session() {
        let set = connection.execute(sql, 0).await;
        set.map_err(|e| e.to_string())?;
    }
    let snapshot = connection.begin_snapshot(database).await;
    if let Err(error) = &snapshot {
        tracing::warn!("the comparison reads without a snapshot: {error}");
    }
    Ok(snapshot.is_ok())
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
