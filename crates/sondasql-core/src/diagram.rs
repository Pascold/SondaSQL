//! The relation diagram of a database: its tables, the foreign keys between
//! them, and where to draw them.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::{ForeignKeyInfo, IndexInfo};

/// A column of a table in the diagram.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramColumn {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    /// Part of the primary key.
    pub primary: bool,
}

/// A foreign key of a table in the diagram.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramKey {
    #[serde(flatten)]
    pub key: ForeignKeyInfo,
    /// At most one row refers to a row of the other table, as a unique
    /// index is on the columns.
    pub unique: bool,
    /// A row can refer to none: one of the columns can be `NULL`.
    pub optional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramTable {
    pub name: String,
    pub columns: Vec<DiagramColumn>,
    pub keys: Vec<DiagramKey>,
}

/// The tables of a database by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagram {
    pub tables: Vec<DiagramTable>,
}

/// A table as a driver reads it; [`Diagram::new`] works out the rest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableParts {
    /// Name, type and whether it can be `NULL`, in order.
    pub columns: Vec<(String, String, bool)>,
    /// The primary key and the unique indexes that are on whole columns and
    /// all rows.
    pub unique: Vec<IndexInfo>,
    pub keys: Vec<ForeignKeyInfo>,
}

impl Diagram {
    /// The diagram of `database` from its tables.
    pub fn new(database: &str, tables: BTreeMap<String, TableParts>) -> Self {
        // MySQL on Windows and SQLite tell names apart without their case,
        // and a key can have another case than the table.
        let mut any_case: HashMap<String, &String> = HashMap::new();
        for name in tables.keys() {
            any_case.entry(name.to_lowercase()).or_insert(name);
        }
        let known = |name: &str| match tables.contains_key(name) {
            true => name.to_owned(),
            false => any_case
                .get(&name.to_lowercase())
                .map_or_else(|| name.to_owned(), |known| (*known).clone()),
        };
        let column_of = |table: &str, column: &str| -> String {
            let Some(parts) = tables.get(table) else {
                return column.to_owned();
            };
            let mut names = parts.columns.iter().map(|(name, ..)| name);
            if names.clone().any(|name| name == column) {
                return column.to_owned();
            }
            names
                .find(|name| name.to_lowercase() == column.to_lowercase())
                .map_or_else(|| column.to_owned(), Clone::clone)
        };
        let drawn = tables
            .iter()
            .map(|(name, parts)| {
                let primary = parts.unique.iter().find(|index| index.primary);
                let columns = parts
                    .columns
                    .iter()
                    .map(|(column, data_type, nullable)| DiagramColumn {
                        name: column.clone(),
                        data_type: data_type.clone(),
                        nullable: *nullable,
                        primary: primary.is_some_and(|index| index.columns.contains(column)),
                    })
                    .collect::<Vec<_>>();
                let keys = parts.keys.iter().map(|key| {
                    let mut key = key.clone();
                    for column in &mut key.columns {
                        *column = column_of(name, column);
                    }
                    if key.referenced_database == database {
                        key.referenced_table = known(&key.referenced_table);
                        for column in &mut key.referenced_columns {
                            *column = column_of(&key.referenced_table, column);
                        }
                    }
                    DiagramKey {
                        unique: parts.unique.iter().any(|index| {
                            !index.columns.is_empty()
                                && index.columns.iter().all(|c| key.columns.contains(c))
                        }),
                        optional: columns
                            .iter()
                            .any(|c| c.nullable && !c.primary && key.columns.contains(&c.name)),
                        key,
                    }
                });
                DiagramTable {
                    name: name.clone(),
                    keys: keys.collect(),
                    columns,
                }
            })
            .collect();
        Self { tables: drawn }
    }
}

/// The size of a box to lay out, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

/// The top left corner of a box.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Space between two boxes in a column.
const ROW_GAP: f64 = 32.0;
/// Space between two columns of tables, where the lines run.
const COLUMN_GAP: f64 = 96.0;
/// Space between groups of tables without a relation to each other.
const GROUP_GAP: f64 = 72.0;
/// How wide the whole is to its height.
const ASPECT: f64 = 1.6;
/// How often the order in the columns is improved.
const SWEEPS: usize = 12;

