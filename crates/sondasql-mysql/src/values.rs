//! Turns `mysql_async` columns and values into the core types. Queries use
//! the text protocol, so values arrive as bytes and the column type decides
//! what they become.

use mysql_async::consts::{ColumnFlags, ColumnType};
use sondasql_core::{Column, ColumnSource, Value};

/// Character set number of binary strings (`BINARY`, `VARBINARY`, `BLOB`).
const BINARY_CHARSET: u16 = 63;

/// What a column holds, as far as converting its values is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Kind {
    pub column_type: ColumnType,
    pub unsigned: bool,
    pub binary: bool,
}

impl Kind {
    pub fn of(column: &mysql_async::Column) -> Self {
        Self {
            column_type: column.column_type(),
            unsigned: column.flags().contains(ColumnFlags::UNSIGNED_FLAG),
            binary: column.character_set() == BINARY_CHARSET,
        }
    }
}

pub(crate) fn column(column: &mysql_async::Column) -> Column {
    let flags = column.flags();
    // The table and column behind an alias; empty for an expression.
    let table = column.org_table_str();
    let source = (!table.is_empty() && !column.org_name_str().is_empty()).then(|| ColumnSource {
        database: column.schema_str().into_owned(),
        table: table.into_owned(),
        column: column.org_name_str().into_owned(),
    });
    Column {
        name: column.name_str().into_owned(),
        type_name: type_name(Kind::of(column), flags),
        source: source.filter(|s| !s.database.is_empty()),
        read_only: false,
    }
}

fn type_name(kind: Kind, flags: ColumnFlags) -> String {
    use ColumnType::*;
    let base = match kind.column_type {
        MYSQL_TYPE_TINY => "TINYINT",
        MYSQL_TYPE_SHORT => "SMALLINT",
        MYSQL_TYPE_INT24 => "MEDIUMINT",
        MYSQL_TYPE_LONG => "INT",
        MYSQL_TYPE_LONGLONG => "BIGINT",
        MYSQL_TYPE_FLOAT => "FLOAT",
        MYSQL_TYPE_DOUBLE => "DOUBLE",
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => "DECIMAL",
        MYSQL_TYPE_BIT => "BIT",
        MYSQL_TYPE_YEAR => "YEAR",
        MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE => "DATE",
        MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2 => "TIME",
        MYSQL_TYPE_DATETIME | MYSQL_TYPE_DATETIME2 => "DATETIME",
        MYSQL_TYPE_TIMESTAMP | MYSQL_TYPE_TIMESTAMP2 => "TIMESTAMP",
        MYSQL_TYPE_JSON => "JSON",
        MYSQL_TYPE_GEOMETRY => "GEOMETRY",
        MYSQL_TYPE_STRING if flags.contains(ColumnFlags::ENUM_FLAG) => "ENUM",
        MYSQL_TYPE_STRING if flags.contains(ColumnFlags::SET_FLAG) => "SET",
        MYSQL_TYPE_STRING if kind.binary => "BINARY",
        MYSQL_TYPE_STRING => "CHAR",
        MYSQL_TYPE_VARCHAR | MYSQL_TYPE_VAR_STRING if kind.binary => "VARBINARY",
        MYSQL_TYPE_VARCHAR | MYSQL_TYPE_VAR_STRING => "VARCHAR",
        MYSQL_TYPE_TINY_BLOB | MYSQL_TYPE_MEDIUM_BLOB | MYSQL_TYPE_LONG_BLOB | MYSQL_TYPE_BLOB
            if kind.binary =>
        {
            "BLOB"
        }
        MYSQL_TYPE_TINY_BLOB | MYSQL_TYPE_MEDIUM_BLOB | MYSQL_TYPE_LONG_BLOB | MYSQL_TYPE_BLOB => {
            "TEXT"
        }
        MYSQL_TYPE_NULL => "NULL",
        _ => "?",
    };
    if kind.unsigned && is_number(kind.column_type) {
        format!("{base} UNSIGNED")
    } else {
        base.to_owned()
    }
}

