//! Rows as an Excel workbook (`.xlsx`): numbers, dates and times as such,
//! texts as texts, so that nothing is guessed as when Excel opens a CSV
//! file. The workbook is written while the rows come; it never sits in
//! memory.

use std::io::Write;

use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};

use crate::{ResultSet, Value};

/// Rows of a sheet of Excel, the header included.
const MAX_ROWS: u32 = 1_048_576;
const MAX_COLUMNS: usize = 16_384;
/// The longest text of a cell, in UTF-16 units.
const MAX_TEXT: usize = 32_767;
/// Excel keeps this many digits of a number.
const MAX_DIGITS: usize = 15;
/// Decimal places with a format of their own.
const MAX_PLACES: usize = 15;
/// Widths of columns, in characters.
const WIDTHS: std::ops::RangeInclusive<usize> = 8..=60;

/// The styles of `styles.xml`, by their place there.
const STYLE_HEADER: usize = 1;
const STYLE_WHOLE: usize = 2;
const STYLE_DATE: usize = 3;
const STYLE_DATE_TIME: usize = 4;
const STYLE_DATE_TIME_MS: usize = 5;
const STYLE_TIME: usize = 6;
const STYLE_TIME_MS: usize = 7;
/// Numbers with 1, 2, … places start after this one.
const STYLE_PLACES: usize = 7;

fn too_large(what: &str) -> std::io::Error {
    std::io::Error::other(format!("an Excel file cannot hold {what}"))
}

/// A file of the archive, for the list at its end.
struct Entry {
    name: String,
    crc: u32,
    packed: u32,
    size: u32,
    offset: u32,
}

/// A ZIP archive written from start to end, without going back: the size of
/// each file comes after it.
#[derive(Default)]
struct Archive {
    offset: u64,
    entries: Vec<Entry>,
    open: Option<(String, DeflateEncoder<Vec<u8>>, Crc, u64)>,
}

/// General purpose flags: the sizes come after the file, names are UTF-8.
const FLAGS: u16 = 0x0808;
/// 1 January 1980, the first date of the format; the files need no other.
const DATE: u16 = 0x0021;

impl Archive {
    fn put(&mut self, out: &mut dyn Write, bytes: &[u8]) -> std::io::Result<()> {
        out.write_all(bytes)?;
        self.offset += bytes.len() as u64;
        Ok(())
    }

    fn begin(&mut self, out: &mut dyn Write, name: &str) -> std::io::Result<()> {
        let offset = u32::try_from(self.offset).map_err(|_| too_large("more than 4 GB"))?;
        self.entries.push(Entry {
            name: name.to_owned(),
            crc: 0,
            packed: 0,
            size: 0,
            offset,
        });
        let mut head = Vec::new();
        head.extend_from_slice(b"PK\x03\x04");
        for word in [20, FLAGS, 8, 0, DATE] {
            head.extend_from_slice(&u16::to_le_bytes(word));
        }
        head.extend_from_slice(&[0; 12]);
        head.extend_from_slice(&(name.len() as u16).to_le_bytes());
        head.extend_from_slice(&[0; 2]);
        head.extend_from_slice(name.as_bytes());
        self.put(out, &head)?;
        let encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
        self.open = Some((name.to_owned(), encoder, Crc::new(), 0));
        Ok(())
    }

    fn write(&mut self, out: &mut dyn Write, text: &str) -> std::io::Result<()> {
        let (_, encoder, crc, packed) = self.open.as_mut().expect("a file is open");
        crc.update(text.as_bytes());
        encoder.write_all(text.as_bytes())?;
        let done = std::mem::take(encoder.get_mut());
        *packed += done.len() as u64;
        self.put(out, &done)
    }

