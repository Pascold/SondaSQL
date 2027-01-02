//! Import of a CSV file into a table: the file is read in chunks, its
//! records parsed and sent as `INSERT` statements of many rows each, over
//! a connection of its own, so files larger than the memory work too. The
//! sheets of Excel files (see [`crate::excel`]) go the same way.

use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::edit::Dialect;
use crate::excel;
use crate::import::{self, ImportError, ImportIssue, ImportProgress, ImportSummary, Source};
use crate::{ColumnInfo, Connection, Value};

/// Bytes read from the file at once.
const CHUNK: usize = 1024 * 1024;
/// Bytes of the file read for the preview.
const PREVIEW_BYTES: usize = 256 * 1024;
/// Records shown in the preview.
pub const PREVIEW_ROWS: usize = 100;
/// Rows of one `INSERT`, unless it grows past [`BATCH_BYTES`] first.
const BATCH_ROWS: usize = 1000;
/// Servers accept statements of a few MiB at least (`max_allowed_packet`).
const BATCH_BYTES: usize = 1024 * 1024;
const PROGRESS_EVERY: Duration = Duration::from_millis(200);
/// Separators tried when the file does not say.
const DELIMITERS: [char; 4] = [',', ';', '\t', '|'];

/// How the text of the file is stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Encoding {
    #[default]
    Utf8,
    Utf16Le,
    Utf16Be,
    /// Central European, as Excel saves CSV on Polish Windows.
    Windows1250,
    /// Western European.
    Windows1252,
    #[serde(rename = "iso8859_2")]
    Iso8859_2,
    #[serde(rename = "iso8859_1")]
    Iso8859_1,
}

impl Encoding {
    pub const ALL: [Encoding; 7] = [
        Encoding::Utf8,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
        Encoding::Windows1250,
        Encoding::Windows1252,
        Encoding::Iso8859_2,
        Encoding::Iso8859_1,
    ];

    /// The name people know it by.
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Windows1250 => "Windows-1250",
            Encoding::Windows1252 => "Windows-1252",
            Encoding::Iso8859_2 => "ISO-8859-2",
            Encoding::Iso8859_1 => "ISO-8859-1",
        }
    }
}

/// How the file is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvFormat {
    pub delimiter: char,
    /// Fields in these quotes may hold delimiters and line breaks; a quote
    /// inside is written twice. `None` for files without quotes.
    pub quote: Option<char>,
    /// The first record names the columns and is not imported.
    pub header: bool,
    pub encoding: Encoding,
    /// The sheet read of an Excel file, which has no separators, quotes or
    /// encoding to choose; `None` for a CSV file.
    #[serde(default)]
    pub sheet: Option<String>,
    /// Fractions are written as `1,5`. `None` for the preview to look for
    /// them in the file, which means no elsewhere.
    #[serde(default)]
    pub decimal_comma: Option<bool>,
}

impl Default for CsvFormat {
    fn default() -> Self {
        Self {
            delimiter: ',',
            quote: Some('"'),
            header: true,
            encoding: Encoding::Utf8,
            sheet: None,
            decimal_comma: None,
        }
    }
}

/// Lines of uneven rows that are listed.
const UNEVEN_LINES: usize = 10;

/// Rows with another number of fields than the first record of the file.
/// They are imported, but a missing or stray separator may have moved
/// their values to other columns.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnevenRows {
    /// Fields of the first record; 0 before it is read.
    pub expected: usize,
    pub rows: u64,
    /// Lines the first of these rows start on.
    pub lines: Vec<usize>,
}

impl UnevenRows {
    /// Looks at the next record of the file, the header included.
    fn check(&mut self, record: &Record) {
        let fields = record.fields.len();
        if self.expected == 0 {
            self.expected = fields;
        } else if fields != self.expected {
            self.rows += 1;
            if self.lines.len() < UNEVEN_LINES {
                self.lines.push(record.line);
            }
        }
    }
}

/// The start of a file, for choosing the format and the columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvPreview {
    /// The format read: as given, or as found in the file.
    pub format: CsvFormat,
    /// Names of the sheets of an Excel file.
    pub sheets: Vec<String>,
    /// Names of the file's columns: the header, or `None` without one.
    pub header: Option<Vec<String>>,
    /// The first records after the header.
    pub rows: Vec<Vec<String>>,
    /// Columns of the widest record seen.
    pub columns: usize,
    /// Bytes of the file.
    pub size: u64,
    /// The text could not be read as the encoding: another one is needed.
    pub decode_error: Option<String>,
    /// Uneven rows in the part of the file that was read.
    pub uneven: UnevenRows,
}

/// What `INSERT` does with a row whose key is already in the table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InsertMode {
    /// The statement fails.
    #[default]
    Insert,
    /// The row is skipped.
    Ignore,
    /// The row replaces the one in the table.
    Replace,
}

impl InsertMode {
    pub const ALL: [InsertMode; 3] = [InsertMode::Insert, InsertMode::Ignore, InsertMode::Replace];
}

/// Everything an import needs besides the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvImport {
    pub format: CsvFormat,
    pub database: String,
    pub table: String,
    /// For each column of the file, the table column it goes to; `None`
    /// skips it.
    pub columns: Vec<Option<String>>,
    /// An empty field is NULL rather than an empty text.
    pub empty_as_null: bool,
    /// A field with exactly this text is NULL, such as `\N` or `NULL`;
    /// empty for none.
    #[serde(default)]
    pub null_text: String,
    #[serde(default)]
    pub mode: InsertMode,
    /// The first failed statement ends the import; otherwise it is listed
    /// (its rows are not imported) and the import goes on.
    pub stop_on_error: bool,
    /// Statements that make the table first; empty for one that is there.
    /// If the import does not get to its end, the new table is dropped.
    #[serde(default)]
    pub create: Vec<String>,
}

/// Bytes to text in one encoding; a character cut by a chunk waits for the
/// next one.
struct TextDecoder {
    encoding: Encoding,
    pending: Vec<u8>,
    started: bool,
    /// Bytes decoded before `pending`, for errors.
    offset: u64,
}

impl TextDecoder {
    fn new(encoding: Encoding) -> Self {
        Self {
            encoding,
            pending: Vec::new(),
            started: false,
            offset: 0,
        }
    }