/// Where to draw `boxes`, so that none overlap. A link goes from a table to
/// the one it refers to, by their index; the referenced tables stand left of
/// those that refer to them. Related tables stand together, and those
/// without a relation come last.
pub fn layout(boxes: &[Size], links: &[(usize, usize)]) -> Vec<Point> {
    let mut seen = HashSet::new();
    let links: Vec<(usize, usize)> = links
        .iter()
        .copied()
        .filter(|&(from, to)| from != to && from < boxes.len() && to < boxes.len())
        .filter(|&link| seen.insert(link))
        .collect();
    let mut neighbours = vec![Vec::new(); boxes.len()];
    for &(from, to) in &links {
        neighbours[from].push(to);
        neighbours[to].push(from);
    }

    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut alone: Vec<usize> = Vec::new();
    let mut found = vec![false; boxes.len()];
    for start in 0..boxes.len() {
        if found[start] {
            continue;
        }
        found[start] = true;
        if neighbours[start].is_empty() {
            alone.push(start);
            continue;
        }
        let mut group = vec![start];
        let mut next = 0;
        while next < group.len() {
            for &other in &neighbours[group[next]] {
                if !found[other] {
                    found[other] = true;
                    group.push(other);
                }
            }
            next += 1;
        }
        group.sort_unstable();
        groups.push(group);
    }
    groups.sort_by_key(|group| std::cmp::Reverse(group.len()));

    let mut points = vec![Point::default(); boxes.len()];
    let mut blocks: Vec<(Vec<usize>, Size)> = Vec::new();
    for group in groups {
        let size = layout_group(boxes, &links, &neighbours, &group, &mut points);
        blocks.push((group, size));
    }
    let blocks_size: Vec<Size> = blocks.iter().map(|(_, size)| *size).collect();
    let (corners, related) = shelves(&blocks_size, GROUP_GAP, 0.0);
    for ((group, _), corner) in blocks.iter().zip(&corners) {
        for &k in group {
            points[k].x += corner.x;
            points[k].y += corner.y;
        }
    }

    let sizes: Vec<Size> = alone.iter().map(|&k| boxes[k]).collect();
    let (corners, _) = shelves(&sizes, ROW_GAP, related.width);
    let top = if blocks.is_empty() {
        0.0
    } else {
        related.height + GROUP_GAP
    };
    for (&k, corner) in alone.iter().zip(&corners) {
        points[k] = Point {
            x: corner.x,
            y: corner.y + top,
        };
    }
    for point in &mut points {
        point.x = point.x.round();
        point.y = point.y.round();
    }
    points
}

/// Puts boxes in rows one below the other, at least `width` wide; returns
/// their corners and the size of all.
fn shelves(sizes: &[Size], gap: f64, width: f64) -> (Vec<Point>, Size) {
    let area: f64 = sizes
        .iter()
        .map(|s| (s.width + gap) * (s.height + gap))
        .sum();
    let limit = sizes
        .iter()
        .map(|s| s.width)
        .fold((area * ASPECT).sqrt().max(width), f64::max);
    let mut all = Size {
        width: 0.0,
        height: 0.0,
    };
    let (mut x, mut y) = (0.0, 0.0);
    let corners = sizes
        .iter()
        .map(|size| {
            if x > 0.0 && x + size.width > limit {
                x = 0.0;
                y = all.height + gap;
            }
            let corner = Point { x, y };
            x += size.width + gap;
            all.width = all.width.max(corner.x + size.width);
            all.height = all.height.max(y + size.height);
            corner
        })
        .collect();
    (corners, all)
}