    fn end(&mut self, out: &mut dyn Write) -> std::io::Result<()> {
        let (_, encoder, crc, packed) = self.open.take().expect("a file is open");
        let size = encoder.total_in();
        let rest = encoder.finish()?;
        let packed = packed + rest.len() as u64;
        self.put(out, &rest)?;
        let fits = |n: u64| u32::try_from(n).map_err(|_| too_large("a sheet of more than 4 GB"));
        let entry = self.entries.last_mut().expect("a file is open");
        entry.crc = crc.sum();
        entry.packed = fits(packed)?;
        entry.size = fits(size)?;
        let mut after = Vec::from(*b"PK\x07\x08");
        for word in [entry.crc, entry.packed, entry.size] {
            after.extend_from_slice(&word.to_le_bytes());
        }
        self.put(out, &after)
    }

    fn file(&mut self, out: &mut dyn Write, name: &str, text: &str) -> std::io::Result<()> {
        self.begin(out, name)?;
        self.write(out, text)?;
        self.end(out)
    }

    fn finish(&mut self, out: &mut dyn Write) -> std::io::Result<()> {
        let start = u32::try_from(self.offset).map_err(|_| too_large("more than 4 GB"))?;
        let mut list = Vec::new();
        for entry in &self.entries {
            list.extend_from_slice(b"PK\x01\x02");
            for word in [20, 20, FLAGS, 8, 0, DATE] {
                list.extend_from_slice(&u16::to_le_bytes(word));
            }
            for word in [entry.crc, entry.packed, entry.size] {
                list.extend_from_slice(&word.to_le_bytes());
            }
            list.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
            list.extend_from_slice(&[0; 12]);
            list.extend_from_slice(&entry.offset.to_le_bytes());
            list.extend_from_slice(entry.name.as_bytes());
        }
        let count = (self.entries.len() as u16).to_le_bytes();
        let size = (list.len() as u32).to_le_bytes();
        list.extend_from_slice(b"PK\x05\x06");
        list.extend_from_slice(&[0; 4]);
        list.extend_from_slice(&count);
        list.extend_from_slice(&count);
        list.extend_from_slice(&size);
        list.extend_from_slice(&start.to_le_bytes());
        list.extend_from_slice(&[0; 2]);
        self.put(out, &list)
    }
}

/// Adds `text` as XML. What XML cannot hold is written as Excel does,
/// `_x001B_`, and a text that already looks like that keeps its look.
fn escape(text: &str, out: &mut String) {
    for (at, c) in text.char_indices() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' => out.push(c),
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {
                out.push_str(&format!("_x{:04X}_", u32::from(c)));
            }
            '_' if is_escape(&text.as_bytes()[at..]) => out.push_str("_x005F_"),
            _ => out.push(c),
        }
    }
}

/// True if `bytes` start like `_x001B_`.
fn is_escape(bytes: &[u8]) -> bool {
    bytes.len() >= 7
        && bytes[1] == b'x'
        && bytes[2..6].iter().all(u8::is_ascii_hexdigit)
        && bytes[6] == b'_'
}

/// The letters of a column: `A` for 0, `AA` for 26.
fn column_name(mut column: usize) -> String {
    let mut name = String::new();
    loop {
        name.insert(0, char::from(b'A' + (column % 26) as u8));
        if column < 26 {
            return name;
        }
        column = column / 26 - 1;
    }
}

/// A number from `text` of digits only, at most `max`.
fn number(text: &str, max: u32) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| *n <= max)
}

