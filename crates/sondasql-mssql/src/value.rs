//! Cells of a result: what the server tells of the columns, and the values
//! of every type of SQL Server.

use std::io;

use bytes::{Buf, Bytes};
use sondasql_core::Value;
use tds_protocol::token::Collation;

use crate::tds::Tds;
use crate::udt;

/// The type of a column as the server describes it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Meta {
    pub name: String,
    kind: u8,
    /// Its size in bytes; `usize::MAX` for `(max)` types.
    size: usize,
    precision: u8,
    scale: u8,
    collation: Option<Collation>,
    /// The name of a type of the CLR, such as `geography`.
    clr: String,
    /// 80 for `rowversion`.
    user_type: u32,
    /// The server takes no value for it.
    pub read_only: bool,
}

mod kind {
    pub const NULL: u8 = 0x1F;
    pub const IMAGE: u8 = 0x22;
    pub const TEXT: u8 = 0x23;
    pub const GUID: u8 = 0x24;
    pub const OLD_VARBINARY: u8 = 0x25;
    pub const INT_N: u8 = 0x26;
    pub const OLD_VARCHAR: u8 = 0x27;
    pub const DATE: u8 = 0x28;
    pub const TIME: u8 = 0x29;
    pub const DATETIME2: u8 = 0x2A;
    pub const DATETIMEOFFSET: u8 = 0x2B;
    pub const OLD_BINARY: u8 = 0x2D;
    pub const OLD_CHAR: u8 = 0x2F;
    pub const TINYINT: u8 = 0x30;
    pub const BIT: u8 = 0x32;
    pub const SMALLINT: u8 = 0x34;
    pub const OLD_DECIMAL: u8 = 0x37;
    pub const INT: u8 = 0x38;
    pub const SMALLDATETIME: u8 = 0x3A;
    pub const REAL: u8 = 0x3B;
    pub const MONEY: u8 = 0x3C;
    pub const DATETIME: u8 = 0x3D;
    pub const FLOAT: u8 = 0x3E;
    pub const OLD_NUMERIC: u8 = 0x3F;
    pub const VARIANT: u8 = 0x62;
    pub const NTEXT: u8 = 0x63;
    pub const BIT_N: u8 = 0x68;
    pub const DECIMAL: u8 = 0x6A;
    pub const NUMERIC: u8 = 0x6C;
    pub const FLOAT_N: u8 = 0x6D;
    pub const MONEY_N: u8 = 0x6E;
    pub const DATETIME_N: u8 = 0x6F;
    pub const SMALLMONEY: u8 = 0x7A;
    pub const BIGINT: u8 = 0x7F;
    pub const VARBINARY: u8 = 0xA5;
    pub const VARCHAR: u8 = 0xA7;
    pub const BINARY: u8 = 0xAD;
    pub const CHAR: u8 = 0xAF;
    pub const NVARCHAR: u8 = 0xE7;
    pub const NCHAR: u8 = 0xEF;
    pub const CLR: u8 = 0xF0;
    pub const XML: u8 = 0xF1;
    pub const JSON: u8 = 0xF4;
}

const ROWVERSION: u32 = 80;
const MAX: usize = usize::MAX;

