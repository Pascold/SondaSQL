//! Reads the sheets of Excel files (`.xlsx`, `.xlsm`) for the import into a
//! table. The cells are read one after another on a thread of its own; only
//! the texts of the workbook sit in memory.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use calamine::{
    CellErrorType, DataRef, ExcelDateTime, ExcelDateTimeType, Reader, SheetType, SheetVisible, Xlsx,
};
use tokio::sync::mpsc;

use crate::csv_import::{CsvFormat, CsvPreview, Record, PREVIEW_ROWS};

/// Rows handed over at once, and how many such pieces wait for the
/// database. The file is read no further than that.
const PIECE: usize = 200;
const WAITING: usize = 4;
const DAY_MS: i64 = 86_400_000;

/// What a column of the table takes, as far as it changes how a cell is
/// written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Text,
    /// Keeps every digit of a floating point number.
    Float,
    /// Has a time with every date.
    DateTime,
    Other,
}

impl Target {
    pub(crate) fn of(data_type: &str) -> Self {
        let data_type = data_type.to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| data_type.contains(w));
        if has(&["char", "text", "clob", "enum"]) {
            Self::Text
        } else if has(&["double", "float", "real"]) {
            Self::Float
        } else if has(&["datetime", "timestamp"]) {
            Self::DateTime
        } else {
            Self::Other
        }
    }
}

/// Counts the bytes read of a file, for the progress.
struct Counted {
    file: File,
    read: Arc<AtomicU64>,
}

impl Read for Counted {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let count = self.file.read(buffer)?;
        self.read.fetch_add(count as u64, Ordering::Relaxed);
        Ok(count)
    }
}

impl Seek for Counted {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(to)
    }
}

type Book = Xlsx<BufReader<Counted>>;

/// The first bytes of older Excel files, and of those with a password.
const OLD_FILE: &[u8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1";

fn starts_with(path: &Path, start: &[u8]) -> std::io::Result<bool> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(start.len() as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes == start)
}

/// True for a file that is read as a workbook rather than as text.
pub(crate) fn is_workbook(path: &Path) -> std::io::Result<bool> {
    // An `.xlsx` file is a ZIP archive.
    Ok(starts_with(path, b"PK\x03\x04")? || starts_with(path, OLD_FILE)?)
}

fn open(path: &Path, read: Arc<AtomicU64>) -> Result<Book, String> {
    if starts_with(path, OLD_FILE).map_err(|e| e.to_string())? {
        return Err(
            "this is an old Excel file (.xls) or one with a password: save it as .xlsx without a password"
                .into(),
        );
    }
    let file = File::open(path).map_err(|e| e.to_string())?;
    Xlsx::new(BufReader::new(Counted { file, read })).map_err(unreadable)
}

fn unreadable(error: impl std::fmt::Display) -> String {
    format!("the Excel file cannot be read: {error}")
}

/// `ms` milliseconds as `13:05:09`, with the hours going on after 24.
fn clock(ms: i64) -> String {
    let (sign, ms) = (if ms < 0 { "-" } else { "" }, ms.abs());
    let (seconds, parts) = (ms / 1000, ms % 1000);
    let mut text = format!(
        "{sign}{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    if parts > 0 {
        text.push_str(&format!(".{parts:03}"));
    }
    text
}

fn date_time(value: &ExcelDateTime, from_1904: bool, target: Target) -> String {
    // Excel counts days; times are parts of one, to the millisecond.
    let ms = (value.as_f64() * DAY_MS as f64).round() as i64;
    if value.is_duration() || ms < DAY_MS {
        // A time alone has no day.
        return clock(ms);
    }
    let day = ExcelDateTime::new((ms / DAY_MS) as f64, ExcelDateTimeType::DateTime, from_1904);
    let (year, month, date, ..) = day.to_ymd_hms_milli();
    let day = format!("{year:04}-{month:02}-{date:02}");
    match ms % DAY_MS {
        0 if target != Target::DateTime => day,
        time => format!("{day} {}", clock(time)),
    }
}

/// A number with the 15 digits that Excel shows: it stores 0.1 + 0.2 as
/// 0.30000000000000004.
fn number(value: f64, target: Target) -> String {
    let shown = if target == Target::Float {
        value
    } else {
        format!("{value:.14e}").parse().unwrap_or(value)
    };
    if shown == 0.0 {
        return "0".into();
    }
    shown.to_string()
}