    /// Decodes `bytes`; `last` says nothing follows.
    fn decode(&mut self, bytes: &[u8], last: bool) -> Result<String, String> {
        self.pending.extend_from_slice(bytes);
        let mut start = 0;
        if !std::mem::replace(&mut self.started, true) {
            let bom: &[u8] = match self.encoding {
                Encoding::Utf8 => b"\xEF\xBB\xBF",
                Encoding::Utf16Le => b"\xFF\xFE",
                Encoding::Utf16Be => b"\xFE\xFF",
                _ => b"",
            };
            if !bom.is_empty() && self.pending.starts_with(bom) {
                start = bom.len();
            }
        }
        let data = &self.pending[start..];
        let (text, used) = match self.encoding {
            Encoding::Utf8 => match std::str::from_utf8(data) {
                Ok(text) => (text.to_owned(), data.len()),
                Err(error) if error.error_len().is_none() && !last => {
                    let valid = error.valid_up_to();
                    let text = std::str::from_utf8(&data[..valid]).expect("checked");
                    (text.to_owned(), valid)
                }
                Err(error) => {
                    return Err(format!(
                        "byte {} is not UTF-8",
                        self.offset + (start + error.valid_up_to()) as u64 + 1
                    ));
                }
            },
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let little = self.encoding == Encoding::Utf16Le;
                let mut units: Vec<u16> = data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&pair| {
                        if little {
                            u16::from_le_bytes(pair)
                        } else {
                            u16::from_be_bytes(pair)
                        }
                    })
                    .collect();
                // A high surrogate at the end waits for its pair.
                if !last && units.last().is_some_and(|u| (0xD800..0xDC00).contains(u)) {
                    units.pop();
                }
                let used = units.len() * 2;
                let text = char::decode_utf16(units)
                    .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect();
                (text, used)
            }
            single => {
                let table = single_byte_table(single);
                let text = data
                    .iter()
                    .map(|&b| match table {
                        Some(table) if b >= 0x80 => table[usize::from(b - 0x80)],
                        _ => char::from(b),
                    })
                    .collect();
                (text, data.len())
            }
        };
        let consumed = start + used;
        self.offset += consumed as u64;
        self.pending.drain(..consumed);
        if last && !self.pending.is_empty() {
            return Err(format!(
                "the file ends inside a character at byte {}",
                self.offset + 1
            ));
        }
        Ok(text)
    }
}

/// Characters of the bytes 0x80 to 0xFF; `None` where they are the same
/// code points (ISO-8859-1).
fn single_byte_table(encoding: Encoding) -> Option<&'static [char; 128]> {
    match encoding {
        Encoding::Windows1250 => Some(&WINDOWS_1250),
        Encoding::Windows1252 => Some(&WINDOWS_1252),
        Encoding::Iso8859_2 => Some(&ISO_8859_2),
        _ => None,
    }
}

/// Bytes with no character of their own map to the control character of
/// the same number, as browsers do.
#[rustfmt::skip]
static WINDOWS_1252: [char; 128] = [
    '\u{20AC}', '\u{81}', '\u{201A}', '\u{192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2C6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8D}', '\u{17D}', '\u{8F}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{2DC}', '\u{2122}', '\u{161}', '\u{203A}', '\u{153}', '\u{9D}', '\u{17E}', '\u{178}',
    '\u{A0}', '\u{A1}', '\u{A2}', '\u{A3}', '\u{A4}', '\u{A5}', '\u{A6}', '\u{A7}',
    '\u{A8}', '\u{A9}', '\u{AA}', '\u{AB}', '\u{AC}', '\u{AD}', '\u{AE}', '\u{AF}',
    '\u{B0}', '\u{B1}', '\u{B2}', '\u{B3}', '\u{B4}', '\u{B5}', '\u{B6}', '\u{B7}',
    '\u{B8}', '\u{B9}', '\u{BA}', '\u{BB}', '\u{BC}', '\u{BD}', '\u{BE}', '\u{BF}',
    '\u{C0}', '\u{C1}', '\u{C2}', '\u{C3}', '\u{C4}', '\u{C5}', '\u{C6}', '\u{C7}',
    '\u{C8}', '\u{C9}', '\u{CA}', '\u{CB}', '\u{CC}', '\u{CD}', '\u{CE}', '\u{CF}',
    '\u{D0}', '\u{D1}', '\u{D2}', '\u{D3}', '\u{D4}', '\u{D5}', '\u{D6}', '\u{D7}',
    '\u{D8}', '\u{D9}', '\u{DA}', '\u{DB}', '\u{DC}', '\u{DD}', '\u{DE}', '\u{DF}',
    '\u{E0}', '\u{E1}', '\u{E2}', '\u{E3}', '\u{E4}', '\u{E5}', '\u{E6}', '\u{E7}',
    '\u{E8}', '\u{E9}', '\u{EA}', '\u{EB}', '\u{EC}', '\u{ED}', '\u{EE}', '\u{EF}',
    '\u{F0}', '\u{F1}', '\u{F2}', '\u{F3}', '\u{F4}', '\u{F5}', '\u{F6}', '\u{F7}',
    '\u{F8}', '\u{F9}', '\u{FA}', '\u{FB}', '\u{FC}', '\u{FD}', '\u{FE}', '\u{FF}',
];

#[rustfmt::skip]
static WINDOWS_1250: [char; 128] = [
    '\u{20AC}', '\u{81}', '\u{201A}', '\u{83}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{88}', '\u{2030}', '\u{160}', '\u{2039}', '\u{15A}', '\u{164}', '\u{17D}', '\u{179}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{98}', '\u{2122}', '\u{161}', '\u{203A}', '\u{15B}', '\u{165}', '\u{17E}', '\u{17A}',
    '\u{A0}', '\u{2C7}', '\u{2D8}', '\u{141}', '\u{A4}', '\u{104}', '\u{A6}', '\u{A7}',
    '\u{A8}', '\u{A9}', '\u{15E}', '\u{AB}', '\u{AC}', '\u{AD}', '\u{AE}', '\u{17B}',
    '\u{B0}', '\u{B1}', '\u{2DB}', '\u{142}', '\u{B4}', '\u{B5}', '\u{B6}', '\u{B7}',
    '\u{B8}', '\u{105}', '\u{15F}', '\u{BB}', '\u{13D}', '\u{2DD}', '\u{13E}', '\u{17C}',
    '\u{154}', '\u{C1}', '\u{C2}', '\u{102}', '\u{C4}', '\u{139}', '\u{106}', '\u{C7}',
    '\u{10C}', '\u{C9}', '\u{118}', '\u{CB}', '\u{11A}', '\u{CD}', '\u{CE}', '\u{10E}',
    '\u{110}', '\u{143}', '\u{147}', '\u{D3}', '\u{D4}', '\u{150}', '\u{D6}', '\u{D7}',
    '\u{158}', '\u{16E}', '\u{DA}', '\u{170}', '\u{DC}', '\u{DD}', '\u{162}', '\u{DF}',
    '\u{155}', '\u{E1}', '\u{E2}', '\u{103}', '\u{E4}', '\u{13A}', '\u{107}', '\u{E7}',
    '\u{10D}', '\u{E9}', '\u{119}', '\u{EB}', '\u{11B}', '\u{ED}', '\u{EE}', '\u{10F}',
    '\u{111}', '\u{144}', '\u{148}', '\u{F3}', '\u{F4}', '\u{151}', '\u{F6}', '\u{F7}',
    '\u{159}', '\u{16F}', '\u{FA}', '\u{171}', '\u{FC}', '\u{FD}', '\u{163}', '\u{2D9}',
];