fn broken(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// The size of a type that always has the same.
fn fixed(kind: u8) -> Option<usize> {
    Some(match kind {
        kind::NULL => 0,
        kind::TINYINT | kind::BIT => 1,
        kind::SMALLINT => 2,
        kind::INT | kind::SMALLDATETIME | kind::REAL | kind::SMALLMONEY => 4,
        kind::MONEY | kind::DATETIME | kind::FLOAT | kind::BIGINT => 8,
        _ => return None,
    })
}

async fn collation(tds: &mut Tds) -> io::Result<Option<Collation>> {
    let bytes = tds.take(5).await?;
    Ok(bytes.as_ref().try_into().ok().map(Collation::from_bytes))
}

/// The columns of a COLMETADATA token; none where the server says that
/// there are none.
pub(crate) async fn columns(tds: &mut Tds) -> io::Result<Vec<Meta>> {
    let count = tds.u16().await?;
    if count == 0xFFFF {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let user_type = tds.u32().await?;
        let flags = tds.u16().await?;
        let mut meta = Meta {
            user_type,
            // Identity and computed columns, and the row version.
            read_only: flags & 0x30 != 0 || user_type == 80,
            ..type_info(tds).await?
        };
        if matches!(meta.kind, kind::TEXT | kind::NTEXT | kind::IMAGE) {
            for _ in 0..tds.u8().await? {
                tds.text(true).await?;
            }
        }
        meta.name = tds.text(false).await?;
        out.push(meta);
    }
    Ok(out)
}

/// A TYPE_INFO.
pub(crate) async fn type_info(tds: &mut Tds) -> io::Result<Meta> {
    let kind = tds.u8().await?;
    let mut meta = Meta {
        kind,
        ..Meta::default()
    };
    if let Some(size) = fixed(kind) {
        meta.size = size;
        return Ok(meta);
    }
    match kind {
        kind::GUID
        | kind::INT_N
        | kind::BIT_N
        | kind::FLOAT_N
        | kind::MONEY_N
        | kind::DATETIME_N
        | kind::OLD_BINARY
        | kind::OLD_VARBINARY => meta.size = usize::from(tds.u8().await?),
        kind::OLD_CHAR | kind::OLD_VARCHAR => {
            meta.size = usize::from(tds.u8().await?);
            meta.collation = collation(tds).await?;
        }
        kind::DECIMAL | kind::NUMERIC | kind::OLD_DECIMAL | kind::OLD_NUMERIC => {
            meta.size = usize::from(tds.u8().await?);
            meta.precision = tds.u8().await?;
            meta.scale = tds.u8().await?;
        }
        kind::DATE => meta.size = 3,
        kind::TIME | kind::DATETIME2 | kind::DATETIMEOFFSET => meta.scale = tds.u8().await?,
        kind::VARBINARY
        | kind::BINARY
        | kind::VARCHAR
        | kind::CHAR
        | kind::NVARCHAR
        | kind::NCHAR => {
            let size = tds.u16().await?;
            meta.size = if size == 0xFFFF {
                MAX
            } else {
                usize::from(size)
            };
            if !matches!(kind, kind::VARBINARY | kind::BINARY) {
                meta.collation = collation(tds).await?;
            }
        }
        kind::TEXT | kind::NTEXT => {
            meta.size = tds.u32().await? as usize;
            meta.collation = collation(tds).await?;
        }
        kind::IMAGE | kind::VARIANT => meta.size = tds.u32().await? as usize,
        kind::XML => {
            meta.size = MAX;
            if tds.u8().await? == 1 {
                tds.text(false).await?;
                tds.text(false).await?;
                tds.text(true).await?;
            }
        }
        kind::CLR => {
            meta.size = MAX;
            tds.u16().await?;
            tds.text(false).await?;
            tds.text(false).await?;
            meta.clr = tds.text(false).await?;
            tds.text(true).await?;
        }
        kind::JSON => meta.size = MAX,
        other => {
            tds.broken = true;
            return Err(broken(format!(
                "the server sent a column of the unknown type 0x{other:02X}"
            )));
        }
    }
    Ok(meta)
}

impl Meta {
    /// The type as it is written in a statement.
    pub(crate) fn type_name(&self) -> String {
        let sized = |name: &str, width: usize| {
            if self.size == MAX {
                format!("{name}(MAX)")
            } else {
                format!("{name}({})", self.size / width)
            }
        };
        if self.user_type == ROWVERSION {
            return "ROWVERSION".into();
        }
        match self.kind {
            kind::NULL => "INT".into(),
            kind::GUID => "UNIQUEIDENTIFIER".into(),
            kind::TINYINT => "TINYINT".into(),
            kind::SMALLINT => "SMALLINT".into(),
            kind::INT => "INT".into(),
            kind::BIGINT => "BIGINT".into(),
            kind::INT_N => match self.size {
                1 => "TINYINT",
                2 => "SMALLINT",
                4 => "INT",
                _ => "BIGINT",
            }
            .into(),
            kind::BIT | kind::BIT_N => "BIT".into(),
            kind::REAL => "REAL".into(),
            kind::FLOAT => "FLOAT".into(),
            kind::FLOAT_N => if self.size == 4 { "REAL" } else { "FLOAT" }.into(),
            kind::MONEY => "MONEY".into(),
            kind::SMALLMONEY => "SMALLMONEY".into(),
            kind::MONEY_N => if self.size == 4 {
                "SMALLMONEY"
            } else {
                "MONEY"
            }
            .into(),
            kind::DATETIME => "DATETIME".into(),
            kind::SMALLDATETIME => "SMALLDATETIME".into(),
            kind::DATETIME_N => if self.size == 4 {
                "SMALLDATETIME"
            } else {
                "DATETIME"
            }
            .into(),
            kind::DATE => "DATE".into(),
            kind::TIME => format!("TIME({})", self.scale),
            kind::DATETIME2 => format!("DATETIME2({})", self.scale),
            kind::DATETIMEOFFSET => format!("DATETIMEOFFSET({})", self.scale),
            kind::DECIMAL | kind::OLD_DECIMAL => {
                format!("DECIMAL({},{})", self.precision, self.scale)
            }
            kind::NUMERIC | kind::OLD_NUMERIC => {
                format!("NUMERIC({},{})", self.precision, self.scale)
            }
            kind::VARBINARY | kind::OLD_VARBINARY => sized("VARBINARY", 1),
            kind::BINARY | kind::OLD_BINARY => sized("BINARY", 1),
            kind::VARCHAR | kind::OLD_VARCHAR => sized("VARCHAR", 1),
            kind::CHAR | kind::OLD_CHAR => sized("CHAR", 1),
            kind::NVARCHAR => sized("NVARCHAR", 2),
            kind::NCHAR => sized("NCHAR", 2),
            kind::TEXT => "TEXT".into(),
            kind::NTEXT => "NTEXT".into(),
            kind::IMAGE => "IMAGE".into(),
            kind::VARIANT => "SQL_VARIANT".into(),
            kind::XML => "XML".into(),
            kind::JSON => "JSON".into(),
            kind::CLR => self.clr.to_ascii_uppercase(),
            other => format!("0x{other:02X}"),
        }
    }

    /// The bytes of the next cell; none for NULL.
    async fn bytes(&self, tds: &mut Tds) -> io::Result<Option<Bytes>> {
        if let Some(size) = fixed(self.kind) {
            return if self.kind == kind::NULL {
                Ok(None)
            } else {
                tds.take(size).await.map(Some)
            };
        }
        match self.kind {
            kind::TEXT | kind::NTEXT | kind::IMAGE => {
                // A pointer to the text and a time, both of no use here.
                let pointer = usize::from(tds.u8().await?);
                if pointer == 0 {
                    return Ok(None);
                }
                tds.skip(pointer + 8).await?;
                let length = tds.u32().await? as usize;
                tds.take(length).await.map(Some)
            }
            kind::VARIANT => match tds.u32().await? as usize {
                0 => Ok(None),
                length => tds.take(length).await.map(Some),
            },
            kind::VARBINARY
            | kind::BINARY
            | kind::VARCHAR
            | kind::CHAR
            | kind::NVARCHAR
            | kind::NCHAR
                if self.size != MAX =>
            {
                match tds.u16().await? {
                    0xFFFF => Ok(None),
                    length => tds.take(usize::from(length)).await.map(Some),
                }
            }
            _ if self.size == MAX => chunks(tds).await,
            // An empty value of the old types of text is no NULL, but
            // these have not been sent since SQL Server 7.
            _ => match usize::from(tds.u8().await?) {
                0 => Ok(None),
                length => tds.take(length).await.map(Some),
            },
        }
    }

    /// The value of a cell. With `raw` the types of the CLR stay bytes,
    /// which hold more than their text, such as the system of coordinates.
    fn value(&self, data: &Bytes, raw: bool) -> Value {
        let data = data.as_ref();
        match self.kind {
            kind::TINYINT
            | kind::SMALLINT
            | kind::INT
            | kind::BIGINT
            | kind::INT_N
            | kind::BIT
            | kind::BIT_N => match *data {
                [a] => Value::Int(i64::from(a)),
                [a, b] => Value::Int(i64::from(i16::from_le_bytes([a, b]))),
                [a, b, c, d] => Value::Int(i64::from(i32::from_le_bytes([a, b, c, d]))),
                _ => data
                    .try_into()
                    .map_or_else(|_| unknown(data), |b| Value::Int(i64::from_le_bytes(b))),
            },
            kind::REAL | kind::FLOAT | kind::FLOAT_N => match *data {
                // As a double 0.1 would show the digits a single has not.
                [a, b, c, d] => Value::Float(
                    f32::from_le_bytes([a, b, c, d])
                        .to_string()
                        .parse()
                        .unwrap_or(f64::NAN),
                ),
                _ => data
                    .try_into()
                    .map_or_else(|_| unknown(data), |b| Value::Float(f64::from_le_bytes(b))),
            },
            kind::MONEY | kind::SMALLMONEY | kind::MONEY_N => money(data),
            kind::DECIMAL | kind::NUMERIC | kind::OLD_DECIMAL | kind::OLD_NUMERIC => {
                decimal(data, self.scale)
            }
            kind::GUID => guid(data),
            kind::DATETIME | kind::SMALLDATETIME | kind::DATETIME_N => datetime(data),
            kind::DATE => match days(data) {
                Some(days) => Value::Date(date(days)),
                None => unknown(data),
            },
            kind::TIME => match ticks(data) {
                Some(t) => Value::Time(time(t, self.scale)),
                None => unknown(data),
            },
            kind::DATETIME2 => data
                .len()
                .checked_sub(3)
                .and_then(|at| {
                    let (time_part, date_part) = data.split_at(at);
                    Some(Value::DateTime(format!(
                        "{} {}",
                        date(days(date_part)?),
                        time(ticks(time_part)?, self.scale)
                    )))
                })
                .unwrap_or_else(|| unknown(data)),
            kind::DATETIMEOFFSET => {
                datetimeoffset(data, self.scale).unwrap_or_else(|| unknown(data))
            }
            kind::NVARCHAR | kind::NCHAR | kind::NTEXT | kind::XML => Value::Text(utf16(data)),
            kind::VARCHAR | kind::CHAR | kind::TEXT | kind::OLD_VARCHAR | kind::OLD_CHAR => {
                Value::Text(narrow(data, self.collation.as_ref()))
            }
            kind::JSON => Value::Text(String::from_utf8_lossy(data).into_owned()),
            kind::VARIANT => variant(data, raw),
            kind::CLR if !raw => {
                udt::text(&self.clr, data).map_or_else(|| Value::Bytes(data.to_vec()), Value::Text)
            }
            _ => Value::Bytes(data.to_vec()),
        }
    }
}

/// Bytes that are not what their type says.
fn unknown(data: &[u8]) -> Value {
    Value::Bytes(data.to_vec())
}

/// A long value, sent in pieces.
async fn chunks(tds: &mut Tds) -> io::Result<Option<Bytes>> {
    let length = tds.u64().await?;
    if length == u64::MAX {
        return Ok(None);
    }
    let mut whole: Vec<u8> = Vec::new();
    loop {
        let size = tds.u32().await? as usize;
        if size == 0 {
            return Ok(Some(whole.into()));
        }
        let part = tds.take(size).await?;
        whole.extend_from_slice(&part);
    }
}

/// A ROW token, or with `bitmap` an NBCROW token, which tells the cells
/// that are NULL first.
pub(crate) async fn row(
    tds: &mut Tds,
    columns: &[Meta],
    bitmap: bool,
    raw: bool,
) -> io::Result<Vec<Value>> {
    let nulls = if bitmap {
        tds.take(columns.len().div_ceil(8)).await?
    } else {
        Bytes::new()
    };
    let mut out = Vec::with_capacity(columns.len());
    for (k, column) in columns.iter().enumerate() {
        if nulls.get(k / 8).is_some_and(|b| b & (1 << (k % 8)) != 0) {
            out.push(Value::Null);
            continue;
        }
        out.push(match column.bytes(tds).await? {
            Some(data) => column.value(&data, raw),
            None => Value::Null,
        });
    }
    Ok(out)
}

/// Passes over a RETURNVALUE token.
pub(crate) async fn return_value(tds: &mut Tds) -> io::Result<()> {
    tds.u16().await?;
    tds.text(false).await?;
    tds.skip(1 + 4 + 2).await?;
    let meta = type_info(tds).await?;
    meta.bytes(tds).await.map(drop)
}

pub(crate) fn utf16(data: &[u8]) -> String {
    let units = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Text of one byte per character, in the code page of its collation.
fn narrow(data: &[u8], collation: Option<&Collation>) -> String {
    if data.is_ascii() || collation.is_some_and(Collation::is_utf8) {
        return String::from_utf8_lossy(data).into_owned();
    }
    let encoding = collation
        .and_then(Collation::encoding)
        .unwrap_or(encoding_rs::WINDOWS_1252);
    encoding.decode_without_bom_handling(data).0.into_owned()
}

/// A whole number with its last `scale` digits after the point.
fn scaled(negative: bool, digits: u128, scale: u8) -> String {
    let scale = usize::from(scale);
    let digits = format!("{digits:0>width$}", width = scale + 1);
    let (whole, part) = digits.split_at(digits.len() - scale);
    let sign = if negative { "-" } else { "" };
    if part.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{part}")
    }
}

fn money(data: &[u8]) -> Value {
    let amount = match *data {
        [a, b, c, d] => i64::from(i32::from_le_bytes([a, b, c, d])),
        // The upper half comes first.
        [a, b, c, d, e, f, g, h] => i64::from_le_bytes([e, f, g, h, a, b, c, d]),
        _ => return unknown(data),
    };
    Value::Decimal(scaled(amount < 0, u128::from(amount.unsigned_abs()), 4))
}

fn decimal(data: &[u8], scale: u8) -> Value {
    let Some((sign, digits)) = data.split_first().filter(|(_, d)| d.len() <= 16) else {
        return unknown(data);
    };
    let mut number = [0; 16];
    number[..digits.len()].copy_from_slice(digits);
    let number = u128::from_le_bytes(number);
    Value::Decimal(scaled(*sign == 0 && number != 0, number, scale))
}

fn guid(data: &[u8]) -> Value {
    let Ok(b) = <[u8; 16]>::try_from(data) else {
        return unknown(data);
    };
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02X}")).collect::<String>();
    Value::Text(format!(
        "{}-{}-{}-{}-{}",
        hex(&[b[3], b[2], b[1], b[0]]),
        hex(&[b[5], b[4]]),
        hex(&[b[7], b[6]]),
        hex(&b[8..10]),
        hex(&b[10..])
    ))
}