fn text(cell: &DataRef<'_>, from_1904: bool, target: Target) -> String {
    match cell {
        DataRef::Empty => String::new(),
        DataRef::Int(value) => value.to_string(),
        DataRef::Float(value) => number(*value, target),
        DataRef::String(value) => value.clone(),
        DataRef::SharedString(value) => (*value).to_owned(),
        DataRef::Bool(value) => match (target, value) {
            (Target::Text, true) => "TRUE",
            (Target::Text, false) => "FALSE",
            (_, true) => "1",
            (_, false) => "0",
        }
        .into(),
        DataRef::DateTime(value) => date_time(value, from_1904, target),
        DataRef::DateTimeIso(value) => value.replacen('T', " ", 1).trim_end_matches('Z').into(),
        DataRef::DurationIso(value) => value.clone(),
        // As Excel shows it: the table refuses it where it takes no texts.
        DataRef::Error(error) => match error {
            CellErrorType::NA => "#N/A".into(),
            other => other.to_string(),
        },
    }
}

/// Goes through the rows of `sheet` that are not empty until `each` says
/// stop with `false`. `target` says what a column goes to; `None` leaves it
/// empty.
fn rows(
    book: &mut Book,
    sheet: &str,
    target: impl Fn(usize) -> Option<Target>,
    mut each: impl FnMut(Record) -> bool,
) -> Result<(), String> {
    let from_1904 = book.has_1904_epoch();
    let mut cells = book.worksheet_cells_reader(sheet).map_err(unreadable)?;
    let mut record = Record {
        line: 0,
        fields: Vec::new(),
    };
    let mut filled = false;
    loop {
        let cell = cells.next_cell().map_err(unreadable)?;
        let line = cell.as_ref().map(|c| c.get_position().0 as usize + 1);
        if line != Some(record.line) {
            let fields = std::mem::take(&mut record.fields);
            let done = Record {
                line: record.line,
                fields,
            };
            if std::mem::take(&mut filled) && !each(done) {
                return Ok(());
            }
        }
        let (Some(cell), Some(line)) = (cell, line) else {
            return Ok(());
        };
        record.line = line;
        let column = cell.get_position().1 as usize;
        let target = target(column);
        let value = text(cell.get_value(), from_1904, target.unwrap_or(Target::Text));
        if value.is_empty() {
            continue;
        }
        // Also of a column that is left out: its row is not empty.
        filled = true;
        if target.is_some() {
            if record.fields.len() <= column {
                record.fields.resize(column + 1, String::new());
            }
            record.fields[column] = value;
        }
    }
}

/// Goes through the rows of `sheet` in the workbook at `path` until `each`
/// says stop with `false`.
pub(crate) fn each_row(
    path: &Path,
    sheet: &str,
    target: Target,
    each: impl FnMut(Record) -> bool,
) -> Result<(), String> {
    let mut book = open(path, Arc::default())?;
    rows(&mut book, sheet, |_| Some(target), each)
}

/// The start of a sheet of the workbook at `path`, by default the first one
/// that is not hidden.
pub(crate) fn preview(
    path: &Path,
    sheet: Option<String>,
    header: bool,
    decimal_comma: Option<bool>,
) -> Result<CsvPreview, String> {
    let mut book = open(path, Arc::default())?;
    let sheets: Vec<_> = book
        .sheets_metadata()
        .iter()
        .filter(|s| s.typ == SheetType::WorkSheet)
        .cloned()
        .collect();
    let first = || {
        let shown = sheets.iter().find(|s| s.visible == SheetVisible::Visible);
        shown.or(sheets.first()).map(|s| s.name.clone())
    };
    let sheet = sheet
        .or_else(first)
        .ok_or("the Excel file has no sheet with cells")?;
    let mut records = Vec::new();
    rows(
        &mut book,
        &sheet,
        |_| Some(Target::Text),
        |record| {
            records.push(record);
            records.len() <= PREVIEW_ROWS
        },
    )?;
    let format = CsvFormat {
        header,
        sheet: Some(sheet),
        decimal_comma,
        ..CsvFormat::default()
    };
    let size = path.metadata().map_err(|e| e.to_string())?.len();
    Ok(CsvPreview {
        sheets: sheets.into_iter().map(|s| s.name).collect(),
        ..CsvPreview::of(format, records, size)
    })
}

