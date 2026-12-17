//! The numbers of selected cells: how many, their sum, average, smallest
//! and largest, as spreadsheets show them under a selection.

use serde::Serialize;

use crate::Value;

/// What the selected cells hold. Sums and averages are text, so whole
/// numbers stay exact.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// Selected cells.
    pub cells: usize,
    /// Cells that are not NULL.
    pub values: usize,
    /// Cells that hold a number.
    pub numbers: usize,
    pub sum: Option<String>,
    pub average: Option<String>,
    pub min: Option<String>,
    pub max: Option<String>,
}

/// The number a cell holds: numbers, and typed text that reads as one
/// (`numeric` columns only).
fn number_of(value: &Value, numeric: bool) -> Option<(f64, Option<i128>)> {
    match value {
        Value::Int(v) => Some((*v as f64, Some(i128::from(*v)))),
        Value::UInt(v) => Some((*v as f64, Some(i128::from(*v)))),
        Value::Float(v) if v.is_finite() => Some((*v, None)),
        Value::Decimal(text) => decimal(text),
        Value::Text(text) if numeric => decimal(text.trim()),
        _ => None,
    }
}

fn decimal(text: &str) -> Option<(f64, Option<i128>)> {
    let value: f64 = text.parse().ok().filter(|v: &f64| v.is_finite())?;
    let whole = text.parse::<i128>().ok();
    Some((value, whole))
}

/// A number without the noise of binary fractions: up to 10 decimals.
pub fn number_text(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        return format!("{value:.0}");
    }
    let text = format!("{value:.10}");
    let text = text.trim_end_matches('0');
    text.trim_end_matches('.').to_owned()
}

/// The summary of `values`; `numeric` tells for each value whether its
/// column holds numbers, so typed text there counts as a number.
pub fn summary<'a>(values: impl IntoIterator<Item = (&'a Value, bool)>) -> Summary {
    let mut cells = 0;
    let mut non_null = 0;
    let mut numbers = 0;
    let mut sum = 0.0_f64;
    let mut exact: Option<i128> = Some(0);
    let mut min: Option<(f64, String)> = None;
    let mut max: Option<(f64, String)> = None;
    for (value, numeric) in values {
        cells += 1;
        if value.is_null() {
            continue;
        }
        non_null += 1;
        let Some((number, whole)) = number_of(value, numeric) else {
            continue;
        };
        numbers += 1;
        sum += number;
        exact = match (exact, whole) {
            (Some(total), Some(whole)) => total.checked_add(whole),
            _ => None,
        };
        let text = || match value {
            Value::Text(text) => text.trim().to_owned(),
            other => other.to_text(),
        };
        if min.as_ref().is_none_or(|(m, _)| number < *m) {
            min = Some((number, text()));
        }
        if max.as_ref().is_none_or(|(m, _)| number > *m) {
            max = Some((number, text()));
        }
    }
    let has = numbers > 0;
    Summary {
        cells,
        values: non_null,
        numbers,
        sum: has.then(|| exact.map_or_else(|| number_text(sum), |total| total.to_string())),
        average: has.then(|| number_text(sum / numbers as f64)),
        min: min.map(|(_, text)| text),
        max: max.map(|(_, text)| text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_cells() {
        let values = [
            Value::Int(3),
            Value::Null,
            Value::Decimal("2.50".into()),
            Value::Text("x".into()),
            Value::UInt(10),
        ];
        let s = summary(values.iter().map(|v| (v, false)));
        assert_eq!(s.cells, 5);
        assert_eq!(s.values, 4);
        assert_eq!(s.numbers, 3);
        assert_eq!(s.sum.as_deref(), Some("15.5"));
        assert_eq!(s.average.as_deref(), Some("5.1666666667"));
        assert_eq!(s.min.as_deref(), Some("2.50"));
        assert_eq!(s.max.as_deref(), Some("10"));
    }

    #[test]
    fn whole_sums_stay_exact() {
        let values = [Value::Int(9_007_199_254_740_993), Value::Int(1)];
        let s = summary(values.iter().map(|v| (v, true)));
        assert_eq!(s.sum.as_deref(), Some("9007199254740994"));
        let floats = [Value::Float(0.1), Value::Float(0.2)];
        assert_eq!(
            summary(floats.iter().map(|v| (v, true))).sum.as_deref(),
            Some("0.3")
        );
    }

    #[test]
    fn typed_text_counts_in_numeric_columns() {
        let typed = Value::Text(" 42 ".into());
        assert_eq!(summary([(&typed, true)]).numbers, 1);
        assert_eq!(summary([(&typed, false)]).numbers, 0);
        let none = summary([(&Value::Null, true)]);
        assert_eq!((none.cells, none.values, none.sum), (1, 0, None));
    }
}