/// Days from the first of January of the year 1 to 1900.
const TO_1900: i64 = 693_595;

/// `YYYY-MM-DD` of the day `days` after the first of January of the year 1.
fn date(days: i64) -> String {
    // The days of four hundred years are always the same; years start in
    // March here, so a leap day is the last of its year.
    let days = days + 306;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let of_month = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{of_month:02}")
}

fn days(data: &[u8]) -> Option<i64> {
    let [a, b, c] = *data else { return None };
    Some(i64::from(u32::from_le_bytes([a, b, c, 0])))
}

fn ticks(data: &[u8]) -> Option<u64> {
    if !(3..=5).contains(&data.len()) {
        return None;
    }
    let mut number = [0; 8];
    number[..data.len()].copy_from_slice(data);
    Some(u64::from_le_bytes(number))
}

/// `HH:MM:SS` and `scale` digits of a second.
fn time(ticks: u64, scale: u8) -> String {
    let scale = scale.min(9);
    let unit = 10u64.pow(u32::from(scale));
    let seconds = ticks / unit;
    let whole = format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    if scale == 0 {
        whole
    } else {
        format!(
            "{whole}.{:0>width$}",
            ticks % unit,
            width = usize::from(scale)
        )
    }
}

fn datetime(data: &[u8]) -> Value {
    Value::DateTime(match *data {
        // Days and minutes.
        [a, b, c, d] => format!(
            "{} {}",
            date(TO_1900 + i64::from(u16::from_le_bytes([a, b]))),
            time(u64::from(u16::from_le_bytes([c, d])) * 60, 0)
        ),
        // Days and three hundredths of a second, shown as milliseconds.
        [a, b, c, d, e, f, g, h] => {
            let part = u64::from(u32::from_le_bytes([e, f, g, h]));
            format!(
                "{} {}",
                date(TO_1900 + i64::from(i32::from_le_bytes([a, b, c, d]))),
                time((part * 10 + 1) / 3, 3)
            )
        }
        _ => return unknown(data),
    })
}

