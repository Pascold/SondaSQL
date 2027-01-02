//! A new table for the rows of a CSV or Excel file: the file is read once,
//! and each column gets a type that all its values fit.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::csv_import::{self, CsvFormat, Record};
use crate::design::ColumnDesign;
use crate::edit::Dialect;
use crate::excel::{self, Target};

/// Reading a large file for longer than this is not worth the wait: the
/// types are those of the rows read until then.
const PATIENCE: Duration = Duration::from_secs(8);
/// Whole numbers and decimals with more digits are kept as texts: they are
/// numbers of accounts or parcels rather than amounts.
const MAX_DIGITS: usize = 18;
/// Values remembered to tell whether a column has each only once.
const MAX_SEEN: usize = 1_000_000;
/// Longest name of a column; databases take 63 bytes or 64 characters.
const MAX_NAME: usize = 60;

/// What the values of a column are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    /// `big` ones do not fit in 32 bits.
    Integer {
        big: bool,
    },
    Decimal {
        whole: usize,
        places: usize,
    },
    Float,
    Date,
    /// `parts`: digits after the seconds.
    DateTime {
        parts: usize,
    },
    Time {
        parts: usize,
    },
    /// The longest one has so many characters.
    Text {
        chars: usize,
    },
}

/// How the file is read; the fields are as in
/// [`crate::csv_import::CsvImport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuessOptions {
    pub format: CsvFormat,
    /// Columns of the file.
    pub columns: usize,
    pub empty_as_null: bool,
    pub null_text: String,
}

/// The columns proposed for the new table, one for each of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuessedTable {
    pub columns: Vec<ColumnDesign>,
    /// The column that can be the primary key: whole numbers, each once.
    pub key: Option<usize>,
    /// Rows read, and whether they are all of the file.
    pub rows: u64,
    pub complete: bool,
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

fn number(text: &str, length: usize, max: u32) -> Option<u32> {
    (text.len() == length && digits(text))
        .then(|| text.parse().ok())
        .flatten()
        .filter(|n| *n <= max)
}

fn is_date(text: &str) -> bool {
    let mut parts = text.split('-');
    let mut next = |length, max| parts.next().and_then(|p| number(p, length, max));
    let (Some(year), Some(month), Some(day)) = (next(4, 9999), next(2, 12), next(2, 31)) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    parts.next().is_none() && year >= 1000 && month > 0 && (1..=last).contains(&day)
}

/// The digits after the seconds of a time of day such as `13:05` or
/// `13:05:09.250`; `None` for another text.
fn time_parts(text: &str) -> Option<usize> {
    let (clock, parts) = match text.split_once('.') {
        Some((clock, parts)) if digits(parts) && parts.len() <= 6 => (clock, parts.len()),
        Some(_) => return None,
        None => (text, 0),
    };
    let fields: Vec<&str> = clock.split(':').collect();
    let fits = match fields.as_slice() {
        [h, m] => parts == 0 && number(h, 2, 23).is_some() && number(m, 2, 59).is_some(),
        [h, m, s] => {
            number(h, 2, 23).is_some() && number(m, 2, 59).is_some() && number(s, 2, 59).is_some()
        }
        _ => false,
    };
    fits.then_some(parts)
}