#[rustfmt::skip]
static ISO_8859_2: [char; 128] = [
    '\u{80}', '\u{81}', '\u{82}', '\u{83}', '\u{84}', '\u{85}', '\u{86}', '\u{87}',
    '\u{88}', '\u{89}', '\u{8A}', '\u{8B}', '\u{8C}', '\u{8D}', '\u{8E}', '\u{8F}',
    '\u{90}', '\u{91}', '\u{92}', '\u{93}', '\u{94}', '\u{95}', '\u{96}', '\u{97}',
    '\u{98}', '\u{99}', '\u{9A}', '\u{9B}', '\u{9C}', '\u{9D}', '\u{9E}', '\u{9F}',
    '\u{A0}', '\u{104}', '\u{2D8}', '\u{141}', '\u{A4}', '\u{13D}', '\u{15A}', '\u{A7}',
    '\u{A8}', '\u{160}', '\u{15E}', '\u{164}', '\u{179}', '\u{AD}', '\u{17D}', '\u{17B}',
    '\u{B0}', '\u{105}', '\u{2DB}', '\u{142}', '\u{B4}', '\u{13E}', '\u{15B}', '\u{2C7}',
    '\u{B8}', '\u{161}', '\u{15F}', '\u{165}', '\u{17A}', '\u{2DD}', '\u{17E}', '\u{17C}',
    '\u{154}', '\u{C1}', '\u{C2}', '\u{102}', '\u{C4}', '\u{139}', '\u{106}', '\u{C7}',
    '\u{10C}', '\u{C9}', '\u{118}', '\u{CB}', '\u{11A}', '\u{CD}', '\u{CE}', '\u{10E}',
    '\u{110}', '\u{143}', '\u{147}', '\u{D3}', '\u{D4}', '\u{150}', '\u{D6}', '\u{D7}',
    '\u{158}', '\u{16E}', '\u{DA}', '\u{170}', '\u{DC}', '\u{DD}', '\u{162}', '\u{DF}',
    '\u{155}', '\u{E1}', '\u{E2}', '\u{103}', '\u{E4}', '\u{13A}', '\u{107}', '\u{E7}',
    '\u{10D}', '\u{E9}', '\u{119}', '\u{EB}', '\u{11B}', '\u{ED}', '\u{EE}', '\u{10F}',
    '\u{111}', '\u{144}', '\u{148}', '\u{F3}', '\u{F4}', '\u{151}', '\u{F6}', '\u{F7}',
    '\u{159}', '\u{16F}', '\u{FA}', '\u{171}', '\u{FC}', '\u{FD}', '\u{163}', '\u{2D9}',
];

/// One record of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Record {
    /// Line it starts on, or its row in a sheet, counted from 1.
    pub(crate) line: usize,
    pub(crate) fields: Vec<String>,
}

/// Splits text into records; a record may go on in the next chunk.
struct Parser {
    delimiter: char,
    quote: Option<char>,
    field: String,
    fields: Vec<String>,
    in_quotes: bool,
    /// A quote just ended a quoted part: a second one is a quote in it.
    after_quote: bool,
    /// The record has a field in quotes: `""` alone is one, a blank line is
    /// none.
    quoted: bool,
    /// The last character was `\r`: a `\n` after it ends no new line.
    after_cr: bool,
    line: usize,
    record_line: usize,
}

impl Parser {
    fn new(format: &CsvFormat) -> Self {
        Self {
            delimiter: format.delimiter,
            quote: format.quote,
            field: String::new(),
            fields: Vec::new(),
            in_quotes: false,
            after_quote: false,
            quoted: false,
            after_cr: false,
            line: 1,
            record_line: 1,
        }
    }

    /// Bytes of the field that is not complete yet.
    fn pending(&self) -> usize {
        self.field.len()
    }

    fn end_record(&mut self, records: &mut Vec<Record>) {
        self.fields.push(std::mem::take(&mut self.field));
        let fields = std::mem::take(&mut self.fields);
        // Blank lines are no records.
        let quoted = std::mem::take(&mut self.quoted);
        if quoted || !(fields.len() == 1 && fields[0].is_empty()) {
            records.push(Record {
                line: self.record_line,
                fields,
            });
        }
    }

    fn push(&mut self, text: &str) -> Vec<Record> {
        let mut records = Vec::new();
        for c in text.chars() {
            let after_cr = std::mem::replace(&mut self.after_cr, false);
            if self.in_quotes {
                if Some(c) == self.quote {
                    self.in_quotes = false;
                    self.after_quote = true;
                } else {
                    if c == '\n' && !after_cr || c == '\r' {
                        self.line += 1;
                    }
                    self.after_cr = c == '\r';
                    self.field.push(c);
                }
                continue;
            }
            if std::mem::replace(&mut self.after_quote, false) && Some(c) == self.quote {
                // A doubled quote in a quoted part.
                self.field.push(c);
                self.in_quotes = true;
                continue;
            }
            if c == self.delimiter {
                self.fields.push(std::mem::take(&mut self.field));
            } else if c == '\n' && after_cr {
                // The end of a `\r\n` already ended the record.
            } else if c == '\n' || c == '\r' {
                self.after_cr = c == '\r';
                self.end_record(&mut records);
                self.line += 1;
                self.record_line = self.line;
            } else if Some(c) == self.quote && self.field.is_empty() {
                self.in_quotes = true;
                self.quoted = true;
            } else {
                self.field.push(c);
            }
        }
        records
    }

    /// The record the file ends with, without a line break after it.
    fn finish(&mut self) -> Option<Record> {
        let mut records = Vec::new();
        if !self.field.is_empty() || !self.fields.is_empty() || self.quoted {
            self.in_quotes = false;
            self.end_record(&mut records);
        }
        records.pop()
    }
}

/// Text read as `encoding` if it can be; `None` if it is not that.
fn decodes(bytes: &[u8], encoding: Encoding, whole: bool) -> bool {
    TextDecoder::new(encoding).decode(bytes, whole).is_ok()
}

/// The encoding of `bytes`, the start of a file: told by its byte order
/// mark, UTF-8 if it reads as such, else `fallback`.
fn guess_encoding(bytes: &[u8], whole: bool, fallback: Encoding) -> Encoding {
    if bytes.starts_with(b"\xEF\xBB\xBF") {
        Encoding::Utf8
    } else if bytes.starts_with(b"\xFF\xFE") {
        Encoding::Utf16Le
    } else if bytes.starts_with(b"\xFE\xFF") {
        Encoding::Utf16Be
    } else if decodes(bytes, Encoding::Utf8, whole) {
        Encoding::Utf8
    } else {
        fallback
    }
}

