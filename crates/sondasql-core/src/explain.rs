//! Query plans as a tree: the JSON plans of MariaDB, MySQL and PostgreSQL
//! and the rows of `EXPLAIN QUERY PLAN` of SQLite and of `SHOWPLAN_ALL` of
//! SQL Server become the same nodes,
//! with their cost, their rows and a mark on full table scans.

use serde::Serialize;
use serde_json::Value as Json;

use crate::{ResultSet, Value};

/// One step of a plan.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanNode {
    /// What the step does, such as `Seq Scan on orders` or `table orders`.
    pub label: String,
    /// Other facts, such as `key: PRIMARY` or `filter: (total > 10)`.
    pub details: Vec<String>,
    pub cost: Option<String>,
    /// Rows the server expects (or counted, with `ANALYZE`).
    pub rows: Option<String>,
    /// Every row of a table is read.
    pub full_scan: bool,
    pub children: Vec<PlanNode>,
}

impl PlanNode {
    fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            details: Vec::new(),
            cost: None,
            rows: None,
            full_scan: false,
            children: Vec::new(),
        }
    }
}

/// The plan in a result of `EXPLAIN`, if it holds one this module reads.
pub fn plan_of(result: &ResultSet) -> Option<PlanNode> {
    // SQLite: id, parent, notused, detail.
    let names: Vec<String> = result
        .columns
        .iter()
        .map(|c| c.name.to_ascii_lowercase())
        .collect();
    if names.iter().any(|n| n == "parent") && names.iter().any(|n| n == "detail") {
        return sqlite_plan(result, &names);
    }
    if names.iter().any(|n| n == "physicalop") && names.iter().any(|n| n == "nodeid") {
        return sql_server_plan(result, &names);
    }
    let text = match result.rows.first()?.first()? {
        Value::Text(text) => text.clone(),
        Value::Bytes(bytes) => String::from_utf8(bytes.clone()).ok()?,
        _ => return None,
    };
    let json: Json = serde_json::from_str(text.trim()).ok()?;
    match &json {
        Json::Array(items) => postgres_plan(items),
        Json::Object(object) if object.contains_key("query_block") => {
            Some(mysql_node("query_block", object.get("query_block")?))
        }
        // Version 2 of the format, the default since MySQL 9.
        Json::Object(object) => {
            let plan = object.get("query_plan").unwrap_or(&json);
            plan.get("operation")?;
            Some(mysql_operation(plan))
        }
        _ => None,
    }
}