/// The step of each table of `group`: one after the last table it refers
/// to. Links that close a circle do not count.
fn steps(links: &[(usize, usize)], group: &[usize]) -> HashMap<usize, usize> {
    let mut parents: HashMap<usize, Vec<usize>> = group.iter().map(|&k| (k, Vec::new())).collect();
    let mut children = parents.clone();
    for &(from, to) in links {
        if let Some(list) = parents.get_mut(&from) {
            list.push(to);
            children.entry(to).or_default().push(from);
        }
    }
    let mut waits: HashMap<usize, usize> =
        parents.iter().map(|(&k, list)| (k, list.len())).collect();
    let mut step: HashMap<usize, usize> = HashMap::new();
    let mut ready: VecDeque<usize> = group.iter().copied().filter(|k| waits[k] == 0).collect();
    while step.len() < group.len() {
        // Only circles are left: the table most others refer to goes first.
        let k = ready.pop_front().unwrap_or_else(|| {
            group
                .iter()
                .copied()
                .filter(|k| !step.contains_key(k))
                .min_by_key(|k| (waits[k], std::cmp::Reverse(children[k].len()), *k))
                .expect("a table is left")
        });
        if step.contains_key(&k) {
            continue;
        }
        let own = parents[&k]
            .iter()
            .filter_map(|p| step.get(p))
            .max()
            .map_or(0, |last| last + 1);
        step.insert(k, own);
        for child in &children[&k] {
            let left = waits.get_mut(child).expect("in the group");
            *left = left.saturating_sub(1);
            if *left == 0 && !step.contains_key(child) {
                ready.push_back(*child);
            }
        }
    }
    // A table that refers to none stands right before the first that needs
    // it, so the lines are short.
    for &k in group {
        if parents[&k].is_empty() {
            if let Some(first) = children[&k].iter().map(|c| step[c]).min() {
                step.insert(k, first.saturating_sub(1));
            }
        }
    }
    step
}