fn is_integer(column_type: ColumnType) -> bool {
    use ColumnType::*;
    matches!(
        column_type,
        MYSQL_TYPE_TINY
            | MYSQL_TYPE_SHORT
            | MYSQL_TYPE_INT24
            | MYSQL_TYPE_LONG
            | MYSQL_TYPE_LONGLONG
            | MYSQL_TYPE_YEAR
    )
}

fn is_number(column_type: ColumnType) -> bool {
    use ColumnType::*;
    is_integer(column_type)
        || matches!(
            column_type,
            MYSQL_TYPE_FLOAT | MYSQL_TYPE_DOUBLE | MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL
        )
}

/// Converts one value of a column with the given kind.
pub(crate) fn value(value: mysql_async::Value, kind: Kind) -> Value {
    use mysql_async::Value as My;
    match value {
        My::NULL => Value::Null,
        My::Bytes(bytes) => from_bytes(bytes, kind),
        My::Int(v) => Value::Int(v),
        My::UInt(v) => Value::UInt(v),
        My::Float(v) => Value::Float(f64::from(v)),
        My::Double(v) => Value::Float(v),
        My::Date(year, month, day, hour, minute, second, micros) => {
            let date = format!("{year:04}-{month:02}-{day:02}");
            match kind.column_type {
                ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE => Value::Date(date),
                _ => Value::DateTime(format!(
                    "{date} {hour:02}:{minute:02}:{second:02}{}",
                    fraction(micros)
                )),
            }
        }
        My::Time(negative, days, hours, minutes, seconds, micros) => {
            let hours = u64::from(days) * 24 + u64::from(hours);
            Value::Time(format!(
                "{}{hours:02}:{minutes:02}:{seconds:02}{}",
                if negative { "-" } else { "" },
                fraction(micros)
            ))
        }
    }
}

fn fraction(micros: u32) -> String {
    if micros == 0 {
        String::new()
    } else {
        format!(".{micros:06}")
    }
}