fn text_of(value: &Json) -> Option<String> {
    match value {
        Json::String(text) => Some(text.clone()),
        Json::Number(number) => Some(number.to_string()),
        Json::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

// ---- PostgreSQL ----

fn postgres_plan(items: &[Json]) -> Option<PlanNode> {
    let first = items.first()?;
    let plan = first.get("Plan")?;
    let mut root = postgres_node(plan);
    for (key, label) in [
        ("Planning Time", "planning"),
        ("Execution Time", "execution"),
    ] {
        if let Some(ms) = first.get(key).and_then(text_of) {
            root.details.push(format!("{label}: {ms} ms"));
        }
    }
    Some(root)
}

fn postgres_node(plan: &Json) -> PlanNode {
    let get = |key: &str| plan.get(key).and_then(text_of);
    let kind = get("Node Type").unwrap_or_else(|| "?".into());
    let mut label = kind.clone();
    if let Some(join) = get("Join Type") {
        label = format!("{join} {label}");
    }
    if let Some(relation) = get("Relation Name") {
        label.push_str(" on ");
        label.push_str(&relation);
        if let Some(alias) = get("Alias").filter(|a| *a != relation) {
            label.push(' ');
            label.push_str(&alias);
        }
    }
    let mut node = PlanNode::new(label);
    node.full_scan = kind == "Seq Scan";
    node.cost = match (get("Startup Cost"), get("Total Cost")) {
        (Some(start), Some(total)) => Some(format!("{start}..{total}")),
        (None, total) => total,
        (start, None) => start,
    };
    node.rows = get("Actual Rows").or_else(|| get("Plan Rows"));
    for (key, name) in [
        ("Index Name", "index"),
        ("Index Cond", "index cond"),
        ("Hash Cond", "hash cond"),
        ("Merge Cond", "merge cond"),
        ("Join Filter", "join filter"),
        ("Filter", "filter"),
        ("Sort Key", "sort key"),
        ("Group Key", "group key"),
        ("Strategy", "strategy"),
        ("Rows Removed by Filter", "removed by filter"),
        ("Actual Total Time", "time ms"),
        ("Actual Loops", "loops"),
    ] {
        if let Some(value) = plan.get(key) {
            let text = match value {
                Json::Array(items) => items
                    .iter()
                    .filter_map(text_of)
                    .collect::<Vec<_>>()
                    .join(", "),
                other => text_of(other).unwrap_or_default(),
            };
            if !text.is_empty() {
                node.details.push(format!("{name}: {text}"));
            }
        }
    }
    if let Some(Json::Array(children)) = plan.get("Plans") {
        node.children = children.iter().map(postgres_node).collect();
    }
    node
}

// ---- MariaDB and MySQL ----

/// The keys whose value holds steps below a step.
const MYSQL_NESTED: &[&str] = &[
    "nested_loop",
    "table",
    "ordering_operation",
    "grouping_operation",
    "duplicates_removal",
    "filesort",
    "temporary_table",
    "union_result",
    "query_specifications",
    "materialized_from_subquery",
    "attached_subqueries",
    "subqueries",
    "query_block",
    "read_sorted_file",
    "buffer_result",
    "windowing",
];

fn mysql_node(kind: &str, value: &Json) -> PlanNode {
    let get = |key: &str| value.get(key).and_then(text_of);
    let label = match kind {
        "table" => format!("table {}", get("table_name").unwrap_or_default()),
        "query_block" => match get("select_id") {
            Some(id) => format!("query block #{id}"),
            None => "query block".into(),
        },
        other => other.replace('_', " "),
    };
    let mut node = PlanNode::new(label);
    if let Some(access) = get("access_type") {
        node.full_scan = access == "ALL";
        node.details.push(format!("access: {access}"));
    }
    for (key, name) in [
        ("key", "key"),
        ("used_key_parts", "key parts"),
        ("ref", "ref"),
        ("filtered", "filtered %"),
        ("attached_condition", "condition"),
        ("using_index", "covering index"),
        ("using_filesort", "filesort"),
        ("using_temporary_table", "temporary table"),
        ("message", "note"),
    ] {
        if let Some(entry) = value.get(key) {
            let text = match entry {
                Json::Array(items) => items
                    .iter()
                    .filter_map(text_of)
                    .collect::<Vec<_>>()
                    .join(", "),
                other => text_of(other).unwrap_or_default(),
            };
            if !text.is_empty() {
                node.details.push(format!("{name}: {text}"));
            }
        }
    }
    node.rows = get("rows_examined_per_scan")
        .or_else(|| get("rows"))
        .or_else(|| get("r_rows"));
    node.cost = value
        .get("cost_info")
        .and_then(|cost| {
            cost.get("query_cost")
                .or_else(|| cost.get("prefix_cost"))
                .or_else(|| cost.get("read_cost"))
        })
        .and_then(text_of)
        .or_else(|| get("cost"));
    for key in MYSQL_NESTED {
        let Some(nested) = value.get(*key) else {
            continue;
        };
        match nested {
            Json::Array(items) => {
                for item in items {
                    node.children.extend(mysql_steps(item));
                }
            }
            Json::Object(_) => node.children.push(mysql_node(key, nested)),
            _ => {}
        }
    }
    node
}

/// The steps an item of a list stands for: `{"table": …}` is the table,
/// `{"query_block": …}` a block; anything else is a step of its own.
fn mysql_steps(item: &Json) -> Vec<PlanNode> {
    let Json::Object(object) = item else {
        return Vec::new();
    };
    if object.len() == 1 {
        if let Some((key, value)) = object.iter().next() {
            if value.is_object() {
                return vec![mysql_node(key, value)];
            }
        }
    }
    vec![mysql_node("step", item)]
}

/// A step of version 2 of MySQL's JSON format: `operation` says what it
/// does, `inputs` are the steps it reads from.
fn mysql_operation(plan: &Json) -> PlanNode {
    let get = |key: &str| plan.get(key).and_then(text_of);
    let mut node = PlanNode::new(get("operation").unwrap_or_default());
    // A scan of a temporary table is a part of sorting or grouping.
    node.full_scan =
        get("access_type").as_deref() == Some("table") && plan.get("schema_name").is_some();
    if let Some(index) = get("index_name") {
        node.details.push(format!("key: {index}"));
    }
    node.rows = get("actual_rows").or_else(|| get("estimated_rows"));
    node.cost = get("estimated_total_cost");
    for key in ["inputs", "inputs_from_select_list", "inputs_from_condition"] {
        if let Some(Json::Array(inputs)) = plan.get(key) {
            node.children.extend(inputs.iter().map(mysql_operation));
        }
    }
    node
}

// ---- SQLite ----

fn sqlite_plan(result: &ResultSet, names: &[String]) -> Option<PlanNode> {
    let at = |name: &str| names.iter().position(|n| n == name);
    let (id, parent, detail) = (at("id")?, at("parent")?, at("detail")?);
    let number = |value: &Value| value.to_text().parse::<i64>().ok();
    let rows: Vec<(i64, i64, String)> = result
        .rows
        .iter()
        .filter_map(|row| {
            Some((
                number(row.get(id)?)?,
                number(row.get(parent)?)?,
                row.get(detail)?.to_text(),
            ))
        })
        .collect();
    fn children(rows: &[(i64, i64, String)], parent: i64) -> Vec<PlanNode> {
        rows.iter()
            .filter(|(_, p, _)| *p == parent)
            .map(|(id, _, detail)| {
                let mut node = PlanNode::new(detail.clone());
                // `SCAN t` reads every row; `SCAN t USING INDEX` does not.
                node.full_scan = detail.starts_with("SCAN ") && !detail.contains(" USING ");
                node.children = children(rows, *id);
                node
            })
            .collect()
    }
    let mut root = PlanNode::new("QUERY PLAN");
    root.children = children(&rows, 0);
    Some(root)
}

// ---- SQL Server ----

/// Each row is a step, or the text of a statement with the steps below it.
fn sql_server_plan(result: &ResultSet, names: &[String]) -> Option<PlanNode> {
    let at = |name: &str| names.iter().position(|n| n == name);
    let (text, statement, id, parent) =
        (at("stmttext")?, at("stmtid")?, at("nodeid")?, at("parent")?);
    let columns = [
        at("physicalop")?,
        at("logicalop")?,
        at("argument")?,
        at("estimaterows")?,
        at("totalsubtreecost")?,
    ];
    let cell = |row: &[Value], k: usize| -> Option<String> {
        row.get(k).filter(|v| !v.is_null()).map(Value::to_text)
    };
    let number = |row: &[Value], k: usize| cell(row, k)?.parse::<i64>().ok();
    let short = |number: String| match number.parse::<f64>() {
        Ok(n) if n >= 100.0 => format!("{n:.0}"),
        Ok(n) => format!("{n:.4}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned(),
        Err(_) => number,
    };
    let mut steps: Vec<((i64, i64), i64, PlanNode)> = Vec::new();
    for row in &result.rows {
        let (Some(of), Some(id), Some(parent)) =
            (number(row, statement), number(row, id), number(row, parent))
        else {
            continue;
        };
        let [physical, logical, argument, rows, cost] = columns.map(|k| cell(row, k));
        let mut node = match &physical {
            None => PlanNode::new(super::import::preview(
                cell(row, text).unwrap_or_default().trim(),
            )),
            Some(physical) => PlanNode::new(physical.clone()),
        };
        if let Some(physical) = physical {
            node.full_scan = matches!(
                physical.as_str(),
                "Table Scan" | "Clustered Index Scan" | "Columnstore Index Scan"
            );
            if let Some(logical) = logical.filter(|l| *l != physical) {
                node.details.push(logical);
            }
            node.details.extend(argument);
        }
        node.rows = rows.map(short);
        node.cost = cost.map(short);
        steps.push(((of, id), parent, node));
    }
    // Steps come after the one they belong to.
    let mut root = PlanNode::new("SHOWPLAN");
    while let Some(((of, _), parent, node)) = steps.pop() {
        let above = steps
            .iter_mut()
            .rev()
            .find(|(key, _, _)| parent != 0 && *key == (of, parent));
        match above {
            Some((_, _, above)) => above.children.insert(0, node),
            None => root.children.insert(0, node),
        }
    }
    match root.children.len() {
        0 => None,
        1 => root.children.pop(),
        _ => Some(root),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Column;

    fn one_cell(text: &str) -> ResultSet {
        ResultSet {
            columns: vec![Column {
                name: "EXPLAIN".into(),
                type_name: "TEXT".into(),
                source: None,
                read_only: false,
            }],
            rows: vec![vec![Value::Text(text.into())]],
        }
    }

    #[test]
    fn plans_of_mysql() {
        let json = r#"{
          "query_block": {
            "select_id": 1,
            "cost_info": {"query_cost": "2.65"},
            "nested_loop": [
              {"table": {"table_name": "c", "access_type": "ALL", "rows_examined_per_scan": 5,
                         "filtered": "100.00", "attached_condition": "(c.amount > 6)"}},
              {"table": {"table_name": "p", "access_type": "eq_ref", "key": "PRIMARY",
                         "rows_examined_per_scan": 1, "ref": ["testdb.c.parent_id"]}}
            ]
          }
        }"#;
        let plan = plan_of(&one_cell(json)).unwrap();
        assert_eq!(plan.label, "query block #1");
        assert_eq!(plan.cost.as_deref(), Some("2.65"));
        assert_eq!(plan.children.len(), 2);
        let scan = &plan.children[0];
        assert_eq!(scan.label, "table c");
        assert!(scan.full_scan);
        assert_eq!(scan.rows.as_deref(), Some("5"));
        assert!(scan
            .details
            .contains(&"condition: (c.amount > 6)".to_string()));
        let lookup = &plan.children[1];
        assert!(!lookup.full_scan);
        assert!(lookup.details.contains(&"key: PRIMARY".to_string()));
        assert!(lookup
            .details
            .contains(&"ref: testdb.c.parent_id".to_string()));
    }

    #[test]
    fn plans_of_mysql_9() {
        let json = r#"{"query": "/* select#1 */ select 1", "query_plan": {
            "operation": "Nested loop inner join", "access_type": "join",
            "estimated_rows": 4.5, "estimated_total_cost": 2.25, "inputs": [
              {"operation": "Table scan on p", "access_type": "table", "table_name": "people",
               "schema_name": "db", "estimated_rows": 3.0},
              {"operation": "Sort: n", "access_type": "sort", "inputs": [
                {"operation": "Table scan on <temporary>", "access_type": "table",
                 "table_name": "<temporary>"}]},
              {"operation": "Single-row index lookup on q using PRIMARY (id = p.boss)",
               "access_type": "index", "index_name": "PRIMARY"}
            ]}, "query_type": "select", "json_schema_version": "2.0"}"#;
        let plan = plan_of(&one_cell(json)).unwrap();
        assert_eq!(plan.label, "Nested loop inner join");
        assert_eq!(plan.cost.as_deref(), Some("2.25"));
        assert_eq!(plan.rows.as_deref(), Some("4.5"));
        assert!(plan.children[0].full_scan);
        assert!(!plan.children[1].children[0].full_scan);
        assert_eq!(plan.children[2].details, ["key: PRIMARY"]);
        assert!(!plan.children[2].full_scan);
    }

    #[test]
    fn plans_of_mariadb_with_ordering() {
        let json = r#"{"query_block": {"select_id": 1, "filesort": {"sort_key": "t.a",
            "temporary_table": {"table": {"table_name": "t", "access_type": "ALL", "rows": 10}}}}}"#;
        let plan = plan_of(&one_cell(json)).unwrap();
        let sort = &plan.children[0];
        assert_eq!(sort.label, "filesort");
        let table = &sort.children[0].children[0];
        assert_eq!((table.label.as_str(), table.full_scan), ("table t", true));
        assert_eq!(table.rows.as_deref(), Some("10"));
    }

    #[test]
    fn plans_of_postgres() {
        let json = r#"[{"Plan": {"Node Type": "Hash Join", "Join Type": "Inner", "Startup Cost": 1.1,
            "Total Cost": 30.5, "Plan Rows": 12, "Hash Cond": "(o.customer = c.id)",
            "Plans": [
              {"Node Type": "Seq Scan", "Relation Name": "orders", "Alias": "o", "Total Cost": 20, "Plan Rows": 100,
               "Filter": "(total > 10)"},
              {"Node Type": "Index Scan", "Relation Name": "customers", "Alias": "customers", "Index Name": "customers_pkey"}
            ]}, "Planning Time": 0.2}]"#;
        let plan = plan_of(&one_cell(json)).unwrap();
        assert_eq!(plan.label, "Inner Hash Join");
        assert_eq!(plan.cost.as_deref(), Some("1.1..30.5"));
        assert!(plan.details.contains(&"planning: 0.2 ms".to_string()));
        assert_eq!(plan.children[0].label, "Seq Scan on orders o");
        assert!(plan.children[0].full_scan);
        assert_eq!(plan.children[1].label, "Index Scan on customers");
        assert!(!plan.children[1].full_scan);
    }

    #[test]
    fn plans_of_sqlite() {
        let column = |name: &str| Column {
            name: name.into(),
            type_name: String::new(),
            source: None,
            read_only: false,
        };
        let result = ResultSet {
            columns: vec![
                column("id"),
                column("parent"),
                column("notused"),
                column("detail"),
            ],
            rows: vec![
                vec![
                    Value::Int(2),
                    Value::Int(0),
                    Value::Int(0),
                    Value::Text("SCAN orders".into()),
                ],
                vec![
                    Value::Int(5),
                    Value::Int(0),
                    Value::Int(0),
                    Value::Text("SEARCH customers USING INTEGER PRIMARY KEY (rowid=?)".into()),
                ],
                vec![
                    Value::Int(7),
                    Value::Int(5),
                    Value::Int(0),
                    Value::Text("SCAN t USING INDEX i".into()),
                ],
            ],
        };
        let plan = plan_of(&result).unwrap();
        assert_eq!(plan.children.len(), 2);
        assert!(plan.children[0].full_scan);
        assert!(!plan.children[1].full_scan);
        assert!(!plan.children[1].children[0].full_scan);
    }

    #[test]
    fn other_results_have_no_plan() {
        assert!(plan_of(&one_cell("hello")).is_none());
        assert!(plan_of(&ResultSet::default()).is_none());
    }
}