/// Lays out related tables in columns from the left; returns their size.
fn layout_group(
    boxes: &[Size],
    links: &[(usize, usize)],
    neighbours: &[Vec<usize>],
    group: &[usize],
    points: &mut [Point],
) -> Size {
    let step = steps(links, group);
    let last = step.values().copied().max().unwrap_or(0);
    let mut columns: Vec<Vec<usize>> = vec![Vec::new(); last + 1];
    for &k in group {
        columns[step[&k]].push(k);
    }
    columns.retain(|column| !column.is_empty());

    // Each table moves to the middle of those it has a line to.
    let mut place: HashMap<usize, f64> = HashMap::new();
    let number = |column: &[usize], place: &mut HashMap<usize, f64>| {
        for (i, &k) in column.iter().enumerate() {
            place.insert(k, (i as f64 + 0.5) / column.len() as f64);
        }
    };
    for column in &columns {
        number(column, &mut place);
    }
    for sweep in 0..SWEEPS {
        let count = columns.len();
        for i in 0..count {
            let i = if sweep % 2 == 0 { i } else { count - 1 - i };
            let middle = |k: &usize| {
                let sum: f64 = neighbours[*k].iter().map(|other| place[other]).sum();
                sum / neighbours[*k].len() as f64
            };
            let mut sorted: Vec<(f64, usize)> =
                columns[i].iter().map(|k| (middle(k), *k)).collect();
            sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
            columns[i] = sorted.into_iter().map(|(_, k)| k).collect();
            number(&columns[i], &mut place);
        }
    }

    // A long column is split, so the whole does not get too high.
    let area: f64 = group
        .iter()
        .map(|&k| (boxes[k].width + COLUMN_GAP) * (boxes[k].height + ROW_GAP))
        .sum();
    let limit = group
        .iter()
        .map(|&k| boxes[k].height)
        .fold((area / ASPECT).sqrt() * 1.15, f64::max);
    let mut split: Vec<Vec<usize>> = Vec::new();
    for column in columns {
        let height: f64 = column.iter().map(|&k| boxes[k].height + ROW_GAP).sum();
        let share = height / (height / (limit + ROW_GAP)).ceil();
        let mut filled = f64::INFINITY;
        for k in column {
            let own = boxes[k].height + ROW_GAP;
            if filled + own / 2.0 > share {
                split.push(Vec::new());
                filled = 0.0;
            }
            filled += own;
            split.last_mut().expect("just pushed").push(k);
        }
    }

    let mut x = 0.0;
    for column in &split {
        let height: f64 = column.iter().map(|&k| boxes[k].height + ROW_GAP).sum();
        let width = column.iter().map(|&k| boxes[k].width).fold(0.0, f64::max);
        let mut y = -height / 2.0;
        for &k in column {
            points[k] = Point { x, y };
            y += boxes[k].height + ROW_GAP;
        }
        x += width + COLUMN_GAP;
    }
    // Tables go to the height of their neighbours as far as there is room.
    for sweep in 0..SWEEPS {
        let count = split.len();
        for i in 0..count {
            let column = &split[if sweep % 2 == 0 { i } else { count - 1 - i }];
            let wished: Vec<f64> = column
                .iter()
                .map(|&k| {
                    let sum: f64 = neighbours[k]
                        .iter()
                        .map(|&other| points[other].y + boxes[other].height / 2.0)
                        .sum();
                    sum / neighbours[k].len() as f64 - boxes[k].height / 2.0
                })
                .collect();
            let mut free = f64::NEG_INFINITY;
            let mut late = 0.0;
            for (&k, &wish) in column.iter().zip(&wished) {
                points[k].y = wish.max(free);
                free = points[k].y + boxes[k].height + ROW_GAP;
                late += points[k].y - wish;
            }
            for &k in column {
                points[k].y -= late / column.len() as f64;
            }
        }
    }

    let top = group
        .iter()
        .map(|&k| points[k].y)
        .fold(f64::INFINITY, f64::min);
    let mut size = Size {
        width: 0.0,
        height: 0.0,
    };
    for &k in group {
        points[k].y -= top;
        size.width = size.width.max(points[k].x + boxes[k].width);
        size.height = size.height.max(points[k].y + boxes[k].height);
    }
    size
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(primary: bool, columns: &[&str]) -> IndexInfo {
        IndexInfo {
            name: "i".into(),
            primary,
            unique: true,
            method: String::new(),
            columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        }
    }

    fn key(database: &str, columns: &[&str], table: &str, referenced: &[&str]) -> ForeignKeyInfo {
        ForeignKeyInfo {
            name: format!("fk_{table}"),
            columns: columns.iter().map(|c| (*c).to_owned()).collect(),
            referenced_database: database.into(),
            referenced_table: table.into(),
            referenced_columns: referenced.iter().map(|c| (*c).to_owned()).collect(),
            on_update: "RESTRICT".into(),
            on_delete: "CASCADE".into(),
        }
    }

    fn parts(
        columns: &[(&str, bool)],
        unique: Vec<IndexInfo>,
        keys: Vec<ForeignKeyInfo>,
    ) -> TableParts {
        TableParts {
            columns: columns
                .iter()
                .map(|(name, nullable)| ((*name).to_owned(), "int".to_owned(), *nullable))
                .collect(),
            unique,
            keys,
        }
    }

    #[test]
    fn keys_know_how_many_rows_they_join() {
        let diagram = Diagram::new(
            "shop",
            BTreeMap::from([
                (
                    "Users".to_owned(),
                    parts(&[("Id", false)], vec![index(true, &["Id"])], vec![]),
                ),
                (
                    "profiles".to_owned(),
                    parts(
                        &[("user_id", false)],
                        vec![index(true, &["user_id"])],
                        vec![key("shop", &["user_id"], "users", &["id"])],
                    ),
                ),
                (
                    "orders".to_owned(),
                    parts(
                        &[("id", false), ("user_id", true), ("no", false)],
                        vec![index(true, &["id"]), index(false, &["user_id", "no"])],
                        vec![
                            key("shop", &["user_id"], "Users", &["Id"]),
                            key("other", &["no"], "users", &["id"]),
                        ],
                    ),
                ),
            ]),
        );
        let names: Vec<_> = diagram.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Users", "orders", "profiles"]);
        let (orders, profiles) = (&diagram.tables[1], &diagram.tables[2]);
        assert!(orders.columns[0].primary && !orders.columns[1].primary);
        assert!(!orders.keys[0].unique && orders.keys[0].optional);
        assert!(!orders.keys[1].optional);
        // Another database keeps its names as they are.
        assert_eq!(orders.keys[1].key.referenced_table, "users");
        assert!(profiles.keys[0].unique && !profiles.keys[0].optional);
        // The case of the table and its column, not that of the key.
        assert_eq!(profiles.keys[0].key.referenced_table, "Users");
        assert_eq!(profiles.keys[0].key.referenced_columns, ["Id"]);
    }

    #[test]
    fn diagrams_as_json() {
        let diagram = Diagram::new(
            "db",
            BTreeMap::from([(
                "a".to_owned(),
                parts(
                    &[("b", false)],
                    vec![],
                    vec![key("db", &["b"], "c", &["d"])],
                ),
            )]),
        );
        let json = serde_json::to_value(&diagram).unwrap();
        let key = &json["tables"][0]["keys"][0];
        assert_eq!(key["referencedTable"], "c");
        assert_eq!(key["unique"], false);
        assert_eq!(json["tables"][0]["columns"][0]["dataType"], "int");
    }

    fn sizes(count: usize) -> Vec<Size> {
        (0..count)
            .map(|k| Size {
                width: 140.0 + (k * 37 % 90) as f64,
                height: 40.0 + (k * 53 % 260) as f64,
            })
            .collect()
    }

    fn assert_apart(boxes: &[Size], points: &[Point]) {
        assert_eq!(boxes.len(), points.len());
        for a in 0..boxes.len() {
            assert!(points[a].x >= 0.0 && points[a].y >= 0.0, "{:?}", points[a]);
            for b in a + 1..boxes.len() {
                let apart = points[a].x + boxes[a].width < points[b].x
                    || points[b].x + boxes[b].width < points[a].x
                    || points[a].y + boxes[a].height < points[b].y
                    || points[b].y + boxes[b].height < points[a].y;
                assert!(apart, "{a} {:?} and {b} {:?}", points[a], points[b]);
            }
        }
    }

    #[test]
    fn referenced_tables_stand_left() {
        let boxes = sizes(5);
        // 1 → 0, 2 → 1, 3 → 1 and 3 → 0; 4 is alone.
        let points = layout(&boxes, &[(1, 0), (2, 1), (3, 1), (3, 0), (3, 0)]);
        assert_apart(&boxes, &points);
        assert!(points[0].x < points[1].x);
        assert!(points[1].x < points[2].x && points[1].x < points[3].x);
        let bottom = (0..4)
            .map(|k| points[k].y + boxes[k].height)
            .fold(0.0, f64::max);
        assert!(points[4].y > bottom);
    }

    #[test]
    fn circles_and_unknown_tables() {
        let boxes = sizes(4);
        let points = layout(&boxes, &[(0, 1), (1, 2), (2, 0), (3, 3), (3, 9)]);
        assert_apart(&boxes, &points);
        assert!(layout(&[], &[]).is_empty());
        assert_eq!(layout(&sizes(1), &[]), [Point::default()]);
    }

    #[test]
    fn many_tables_stay_apart_and_in_shape() {
        let count = 400;
        let boxes = sizes(count);
        // Most refer to a few tables, as `users` in a real database.
        let links: Vec<_> = (0..count)
            .filter(|k| k % 7 != 0)
            .flat_map(|k| [(k, k % 5), (k, k * 31 % count)])
            .collect();
        let points = layout(&boxes, &links);
        assert_apart(&boxes, &points);
        let width = (0..count)
            .map(|k| points[k].x + boxes[k].width)
            .fold(0.0, f64::max);
        let height = (0..count)
            .map(|k| points[k].y + boxes[k].height)
            .fold(0.0, f64::max);
        assert!((0.4..6.0).contains(&(width / height)), "{width} x {height}");
        assert_eq!(points, layout(&boxes, &links));
    }
}