/// What one value is.
fn kind_of(text: &str) -> ColumnKind {
    let as_text = ColumnKind::Text {
        chars: text.chars().count(),
    };
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    if unsigned.starts_with(|c: char| c.is_ascii_digit()) {
        let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
            Some((mantissa, exponent)) => (mantissa, Some(exponent)),
            None => (unsigned, None),
        };
        let (whole, places) = match mantissa.split_once('.') {
            Some((whole, places)) => (whole, Some(places)),
            None => (mantissa, None),
        };
        // `007` is a code: as a number it would lose its zeros.
        let plain =
            digits(whole) && places.is_none_or(digits) && (whole == "0" || !whole.starts_with('0'));
        if plain {
            let places = places.map_or(0, str::len);
            if let Some(exponent) = exponent {
                let power = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
                let fits = digits(power) && text.parse().is_ok_and(f64::is_finite);
                return if fits { ColumnKind::Float } else { as_text };
            }
            return if whole.len() + places > MAX_DIGITS {
                as_text
            } else if places > 0 {
                ColumnKind::Decimal {
                    whole: whole.len(),
                    places,
                }
            } else {
                ColumnKind::Integer {
                    big: text.parse::<i32>().is_err(),
                }
            };
        }
    }
    if is_date(text) {
        return ColumnKind::Date;
    }
    if let Some(parts) = time_parts(text) {
        return ColumnKind::Time { parts };
    }
    if let Some((date, time)) = text.split_once([' ', 'T']) {
        if let (true, Some(parts)) = (is_date(date), time_parts(time)) {
            return ColumnKind::DateTime { parts };
        }
    }
    as_text
}

/// As [`kind_of`], in a file with decimal commas.
fn kind_with_comma(text: &str) -> ColumnKind {
    match csv_import::with_decimal_point(text) {
        Some(number) => match kind_of(&number) {
            ColumnKind::Text { .. } => kind_of(text),
            kind => kind,
        },
        None => match kind_of(text) {
            // `1.234` may be over a thousand there.
            ColumnKind::Decimal { whole, places: 3 } if whole <= 3 && !text.contains("0.") => {
                ColumnKind::Text {
                    chars: text.chars().count(),
                }
            }
            kind => kind,
        },
    }
}

/// What takes both kinds, `None` if only a text does.
fn both(a: ColumnKind, b: ColumnKind) -> Option<ColumnKind> {
    use ColumnKind::*;
    Some(match (a, b) {
        (Integer { big: a }, Integer { big: b }) => Integer { big: a || b },
        (Decimal { whole, places }, Integer { big })
        | (Integer { big }, Decimal { whole, places }) => {
            // Whole numbers may have more digits than those with places.
            let whole = whole.max(if big { MAX_DIGITS } else { 10 });
            Decimal { whole, places }
        }
        (
            Decimal {
                whole: a,
                places: p,
            },
            Decimal {
                whole: b,
                places: q,
            },
        ) => Decimal {
            whole: a.max(b),
            places: p.max(q),
        },
        (Float, Integer { .. } | Decimal { .. } | Float)
        | (Integer { .. } | Decimal { .. }, Float) => Float,
        (Date, Date) => Date,
        (Date, DateTime { parts }) | (DateTime { parts }, Date) => DateTime { parts },
        (DateTime { parts: a }, DateTime { parts: b }) => DateTime { parts: a.max(b) },
        (Time { parts: a }, Time { parts: b }) => Time { parts: a.max(b) },
        _ => return None,
    })
}

/// What is known of a column so far.
#[derive(Default)]
struct Column {
    /// `None` while every value is NULL.
    kind: Option<ColumnKind>,
    /// Characters of the longest value, also of one that is no text.
    chars: usize,
    nulls: bool,
    /// Values so far, while each came once; `None` once one came again or
    /// there are too many.
    seen: Option<HashSet<i64>>,
    /// The last one, while each is larger than the one before.
    last: Option<i64>,
    rising: bool,
}

impl Column {
    fn add(&mut self, text: &str, decimal_comma: bool) {
        let chars = text.chars().count();
        self.chars = self.chars.max(chars);
        if let Some(ColumnKind::Text { .. }) = self.kind {
            return;
        }
        let kind = if decimal_comma {
            kind_with_comma(text)
        } else {
            kind_of(text)
        };
        self.kind = match self.kind {
            None => Some(kind),
            Some(known) => both(known, kind).or(Some(ColumnKind::Text { chars })),
        };
        if let (Some(seen), Ok(value)) = (&mut self.seen, text.parse()) {
            if seen.len() >= MAX_SEEN || !seen.insert(value) {
                self.seen = None;
            }
        }
        if let (true, Ok(value)) = (self.rising, text.parse::<i64>()) {
            self.rising = self.last.is_none_or(|last| last < value);
            self.last = Some(value);
        }
    }