fn from_bytes(bytes: Vec<u8>, kind: Kind) -> Value {
    use ColumnType::*;
    let text = || String::from_utf8_lossy(&bytes).into_owned();
    match kind.column_type {
        t if is_integer(t) => {
            let s = text();
            let parsed = if kind.unsigned {
                s.parse().map(Value::UInt).ok()
            } else {
                s.parse().map(Value::Int).ok()
            };
            parsed.unwrap_or(Value::Text(s))
        }
        MYSQL_TYPE_FLOAT | MYSQL_TYPE_DOUBLE => {
            let s = text();
            s.parse().map(Value::Float).unwrap_or(Value::Text(s))
        }
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => Value::Decimal(text()),
        // BIT(n) arrives as big-endian bytes.
        MYSQL_TYPE_BIT if bytes.len() <= 8 => Value::UInt(
            bytes
                .iter()
                .fold(0u64, |acc, byte| (acc << 8) | u64::from(*byte)),
        ),
        MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE => Value::Date(text()),
        MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2 => Value::Time(text()),
        MYSQL_TYPE_DATETIME
        | MYSQL_TYPE_DATETIME2
        | MYSQL_TYPE_TIMESTAMP
        | MYSQL_TYPE_TIMESTAMP2 => Value::DateTime(text()),
        MYSQL_TYPE_GEOMETRY | MYSQL_TYPE_BIT => Value::Bytes(bytes),
        // MySQL marks JSON as binary, though it is always text.
        _ if kind.binary && kind.column_type != MYSQL_TYPE_JSON => Value::Bytes(bytes),
        _ => match String::from_utf8(bytes) {
            Ok(s) => Value::Text(s),
            Err(e) => Value::Bytes(e.into_bytes()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(column_type: ColumnType) -> Kind {
        Kind {
            column_type,
            unsigned: false,
            binary: false,
        }
    }

    fn bytes(s: &str) -> mysql_async::Value {
        mysql_async::Value::Bytes(s.as_bytes().to_vec())
    }

    #[test]
    fn numbers() {
        use ColumnType::*;
        assert_eq!(value(bytes("-42"), kind(MYSQL_TYPE_LONG)), Value::Int(-42));
        let unsigned = Kind {
            unsigned: true,
            ..kind(MYSQL_TYPE_LONGLONG)
        };
        assert_eq!(
            value(bytes("18446744073709551615"), unsigned),
            Value::UInt(u64::MAX)
        );
        assert_eq!(
            value(bytes("1.5"), kind(MYSQL_TYPE_DOUBLE)),
            Value::Float(1.5)
        );
        assert_eq!(
            value(bytes("12.50"), kind(MYSQL_TYPE_NEWDECIMAL)),
            Value::Decimal("12.50".into())
        );
        assert_eq!(
            value(bytes("2026"), kind(MYSQL_TYPE_YEAR)),
            Value::Int(2026)
        );
        assert_eq!(
            value(mysql_async::Value::Bytes(vec![1, 2]), kind(MYSQL_TYPE_BIT)),
            Value::UInt(258)
        );
    }

    #[test]
    fn texts_dates_and_bytes() {
        use ColumnType::*;
        assert_eq!(
            value(bytes("Zoë"), kind(MYSQL_TYPE_VAR_STRING)),
            Value::Text("Zoë".into())
        );
        assert_eq!(
            value(bytes("0000-00-00"), kind(MYSQL_TYPE_DATE)),
            Value::Date("0000-00-00".into())
        );
        assert_eq!(
            value(bytes("2026-11-30 12:00:00.5"), kind(MYSQL_TYPE_DATETIME)),
            Value::DateTime("2026-11-30 12:00:00.5".into())
        );
        assert_eq!(
            value(bytes("-838:59:59"), kind(MYSQL_TYPE_TIME)),
            Value::Time("-838:59:59".into())
        );
        let binary = Kind {
            binary: true,
            ..kind(MYSQL_TYPE_BLOB)
        };
        assert_eq!(
            value(mysql_async::Value::Bytes(vec![0xFF, 0]), binary),
            Value::Bytes(vec![0xFF, 0])
        );
        let json = Kind {
            binary: true,
            ..kind(MYSQL_TYPE_JSON)
        };
        assert_eq!(
            value(bytes("{\"a\": \"ż\"}"), json),
            Value::Text("{\"a\": \"ż\"}".into())
        );
        // Invalid UTF-8 in a text column is kept as bytes, not mangled.
        assert_eq!(
            value(mysql_async::Value::Bytes(vec![0xFF]), kind(MYSQL_TYPE_BLOB)),
            Value::Bytes(vec![0xFF])
        );
        assert_eq!(
            value(mysql_async::Value::NULL, kind(MYSQL_TYPE_LONG)),
            Value::Null
        );
    }

    #[test]
    fn binary_protocol_values() {
        use ColumnType::*;
        assert_eq!(
            value(
                mysql_async::Value::Date(2026, 11, 30, 0, 0, 0, 0),
                kind(MYSQL_TYPE_DATE)
            ),
            Value::Date("2026-11-30".into())
        );
        assert_eq!(
            value(
                mysql_async::Value::Date(2026, 11, 30, 8, 5, 3, 120),
                kind(MYSQL_TYPE_DATETIME)
            ),
            Value::DateTime("2026-11-30 08:05:03.000120".into())
        );
        assert_eq!(
            value(
                mysql_async::Value::Time(true, 1, 2, 3, 4, 0),
                kind(MYSQL_TYPE_TIME)
            ),
            Value::Time("-26:03:04".into())
        );
    }

    #[test]
    fn type_names() {
        use ColumnType::*;
        let unsigned = Kind {
            unsigned: true,
            ..kind(MYSQL_TYPE_LONG)
        };
        assert_eq!(type_name(unsigned, ColumnFlags::empty()), "INT UNSIGNED");
        assert_eq!(
            type_name(kind(MYSQL_TYPE_STRING), ColumnFlags::ENUM_FLAG),
            "ENUM"
        );
        let blob = Kind {
            binary: true,
            ..kind(MYSQL_TYPE_BLOB)
        };
        assert_eq!(type_name(blob, ColumnFlags::empty()), "BLOB");
        assert_eq!(
            type_name(kind(MYSQL_TYPE_BLOB), ColumnFlags::empty()),
            "TEXT"
        );
    }
}