/// The separator that splits the first lines into the same number of
/// fields, the most of them.
fn guess_delimiter(text: &str, quote: Option<char>) -> char {
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(20)
        .collect();
    let count = |line: &str, delimiter: char| {
        let mut quoted = false;
        line.chars()
            .filter(|&c| {
                if Some(c) == quote {
                    quoted = !quoted;
                }
                !quoted && c == delimiter
            })
            .count()
    };
    DELIMITERS
        .iter()
        .map(|&delimiter| {
            let counts: Vec<usize> = lines.iter().map(|l| count(l, delimiter)).collect();
            let first = counts.first().copied().unwrap_or(0);
            let same = counts.iter().filter(|&&n| n == first).count();
            (delimiter, first > 0, same, first)
        })
        .filter(|(_, found, _, _)| *found)
        .max_by_key(|&(_, _, same, first)| (same, first))
        .map_or(',', |(delimiter, ..)| delimiter)
}

/// The number `1,5`, also `1 234,50` or `1.234,50`, as databases read it:
/// with a point and nothing between the thousands. `None` for another text.
pub(crate) fn with_decimal_point(text: &str) -> Option<String> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let (sign, unsigned) = match text.strip_prefix('-') {
        Some(unsigned) => ("-", unsigned),
        None => ("", text),
    };
    let (whole, places) = unsigned.split_once(',')?;
    let fraction = match places.split_once(['e', 'E']) {
        Some((fraction, power)) => {
            let power = power.strip_prefix(['+', '-']).unwrap_or(power);
            digits(power).then_some(fraction)?
        }
        None => places,
    };
    // Spaces that do not break the line stand there too.
    let between = [' ', '\u{a0}', '\u{202f}', '.'];
    let whole = match whole.chars().find(|c| between.contains(c)) {
        None => whole.to_owned(),
        Some(between) => {
            let mut groups = whole.split(between);
            let first = groups.next().unwrap_or_default();
            let fits = (1..=3).contains(&first.len()) && groups.all(|g| g.len() == 3);
            fits.then(|| whole.replace(between, ""))?
        }
    };
    (digits(&whole) && digits(fraction)).then(|| format!("{sign}{whole}.{places}"))
}

/// `1,234` is a fraction in one country and over a thousand in another.
fn may_be_thousands(text: &str) -> bool {
    let text = text.strip_prefix('-').unwrap_or(text);
    text.split_once(',').is_some_and(|(whole, places)| {
        (1..=3).contains(&whole.len()) && !whole.starts_with('0') && places.len() == 3
    })
}

/// `1,234,567` or `1,234.50`.
fn has_thousands_commas(text: &str) -> bool {
    let text = text.strip_prefix('-').unwrap_or(text);
    let (whole, places) = text.split_once('.').unwrap_or((text, ""));
    let groups: Vec<&str> = whole.split(',').collect();
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    let enough = groups.len() > 2 || (groups.len() == 2 && !places.is_empty());
    enough
        && digits(places)
        && (1..=3).contains(&groups[0].len())
        && groups[1..].iter().all(|g| g.len() == 3)
        && groups.iter().all(|g| digits(g))
}

/// Whether the numbers in `rows` have a decimal comma. Files that say
/// neither are read as they are, except for those split by semicolons, as
/// programs write them where the comma is taken by the numbers.
fn has_decimal_commas(format: &CsvFormat, rows: &[Vec<String>]) -> bool {
    let (mut sure, mut maybe) = (false, false);
    for text in rows.iter().flatten().filter(|t| t.contains(',')) {
        if has_thousands_commas(text) {
            return false;
        }
        if with_decimal_point(text).is_some() {
            if may_be_thousands(text) {
                maybe = true;
            } else {
                sure = true;
            }
        }
    }
    sure || (maybe && format.sheet.is_none() && format.delimiter == ';')
}

/// Columns that take fractions. A whole number refuses `1,5`, as it would
/// be rounded.
fn takes_fractions(data_type: &str) -> bool {
    let name = data_type
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "decimal"
            | "numeric"
            | "dec"
            | "fixed"
            | "number"
            | "double"
            | "float"
            | "float4"
            | "float8"
            | "real"
    )
}

/// The start of the file at `path`. Without `format` the encoding and the
/// separator are found in the file (`fallback` is the encoding of a file
/// that is not UTF-8) and the first record is taken for the header.
pub fn preview(
    path: &Path,
    format: Option<CsvFormat>,
    fallback: Encoding,
) -> std::io::Result<CsvPreview> {
    let sheet = format.as_ref().and_then(|f| f.sheet.clone());
    if sheet.is_some() || (format.is_none() && excel::is_workbook(path)?) {
        let header = format.as_ref().is_none_or(|f| f.header);
        let decimal_comma = format.and_then(|f| f.decimal_comma);
        return excel::preview(path, sheet, header, decimal_comma).map_err(std::io::Error::other);
    }
    let mut source = Source::open(path)?;
    let size = source.total;
    let mut bytes = Vec::with_capacity(PREVIEW_BYTES);
    (&mut source.reader)
        .take(PREVIEW_BYTES as u64)
        .read_to_end(&mut bytes)?;
    let whole = bytes.len() < PREVIEW_BYTES;
    let format = format.unwrap_or_else(|| {
        let encoding = guess_encoding(&bytes, whole, fallback);
        let text = TextDecoder::new(encoding)
            .decode(&bytes, false)
            .unwrap_or_default();
        CsvFormat {
            delimiter: guess_delimiter(&text, Some('"')),
            encoding,
            ..CsvFormat::default()
        }
    });
    let mut decode_error = None;
    let text = match TextDecoder::new(format.encoding).decode(&bytes, whole) {
        Ok(text) => text,
        Err(error) => {
            decode_error = Some(error);
            String::new()
        }
    };
    let mut parser = Parser::new(&format);
    let mut records = parser.push(&text);
    // The last record of a cut file may be cut too.
    if whole {
        records.extend(parser.finish());
    }
    let mut uneven = UnevenRows::default();
    records.iter().for_each(|r| uneven.check(r));
    Ok(CsvPreview {
        decode_error,
        uneven,
        ..CsvPreview::of(format, records, size)
    })
}