    fn kind(&self) -> ColumnKind {
        match self.kind {
            Some(ColumnKind::Text { .. }) | None => ColumnKind::Text { chars: self.chars },
            Some(kind) => kind,
        }
    }

    /// Whole numbers, each only once, and no NULL.
    fn is_key(&self) -> bool {
        matches!(self.kind, Some(ColumnKind::Integer { .. }))
            && !self.nulls
            && (self.rising || self.seen.is_some())
    }
}

/// Names for the columns of a table from the header of a file: none empty,
/// too long or there twice.
fn names(header: &[String], columns: usize) -> Vec<String> {
    let mut taken = BTreeSet::new();
    (0..columns)
        .map(|at| {
            let mut name = String::new();
            for c in header.get(at).map_or("", |n| n.trim()).chars() {
                if name.len() + c.len_utf8() > MAX_NAME {
                    break;
                }
                name.push(if c.is_control() { ' ' } else { c });
            }
            let mut name = name.trim().to_owned();
            if name.is_empty() {
                name = format!("column_{}", at + 1);
            }
            let free = std::iter::once(name.clone())
                .chain((2..).map(|n| format!("{name}_{n}")))
                .find(|n| !taken.contains(&n.to_lowercase()))
                .expect("numbers do not end");
            taken.insert(free.to_lowercase());
            free
        })
        .collect()
}

/// Reads the file at `path` and proposes the columns of a table for its
/// rows, in the types of `dialect`.
pub fn guess(
    path: &Path,
    dialect: &dyn Dialect,
    options: &GuessOptions,
) -> Result<GuessedTable, String> {
    guess_within(path, dialect, options, PATIENCE)
}