/// The day Excel counts `2024-01-31` as. It takes 1900 for a leap year, so
/// days before 1 March 1900 are left out, and it knows no year after 9999.
fn day(text: &str) -> Option<i64> {
    let mut parts = text.split('-');
    let (year, month, date) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || year.len() != 4 {
        return None;
    }
    let (year, month, date) = (number(year, 9999)?, number(month, 12)?, number(date, 31)?);
    if (year, month) < (1900, 3) || month == 0 || date == 0 {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if date > last {
        return None;
    }
    // Days since 1 March 0000, as in a calendar whose year starts in March.
    let (y, m) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + date - 1;
    // 30 December 1899 is day 0.
    Some(i64::from(days) - 693_899)
}

/// Milliseconds of `13:05:09.250`, and whether it has parts of a second.
/// `None` where Excel would lose something, such as microseconds.
fn time(text: &str, max_hours: u32) -> Option<(i64, bool)> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let mut parts = whole.split(':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let seconds = number(h, max_hours)? * 3600 + number(m, 59)? * 60 + number(s, 59)?;
    let fraction = fraction.trim_end_matches('0');
    let ms = if fraction.is_empty() {
        0
    } else if fraction.len() <= 3 {
        number(&format!("{fraction:0<3}"), 999)?
    } else {
        return None;
    };
    Some((i64::from(seconds) * 1000 + i64::from(ms), ms > 0))
}

const DAY_MS: f64 = 86_400_000.0;

/// A number Excel keeps whole, and its style; `None` for one with more
/// digits than it can hold.
fn decimal(text: &str) -> Option<usize> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let plain = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !plain(whole) || !plain(fraction) || fraction.len() > MAX_PLACES {
        return None;
    }
    let all = format!("{whole}{fraction}");
    if all.trim_start_matches('0').len() > MAX_DIGITS {
        return None;
    }
    Some(match fraction.len() {
        0 => STYLE_WHOLE,
        places => STYLE_PLACES + places,
    })
}

/// A cell as Excel shows it: a number with its style, or a text.
enum Cell {
    Empty,
    Number(String, usize),
    Text(String),
}

fn cell(value: &Value) -> Cell {
    let text = || Cell::Text(value.to_text());
    match value {
        Value::Null => Cell::Empty,
        Value::Int(_) | Value::UInt(_) | Value::Decimal(_) => {
            let shown = value.to_text();
            match decimal(&shown) {
                Some(style) => Cell::Number(shown, style),
                None => Cell::Text(shown),
            }
        }
        Value::Float(v) if v.is_finite() => Cell::Number(format!("{v:?}"), 0),
        Value::Float(_) | Value::Text(_) | Value::Bytes(_) => text(),
        Value::Date(s) => day(s).map_or_else(text, |d| Cell::Number(d.to_string(), STYLE_DATE)),
        Value::Time(s) => time(s, 9999).map_or_else(text, |(ms, parts)| {
            let style = if parts { STYLE_TIME_MS } else { STYLE_TIME };
            Cell::Number(format!("{:?}", ms as f64 / DAY_MS), style)
        }),
        Value::DateTime(s) => {
            let parsed = s
                .split_once([' ', 'T'])
                .and_then(|(date, clock)| Some((day(date)?, time(clock, 23)?)));
            match parsed {
                Some((day, (ms, parts))) => {
                    let style = if parts {
                        STYLE_DATE_TIME_MS
                    } else {
                        STYLE_DATE_TIME
                    };
                    Cell::Number(format!("{:?}", day as f64 + ms as f64 / DAY_MS), style)
                }
                // Such as one with a time zone, which Excel does not know.
                None => text(),
            }
        }
    }
}