/// Goes through the records of the CSV file at `path` until `each` says
/// stop with `false`.
pub(crate) fn each_record(
    path: &Path,
    format: &CsvFormat,
    mut each: impl FnMut(Record) -> bool,
) -> Result<(), String> {
    let mut source = Source::open(path).map_err(|e| e.to_string())?;
    let mut decoder = TextDecoder::new(format.encoding);
    let mut parser = Parser::new(format);
    let mut buffer = vec![0; CHUNK];
    loop {
        let read = source.reader.read(&mut buffer).map_err(|e| e.to_string())?;
        if parser.pending() > import::MAX_STATEMENT {
            return Err(import::TOO_LONG.into());
        }
        let mut records = parser.push(&decoder.decode(&buffer[..read], read == 0)?);
        if read == 0 {
            records.extend(parser.finish());
        }
        for record in records {
            if !each(record) {
                return Ok(());
            }
        }
        if read == 0 {
            return Ok(());
        }
    }
}

impl CsvPreview {
    /// A preview of the first `records` of a file.
    pub(crate) fn of(mut format: CsvFormat, records: Vec<Record>, size: u64) -> Self {
        let mut records = records.into_iter().map(|r| r.fields);
        let header = if format.header { records.next() } else { None };
        let mut rows: Vec<Vec<String>> = records.collect();
        if format.decimal_comma.is_none() {
            format.decimal_comma = Some(has_decimal_commas(&format, &rows));
        }
        rows.truncate(PREVIEW_ROWS);
        let columns = rows
            .iter()
            .chain(header.iter())
            .map(Vec::len)
            .max()
            .unwrap_or(0);
        Self {
            format,
            sheets: Vec::new(),
            header,
            rows,
            columns,
            size,
            decode_error: None,
            uneven: UnevenRows::default(),
        }
    }
}

/// Builds the `INSERT` statements of many rows each.
struct Batch<'a> {
    dialect: &'a dyn Dialect,
    plan: &'a CsvImport,
    /// `INSERT INTO t (a, b) VALUES `.
    start: String,
    /// What follows the rows, such as `ON CONFLICT DO NOTHING`.
    end: String,
    /// Positions of the imported file columns.
    positions: Vec<usize>,
    /// The types of the table columns they go to, as far as known.
    types: Vec<String>,
    sql: String,
    rows: u64,
    /// Line of the first row in `sql`.
    line: usize,
}

impl<'a> Batch<'a> {
    fn new(
        dialect: &'a dyn Dialect,
        plan: &'a CsvImport,
        columns: &[ColumnInfo],
    ) -> Result<Self, String> {
        let prefix = dialect
            .insert_prefix(plan.mode)
            .ok_or("the database does not support this kind of insert")?;
        let q = |name: &str| dialect.quote_identifier(name);
        let type_of = |name: &String| {
            let column = columns.iter().find(|c| &c.name == name);
            column.map(|c| c.data_type.clone()).unwrap_or_default()
        };
        let types = plan.columns.iter().flatten().map(type_of).collect();
        let (positions, names): (Vec<usize>, Vec<String>) = plan
            .columns
            .iter()
            .enumerate()
            .filter_map(|(at, column)| column.as_deref().map(|c| (at, q(c))))
            .unzip();
        if positions.is_empty() {
            return Err("no column of the file goes to the table".into());
        }
        let written: Vec<String> = plan.columns.iter().flatten().cloned().collect();
        let (before, after) = dialect
            .identity_insert(&plan.database, &plan.table, columns, &written)
            .map_or_else(Default::default, |(on, off)| {
                (format!("{on};\n"), format!(";\n{off}"))
            });
        Ok(Self {
            dialect,
            plan,
            start: format!(
                "{before}{prefix} {} ({}){} VALUES ",
                dialect.qualify(&plan.database, &plan.table),
                names.join(", "),
                dialect.insert_overriding()
            ),
            positions,
            types,
            end: format!("{}{after}", dialect.insert_suffix(plan.mode)),
            sql: String::new(),
            rows: 0,
            line: 0,
        })
    }

    fn value(&self, field: Option<&String>, data_type: &str) -> String {
        let field = field.map_or("", String::as_str);
        let null = (field.is_empty() && self.plan.empty_as_null)
            || (!self.plan.null_text.is_empty() && field == self.plan.null_text);
        if null {
            self.dialect.literal(&Value::Null)
        } else {
            let number =
                if self.plan.format.decimal_comma == Some(true) && takes_fractions(data_type) {
                    with_decimal_point(field)
                } else {
                    None
                };
            let text = number.unwrap_or_else(|| field.to_owned());
            let value = self.dialect.typed_value(data_type, text);
            self.dialect.literal(&value)
        }
    }

    fn add(&mut self, record: &Record) {
        if self.rows == 0 {
            self.sql.push_str(&self.start);
            self.line = record.line;
        } else {
            self.sql.push_str(", ");
        }
        self.sql.push('(');
        for (n, &at) in self.positions.iter().enumerate() {
            if n > 0 {
                self.sql.push_str(", ");
            }
            let value = self.value(record.fields.get(at), &self.types[n]);
            self.sql.push_str(&value);
        }
        self.sql.push(')');
        self.rows += 1;
    }

    fn full(&self) -> bool {
        self.rows as usize >= BATCH_ROWS.min(self.dialect.rows_per_insert())
            || self.sql.len() >= BATCH_BYTES
    }
}

fn failed(message: String) -> ImportError {
    ImportError::Failed(ImportIssue {
        line: None,
        statement: None,
        message,
    })
}

/// Sends records to the table as they come.
struct Loader<'a> {
    connection: &'a mut dyn Connection,
    plan: &'a CsvImport,
    batch: Batch<'a>,
    state: ImportProgress,
    summary: ImportSummary,
    /// The next record is the header.
    header: bool,
    progress: &'a mut (dyn FnMut(ImportProgress) + Send),
    last_progress: Instant,
    cancelled: &'a AtomicBool,
}

impl<'a> Loader<'a> {
    fn new(
        connection: &'a mut dyn Connection,
        dialect: &'a dyn Dialect,
        plan: &'a CsvImport,
        columns: &[ColumnInfo],
        total: u64,
        progress: &'a mut (dyn FnMut(ImportProgress) + Send),
        cancelled: &'a AtomicBool,
    ) -> Result<Self, ImportError> {
        let state = ImportProgress {
            total,
            ..ImportProgress::default()
        };
        progress(state.clone());
        Ok(Self {
            connection,
            plan,
            batch: Batch::new(dialect, plan, columns).map_err(failed)?,
            state,
            summary: ImportSummary::default(),
            header: plan.format.header,
            progress,
            last_progress: Instant::now(),
            cancelled,
        })
    }