fn guess_within(
    path: &Path,
    dialect: &dyn Dialect,
    options: &GuessOptions,
    patience: Duration,
) -> Result<GuessedTable, String> {
    let started = Instant::now();
    let mut header = options.format.header.then(Vec::new);
    let mut header_read = !options.format.header;
    let mut columns: Vec<Column> = (0..options.columns)
        .map(|_| Column {
            seen: Some(HashSet::new()),
            rising: true,
            ..Column::default()
        })
        .collect();
    let (mut rows, mut complete) = (0_u64, true);
    let is_null = |text: &str| {
        (text.is_empty() && options.empty_as_null)
            || (!options.null_text.is_empty() && text == options.null_text)
    };
    let decimal_comma = options.format.decimal_comma == Some(true);
    let mut each = |record: Record| {
        if !std::mem::replace(&mut header_read, true) {
            header = Some(record.fields);
            return true;
        }
        rows += 1;
        for (at, column) in columns.iter_mut().enumerate() {
            match record.fields.get(at).map_or("", String::as_str) {
                text if is_null(text) => column.nulls = true,
                text => column.add(text, decimal_comma),
            }
        }
        if rows % 256 == 0 && started.elapsed() > patience {
            complete = false;
        }
        complete
    };
    match &options.format.sheet {
        Some(sheet) => excel::each_row(path, sheet, Target::Other, &mut each)?,
        None => csv_import::each_record(path, &options.format, &mut each)?,
    }
    let names = names(header.as_deref().unwrap_or_default(), options.columns);
    let kinds: Vec<ColumnKind> = columns.iter().map(Column::kind).collect();
    let named_id = |at: &usize| names[*at].eq_ignore_ascii_case("id");
    let key = (0..columns.len())
        .find(named_id)
        .or((!columns.is_empty()).then_some(0))
        .filter(|at| complete && rows > 0 && columns[*at].is_key());
    let columns = names
        .into_iter()
        .zip(dialect.types_for(&kinds))
        .map(|(name, (data_type, length))| ColumnDesign {
            name,
            data_type,
            length,
            nullable: true,
            ..ColumnDesign::default()
        })
        .collect();
    Ok(GuessedTable {
        columns,
        key,
        rows,
        complete,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;

    struct Plain;

    impl Dialect for Plain {
        fn quote_identifier(&self, name: &str) -> String {
            name.to_owned()
        }

        fn literal(&self, value: &Value) -> String {
            value.to_text()
        }
    }

    fn table(text: &str, columns: usize) -> GuessedTable {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.csv");
        std::fs::write(&path, text).unwrap();
        let options = GuessOptions {
            format: CsvFormat::default(),
            columns,
            empty_as_null: true,
            null_text: "\\N".into(),
        };
        guess(&path, &Plain, &options).unwrap()
    }

    #[test]
    fn values_have_kinds() {
        use ColumnKind::*;
        for (text, kind) in [
            ("0", Integer { big: false }),
            ("-12", Integer { big: false }),
            ("3000000000", Integer { big: true }),
            (
                "0.50",
                Decimal {
                    whole: 1,
                    places: 2,
                },
            ),
            ("1e5", Float),
            ("2024-02-29", Date),
            ("2024-02-29 10:00:00.5", DateTime { parts: 1 }),
            ("2024-02-29T10:00", DateTime { parts: 0 }),
            ("23:59", Time { parts: 0 }),
        ] {
            assert_eq!(kind_of(text), kind, "{text}");
        }
        for text in [
            "007",
            "+5",
            "1,5",
            "1.",
            ".5",
            "-",
            "1e",
            "1e999",
            "12345678901234567890",
            "2023-02-29",
            "31.12.2024",
            "24:00:00",
            "2024-01-01 10:00:00+01",
            "0000-00-00",
            " 1",
            "",
        ] {
            assert!(matches!(kind_of(text), Text { .. }), "{text}");
        }
    }

    #[test]
    fn decimal_commas_make_numbers() {
        use ColumnKind::*;
        for (text, whole, places) in [("1,50", 1, 2), ("1 234,5", 4, 1), ("0.125", 1, 3)] {
            assert_eq!(kind_with_comma(text), Decimal { whole, places }, "{text}");
        }
        assert_eq!(kind_with_comma("-12"), Integer { big: false });
        for text in ["007,5", "1.234", "1,2,3", "1 234"] {
            assert!(matches!(kind_with_comma(text), Text { .. }), "{text}");
        }
    }

    #[test]
    fn columns_take_every_value() {
        let table = table(
            "ID,name,price,born,seen,code,Name,,mixed\n\
             3,Ewa,1.5,2024-01-31,2024-01-31,01,x,,1\n\
             1,\\N,20,,2024-01-31 10:00:00,2,y,,a longer text\n",
            9,
        );
        let shown: Vec<(&str, String)> = table
            .columns
            .iter()
            .map(|c| (c.name.as_str(), format!("{} {}", c.data_type, c.length)))
            .collect();
        let expected = [
            ("ID", "integer "),
            ("name", "varchar 50"),
            ("price", "decimal 11,1"),
            ("born", "date "),
            ("seen", "timestamp "),
            ("code", "varchar 50"),
            ("Name_2", "varchar 50"),
            ("column_8", "varchar 50"),
            ("mixed", "varchar 50"),
        ];
        assert_eq!(shown, expected.map(|(n, t)| (n, t.to_owned())));
        assert_eq!(table.key, Some(0));
        assert_eq!((table.rows, table.complete), (2, true));
    }

    #[test]
    fn a_key_has_each_value_once() {
        assert_eq!(table("n\n2\n1\n2\n", 1).key, None);
        assert_eq!(table("n,m\n2,1\n,2\n", 2).key, None);
        assert_eq!(table("a,id\nx,1\ny,2\n", 2).key, Some(1));
        assert_eq!(table("id\n", 1).key, None);
    }

    #[test]
    fn a_long_file_is_not_read_to_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.csv");
        std::fs::write(&path, "id\n".to_owned() + &"1\n".repeat(1000)).unwrap();
        let options = GuessOptions {
            format: CsvFormat::default(),
            columns: 1,
            empty_as_null: true,
            null_text: String::new(),
        };
        let table = guess_within(&path, &Plain, &options, Duration::ZERO).unwrap();
        assert_eq!((table.rows, table.complete), (256, false));
    }
}