enum Piece {
    Rows(Vec<Record>),
    Failed(String),
    End,
}

/// The rows of a sheet, read on a thread while others go to the database.
pub(crate) struct Rows {
    pieces: mpsc::Receiver<Piece>,
    read: Arc<AtomicU64>,
    /// Bytes of the file.
    pub(crate) total: u64,
}

impl Rows {
    /// Starts reading `sheet`. `targets` are the columns of the table that
    /// those of the sheet go to; the others are left out.
    pub(crate) fn read(
        path: &Path,
        sheet: String,
        targets: Vec<Option<Target>>,
    ) -> Result<Self, String> {
        let total = path.metadata().map_err(|e| e.to_string())?.len();
        let read = Arc::new(AtomicU64::new(0));
        let (sender, pieces) = mpsc::channel(WAITING);
        let (path, counter) = (path.to_owned(), read.clone());
        let work = move || {
            let mut waiting = Vec::with_capacity(PIECE);
            let result = open(&path, counter).and_then(|mut book| {
                rows(
                    &mut book,
                    &sheet,
                    |column| targets.get(column).copied().flatten(),
                    |record| {
                        waiting.push(record);
                        // Nobody listens after a failure or a cancel.
                        waiting.len() < PIECE
                            || sender
                                .blocking_send(Piece::Rows(std::mem::take(&mut waiting)))
                                .is_ok()
                    },
                )
            });
            let last = match result {
                Ok(()) => {
                    let _ = sender.blocking_send(Piece::Rows(waiting));
                    Piece::End
                }
                Err(message) => Piece::Failed(message),
            };
            let _ = sender.blocking_send(last);
        };
        std::thread::Builder::new()
            .name("excel".into())
            .spawn(work)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            pieces,
            read,
            total,
        })
    }

    /// The next rows, or `None` after the last. Waiting may be given up and
    /// begun again.
    pub(crate) async fn next(&mut self) -> Result<Option<Vec<Record>>, String> {
        match self.pieces.recv().await {
            Some(Piece::Rows(rows)) => Ok(Some(rows)),
            Some(Piece::End) => Ok(None),
            Some(Piece::Failed(message)) => Err(message),
            None => Err(unreadable("reading broke off")),
        }
    }

    /// Bytes of the file read so far.
    pub(crate) fn bytes(&self) -> u64 {
        self.read.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Column, ResultSet, Value};

    /// A workbook of the exporter with these columns and rows.
    fn file(columns: &[&str], rows: Vec<Vec<Value>>) -> tempfile::NamedTempFile {
        let result = ResultSet {
            columns: columns.iter().map(|n| column(n)).collect(),
            rows,
        };
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let mut book = crate::xlsx::Workbook::new("people");
        book.add(&mut file, &result).unwrap();
        book.finish(&mut file).unwrap();
        file
    }

    fn column(name: &str) -> Column {
        Column {
            name: name.into(),
            type_name: String::new(),
            source: None,
            read_only: false,
        }
    }

    fn read(path: &Path, targets: &[Option<Target>]) -> Result<Vec<Record>, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut rows = Rows::read(path, "people".into(), targets.to_vec())?;
            let mut all = Vec::new();
            while let Some(records) = rows.next().await? {
                all.extend(records);
            }
            Ok(all)
        })
    }

    #[test]
    fn what_is_exported_comes_back() {
        let texts = ["Zażółć 😀", "0012", " a\nb ", "_x0041_ & <b>", "\u{1b}[0m"];
        let mut rows: Vec<Vec<Value>> = texts
            .iter()
            .enumerate()
            .map(|(n, text)| {
                vec![
                    Value::Int(n as i64),
                    Value::Text((*text).into()),
                    Value::Decimal("10.50".into()),
                    Value::Float(0.1 + 0.2),
                    Value::Date("2024-02-29".into()),
                    Value::DateTime("2024-02-29 13:05:09.250".into()),
                    Value::Time("26:05:09".into()),
                ]
            })
            .collect();
        rows.push(vec![Value::Null; 7]);
        rows.push(vec![
            Value::Int(9),
            Value::Null,
            Value::Null,
            Value::Null,
            Value::DateTime("2024-02-29 00:00:00".into()),
            Value::DateTime("2024-02-29 00:00:00".into()),
            Value::Time("00:00:00".into()),
        ]);
        let names = ["id", "name", "price", "part", "day", "at", "long"];
        let file = file(&names, rows);
        let preview = preview(file.path(), None, true, None).unwrap();
        assert_eq!(preview.sheets, ["people"]);
        assert_eq!(preview.format.sheet.as_deref(), Some("people"));
        assert_eq!(preview.header.unwrap(), names);
        assert_eq!(preview.columns, 7);
        assert_eq!(preview.rows.len(), 6, "an empty row is none");
        assert_eq!(preview.rows[0][3], "0.3");

        let targets = [
            Some(Target::Other),
            Some(Target::Text),
            Some(Target::Other),
            Some(Target::Float),
            Some(Target::Other),
            Some(Target::DateTime),
            Some(Target::Other),
        ];
        let read = read(file.path(), &targets).unwrap();
        for (n, text) in texts.iter().enumerate() {
            let id = n.to_string();
            let expected = [
                id.as_str(),
                text,
                "10.5",
                "0.30000000000000004",
                "2024-02-29",
                "2024-02-29 13:05:09.250",
                "26:05:09",
            ];
            assert_eq!(read[n + 1].fields, expected);
        }
        let last = read.last().unwrap();
        assert_eq!(last.line, 8, "the row of the sheet");
        assert_eq!(
            last.fields,
            [
                "9",
                "",
                "",
                "",
                "2024-02-29",
                "2024-02-29 00:00:00",
                "00:00:00"
            ]
        );
    }

    #[test]
    fn many_rows_and_columns_left_out() {
        let rows = (0..1001)
            .map(|n| vec![Value::Int(n), Value::Text("x".into())])
            .collect();
        let file = file(&["id", "name"], rows);
        let read = read(file.path(), &[None, Some(Target::Text)]).unwrap();
        assert_eq!(read.len(), 1002);
        assert_eq!(read[1001].fields, ["", "x"]);
        // A reader that is not needed any more ends.
        drop(Rows::read(file.path(), "people".into(), Vec::new()).unwrap());
    }

    #[test]
    fn cells_become_texts() {
        let date = |value, from_1904, target| {
            let kind = ExcelDateTimeType::DateTime;
            date_time(
                &ExcelDateTime::new(value, kind, from_1904),
                from_1904,
                target,
            )
        };
        assert_eq!(date(45_351.0, false, Target::Other), "2024-02-29");
        assert_eq!(date(43_889.0, true, Target::Other), "2024-02-29");
        assert_eq!(date(0.5, false, Target::Other), "12:00:00");
        // A moment before midnight is midnight to the millisecond.
        assert_eq!(
            date(45_350.999_999_999_9, false, Target::DateTime),
            "2024-02-29 00:00:00"
        );
        assert_eq!(number(1e21, Target::Other), "1000000000000000000000");
        assert_eq!(number(-0.0, Target::Other), "0");
        assert_eq!(number(-1.25, Target::Other), "-1.25");
        assert_eq!(text(&DataRef::Bool(true), false, Target::Text), "TRUE");
        assert_eq!(text(&DataRef::Bool(true), false, Target::Other), "1");
        let error = DataRef::Error(CellErrorType::Div0);
        assert_eq!(text(&error, false, Target::Other), "#DIV/0!");
    }

    #[test]
    fn other_files_say_what_they_are() {
        let folder = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = folder.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let old = write("old.xls", OLD_FILE);
        assert!(is_workbook(&old).unwrap());
        assert!(preview(&old, None, true, None)
            .unwrap_err()
            .contains("(.xls)"));
        let broken = write("broken.xlsx", b"PK\x03\x04 and nothing more");
        assert!(preview(&broken, None, true, None)
            .unwrap_err()
            .starts_with("the Excel file cannot be read"));
        assert!(read(&broken, &[]).is_err());
        assert!(!is_workbook(&write("a.csv", b"a,b")).unwrap());
        assert!(!is_workbook(&write("empty.csv", b"")).unwrap());
    }
}
