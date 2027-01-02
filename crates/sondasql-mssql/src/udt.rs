//! The types of the CLR that come with SQL Server as text: `hierarchyid`
//! as its path, `geometry` and `geography` as well-known text. They arrive
//! as bytes, described in [MS-SSCLRT].

use bytes::Buf;

/// The text of a value of the type `name`; none for other types and for
/// bytes that are not understood.
pub(crate) fn text(name: &str, data: &[u8]) -> Option<String> {
    match name.to_ascii_lowercase().as_str() {
        "hierarchyid" => hierarchy(data),
        "geometry" => Shape::read(data)?.text(false),
        "geography" => Shape::read(data)?.text(true),
        _ => None,
    }
}

/// How a number of a path is written: its smallest value and its bits. `x`
/// are the bits of the number, and `T` ends a level.
const NUMBERS: &[(i64, &str)] = &[
    (0, "01xxT"),
    (4, "100xxT"),
    (8, "101xxxT"),
    (16, "110xx0x1xxxT"),
    (80, "1110xxx0xxx0x1xxxT"),
    (1104, "11110xxxxx0xxx0x1xxxT"),
    (5200, "111110xxxxxxxxxxxxxxxxxxx0xxxxxx0xxx0x1xxxT"),
    (
        4_294_972_496,
        "111111xxxxxxxxxxxxxx0xxxxxxxxxxxxxxxxxxxxx0xxxxxx0xxx0x1xxxT",
    ),
    (-8, "00111xxxT"),
    (-72, "0010xx0x1xxxT"),
    (-4168, "000110xxxxx0xxx0x1xxxT"),
    (
        -4_294_971_464,
        "000101xxxxxxxxxxxxxxxxxxx0xxxxxx0xxx0x1xxxT",
    ),
    (
        -281_479_271_682_120,
        "000100xxxxxxxxxxxxxx0xxxxxxxxxxxxxxxxxxxxx0xxxxxx0xxx0x1xxxT",
    ),
];

/// A path such as `/1/2.1/`.
fn hierarchy(data: &[u8]) -> Option<String> {
    let bit = |k: usize| data.get(k / 8).map(|b| b >> (7 - k % 8) & 1);
    let bits = data.len() * 8;
    let mut out = String::from("/");
    let mut at = 0;
    // The last byte is filled up with zeros.
    while (at..bits).any(|k| bit(k) == Some(1)) {
        let (number, ends, length) = NUMBERS.iter().find_map(|(least, pattern)| {
            let mut number = 0i64;
            let mut ends = false;
            for (k, p) in pattern.bytes().enumerate() {
                let b = bit(at + k)?;
                match p {
                    b'x' => number = number << 1 | i64::from(b),
                    b'T' => ends = b == 1,
                    fixed => {
                        if b != fixed - b'0' {
                            return None;
                        }
                    }
                }
            }
            Some((least + number, ends, pattern.len()))
        })?;
        at += length;
        // Before a point the number is kept one higher, so that `1.1`
        // sorts between `1` and `2`.
        if ends {
            out.push_str(&format!("{number}/"));
        } else {
            out.push_str(&format!("{}.", number - 1));
        }
    }
    Some(out)
}

#[derive(Debug, Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
    z: Option<f64>,
    m: Option<f64>,
}

#[derive(Debug)]
struct Part {
    parent: i32,
    /// Its first figure; -1 if it is empty.
    figure: i32,
    kind: u8,
}

/// A value of `geometry` or `geography`.
#[derive(Debug, Default)]
struct Shape {
    points: Vec<Point>,
    /// The first point of each figure: a line or a ring.
    figures: Vec<usize>,
    parts: Vec<Part>,
}

const POINT: u8 = 1;
const LINE: u8 = 2;
const COLLECTION: u8 = 7;

impl Shape {
    fn read(data: &[u8]) -> Option<Self> {
        let mut r = data;
        // The system of coordinates is not part of the text.
        r.try_get_i32_le().ok()?;
        let _version = r.try_get_u8().ok()?;
        let flags = r.try_get_u8().ok()?;
        let (has_z, has_m) = (flags & 1 != 0, flags & 2 != 0);
        let (one_point, one_line) = (flags & 8 != 0, flags & 16 != 0);
        let count = match (one_point, one_line) {
            (true, _) => 1,
            (_, true) => 2,
            _ => r.try_get_u32_le().ok()? as usize,
        };
        // Nothing is made ready for more than what is there.
        if r.len() / 16 < count {
            return None;
        }
        let mut points = Vec::with_capacity(count);
        for _ in 0..count {
            points.push(Point {
                x: r.try_get_f64_le().ok()?,
                y: r.try_get_f64_le().ok()?,
                z: None,
                m: None,
            });
        }
        if has_z {
            for point in &mut points {
                point.z = Some(r.try_get_f64_le().ok()?);
            }
        }
        if has_m {
            for point in &mut points {
                point.m = Some(r.try_get_f64_le().ok()?);
            }
        }
        if one_point || one_line {
            return Some(Shape {
                points,
                figures: vec![0],
                parts: vec![Part {
                    parent: -1,
                    figure: 0,
                    kind: if one_point { POINT } else { LINE },
                }],
            });
        }
        let mut shape = Shape {
            points,
            ..Shape::default()
        };
        for _ in 0..r.try_get_u32_le().ok()? {
            r.try_get_u8().ok()?;
            shape.figures.push(r.try_get_u32_le().ok()? as usize);
        }
        for _ in 0..r.try_get_u32_le().ok()? {
            shape.parts.push(Part {
                parent: r.try_get_i32_le().ok()?,
                figure: r.try_get_i32_le().ok()?,
                kind: r.try_get_u8().ok()?,
            });
        }
        Some(shape)
    }