fn datetimeoffset(data: &[u8], scale: u8) -> Option<Value> {
    let at = data.len().checked_sub(5)?;
    let scale = scale.min(7);
    let ticks = ticks(&data[..at])?;
    let day = days(&data[at..at + 3])?;
    let offset = i64::from(i16::from_le_bytes([data[at + 3], data[at + 4]]));
    // The time is that of Greenwich.
    let unit = 10i64.pow(u32::from(scale));
    let of_day = 86_400 * unit;
    let local = i64::try_from(ticks).ok()? + offset * 60 * unit;
    let day = day + local.div_euclid(of_day);
    let local = u64::try_from(local.rem_euclid(of_day)).ok()?;
    let sign = if offset < 0 { '-' } else { '+' };
    let offset = offset.unsigned_abs();
    Some(Value::DateTime(format!(
        "{} {} {sign}{:02}:{:02}",
        date(day),
        time(local, scale),
        offset / 60,
        offset % 60
    )))
}

/// Starts the text of a `sql_variant` in a dump: a character that stands
/// for none.
pub(crate) const VARIANT_MARK: char = '\u{10FFFE}';

/// A value that brings its type along.
///
/// With `raw` its type comes along as `mark type NUL value`, so that it can
/// be written again as it was.
fn variant(data: &[u8], raw: bool) -> Value {
    let whole = data;
    let Some((&[kind, properties], rest)) = data.split_first_chunk::<2>() else {
        return unknown(whole);
    };
    let properties = usize::from(properties);
    if rest.len() < properties {
        return unknown(whole);
    }
    let (mut properties, data) = rest.split_at(properties);
    let mut meta = Meta {
        kind,
        size: data.len(),
        ..Meta::default()
    };
    match kind {
        kind::TIME | kind::DATETIME2 | kind::DATETIMEOFFSET if !properties.is_empty() => {
            meta.scale = properties.get_u8();
        }
        kind::DECIMAL | kind::NUMERIC if properties.len() >= 2 => {
            meta.precision = properties.get_u8();
            meta.scale = properties.get_u8();
        }
        kind::VARCHAR | kind::CHAR | kind::NVARCHAR | kind::NCHAR => {
            meta.collation = properties.first_chunk::<5>().map(Collation::from_bytes);
        }
        // A variant in a variant, or a type of the CLR, cannot be.
        kind::VARIANT | kind::CLR | kind::XML => return unknown(whole),
        _ => {}
    }
    let value = meta.value(&Bytes::copy_from_slice(data), false);
    if !raw || value.is_null() {
        return value;
    }
    let wide = matches!(kind, kind::NVARCHAR | kind::NCHAR);
    let size = if wide { data.len() / 2 } else { data.len() };
    let name = match kind {
        kind::NVARCHAR
        | kind::NCHAR
        | kind::VARCHAR
        | kind::CHAR
        | kind::VARBINARY
        | kind::BINARY => {
            let name = meta.type_name();
            let name = name.split('(').next().unwrap_or_default();
            format!("{name}({})", size.max(1))
        }
        _ => meta.type_name(),
    };
    let text = match &value {
        Value::Float(v) => format!("{v:e}"),
        Value::DateTime(v) => crate::sql::iso(v),
        Value::Bytes(_) => crate::sql::literal(&value),
        other => other.to_text(),
    };
    Value::Text(format!("{VARIANT_MARK}{name}\0{text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(kind: u8, scale: u8, data: &[u8]) -> Value {
        Meta {
            kind,
            scale,
            size: data.len(),
            ..Meta::default()
        }
        .value(&Bytes::copy_from_slice(data), false)
    }

    fn text(value: Value) -> String {
        value.to_text()
    }

    #[test]
    fn whole_numbers_and_bits() {
        assert_eq!(read(kind::INT_N, 0, &[0xFF]), Value::Int(255));
        assert_eq!(read(kind::INT_N, 0, &[0xFF, 0xFF]), Value::Int(-1));
        assert_eq!(
            read(kind::INT, 0, &[1, 0, 0, 0x80]),
            Value::Int(-2_147_483_647)
        );
        assert_eq!(
            read(kind::INT_N, 0, &i64::MIN.to_le_bytes()),
            Value::Int(i64::MIN)
        );
        assert_eq!(read(kind::BIT_N, 0, &[1]), Value::Int(1));
    }

    #[test]
    fn amounts_keep_every_digit() {
        let money = |v: i64| {
            let b = v.to_le_bytes();
            text(read(
                kind::MONEY_N,
                0,
                &[b[4], b[5], b[6], b[7], b[0], b[1], b[2], b[3]],
            ))
        };
        assert_eq!(money(i64::MAX), "922337203685477.5807");
        assert_eq!(money(i64::MIN), "-922337203685477.5808");
        assert_eq!(money(-1), "-0.0001");
        assert_eq!(money(0), "0.0000");
        assert_eq!(
            text(read(kind::SMALLMONEY, 0, &12_345i32.to_le_bytes())),
            "1.2345"
        );
        let mut digits = vec![0];
        digits.extend_from_slice(
            &99_999_999_999_999_999_999_999_999_999_999_999_999u128.to_le_bytes(),
        );
        assert_eq!(
            text(read(kind::DECIMAL, 10, &digits)),
            "-9999999999999999999999999999.9999999999"
        );
        assert_eq!(text(read(kind::NUMERIC, 2, &[1, 5, 0, 0, 0])), "0.05");
        assert_eq!(text(read(kind::NUMERIC, 0, &[0, 0, 0, 0, 0])), "0");
    }

    #[test]
    fn floats_are_short() {
        assert_eq!(
            read(kind::REAL, 0, &0.1f32.to_le_bytes()),
            Value::Float(0.1)
        );
        assert_eq!(
            read(kind::FLOAT, 0, &0.1f64.to_le_bytes()),
            Value::Float(0.1)
        );
    }

    #[test]
    fn dates_and_times() {
        assert_eq!(date(0), "0001-01-01");
        assert_eq!(date(TO_1900), "1900-01-01");
        assert_eq!(date(3_652_058), "9999-12-31");
        assert_eq!(date(TO_1900 + 36_583), "2000-02-29");
        assert_eq!(
            text(read(kind::TIME, 7, &[0xFF, 0xBF, 0x69, 0x2A, 0xC9])),
            "23:59:59.9999999"
        );
        assert_eq!(text(read(kind::TIME, 0, &[0x7F, 0x51, 0x01])), "23:59:59");
        // The smallest and the largest DATETIME.
        let value = |days: i32, part: u32| {
            let mut data = days.to_le_bytes().to_vec();
            data.extend_from_slice(&part.to_le_bytes());
            text(read(kind::DATETIME, 0, &data))
        };
        assert_eq!(value(-53_690, 0), "1753-01-01 00:00:00.000");
        assert_eq!(value(2_958_463, 25_919_999), "9999-12-31 23:59:59.997");
        // It counts .000, .003 and .007.
        assert_eq!(value(0, 1), "1900-01-01 00:00:00.003");
        assert_eq!(value(0, 2), "1900-01-01 00:00:00.007");
        assert_eq!(
            text(read(kind::SMALLDATETIME, 0, &[1, 0, 61, 0])),
            "1900-01-02 01:01:00"
        );
    }

    #[test]
    fn offsets_cross_midnight() {
        // 23:30 in Greenwich is the next day two hours further east.
        let seconds: u32 = 23 * 3600 + 30 * 60;
        let mut data = seconds.to_le_bytes()[..3].to_vec();
        data.extend_from_slice(&u32::try_from(TO_1900).unwrap().to_le_bytes()[..3]);
        let mut east = data.clone();
        east.extend_from_slice(&120i16.to_le_bytes());
        assert_eq!(
            text(read(kind::DATETIMEOFFSET, 0, &east)),
            "1900-01-02 01:30:00 +02:00"
        );
        data.extend_from_slice(&(-330i16).to_le_bytes());
        assert_eq!(
            text(read(kind::DATETIMEOFFSET, 0, &data)),
            "1900-01-01 18:00:00 -05:30"
        );
    }

    #[test]
    fn texts_by_collation() {
        let polish = Collation {
            lcid: 0x0415,
            sort_id: 0,
        };
        assert_eq!(narrow(b"\xA3\xF3d\x9F", Some(&polish)), "Łódź");
        let utf8 = Collation {
            lcid: 0x0400_0409,
            sort_id: 0,
        };
        assert_eq!(narrow("Łódź".as_bytes(), Some(&utf8)), "Łódź");
        assert_eq!(narrow(b"caf\xE9", None), "café");
        // Half of a pair of UTF-16 is no reason to fail.
        assert_eq!(utf16(&[0x41, 0, 0x3D, 0xD8]), "A\u{FFFD}");
    }

    #[test]
    fn guids_are_written_as_the_server_does() {
        let data = [
            0x33, 0x22, 0x11, 0x00, 0x55, 0x44, 0x77, 0x66, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD,
            0xEE, 0xFF,
        ];
        assert_eq!(
            text(read(kind::GUID, 0, &data)),
            "00112233-4455-6677-8899-AABBCCDDEEFF"
        );
    }

    #[test]
    fn variants_hold_any_type() {
        assert_eq!(variant(&[kind::INT, 0, 7, 0, 0, 0], false), Value::Int(7));
        assert_eq!(
            variant(&[kind::NUMERIC, 2, 5, 2, 1, 0x39, 0x30, 0, 0], false),
            Value::Decimal("123.45".into())
        );
        let mut data = vec![kind::NVARCHAR, 7, 0x09, 0x04, 0, 0, 0, 0x40, 0x1F];
        data.extend([0x41, 0x01]);
        assert_eq!(variant(&data, false), Value::Text("Ł".into()));
        // What makes no sense is shown as it came.
        assert_eq!(variant(&[1], false), Value::Bytes(vec![1]));
        assert_eq!(
            variant(&[kind::INT, 9], false),
            Value::Bytes(vec![kind::INT, 9])
        );
    }

    #[test]
    fn broken_values_do_not_panic() {
        for kind in 0..=255u8 {
            for length in 0..20 {
                let data = vec![0xFF; length];
                let _ = read(kind, 255, &data);
                let mut nested = vec![kind, 2];
                nested.extend(&data);
                let _ = variant(&nested, false);
            }
        }
    }

    #[test]
    fn names_of_types() {
        let name = |kind, size, user_type| {
            Meta {
                kind,
                size,
                precision: 10,
                scale: 2,
                user_type,
                read_only: false,
                ..Meta::default()
            }
            .type_name()
        };
        assert_eq!(name(kind::NVARCHAR, 100, 0), "NVARCHAR(50)");
        assert_eq!(name(kind::NVARCHAR, MAX, 0), "NVARCHAR(MAX)");
        assert_eq!(name(kind::VARCHAR, 100, 0), "VARCHAR(100)");
        assert_eq!(name(kind::DECIMAL, 9, 0), "DECIMAL(10,2)");
        assert_eq!(name(kind::BINARY, 8, ROWVERSION), "ROWVERSION");
        assert_eq!(name(kind::INT_N, 1, 0), "TINYINT");
    }
}