/// The name of a sheet from the name of a table: at most 31 characters and
/// none that Excel refuses.
fn sheet_name(table: &str, number: usize) -> String {
    let suffix = if number > 1 {
        format!(" ({number})")
    } else {
        String::new()
    };
    let clean: String = table
        .chars()
        .map(|c| {
            if "[]:*?/\\".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut name = String::new();
    let mut length = suffix.len();
    for c in clean.trim().trim_matches('\'').chars() {
        length += c.len_utf16();
        if length > 31 {
            break;
        }
        name.push(c);
    }
    let name = name.trim_end_matches('\'').trim();
    // Excel keeps this name for itself.
    if name.is_empty() || name.eq_ignore_ascii_case("history") {
        return format!("Export{suffix}");
    }
    format!("{name}{suffix}")
}

fn styles() -> String {
    let mut formats = String::new();
    let mut cells = String::new();
    let mut add = |id: usize, code: &str| {
        formats.push_str(&format!(r#"<numFmt numFmtId="{id}" formatCode="{code}"/>"#));
        cells.push_str(&format!(
            r#"<xf numFmtId="{id}" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>"#
        ));
    };
    add(164, "0");
    add(165, "yyyy\\-mm\\-dd");
    add(166, "yyyy\\-mm\\-dd\\ hh:mm:ss");
    add(167, "yyyy\\-mm\\-dd\\ hh:mm:ss.000");
    add(168, "[h]:mm:ss");
    add(169, "[h]:mm:ss.000");
    for places in 1..=MAX_PLACES {
        add(169 + places, &format!("0.{}", "0".repeat(places)));
    }
    let count = 6 + MAX_PLACES;
    format!(
        r#"{XML}<styleSheet xmlns="{MAIN}"><numFmts count="{count}">{formats}</numFmts><fonts count="2"><font><sz val="11"/><name val="Calibri"/><family val="2"/></font><font><b/><sz val="11"/><name val="Calibri"/><family val="2"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="{}"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/>{cells}</cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#,
        count + 2
    )
}

const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";

/// A workbook with the rows of tables, or of one result, each in a sheet of
/// its own. More rows than a sheet can hold go on in another one.
pub struct Workbook {
    archive: Archive,
    table: String,
    sheets: Vec<String>,
    /// The open table has a sheet.
    begun: bool,
    /// Rows of the open sheet, and the names above them.
    rows: u32,
    columns: Vec<String>,
    max_rows: u32,
    /// Texts that were longer than a cell can hold.
    cut: u64,
}

impl Workbook {
    pub fn new(table: &str) -> Self {
        Self {
            archive: Archive::default(),
            table: table.to_owned(),
            sheets: Vec::new(),
            begun: false,
            rows: 0,
            columns: Vec::new(),
            max_rows: MAX_ROWS,
            cut: 0,
        }
    }

    /// Ends the sheet of the table before; the rows that follow are those of
    /// `table`.
    pub fn next_table(&mut self, out: &mut dyn Write, table: &str) -> std::io::Result<()> {
        if !self.begun {
            self.begin_sheet(out, &[])?;
        }
        self.end_sheet(out)?;
        self.begun = false;
        self.columns.clear();
        self.table = table.to_owned();
        Ok(())
    }

    /// A name for the next sheet that no other one has; Excel does not tell
    /// capitals from small letters.
    fn free_name(&self) -> String {
        let taken = |name: &String| {
            let name = name.to_lowercase();
            self.sheets.iter().any(|s| s.to_lowercase() == name)
        };
        (1..)
            .map(|number| sheet_name(&self.table, number))
            .find(|name| !taken(name))
            .expect("numbers do not end")
    }

    /// Adds the rows of `result`; every call for a table has the same
    /// columns.
    pub fn add(&mut self, out: &mut dyn Write, result: &ResultSet) -> std::io::Result<()> {
        if !self.begun {
            self.columns = result.columns.iter().map(|c| c.name.clone()).collect();
            if self.columns.len() > MAX_COLUMNS {
                return Err(too_large("more than 16384 columns"));
            }
        }
        let mut rows = result.rows.as_slice();
        loop {
            if !self.begun || (self.rows >= self.max_rows && !rows.is_empty()) {
                self.begin_sheet(out, rows)?;
            }
            let fits = rows.len().min((self.max_rows - self.rows) as usize);
            let (now, later) = rows.split_at(fits);
            let mut text = String::new();
            for row in now {
                self.rows += 1;
                self.row(&mut text, row.iter().map(cell), 0);
            }
            if !text.is_empty() {
                self.archive.write(out, &text)?;
            }
            rows = later;
            if rows.is_empty() {
                return Ok(());
            }
        }
    }

    fn row(&mut self, out: &mut String, cells: impl Iterator<Item = Cell>, text_style: usize) {
        let number = self.rows;
        out.push_str(&format!("<row r=\"{number}\">"));
        for (k, cell) in cells.enumerate() {
            match cell {
                Cell::Empty => {}
                Cell::Number(value, style) => out.push_str(&format!(
                    "<c r=\"{}{number}\" s=\"{style}\"><v>{value}</v></c>",
                    column_name(k)
                )),
                Cell::Text(value) => {
                    out.push_str(&format!(
                        "<c r=\"{}{number}\" s=\"{text_style}\" t=\"inlineStr\"><is>\
                         <t xml:space=\"preserve\">",
                        column_name(k)
                    ));
                    escape(self.fitting(&value), out);
                    out.push_str("</t></is></c>");
                }
            }
        }
        out.push_str("</row>");
    }

    /// The part of `text` a cell can hold.
    fn fitting<'t>(&mut self, text: &'t str) -> &'t str {
        if text.len() <= MAX_TEXT {
            return text;
        }
        let mut length = 0;
        for (at, c) in text.char_indices() {
            length += c.len_utf16();
            if length > MAX_TEXT {
                self.cut += 1;
                return &text[..at];
            }
        }
        text
    }

    /// Starts a sheet with the names of the columns; `rows` tell how wide
    /// they are.
    fn begin_sheet(&mut self, out: &mut dyn Write, rows: &[Vec<Value>]) -> std::io::Result<()> {
        if std::mem::replace(&mut self.begun, true) {
            self.end_sheet(out)?;
        }
        self.sheets.push(self.free_name());
        let number = self.sheets.len();
        self.archive
            .begin(out, &format!("xl/worksheets/sheet{number}.xml"))?;
        let mut text = format!(
            "{XML}<worksheet xmlns=\"{MAIN}\"><sheetViews><sheetView workbookViewId=\"0\">\
             <pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/>\
             </sheetView></sheetViews>"
        );
        if !self.columns.is_empty() {
            text.push_str("<cols>");
            for (k, name) in self.columns.iter().enumerate() {
                let longest = rows
                    .iter()
                    .take(200)
                    .filter_map(|row| row.get(k).filter(|v| !v.is_null()))
                    .map(|v| v.to_cell_text(*WIDTHS.end()).chars().count())
                    // The button of the filter stands next to the name.
                    .chain([name.chars().count() + 3])
                    .max()
                    .unwrap_or_default();
                let width = (longest + 1).clamp(*WIDTHS.start(), *WIDTHS.end());
                let n = k + 1;
                text.push_str(&format!(
                    "<col min=\"{n}\" max=\"{n}\" width=\"{width}\" customWidth=\"1\"/>"
                ));
            }
            text.push_str("</cols>");
        }
        text.push_str("<sheetData>");
        self.rows = 1;
        let names = self.columns.clone();
        self.row(&mut text, names.into_iter().map(Cell::Text), STYLE_HEADER);
        self.archive.write(out, &text)
    }

    fn end_sheet(&mut self, out: &mut dyn Write) -> std::io::Result<()> {
        let mut text = String::from("</sheetData>");
        if let Some(last) = self.columns.len().checked_sub(1) {
            let range = format!("A1:{}{}", column_name(last), self.rows);
            text.push_str(&format!("<autoFilter ref=\"{range}\"/>"));
            // Digits kept as text on purpose need no green corner.
            text.push_str(&format!(
                "<ignoredErrors><ignoredError sqref=\"{range}\" numberStoredAsText=\"1\"/></ignoredErrors>"
            ));
        }
        text.push_str("</worksheet>");
        self.archive.write(out, &text)?;
        self.archive.end(out)
    }

    /// Writes the rest of the workbook. Returns how many texts were cut
    /// because a cell cannot hold them.
    pub fn finish(mut self, out: &mut dyn Write) -> std::io::Result<u64> {
        if !self.begun {
            self.begin_sheet(out, &[])?;
        }
        self.end_sheet(out)?;
        let (mut sheets, mut relations, mut types) = (String::new(), String::new(), String::new());
        for (k, name) in self.sheets.iter().enumerate() {
            let n = k + 1;
            let mut escaped = String::new();
            escape(name, &mut escaped);
            sheets.push_str(&format!(
                r#"<sheet name="{escaped}" sheetId="{n}" r:id="rId{n}"/>"#
            ));
            relations.push_str(&format!(
                r#"<Relationship Id="rId{n}" Type="{RELATIONS}/worksheet" Target="worksheets/sheet{n}.xml"/>"#
            ));
            types.push_str(&format!(
                r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#
            ));
        }
        let styles_id = self.sheets.len() + 1;
        let files = [
            (
                "xl/workbook.xml",
                format!(
                    r#"{XML}<workbook xmlns="{MAIN}" xmlns:r="{RELATIONS}"><sheets>{sheets}</sheets></workbook>"#
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    r#"{XML}<Relationships xmlns="{PACKAGE}/relationships">{relations}<Relationship Id="rId{styles_id}" Type="{RELATIONS}/styles" Target="styles.xml"/></Relationships>"#
                ),
            ),
            ("xl/styles.xml", styles()),
            (
                "_rels/.rels",
                format!(
                    r#"{XML}<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="rId1" Type="{RELATIONS}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
                ),
            ),
            (
                "[Content_Types].xml",
                format!(
                    r#"{XML}<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>{types}<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#
                ),
            ),
        ];
        for (name, text) in files {
            self.archive.file(out, name, &text)?;
        }
        self.archive.finish(out)?;
        Ok(self.cut)
    }
}

/// `result` as a workbook with one sheet named after `table`, and how many
/// texts were cut.
pub fn workbook(result: &ResultSet, table: &str) -> std::io::Result<(Vec<u8>, u64)> {
    let mut bytes = Vec::new();
    let mut book = Workbook::new(table);
    book.add(&mut bytes, result)?;
    let cut = book.finish(&mut bytes)?;
    Ok((bytes, cut))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Read;

    use super::*;
    use crate::Column;

    /// The files of an archive, read by its list at the end.
    fn unpack(bytes: &[u8]) -> BTreeMap<String, String> {
        let u16_at = |at: usize| usize::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]));
        let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let end = bytes.len() - 22;
        assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
        let mut at = u32_at(end + 16) as usize;
        assert_eq!(at + u32_at(end + 12) as usize, end);
        let mut files = BTreeMap::new();
        for _ in 0..u16_at(end + 10) {
            assert_eq!(&bytes[at..at + 4], b"PK\x01\x02");
            let name = u16_at(at + 28);
            let (crc, packed, size) = (u32_at(at + 16), u32_at(at + 20), u32_at(at + 24));
            let start = u32_at(at + 42) as usize;
            assert_eq!(&bytes[start..start + 4], b"PK\x03\x04");
            let data = start + 30 + u16_at(start + 26) + u16_at(start + 28);
            let after = data + packed as usize;
            assert_eq!(&bytes[after..after + 4], b"PK\x07\x08");
            assert_eq!(u32_at(after + 4), crc);
            let mut text = String::new();
            flate2::read::DeflateDecoder::new(&bytes[data..after])
                .read_to_string(&mut text)
                .unwrap();
            assert_eq!(text.len(), size as usize);
            let mut sum = Crc::new();
            sum.update(text.as_bytes());
            assert_eq!(sum.sum(), crc);
            let label = String::from_utf8(bytes[at + 46..at + 46 + name].to_vec()).unwrap();
            files.insert(label, text);
            at += 46 + name;
        }
        files
    }

    fn result(names: &[&str], rows: Vec<Vec<Value>>) -> ResultSet {
        ResultSet {
            columns: names
                .iter()
                .map(|name| Column {
                    name: (*name).into(),
                    type_name: String::new(),
                    source: None,
                    read_only: false,
                })
                .collect(),
            rows,
        }
    }

    fn sheet(rows: Vec<Vec<Value>>) -> String {
        let names: Vec<String> = (0..rows[0].len()).map(|k| format!("c{k}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (bytes, _) = workbook(&result(&names, rows), "t").unwrap();
        unpack(&bytes)["xl/worksheets/sheet1.xml"].clone()
    }

    #[test]
    fn values_keep_their_kind() {
        let text = |s: &str| Value::Text(s.into());
        let date = |s: &str| Value::DateTime(s.into());
        let xml = sheet(vec![vec![
            Value::Int(-42),
            Value::UInt(u64::MAX),
            Value::Decimal("12.50".into()),
            Value::Float(0.1),
            text("007"),
            text("=1+1"),
            Value::Null,
            text(""),
            Value::Date("2024-01-31".into()),
            date("2024-01-31 12:00:00"),
            date("2024-01-31 12:00:00.250000"),
            date("2024-01-31 12:00:00.123456"),
            date("2024-01-31 12:00:00+01"),
            Value::Date("0000-00-00".into()),
            Value::Time("30:30:00".into()),
            Value::Bytes(vec![0, 255]),
            Value::Float(1e300),
            Value::Float(f64::NAN),
        ]]);
        let has = |part: &str| assert!(xml.contains(part), "{part} in {xml}");
        has(r#"<c r="A2" s="2"><v>-42</v></c>"#);
        has(r#"<c r="B2" s="0" t="inlineStr"><is><t xml:space="preserve">18446744073709551615<"#);
        has(r#"<c r="C2" s="9"><v>12.50</v></c>"#);
        has(r#"<c r="D2" s="0"><v>0.1</v></c>"#);
        has(r#"<c r="E2" s="0" t="inlineStr"><is><t xml:space="preserve">007<"#);
        has(r#"<c r="F2" s="0" t="inlineStr"><is><t xml:space="preserve">=1+1<"#);
        assert!(!xml.contains("r=\"G2\""));
        has(r#"<c r="H2" s="0" t="inlineStr"><is><t xml:space="preserve"></t>"#);
        has(r#"<c r="I2" s="3"><v>45322</v></c>"#);
        has(r#"<c r="J2" s="4"><v>45322.5</v></c>"#);
        has(r#"<c r="K2" s="5"><v>45322.5000028"#);
        has("2024-01-31 12:00:00.123456<");
        has("2024-01-31 12:00:00+01<");
        has("0000-00-00<");
        has(r#"<c r="O2" s="6"><v>1.2708333333333333</v></c>"#);
        has("0x00FF<");
        has("<v>1e300</v>");
        has("NaN<");
        has("<autoFilter ref=\"A1:R2\"/>");
    }

    #[test]
    fn days_as_excel_counts_them() {
        assert_eq!(day("1900-03-01"), Some(61));
        assert_eq!(day("1970-01-01"), Some(25_569));
        assert_eq!(day("2000-02-29"), Some(36_585));
        assert_eq!(day("9999-12-31"), Some(2_958_465));
        for none in [
            "1900-02-28",
            "2023-02-29",
            "10000-01-01",
            "2024-13-01",
            "x",
            "2024-01-01 BC",
        ] {
            assert_eq!(day(none), None, "{none}");
        }
    }

    #[test]
    fn texts_as_xml() {
        let xml = |text: &str| {
            let mut out = String::new();
            escape(text, &mut out);
            out
        };
        assert_eq!(xml("a<b> & \"c\"\n"), "a&lt;b&gt; &amp; &quot;c&quot;\n");
        assert_eq!(xml("\u{1b}[0m\r"), "_x001B_[0m_x000D_");
        assert_eq!(xml("_x0041_ _x"), "_x005F_x0041_ _x");
        assert_eq!(xml("zażółć 😀"), "zażółć 😀");
    }

    #[test]
    fn long_texts_are_cut_and_counted() {
        let long = Value::Text("😀".repeat(20_000));
        let fits = Value::Text("ż".repeat(MAX_TEXT));
        let (bytes, cut) = workbook(&result(&["a", "b"], vec![vec![long, fits]]), "t").unwrap();
        assert_eq!(cut, 1);
        let xml = &unpack(&bytes)["xl/worksheets/sheet1.xml"];
        assert_eq!(xml.matches('😀').count(), MAX_TEXT / 2);
        assert_eq!(xml.matches('ż').count(), MAX_TEXT);
    }

    #[test]
    fn rows_go_on_in_another_sheet() {
        let mut bytes = Vec::new();
        let mut book = Workbook::new("a/b & 'c'");
        book.max_rows = 4;
        for from in [0, 2, 4] {
            let rows = (from..from + 2).map(|n| vec![Value::Int(n)]).collect();
            book.add(&mut bytes, &result(&["n"], rows)).unwrap();
        }
        book.finish(&mut bytes).unwrap();
        let files = unpack(&bytes);
        let book = &files["xl/workbook.xml"];
        assert!(book.contains("name=\"a_b &amp; 'c\""), "{book}");
        assert!(book.contains("name=\"a_b &amp; 'c (2)\""), "{book}");
        assert!(!files.contains_key("xl/worksheets/sheet3.xml"));
        let second = &files["xl/worksheets/sheet2.xml"];
        assert!(second.contains(">n<"), "{second}");
        assert!(second.contains(r#"<c r="A2" s="2"><v>3</v></c>"#));
        assert!(second.contains(r#"<c r="A4" s="2"><v>5</v></c>"#));
        assert!(files["[Content_Types].xml"].contains("sheet2.xml"));
    }

    #[test]
    fn tables_have_sheets_of_their_own() {
        let mut bytes = Vec::new();
        let long = "x".repeat(40);
        let mut book = Workbook::new("people");
        let rows = |n| vec![vec![Value::Int(n)]];
        book.add(&mut bytes, &result(&["id"], rows(1))).unwrap();
        book.next_table(&mut bytes, "empty").unwrap();
        book.add(&mut bytes, &result(&["nothing"], Vec::new()))
            .unwrap();
        for (n, name) in [(3, "PEOPLE"), (4, long.as_str()), (5, long.as_str())] {
            book.next_table(&mut bytes, name).unwrap();
            book.add(&mut bytes, &result(&["other"], rows(n))).unwrap();
        }
        book.finish(&mut bytes).unwrap();
        let files = unpack(&bytes);
        let list = &files["xl/workbook.xml"];
        for name in ["people", "empty", "PEOPLE (2)", &"x".repeat(31)] {
            assert!(list.contains(&format!("name=\"{name}\"")), "{name}: {list}");
        }
        assert!(list.contains(&format!("name=\"{} (2)\"", "x".repeat(27))));
        let second = &files["xl/worksheets/sheet2.xml"];
        assert!(
            second.contains(">nothing<") && !second.contains("r=\"A2\""),
            "{second}"
        );
        let third = &files["xl/worksheets/sheet3.xml"];
        assert!(third.contains(">other<") && third.contains("<v>3</v>"));
        assert!(!files.contains_key("xl/worksheets/sheet6.xml"));
    }

    #[test]
    fn a_result_without_rows_has_its_header() {
        let (bytes, _) = workbook(&result(&["id"], Vec::new()), "").unwrap();
        let files = unpack(&bytes);
        assert!(files["xl/worksheets/sheet1.xml"].contains(">id<"));
        assert!(files["xl/workbook.xml"].contains("\"Export\""));
    }

    #[test]
    fn names_of_columns_and_sheets() {
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(25), "Z");
        assert_eq!(column_name(26), "AA");
        assert_eq!(column_name(701), "ZZ");
        assert_eq!(column_name(MAX_COLUMNS - 1), "XFD");
        assert_eq!(sheet_name("History", 1), "Export");
        assert_eq!(sheet_name(&"x".repeat(40), 1).len(), 31);
        assert_eq!(sheet_name(&"x".repeat(40), 12).len(), 31);
    }
}