    fn check_cancelled(&self) -> Result<(), ImportError> {
        if self.cancelled.load(Ordering::SeqCst) {
            Err(ImportError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Tells how much of the file is read, now and then.
    fn read(&mut self, bytes: u64) {
        self.state.bytes = bytes.min(self.state.total);
        if self.last_progress.elapsed() >= PROGRESS_EVERY {
            self.last_progress = Instant::now();
            (self.progress)(self.state.clone());
        }
    }

    async fn add(&mut self, record: &Record) -> Result<(), ImportError> {
        if std::mem::take(&mut self.header) {
            return Ok(());
        }
        self.batch.add(record);
        if self.batch.full() {
            self.send().await?;
            self.read(self.state.bytes);
        }
        Ok(())
    }

    async fn send(&mut self) -> Result<(), ImportError> {
        send(
            self.connection,
            &mut self.batch,
            self.plan,
            &mut self.state,
            &mut self.summary,
            self.cancelled,
        )
        .await
    }

    async fn finish(mut self) -> Result<ImportSummary, ImportError> {
        if self.batch.rows > 0 {
            self.send().await?;
        }
        self.state.bytes = self.state.total;
        (self.progress)(self.state.clone());
        self.summary.statements = self.state.statements;
        self.summary.errors = self.state.errors;
        self.summary.rows = self.state.rows;
        Ok(self.summary)
    }
}

/// The columns of the table of `plan`. Without them every field goes to
/// the server as text.
async fn columns_of(connection: &mut dyn Connection, plan: &CsvImport) -> Vec<ColumnInfo> {
    connection
        .table_columns(&plan.database, &plan.table)
        .await
        .unwrap_or_default()
}

/// Imports the file at `path`, whatever kind it is, and makes the table
/// first if `plan` says how. A table made here does not stay without its
/// rows.
pub async fn run_file(
    connection: &mut dyn Connection,
    dialect: &dyn Dialect,
    path: &Path,
    source: Source,
    plan: &CsvImport,
    progress: &mut (dyn FnMut(ImportProgress) + Send),
    cancelled: &AtomicBool,
) -> Result<ImportSummary, ImportError> {
    let mut made = false;
    let mut result = create(connection, plan, &mut made, cancelled).await;
    if result.is_ok() {
        result = if plan.format.sheet.is_some() {
            run_sheet(connection, dialect, path, plan, progress, cancelled).await
        } else {
            run(connection, dialect, source, plan, progress, cancelled).await
        };
    }
    if made && result.is_err() {
        let drop = dialect.drop_object(crate::ObjectKind::Table, &plan.database, &plan.table);
        // A cancel on its way to the server can still stop the first try.
        for _ in 0..3 {
            match connection.execute(&drop, 0).await {
                Ok(_) => break,
                Err(error) => tracing::warn!("dropping the unfinished table failed: {error}"),
            }
        }
    }
    result
}

/// Makes the new table of `plan`; `made` tells that it is there, also when
/// a later statement fails.
async fn create(
    connection: &mut dyn Connection,
    plan: &CsvImport,
    made: &mut bool,
    cancelled: &AtomicBool,
) -> Result<ImportSummary, ImportError> {
    if !plan.create.is_empty() {
        let used = connection.use_database(&plan.database).await;
        used.map_err(|e| failed(e.to_string()))?;
    }
    for statement in &plan.create {
        if cancelled.load(Ordering::SeqCst) {
            return Err(ImportError::Cancelled);
        }
        if let Err(error) = connection.execute(statement, 0).await {
            if cancelled.load(Ordering::SeqCst) {
                return Err(ImportError::Cancelled);
            }
            return Err(ImportError::Failed(ImportIssue {
                line: None,
                statement: Some(statement.clone()),
                message: error.to_string(),
            }));
        }
        *made = true;
    }
    Ok(ImportSummary::default())
}

/// Imports the rows of the CSV file `source` into the table of `plan` over
/// `connection`. `progress` hears about it now and then; `cancelled` stops
/// it before the next statement (the running one is stopped by the
/// caller).
pub async fn run(
    connection: &mut dyn Connection,
    dialect: &dyn Dialect,
    mut source: Source,
    plan: &CsvImport,
    progress: &mut (dyn FnMut(ImportProgress) + Send),
    cancelled: &AtomicBool,
) -> Result<ImportSummary, ImportError> {
    let columns = columns_of(connection, plan).await;
    let total = source.total;
    let mut loader = Loader::new(
        connection, dialect, plan, &columns, total, progress, cancelled,
    )?;
    let mut decoder = TextDecoder::new(plan.format.encoding);
    let mut parser = Parser::new(&plan.format);
    let mut buffer = vec![0; CHUNK];
    loop {
        loader.check_cancelled()?;
        let read = source.reader.read(&mut buffer)?;
        if parser.pending() > import::MAX_STATEMENT {
            return Err(import::too_long());
        }
        let text = decoder.decode(&buffer[..read], read == 0).map_err(failed)?;
        let mut records = parser.push(&text);
        if read == 0 {
            // What follows a stray quote would become one long field.
            if parser.in_quotes {
                return Err(ImportError::Failed(ImportIssue {
                    line: Some(parser.record_line),
                    statement: None,
                    message: "the file ends inside a quoted field of this row".into(),
                }));
            }
            records.extend(parser.finish());
        }
        loader.read(source.read.load(Ordering::Relaxed));
        for record in records {
            loader.summary.uneven.check(&record);
            loader.add(&record).await?;
        }
        if read == 0 {
            return loader.finish().await;
        }
    }
}

/// Imports a sheet of the Excel file at `path`, as [`run`] does a CSV
/// file.
pub async fn run_sheet(
    connection: &mut dyn Connection,
    dialect: &dyn Dialect,
    path: &Path,
    plan: &CsvImport,
    progress: &mut (dyn FnMut(ImportProgress) + Send),
    cancelled: &AtomicBool,
) -> Result<ImportSummary, ImportError> {
    let columns = columns_of(connection, plan).await;
    let targets = plan
        .columns
        .iter()
        .map(|name| {
            let name = name.as_ref()?;
            let column = columns.iter().find(|c| &c.name == name);
            Some(excel::Target::of(column.map_or("", |c| &c.data_type)))
        })
        .collect();
    let sheet = plan.format.sheet.clone().unwrap_or_default();
    let mut rows = excel::Rows::read(path, sheet, targets).map_err(failed)?;
    let mut loader = Loader::new(
        connection, dialect, plan, &columns, rows.total, progress, cancelled,
    )?;
    loop {
        // A large workbook takes a while before its first row.
        let next = tokio::time::timeout(PROGRESS_EVERY, rows.next()).await;
        loader.check_cancelled()?;
        loader.read(rows.bytes());
        match next {
            Err(_) => {}
            Ok(Err(message)) => return Err(failed(message)),
            Ok(Ok(None)) => return loader.finish().await,
            Ok(Ok(Some(records))) => {
                for record in &records {
                    loader.add(record).await?;
                }
            }
        }
    }
}

/// Runs the statement of the batch and empties it.
async fn send(
    connection: &mut dyn Connection,
    batch: &mut Batch<'_>,
    plan: &CsvImport,
    state: &mut ImportProgress,
    summary: &mut ImportSummary,
    cancelled: &AtomicBool,
) -> Result<(), ImportError> {
    if cancelled.load(Ordering::SeqCst) {
        return Err(ImportError::Cancelled);
    }
    let mut sql = std::mem::take(&mut batch.sql);
    sql.push_str(&batch.end);
    let rows = std::mem::take(&mut batch.rows);
    state.statements += 1;
    let Err(error) = connection.execute(&sql, 0).await else {
        state.rows += rows;
        return Ok(());
    };
    if cancelled.load(Ordering::SeqCst) {
        return Err(ImportError::Cancelled);
    }
    state.errors += 1;
    let issue = ImportIssue {
        line: Some(batch.line),
        statement: Some(import::preview(&sql)),
        message: error.to_string(),
    };
    if plan.stop_on_error {
        return Err(ImportError::Failed(issue));
    }
    if summary.issues.len() < import::MAX_ISSUES {
        summary.issues.push(issue);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str, format: &CsvFormat) -> Vec<Vec<String>> {
        let mut parser = Parser::new(format);
        let mut records = parser.push(text);
        records.extend(parser.finish());
        records.into_iter().map(|r| r.fields).collect()
    }

    fn rows(rows: &[&[&str]]) -> Vec<Vec<String>> {
        rows.iter()
            .map(|r| r.iter().map(|f| f.to_string()).collect())
            .collect()
    }

    #[test]
    fn records_follow_rfc_4180() {
        let format = CsvFormat::default();
        let text =
            "id,name\r\n1,\"Kowalski, Jan\"\r\n2,\"say \"\"hi\"\"\"\r\n\r\n3,\"two\nlines\"\n4,";
        assert_eq!(
            parse(text, &format),
            rows(&[
                &["id", "name"],
                &["1", "Kowalski, Jan"],
                &["2", "say \"hi\""],
                &["3", "two\nlines"],
                &["4", ""],
            ])
        );
        // A blank line is no record, an empty field in quotes is one.
        assert_eq!(
            parse("a\n\n\"\"\n\"\"", &format),
            rows(&[&["a"], &[""], &[""]])
        );
        // Lines are counted also inside quoted fields.
        let mut parser = Parser::new(&format);
        let lines: Vec<usize> = parser.push(text).iter().map(|r| r.line).collect();
        assert_eq!(lines, [1, 2, 3, 5]);
        assert_eq!(parser.finish().unwrap().line, 7);

        let semicolons = CsvFormat {
            delimiter: ';',
            quote: None,
            ..CsvFormat::default()
        };
        assert_eq!(
            parse("a;\"b\";c\r", &semicolons),
            rows(&[&["a", "\"b\"", "c"]])
        );
    }

    #[test]
    fn records_may_be_cut_anywhere() {
        let format = CsvFormat::default();
        let text = "1,\"a\"\"b\"\r\n2,\"c\r\nd\"\r\n";
        let whole = parse(text, &format);
        for cut in 0..text.len() {
            let mut parser = Parser::new(&format);
            let mut records = parser.push(&text[..cut]);
            records.extend(parser.push(&text[cut..]));
            records.extend(parser.finish());
            let fields: Vec<_> = records.into_iter().map(|r| r.fields).collect();
            assert_eq!(fields, whole, "cut at {cut}");
        }
    }

    #[test]
    fn encodings_are_decoded() {
        let polish = "ąćęłńóśźżĄŚŹŻ";
        let windows: &[u8] = b"\xB9\xE6\xEA\xB3\xF1\xF3\x9C\x9F\xBF\xA5\x8C\x8F\xAF";
        let iso: &[u8] = b"\xB1\xE6\xEA\xB3\xF1\xF3\xB6\xBC\xBF\xA1\xA6\xAC\xAF";
        let decode = |bytes: &[u8], encoding| TextDecoder::new(encoding).decode(bytes, true);
        assert_eq!(decode(windows, Encoding::Windows1250).unwrap(), polish);
        assert_eq!(decode(iso, Encoding::Iso8859_2).unwrap(), polish);
        assert_eq!(
            decode(b"\x80 caf\xE9", Encoding::Windows1252).unwrap(),
            "€ café"
        );
        assert_eq!(decode(b"caf\xE9", Encoding::Iso8859_1).unwrap(), "café");
        assert!(decode(windows, Encoding::Utf8)
            .unwrap_err()
            .contains("byte 1"));

        // Byte order marks go; characters cut by a chunk wait.
        let mut utf8 = TextDecoder::new(Encoding::Utf8);
        let bytes = "\u{feff}zó".as_bytes();
        assert_eq!(utf8.decode(&bytes[..5], false).unwrap(), "z");
        assert_eq!(utf8.decode(&bytes[5..], true).unwrap(), "ó");
        let utf16: Vec<u8> = [0xFEFF_u16, 0x7A, 0xD83D, 0xDE00]
            .iter()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let mut decoder = TextDecoder::new(Encoding::Utf16Le);
        assert_eq!(decoder.decode(&utf16[..5], false).unwrap(), "z");
        assert_eq!(decoder.decode(&utf16[5..], true).unwrap(), "😀");
        assert!(TextDecoder::new(Encoding::Utf8)
            .decode(b"a\xC5", true)
            .is_err());
    }

    #[test]
    fn formats_are_found_in_files() {
        assert_eq!(guess_delimiter("a;b;c\n1;2,5;3\n", Some('"')), ';');
        assert_eq!(guess_delimiter("a\tb\n1\t\"x,y\"\n", Some('"')), '\t');
        assert_eq!(guess_delimiter("one column\n", Some('"')), ',');
        assert_eq!(
            guess_encoding(b"\xEF\xBB\xBFa", true, Encoding::Windows1250),
            Encoding::Utf8
        );
        assert_eq!(
            guess_encoding("zażółć".as_bytes(), true, Encoding::Windows1250),
            Encoding::Utf8
        );
        assert_eq!(
            guess_encoding(b"za\xBF\xF3", true, Encoding::Windows1250),
            Encoding::Windows1250
        );
        assert_eq!(
            guess_encoding(b"\xFF\xFEa\0", true, Encoding::Windows1250),
            Encoding::Utf16Le
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("people.csv");
        std::fs::write(&path, b"id;name\r\n1;\xA3ukasz\r\n2;\"Zo\xB6ka; Anna\"").unwrap();
        let shown = preview(&path, None, Encoding::Iso8859_2).unwrap();
        assert_eq!(shown.format.delimiter, ';');
        assert_eq!(shown.format.encoding, Encoding::Iso8859_2);
        assert_eq!(
            shown.header,
            Some(vec!["id".to_string(), "name".to_string()])
        );
        assert_eq!(shown.rows, rows(&[&["1", "Łukasz"], &["2", "Zośka; Anna"]]));
        assert_eq!(shown.columns, 2);
        assert_eq!(shown.decode_error, None);

        let as_utf8 = CsvFormat {
            delimiter: ';',
            header: false,
            ..CsvFormat::default()
        };
        let shown = preview(&path, Some(as_utf8), Encoding::Utf8).unwrap();
        assert!(shown.decode_error.is_some());
        assert!(shown.rows.is_empty());
    }

    #[test]
    fn uneven_rows_are_counted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("uneven.csv");
        let shown = |text: &str, header| {
            std::fs::write(&path, text).unwrap();
            let format = CsvFormat {
                header,
                ..CsvFormat::default()
            };
            preview(&path, Some(format), Encoding::Utf8).unwrap().uneven
        };
        // Blank lines and line breaks in quotes are fine.
        let uneven = shown("a,b\n1,2\n\n3\n\"x\ny\",\n4,5,6\n7,8", true);
        assert_eq!((uneven.expected, uneven.rows), (2, 2));
        assert_eq!(uneven.lines, [4, 7]);
        // Without a header the first row counts.
        let uneven = shown("1,2,3\n4,5\n", false);
        assert_eq!((uneven.expected, uneven.rows), (3, 1));
        assert_eq!(uneven.lines, [2]);
        // All are counted, the first are listed.
        let uneven = shown(&format!("a,b\n{}", "1\n".repeat(50)), true);
        assert_eq!((uneven.rows, uneven.lines.len()), (50, UNEVEN_LINES));
        assert_eq!(shown("a,b\n1,2\n", true).rows, 0);
    }

    #[test]
    fn decimal_commas_become_points() {
        for (text, number) in [
            ("1,5", "1.5"),
            ("-0,25", "-0.25"),
            ("1 234,50", "1234.50"),
            ("1\u{a0}234\u{202f}567,5", ""),
            ("12\u{a0}345\u{a0}678,5", "12345678.5"),
            ("1.234,50", "1234.50"),
            ("1,5E+10", "1.5E+10"),
        ] {
            let found = with_decimal_point(text).unwrap_or_default();
            assert_eq!(found, number, "{text}");
        }
        for text in [
            "",
            ",",
            "1,",
            ",5",
            "15",
            "1.5",
            "1,2,3",
            "12 34,5",
            "1234 567,5",
            "1,5 zł",
            "1,5E",
            "1,234.50",
            "a,5",
            "--1,5",
            "+1,5",
            " 1,5",
        ] {
            assert_eq!(with_decimal_point(text), None, "{text}");
        }
    }

    #[test]
    fn decimal_commas_are_found() {
        let found = |delimiter, fields: &[&str]| {
            let format = CsvFormat {
                delimiter,
                ..CsvFormat::default()
            };
            has_decimal_commas(&format, &rows(&[fields]))
        };
        assert!(found(';', &["Ewa", "1,5"]));
        assert!(found(',', &["0,125"]));
        assert!(found(';', &["1,234"]));
        // May be over a thousand.
        assert!(!found(',', &["1,234"]));
        assert!(!found('\t', &["1,234"]));
        assert!(!found(';', &["1,5", "1,234.50"]));
        assert!(!found(';', &["1,5", "1,234,567"]));
        assert!(!found(';', &["1.5", "a, b", "7"]));
    }

    #[test]
    fn commas_change_only_where_fractions_go() {
        let mut plan = CsvImport {
            format: CsvFormat {
                decimal_comma: Some(true),
                ..CsvFormat::default()
            },
            database: "shop".into(),
            table: "prices".into(),
            columns: ["price", "note", "count"].map(|c| Some(c.into())).into(),
            empty_as_null: true,
            null_text: String::new(),
            mode: InsertMode::Insert,
            stop_on_error: true,
            create: Vec::new(),
        };
        let columns = [
            ("price", "DECIMAL(8,2)"),
            ("note", "text"),
            ("count", "int"),
        ]
        .map(|(name, data_type)| ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
            nullable: true,
            default: None,
            extra: String::new(),
            collation: None,
            comment: String::new(),
        });
        let record = Record {
            line: 2,
            fields: vec!["1 234,5".into(), "1,5".into(), "1,5".into()],
        };
        let sql = |plan: &CsvImport| {
            let mut batch = Batch::new(&TestDialect, plan, &columns).unwrap();
            batch.add(&record);
            batch.sql
        };
        assert!(sql(&plan).ends_with("('1234.5', '1,5', '1,5')"));
        plan.format.decimal_comma = Some(false);
        assert!(sql(&plan).ends_with("('1 234,5', '1,5', '1,5')"));
    }

    struct TestDialect;

    impl Dialect for TestDialect {
        fn quote_identifier(&self, name: &str) -> String {
            format!("`{name}`")
        }

        fn literal(&self, value: &Value) -> String {
            match value {
                Value::Null => "NULL".into(),
                Value::Text(text) => format!("'{}'", text.replace('\'', "''")),
                other => format!("{other:?}"),
            }
        }
    }

    #[test]
    fn rows_become_inserts() {
        let plan = CsvImport {
            format: CsvFormat::default(),
            database: "shop".into(),
            table: "people".into(),
            columns: vec![Some("id".into()), None, Some("name".into())],
            empty_as_null: true,
            null_text: "\\N".into(),
            mode: InsertMode::Insert,
            stop_on_error: true,
            create: Vec::new(),
        };
        let mut batch = Batch::new(&TestDialect, &plan, &[]).unwrap();
        let record = |line, fields: &[&str]| Record {
            line,
            fields: fields.iter().map(|f| f.to_string()).collect(),
        };
        batch.add(&record(2, &["1", "x", "O'Brien"]));
        batch.add(&record(3, &["\\N", "x", ""]));
        batch.add(&record(4, &["3"]));
        assert_eq!(
            batch.sql,
            "INSERT INTO `shop`.`people` (`id`, `name`) VALUES ('1', 'O''Brien'), \
             (NULL, NULL), ('3', NULL)"
        );
        assert_eq!((batch.rows, batch.line), (3, 2));

        let ignore = CsvImport {
            mode: InsertMode::Ignore,
            ..plan.clone()
        };
        assert!(
            Batch::new(&TestDialect, &ignore, &[]).is_err(),
            "not every database has it"
        );
        let nothing = CsvImport {
            columns: vec![None, None],
            ..plan
        };
        assert!(Batch::new(&TestDialect, &nothing, &[]).is_err());
    }
}