    /// The well-known text; `swap` for `geography`, which keeps the
    /// latitude first.
    fn text(&self, swap: bool) -> Option<String> {
        self.part(0, true, swap)
    }

    /// The figures of the part `k`: up to those of the next one.
    fn figures_of(&self, k: usize) -> Option<std::ops::Range<usize>> {
        let first = usize::try_from(self.parts[k].figure).ok()?;
        let end = self.parts[k + 1..]
            .iter()
            .find_map(|p| usize::try_from(p.figure).ok())
            .unwrap_or(self.figures.len());
        (first <= end).then_some(first..end)
    }

    fn figure(&self, k: usize, swap: bool) -> Option<String> {
        let first = *self.figures.get(k)?;
        let end = self
            .figures
            .get(k + 1)
            .copied()
            .unwrap_or(self.points.len());
        let points: Vec<String> = self
            .points
            .get(first..end)?
            .iter()
            .map(|p| {
                let (a, b) = if swap { (p.y, p.x) } else { (p.x, p.y) };
                let mut out = format!("{a} {b}");
                let extra = |v: Option<f64>| match v {
                    Some(v) if !v.is_nan() => format!(" {v}"),
                    _ => " NULL".into(),
                };
                if p.z.is_some_and(|z| !z.is_nan()) || p.m.is_some_and(|m| !m.is_nan()) {
                    out.push_str(&extra(p.z));
                }
                if p.m.is_some_and(|m| !m.is_nan()) {
                    out.push_str(&extra(p.m));
                }
                out
            })
            .collect();
        Some(format!("({})", points.join(", ")))
    }

    fn part(&self, k: usize, named: bool, swap: bool) -> Option<String> {
        let part = self.parts.get(k)?;
        let name = match part.kind {
            POINT => "POINT",
            LINE => "LINESTRING",
            3 => "POLYGON",
            4 => "MULTIPOINT",
            5 => "MULTILINESTRING",
            6 => "MULTIPOLYGON",
            COLLECTION => "GEOMETRYCOLLECTION",
            8 => "CIRCULARSTRING",
            11 => return Some("FULLGLOBE".into()),
            // Curves of several pieces stay bytes.
            _ => return None,
        };
        let body = if part.figure < 0 && !matches!(part.kind, 4..=COLLECTION) {
            "EMPTY".to_owned()
        } else {
            match part.kind {
                POINT | LINE | 8 => self.figure(usize::try_from(part.figure).ok()?, swap)?,
                3 => {
                    let rings: Option<Vec<String>> = self
                        .figures_of(k)?
                        .map(|figure| self.figure(figure, swap))
                        .collect();
                    format!("({})", rings?.join(", "))
                }
                _ => {
                    let parent = i32::try_from(k).ok()?;
                    let children: Option<Vec<String>> = (k + 1..self.parts.len())
                        .filter(|child| self.parts[*child].parent == parent)
                        .map(|child| self.part(child, part.kind == COLLECTION, swap))
                        .collect();
                    let children = children?;
                    if children.is_empty() {
                        "EMPTY".into()
                    } else {
                        format!("({})", children.join(", "))
                    }
                }
            }
        };
        Some(if named {
            format!("{name} {body}")
        } else {
            body
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        sondasql_core::from_hex(hex).unwrap()
    }

    #[test]
    fn paths() {
        for (hex, path) in [
            ("", "/"),
            ("58", "/1/"),
            ("5AC0", "/1/1/"),
            ("5B40", "/1/2/"),
            ("62C0", "/1.1/"),
        ] {
            assert_eq!(
                text("hierarchyid", &bytes(hex)).as_deref(),
                Some(path),
                "{hex}"
            );
        }
    }

    #[test]
    fn points_and_lines() {
        // geometry::Point(1, 2, 0) and geography::Point(47.651, -122.349, 4326).
        let point = bytes("00000000010C000000000000F03F0000000000000040");
        assert_eq!(text("geometry", &point).as_deref(), Some("POINT (1 2)"));
        assert_eq!(text("geography", &point).as_deref(), Some("POINT (2 1)"));
        let line =
            bytes("000000000114000000000000F03F0000000000000040000000000000084000000000000010C0");
        assert_eq!(
            text("geometry", &line).as_deref(),
            Some("LINESTRING (1 2, 3 -4)")
        );
    }

    #[test]
    fn nonsense_is_no_shape() {
        for length in 0..60 {
            for byte in [0, 1, 2, 7, 0x7F, 0xFF] {
                let data = vec![byte; length];
                let _ = text("geometry", &data);
                let _ = text("hierarchyid", &data);
            }
        }
        assert_eq!(text("somethingelse", &[1, 2]), None);
    }
}
