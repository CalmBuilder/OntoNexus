//! Preview/validator: parse each resource, enforce table/schema/types/transforms,
//! build canonical records and basic cross-resource constraints/hashes.

#![expect(
    clippy::result_large_err,
    reason = "Structured imports expose Issue with row, column and raw value in the public API"
)]

use super::canonical::*;
use super::limits::*;
use super::model::*;
use super::parser::*;
use super::schema::*;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

fn num_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if f.fract() == 0.0 && f.abs() < 1e15 {
                    format!("{}", f as i64)
                } else {
                    n.to_string()
                }
            } else {
                n.to_string()
            }
        }
        Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    }
}

fn scalar_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(num_text(&Value::Number(n.clone()))),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn value_to_scalar_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
        Value::Number(_) | Value::Bool(_) => Some(num_text(v)),
        _ => None,
    }
}

fn is_missing(raw: Option<&Value>, missing: &[String]) -> bool {
    match raw {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            missing.iter().any(|m| m.trim() == trimmed)
        }
        _ => false,
    }
}

fn validate_transform_shape(t: &Transform) -> Result<(), Issue> {
    match t {
        Transform::Trim | Transform::JsonParse | Transform::Constant { .. } => Ok(()),
        Transform::Split { delimiter, .. } => {
            if delimiter.is_empty() {
                Err(Issue::error(
                    "invalid_transform",
                    "split delimiter is empty",
                ))
            } else {
                Ok(())
            }
        }
        Transform::ValueMap { on_unmapped, .. } => {
            if matches!(on_unmapped.as_str(), "keep" | "error" | "null") {
                Ok(())
            } else {
                Err(Issue::error(
                    "invalid_transform",
                    "value_map.on_unmapped must be keep, error or null",
                ))
            }
        }
        Transform::FillMerged { direction } => {
            if matches!(direction.as_str(), "down" | "right" | "down_then_right") {
                Ok(())
            } else {
                Err(Issue::error(
                    "invalid_transform",
                    "fill_merged.direction must be down, right or down_then_right",
                ))
            }
        }
    }
}

fn split_text(
    input: &str,
    delimiter: &str,
    escape: Option<&str>,
    trim: bool,
    drop: bool,
) -> Vec<String> {
    let delim = delimiter.chars().next().unwrap_or(',');
    let esc = escape.and_then(|s| s.chars().next());
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut escaped = false;
    for c in input.chars() {
        if escaped {
            cur.push(c);
            escaped = false;
        } else if Some(c) == esc {
            escaped = true;
        } else if c == delim {
            let s = if trim {
                cur.trim().to_string()
            } else {
                std::mem::take(&mut cur)
            };
            if !(drop && s.is_empty()) {
                out.push(s);
            }
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    if escaped {
        cur.push(esc.unwrap_or('\\'));
    }
    let s = if trim { cur.trim().to_string() } else { cur };
    if !(drop && s.is_empty()) {
        out.push(s);
    }
    out
}

fn apply_transforms(
    raw: Option<&Value>,
    field: &Field,
    filename: &str,
    file_position: i32,
    resource_key: &str,
    row_number: i64,
) -> Result<Option<Value>, Issue> {
    let mut value = raw.cloned();
    for t in field.transform.list() {
        match t {
            Transform::FillMerged { .. } => {}
            Transform::Trim => {
                if let Some(Value::String(s)) = value.as_ref() {
                    value = Some(Value::String(s.trim().to_string()));
                }
            }
            Transform::Constant { value: c } => value = Some(c.clone()),
            Transform::JsonParse => {
                if let Some(Value::String(s)) = value.as_ref() {
                    let parsed: Value = serde_json::from_str(s.trim()).map_err(|e| {
                        Issue::error("type_coercion_failed", format!("invalid JSON cell: {e}"))
                            .at(filename, Some(file_position), Some(resource_key))
                            .row(
                                row_number,
                                Some(&field.source_name),
                                Some(Value::String(s.clone())),
                            )
                    })?;
                    value = Some(parsed);
                }
            }
            Transform::Split {
                delimiter,
                escape,
                trim_items,
                drop_empty,
            } => {
                let Some(v) = value.as_ref() else {
                    continue;
                };
                let Some(s) = v.as_str() else {
                    return Err(Issue::error(
                        "type_coercion_failed",
                        "split expects a string cell",
                    )
                    .at(filename, Some(file_position), Some(resource_key))
                    .row(row_number, Some(&field.source_name), Some(v.clone())));
                };
                let items = split_text(
                    s,
                    delimiter.as_str(),
                    escape.as_deref(),
                    trim_items,
                    drop_empty,
                );
                value = Some(Value::Array(items.into_iter().map(Value::String).collect()));
            }
            Transform::ValueMap {
                map,
                on_unmapped,
                default,
            } => {
                if let Some(v) = value.as_ref() {
                    let key = scalar_text(v).unwrap_or_default();
                    if let Some(hit) = map.get(&key) {
                        value = Some(hit.clone());
                    } else if let Some(d) = default {
                        value = Some(d.clone());
                    } else {
                        match on_unmapped.as_str() {
                            "error" => {
                                return Err(Issue::error(
                                    "type_coercion_failed",
                                    format!("value_map has no mapping for {key:?}"),
                                )
                                .at(filename, Some(file_position), Some(resource_key))
                                .row(
                                    row_number,
                                    Some(&field.source_name),
                                    Some(v.clone()),
                                ))
                            }
                            "null" => value = None,
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    Ok(value)
}

fn ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn valid_date(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    let (y, m, d) = match parts.as_slice() {
        [y, m] if y.len() == 4 && m.len() == 2 && ascii_digits(y) && ascii_digits(m) => {
            (y.parse::<i32>().ok(), m.parse::<u32>().ok(), None)
        }
        [y, m, d]
            if y.len() == 4
                && m.len() == 2
                && d.len() == 2
                && ascii_digits(y)
                && ascii_digits(m)
                && ascii_digits(d) =>
        {
            (
                y.parse::<i32>().ok(),
                m.parse::<u32>().ok(),
                d.parse::<u32>().ok(),
            )
        }
        _ => return false,
    };
    let (Some(y), Some(m)) = (y, m) else {
        return false;
    };
    if !(1..=12).contains(&m) || !(1..=9999).contains(&y) {
        return false;
    }
    let Some(d) = d else { return true };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let max = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => 0,
    };
    (1..=max).contains(&d)
}

fn valid_datetime(s: &str) -> bool {
    let Some((date, rest)) = s.split_once('T') else {
        return false;
    };
    if date.len() != 10 || !valid_date(date) {
        return false;
    }
    let (clock, tz) = if let Some(c) = rest.strip_suffix('Z') {
        (c, "Z")
    } else if let Some(pos) = rest.rfind(['+', '-']) {
        (&rest[..pos], &rest[pos..])
    } else {
        return false;
    };
    if tz != "Z" {
        let bytes = tz.as_bytes();
        if bytes.len() != 6
            || (bytes[0] != b'+' && bytes[0] != b'-')
            || bytes[3] != b':'
            || !bytes[1..3].iter().all(u8::is_ascii_digit)
            || !bytes[4..6].iter().all(u8::is_ascii_digit)
            || tz[1..3].parse::<u32>().map_or(true, |h| h > 23)
            || tz[4..6].parse::<u32>().map_or(true, |m| m > 59)
        {
            return false;
        }
    }
    let parts: Vec<&str> = clock.split(':').collect();
    if !(2..=3).contains(&parts.len())
        || parts.iter().any(|p| p.is_empty())
        || parts[0].len() != 2
        || parts[1].len() != 2
        || !ascii_digits(parts[0])
        || !ascii_digits(parts[1])
    {
        return false;
    }
    let h: u32 = parts[0].parse().unwrap_or(99);
    let m: u32 = parts[1].parse().unwrap_or(99);
    let sec: u32 = match parts.get(2).copied() {
        Some(sf) => {
            let mut it = sf.split('.');
            let whole = it.next().unwrap_or("");
            if whole.len() != 2 || !ascii_digits(whole) {
                return false;
            }
            if let Some(frac) = it.next() {
                if !ascii_digits(frac) {
                    return false;
                }
            }
            if it.next().is_some() {
                return false;
            }
            whole.parse().unwrap_or(99)
        }
        None => 0,
    };
    h < 24 && m < 60 && sec < 60
}

fn coerce_value(
    value: Option<Value>,
    ty: FieldType,
    field: &Field,
    filename: &str,
    file_position: i32,
    resource_key: &str,
    row_number: i64,
) -> Result<Option<Value>, Issue> {
    let Some(v) = value else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let raw_v = v.clone();
    let fail = |msg: String| {
        Issue::error("type_coercion_failed", msg)
            .at(filename, Some(file_position), Some(resource_key))
            .row(row_number, Some(&field.source_name), Some(raw_v.clone()))
    };
    let out = match ty {
        FieldType::String => {
            let s = scalar_text(&v).ok_or_else(|| fail("expected a scalar string".into()))?;
            if s.contains('\0') {
                return Err(fail("string contains NUL".into()));
            }
            if s.chars().count() > MAX_CELL_CHARS {
                return Err(
                    Issue::error("cell_too_long", "cell exceeds character limit")
                        .at(filename, Some(file_position), Some(resource_key))
                        .row(row_number, Some(&field.source_name), Some(v.clone())),
                );
            }
            Value::String(s)
        }
        FieldType::Number => {
            let n = match &v {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s
                    .trim()
                    .replace([',', ' '], "")
                    .parse::<f64>()
                    .ok()
                    .filter(|f| f.is_finite()),
                _ => None,
            }
            .ok_or_else(|| fail("expected a finite number".into()))?;
            Value::Number(serde_json::Number::from_f64(n).ok_or_else(|| fail("non-finite".into()))?)
        }
        FieldType::Integer => {
            let n = match &v {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().replace([',', ' '], "").parse::<f64>().ok(),
                _ => None,
            }
            .filter(|f| f.is_finite())
            .ok_or_else(|| fail("expected an integer".into()))?;
            if n.fract() != 0.0 {
                return Err(fail("expected an integral number".into()));
            }
            if n >= i64::MIN as f64 && n <= i64::MAX as f64 {
                Value::Number((n as i64).into())
            } else {
                Value::Number(serde_json::Number::from_f64(n).unwrap())
            }
        }
        FieldType::Boolean => match &v {
            Value::Bool(b) => Value::Bool(*b),
            Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" | "是" => Value::Bool(true),
                "false" | "no" | "0" | "否" => Value::Bool(false),
                _ => return Err(fail("expected a boolean".into())),
            },
            _ => return Err(fail("expected a boolean".into())),
        },
        FieldType::Date => {
            let s = scalar_text(&v).ok_or_else(|| fail("expected ISO date".into()))?;
            if !(s.len() == 7 || s.len() == 10) || !valid_date(&s) {
                return Err(fail(format!(
                    "expected ISO date YYYY-MM-DD or YYYY-MM, got {s:?}"
                )));
            }
            Value::String(s)
        }
        FieldType::Datetime => {
            let s = scalar_text(&v).ok_or_else(|| fail("expected RFC3339 datetime".into()))?;
            if !valid_datetime(&s) {
                return Err(fail(format!("expected RFC3339 datetime, got {s:?}")));
            }
            Value::String(s)
        }
        FieldType::Json => match v {
            Value::String(s) => match serde_json::from_str(&s) {
                Ok(parsed) => parsed,
                // Standard business_rules `attribute_defs.subject_type` is a single class key.
                Err(_) if field.target == "domains" && field.source_name == "subject_type" => {
                    let key = s.trim().to_string();
                    Value::Array(vec![Value::String(key)])
                }
                Err(e) => return Err(fail(format!("expected JSON cell: {e}"))),
            },
            other => other,
        },
        FieldType::StringArray => match v {
            Value::Array(items) => {
                let mut out = Vec::new();
                for item in items {
                    let s = scalar_text(&item)
                        .ok_or_else(|| fail("string_array items must be scalars".into()))?;
                    if !s.is_empty() {
                        out.push(Value::String(s));
                    }
                }
                Value::Array(out)
            }
            Value::String(s) => {
                let parsed: Value = serde_json::from_str(s.trim()).map_err(|_| {
                    fail("string_array needs a JSON array or explicit split".into())
                })?;
                let Value::Array(items) = parsed else {
                    return Err(fail("string_array needs a JSON array".into()));
                };
                let mut out = Vec::new();
                for item in items {
                    let s = scalar_text(&item)
                        .ok_or_else(|| fail("string_array items must be scalars".into()))?;
                    if !s.is_empty() {
                        out.push(Value::String(s));
                    }
                }
                Value::Array(out)
            }
            _ => return Err(fail("expected string array".into())),
        },
    };
    Ok(Some(out))
}

fn value_scalar_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        _ => false,
    }
}

fn check_constraints(
    value: Option<&Value>,
    field: &Field,
    seen_unique: &mut HashMap<String, i64>,
    filename: &str,
    file_position: i32,
    resource_key: &str,
    row_number: i64,
) -> Result<(), Issue> {
    let Some(v) = value else {
        return Ok(());
    };
    let at = |code: &str, msg: String| {
        Issue::error(code, msg)
            .at(filename, Some(file_position), Some(resource_key))
            .row(row_number, Some(&field.source_name), Some(v.clone()))
    };
    if let Some(enum_values) = &field.constraints.enum_values {
        if !enum_values.iter().any(|e| value_scalar_equal(e, v)) {
            return Err(at(
                "constraint_enum_violation",
                format!("value {v} is not in enum"),
            ));
        }
    }
    if matches!(field.field_type, FieldType::Number | FieldType::Integer) {
        if let Some(n) = v.as_f64() {
            if let Some(min) = field.constraints.min {
                if n < min {
                    return Err(at(
                        "constraint_range_violation",
                        format!("value {n} < min {min}"),
                    ));
                }
            }
            if let Some(max) = field.constraints.max {
                if n > max {
                    return Err(at(
                        "constraint_range_violation",
                        format!("value {n} > max {max}"),
                    ));
                }
            }
        }
    }
    if field.constraints.unique {
        let key = canonical_json(v);
        if let Some(previous) = seen_unique.get(&key) {
            return Err(at(
                "constraint_unique_violation",
                format!("duplicate value (first seen row {previous})"),
            ));
        }
        seen_unique.insert(key, row_number);
    }
    Ok(())
}

fn normalize_name_key(raw: &str) -> String {
    normalize_entity_name(raw)
}

fn key_valid(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 40
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn scalar_to_strings(value: Option<&Value>) -> Result<Vec<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            for item in items {
                let s = scalar_text(item)
                    .ok_or_else(|| "array items must be scalar strings".to_string())?;
                if !s.is_empty() {
                    out.push(s);
                }
            }
            Ok(out)
        }
        Some(v) => Ok(vec![
            scalar_text(v).ok_or_else(|| "expected string or array".to_string())?
        ]),
    }
}

fn normalize_key_list(value: Option<&Value>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for s in scalar_to_strings(value)? {
        let k = normalize_key(&s);
        if !k.is_empty() && !out.contains(&k) {
            out.push(k);
        }
    }
    Ok(out)
}

fn normalize_scalar_map(
    value: Option<&Value>,
    kind: &str,
    filename: &str,
    file_position: i32,
    resource_key: &str,
    row_number: i64,
    issues: &mut Vec<Issue>,
) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(v) = value else {
        return out;
    };
    let Value::Object(map) = v else {
        issues.push(
            Issue::error("type_coercion_failed", format!("{kind} must be an object"))
                .at(filename, Some(file_position), Some(resource_key))
                .row(row_number, None, Some(v.clone())),
        );
        return out;
    };
    for (k, val) in map {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        if kind == "qualifiers" && key.eq_ignore_ascii_case("mood") {
            issues.push(
                Issue::error("reserved_qualifier", "qualifier role mood is reserved")
                    .at(filename, Some(file_position), Some(resource_key))
                    .row(row_number, Some(key), Some(val.clone())),
            );
            continue;
        }
        let Some(scalar) = value_to_scalar_string(val) else {
            issues.push(
                Issue::error(
                    "type_coercion_failed",
                    format!("{kind}.{key} must be a scalar"),
                )
                .at(filename, Some(file_position), Some(resource_key))
                .row(row_number, Some(key), Some(val.clone())),
            );
            continue;
        };
        let scalar_value = match val {
            Value::Bool(_) => Value::String(scalar),
            other => other.clone(),
        };
        if let Some(existing) = out.get(key) {
            if !value_scalar_equal(existing, &scalar_value) {
                issues.push(
                    Issue::error(
                        "qualifier_role_conflict",
                        format!("{kind}.{key} received conflicting values"),
                    )
                    .at(filename, Some(file_position), Some(resource_key))
                    .row(row_number, Some(key), Some(val.clone())),
                );
            }
        } else {
            out.insert(key.to_string(), scalar_value);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn merge_scalar_entry(
    out: &mut Map<String, Value>,
    kind: &str,
    raw_key: &str,
    val: &Value,
    filename: &str,
    file_position: i32,
    resource_key: &str,
    row_number: i64,
    column: Option<&str>,
    issues: &mut Vec<Issue>,
) {
    let key = raw_key.trim();
    if key.is_empty() {
        return;
    }
    if kind == "qualifiers" && key.eq_ignore_ascii_case("mood") {
        issues.push(
            Issue::error("reserved_qualifier", "qualifier role mood is reserved")
                .at(filename, Some(file_position), Some(resource_key))
                .row(row_number, column.or(Some(key)), Some(val.clone())),
        );
        return;
    }
    let Some(scalar) = value_to_scalar_string(val) else {
        issues.push(
            Issue::error(
                "type_coercion_failed",
                format!("{kind}.{key} must be a scalar"),
            )
            .at(filename, Some(file_position), Some(resource_key))
            .row(row_number, column.or(Some(key)), Some(val.clone())),
        );
        return;
    };
    let scalar_value = match val {
        Value::Bool(_) => Value::String(scalar),
        other => other.clone(),
    };
    if let Some(existing) = out.get(key) {
        if !value_scalar_equal(existing, &scalar_value) {
            issues.push(
                Issue::error(
                    "qualifier_role_conflict",
                    format!("{kind}.{key} received conflicting values"),
                )
                .at(filename, Some(file_position), Some(resource_key))
                .row(row_number, column.or(Some(key)), Some(val.clone())),
            );
        }
    } else {
        out.insert(key.to_string(), scalar_value);
    }
}

#[allow(clippy::too_many_arguments)]
fn merge_scalar_object(
    out: &mut Map<String, Value>,
    kind: &str,
    val: &Value,
    filename: &str,
    file_position: i32,
    resource_key: &str,
    row_number: i64,
    column: Option<&str>,
    issues: &mut Vec<Issue>,
) {
    let Value::Object(map) = val else {
        issues.push(
            Issue::error("type_coercion_failed", format!("{kind} must be an object"))
                .at(filename, Some(file_position), Some(resource_key))
                .row(row_number, column, Some(val.clone())),
        );
        return;
    };
    for (k, v) in map {
        merge_scalar_entry(
            out,
            kind,
            k,
            v,
            filename,
            file_position,
            resource_key,
            row_number,
            column,
            issues,
        );
    }
}

fn parse_bool_like(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "true" | "yes" | "1" | "是"
        ),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        _ => false,
    }
}

fn parse_conditions(
    value: &Value,
    filename: &str,
    file_position: i32,
    resource_key: &str,
    row_number: i64,
    issues: &mut Vec<Issue>,
) -> Vec<Value> {
    let Some(arr) = value.as_array() else {
        issues.push(
            Issue::error("resource_schema_invalid", "conditions must be a JSON array")
                .at(filename, Some(file_position), Some(resource_key))
                .row(row_number, Some("conditions"), Some(value.clone())),
        );
        return Vec::new();
    };
    if arr.is_empty() {
        issues.push(
            Issue::error("no_conditions", "A rule needs at least one condition.")
                .at(filename, Some(file_position), Some(resource_key))
                .row(row_number, Some("conditions"), Some(value.clone())),
        );
        return Vec::new();
    }
    let mut out = Vec::new();
    for c in arr {
        let Some(obj) = c.as_object() else {
            issues.push(
                Issue::error("bad_operand", "condition must be an object")
                    .at(filename, Some(file_position), Some(resource_key))
                    .row(row_number, Some("conditions"), Some(c.clone())),
            );
            continue;
        };
        let op = obj.get("op").and_then(Value::as_str).unwrap_or("").trim();
        if !matches!(
            op,
            "gt" | "gte" | "lt" | "lte" | "between" | "in" | "not_in" | "present"
        ) {
            issues.push(
                Issue::error("bad_op", format!("unknown rule op {op:?}"))
                    .at(filename, Some(file_position), Some(resource_key))
                    .row(row_number, Some("conditions"), Some(c.clone())),
            );
        }
        let side = obj
            .get("side")
            .and_then(Value::as_str)
            .unwrap_or("x")
            .trim()
            .to_ascii_lowercase();
        if side != "x" {
            if side == "y" {
                issues.push(
                    Issue::error(
                        "condition_side_without_join",
                        "Only a joined rule can read the other side of an edge.",
                    )
                    .at(filename, Some(file_position), Some(resource_key))
                    .row(row_number, Some("conditions"), Some(c.clone())),
                );
            } else {
                issues.push(
                    Issue::error("bad_condition_side", "side must be x or y")
                        .at(filename, Some(file_position), Some(resource_key))
                        .row(row_number, Some("conditions"), Some(c.clone())),
                );
            }
        }
        let pred = obj
            .get("predicate")
            .or_else(|| obj.get("attribute_key"))
            .and_then(Value::as_str)
            .map(normalize_key)
            .unwrap_or_default();
        if pred.is_empty() {
            issues.push(
                Issue::error(
                    "unknown_predicate",
                    "condition needs predicate/attribute_key",
                )
                .at(filename, Some(file_position), Some(resource_key))
                .row(row_number, Some("conditions"), Some(c.clone())),
            );
        }
        let group = obj.get("group").and_then(Value::as_i64).unwrap_or(0) as i32;
        let operand = obj.get("operand").cloned().unwrap_or(Value::Null);
        let shaped = match op {
            "present" => operand.is_null(),
            "between" => operand
                .as_array()
                .is_some_and(|a| a.len() == 2 && a.iter().all(|x| x.as_f64().is_some())),
            "in" | "not_in" => operand.as_array().is_some_and(|a| !a.is_empty()),
            "gt" | "gte" | "lt" | "lte" => {
                operand.as_f64().is_some()
                    || operand
                        .as_str()
                        .is_some_and(|s| s.trim().parse::<f64>().is_ok())
                    || operand.is_object()
            }
            _ => false,
        };
        if !shaped {
            issues.push(
                Issue::error(
                    "bad_operand",
                    format!("operand shape does not match op {op:?}"),
                )
                .at(filename, Some(file_position), Some(resource_key))
                .row(row_number, Some("conditions"), Some(c.clone())),
            );
        }
        out.push(json!({
            "group": group,
            "predicate": pred,
            "op": op,
            "operand": if op == "present" { Value::Null } else { operand },
            "side": "x",
        }));
    }
    out
}

fn parse_conclusion(
    value: &Value,
    filename: &str,
    file_position: i32,
    resource_key: &str,
    row_number: i64,
    issues: &mut Vec<Issue>,
) -> Value {
    let Some(obj) = value.as_object() else {
        issues.push(
            Issue::error("bad_conclusion", "conclusion must be an object")
                .at(filename, Some(file_position), Some(resource_key))
                .row(row_number, Some("conclusion"), Some(value.clone())),
        );
        return Value::Null;
    };
    let kind = obj.get("kind").and_then(Value::as_str).unwrap_or("").trim();
    match kind {
        "typing" => {
            let class = obj
                .get("class")
                .or_else(|| obj.get("type_key"))
                .or_else(|| obj.get("type"))
                .and_then(Value::as_str)
                .map(normalize_key)
                .unwrap_or_default();
            if class.is_empty() {
                issues.push(
                    Issue::error("no_class", "A typing rule needs the class it concludes.")
                        .at(filename, Some(file_position), Some(resource_key))
                        .row(row_number, Some("conclusion"), Some(value.clone())),
                );
            }
            json!({"kind": "typing", "class": class})
        }
        "attribute" => {
            let predicate = obj
                .get("predicate")
                .or_else(|| obj.get("attribute_key"))
                .and_then(Value::as_str)
                .map(normalize_key)
                .unwrap_or_default();
            if predicate.is_empty() {
                issues.push(
                    Issue::error(
                        "no_predicate",
                        "An attribute rule needs the attribute it sets.",
                    )
                    .at(filename, Some(file_position), Some(resource_key))
                    .row(row_number, Some("conclusion"), Some(value.clone())),
                );
            }
            let Some(val) = obj.get("value").filter(|v| !v.is_null()) else {
                issues.push(
                    Issue::error("no_value", "An attribute rule needs the value it sets.")
                        .at(filename, Some(file_position), Some(resource_key))
                        .row(row_number, Some("conclusion"), Some(value.clone())),
                );
                return json!({"kind": "attribute", "predicate": predicate});
            };
            json!({"kind": "attribute", "predicate": predicate, "value": val})
        }
        "computed" | "relation" => {
            issues.push(
                Issue::error(
                    "unsupported_conclusion_kind",
                    format!("rule conclusion kind {kind} is not supported in v1"),
                )
                .at(filename, Some(file_position), Some(resource_key))
                .row(row_number, Some("conclusion"), Some(value.clone())),
            );
            Value::Null
        }
        _ => {
            issues.push(
                Issue::error(
                    "bad_conclusion",
                    "A conclusion is a typing, an attribute, a computed attribute or a relation.",
                )
                .at(filename, Some(file_position), Some(resource_key))
                .row(row_number, Some("conclusion"), Some(value.clone())),
            );
            Value::Null
        }
    }
}

fn resolve_field_name<'a>(name: &str, fields: &'a [Field]) -> Option<&'a Field> {
    fields
        .iter()
        .find(|f| f.target == name || f.source_name == name)
}

fn row_field_value(row: &RawRow, field: &Field, parsed: &ParsedResource) -> Option<Value> {
    if parsed.is_objects {
        json_pointer_get(&row.value, &field.source_name).cloned()
    } else {
        row.value
            .as_array()
            .and_then(|a| a.get(field.source_index))
            .cloned()
    }
}

fn parse_file_bytes<'a>(files: &'a [UploadFile], filename: &str) -> Option<&'a UploadFile> {
    files.iter().find(|f| f.filename == filename)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Pass source coordinates through to each validation issue"
)]
fn canonical_record(
    role: Role,
    targets: &Map<String, Value>,
    qualifiers: Map<String, Value>,
    evidence: Map<String, Value>,
    filename: &str,
    file_position: i32,
    resource_key: &str,
    row_number: i64,
    issues: &mut Vec<Issue>,
) -> Option<Value> {
    let get = |k: &str| targets.get(k);
    let get_str = |k: &str| get(k).and_then(scalar_text);
    let push_err =
        |issues: &mut Vec<Issue>, code: &str, msg: &str, col: &str, raw: Option<Value>| {
            issues.push(
                Issue::error(code, msg)
                    .at(filename, Some(file_position), Some(resource_key))
                    .row(row_number, Some(col), raw),
            );
        };
    let qualifiers_value = if qualifiers.is_empty() {
        json!({})
    } else {
        Value::Object(qualifiers.clone())
    };
    let evidence_value = if evidence.is_empty() {
        json!({})
    } else {
        Value::Object(evidence.clone())
    };
    let record = match role {
        Role::OntologyClasses => {
            let key = get_str("key")
                .map(|s| normalize_key(&s))
                .unwrap_or_default();
            let label = get_str("label").unwrap_or_default();
            if key.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "key is required",
                    "key",
                    None,
                );
            } else if !key_valid(&key) {
                push_err(
                    issues,
                    "bad_key",
                    "Key must be lowercase snake_case (a-z, 0-9, _), max 40 chars",
                    "key",
                    Some(Value::String(key.clone())),
                );
            }
            if label.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "label is required",
                    "label",
                    None,
                );
            }
            let parents = match normalize_key_list(get("parents")) {
                Ok(v) => v,
                Err(e) => {
                    push_err(
                        issues,
                        "resource_schema_invalid",
                        &e,
                        "parents",
                        get("parents").cloned(),
                    );
                    Vec::new()
                }
            };
            json!({
                "key": key,
                "label": label.trim(),
                "description": get_str("description").unwrap_or_default(),
                "parents": parents,
            })
        }
        Role::OntologyRelations => {
            let key = get_str("key")
                .map(|s| normalize_key(&s))
                .unwrap_or_default();
            let label = get_str("label").unwrap_or_default();
            if key.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "key is required",
                    "key",
                    None,
                );
            } else if !key_valid(&key) {
                push_err(
                    issues,
                    "bad_key",
                    "Key must be lowercase snake_case (a-z, 0-9, _), max 40 chars",
                    "key",
                    Some(Value::String(key.clone())),
                );
            }
            if label.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "label is required",
                    "label",
                    None,
                );
            }
            let kind = get_str("kind").unwrap_or_else(|| "relation".into());
            if !matches!(kind.as_str(), "relation" | "attribute") {
                push_err(
                    issues,
                    "resource_schema_invalid",
                    "kind must be relation or attribute",
                    "kind",
                    Some(Value::String(kind.clone())),
                );
            }
            let temporal = get_str("temporal").unwrap_or_else(|| "state".into());
            if !matches!(temporal.as_str(), "state" | "event" | "eternal") {
                push_err(
                    issues,
                    "ontology_temporal_invalid",
                    "temporal must be state / event / eternal",
                    "temporal",
                    Some(Value::String(temporal.clone())),
                );
            }
            let domains = normalize_key_list(get("domains")).unwrap_or_default();
            let ranges = normalize_key_list(get("ranges")).unwrap_or_default();
            let qualifiers_list = normalize_key_list(get("qualifiers")).unwrap_or_default();
            json!({
                "key": key,
                "label": label.trim(),
                "kind": kind,
                "temporal": temporal,
                "description": get_str("description").unwrap_or_default(),
                "domains": domains,
                "ranges": ranges,
                "functional": parse_bool_like(get("functional")),
                "inverse_functional": parse_bool_like(get("inverse_functional")),
                "is_transitive": parse_bool_like(get("is_transitive")),
                "is_symmetric": parse_bool_like(get("is_symmetric")),
                "is_asymmetric": parse_bool_like(get("is_asymmetric")),
                "is_irreflexive": parse_bool_like(get("is_irreflexive")),
                "inverse_of": get_str("inverse_of").map(|s| normalize_key(&s)).filter(|s| !s.is_empty()),
                "sub_property_of": get_str("sub_property_of").map(|s| normalize_key(&s)).filter(|s| !s.is_empty()),
                "qualifiers": qualifiers_list,
            })
        }
        Role::OntologyAttributes => {
            let key = get_str("key")
                .map(|s| normalize_key(&s))
                .unwrap_or_default();
            let label = get_str("label").unwrap_or_default();
            if key.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "key is required",
                    "key",
                    None,
                );
            } else if !key_valid(&key) {
                push_err(
                    issues,
                    "bad_key",
                    "Key must be lowercase snake_case (a-z, 0-9, _), max 40 chars",
                    "key",
                    Some(Value::String(key.clone())),
                );
            }
            if label.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "label is required",
                    "label",
                    None,
                );
            }
            let datatype = get_str("datatype").unwrap_or_else(|| "text".into());
            if !matches!(datatype.as_str(), "text" | "number" | "date" | "bool") {
                push_err(
                    issues,
                    "ontology_datatype_invalid",
                    "datatype must be text / number / date / bool",
                    "datatype",
                    Some(Value::String(datatype.clone())),
                );
            }
            let domains = normalize_key_list(get("domains")).unwrap_or_default();
            json!({
                "key": key,
                "label": label.trim(),
                "datatype": datatype,
                "unit": get_str("unit").filter(|s| !s.is_empty()),
                "domains": domains,
                "description": get_str("description").unwrap_or_default(),
            })
        }
        Role::Entities => {
            let raw_name = get_str("name").unwrap_or_default();
            let name = normalize_name_key(&raw_name);
            if name.is_empty() {
                push_err(
                    issues,
                    "entity_name_required",
                    "Name cannot be empty",
                    "name",
                    get("name").cloned(),
                );
            } else if name.chars().count() > 100 {
                push_err(
                    issues,
                    "entity_name_too_long",
                    "Name is too long (max 100)",
                    "name",
                    get("name").cloned(),
                );
            }
            let type_key = get_str("type_key")
                .map(|s| normalize_key(&s))
                .unwrap_or_default();
            if type_key.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "type_key is required",
                    "type_key",
                    None,
                );
            }
            let aliases: Vec<Value> = scalar_to_strings(get("aliases"))
                .unwrap_or_default()
                .into_iter()
                .map(|a| Value::String(normalize_name_key(&a)))
                .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                .collect();
            let mut obj = Map::new();
            if let Some(rid) = get_str("record_id").filter(|s| !s.is_empty()) {
                obj.insert("record_id".into(), Value::String(rid));
            }
            if let Some(ext) = get_str("external_id").filter(|s| !s.is_empty()) {
                obj.insert("external_id".into(), Value::String(ext));
            }
            obj.insert("name".into(), Value::String(name));
            obj.insert("type_key".into(), Value::String(type_key));
            obj.insert("aliases".into(), Value::Array(aliases));
            obj.insert("qualifiers".into(), qualifiers_value);
            obj.insert("evidence".into(), evidence_value);
            Value::Object(obj)
        }
        Role::RelationFacts => {
            let subject = normalize_name_key(&get_str("subject").unwrap_or_default());
            let subject_type = normalize_key(&get_str("subject_type").unwrap_or_default());
            let predicate = normalize_key(&get_str("predicate").unwrap_or_default());
            let phrase = get_str("phrase")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| predicate.clone());
            let object = get_str("object")
                .map(|s| normalize_name_key(&s))
                .filter(|s| !s.is_empty());
            let object_type = get_str("object_type")
                .map(|s| normalize_key(&s))
                .filter(|s| !s.is_empty());
            let raw_value = get("value").filter(|v| !v.is_null()).and_then(scalar_text);
            if subject.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "subject is required",
                    "subject",
                    None,
                );
            }
            if subject_type.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "subject_type is required",
                    "subject_type",
                    None,
                );
            }
            if predicate.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "predicate is required",
                    "predicate",
                    None,
                );
            }
            if object.is_none() && raw_value.is_none() {
                push_err(
                    issues,
                    "missing_required_field",
                    "relation fact needs object or value",
                    "object",
                    None,
                );
            }
            if let (Some(o), Some(_)) = (&object, &raw_value) {
                if normalize_name_key(o) == subject {
                    push_err(
                        issues,
                        "self_loop_statement",
                        "self-referential statements are not allowed",
                        "object",
                        get("object").cloned(),
                    );
                }
            }
            let marks = get_str("marks").filter(|s| !s.is_empty());
            if let Some(m) = &marks {
                if !matches!(m.as_str(), "start" | "end" | "none") {
                    push_err(
                        issues,
                        "resource_schema_invalid",
                        "marks must be start, end or none",
                        "marks",
                        Some(Value::String(m.clone())),
                    );
                }
            }
            let direction = get_str("direction")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "forward".into());
            let mut obj = Map::new();
            if let Some(rid) = get_str("record_id").filter(|s| !s.is_empty()) {
                obj.insert("record_id".into(), Value::String(rid));
            }
            if let Some(ext) = get_str("external_id").filter(|s| !s.is_empty()) {
                obj.insert("external_id".into(), Value::String(ext));
            }
            if let Some(k) = get_str("knowledge_id").filter(|s| !s.is_empty()) {
                obj.insert("knowledge_id".into(), Value::String(k));
            }
            obj.insert("subject".into(), Value::String(subject));
            obj.insert("subject_type".into(), Value::String(subject_type));
            obj.insert("predicate".into(), Value::String(predicate));
            obj.insert("phrase".into(), Value::String(phrase));
            if let Some(o) = object {
                obj.insert("object".into(), Value::String(o));
            } else {
                obj.insert("object".into(), Value::Null);
            }
            if let Some(ot) = object_type {
                obj.insert("object_type".into(), Value::String(ot));
            } else {
                obj.insert("object_type".into(), Value::Null);
            }
            if let Some(v) = raw_value {
                obj.insert("value".into(), Value::String(v));
            } else {
                obj.insert("value".into(), Value::Null);
            }
            obj.insert(
                "when".into(),
                get_str("when")
                    .filter(|s| !s.is_empty())
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            obj.insert(
                "ended".into(),
                get_str("ended")
                    .filter(|s| !s.is_empty())
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            obj.insert(
                "marks".into(),
                marks.map(Value::String).unwrap_or(Value::Null),
            );
            obj.insert("direction".into(), Value::String(direction));
            obj.insert("qualifiers".into(), qualifiers_value);
            obj.insert("evidence".into(), evidence_value);
            Value::Object(obj)
        }
        Role::AttributeFacts => {
            let subject = normalize_name_key(&get_str("subject").unwrap_or_default());
            let subject_type = normalize_key(&get_str("subject_type").unwrap_or_default());
            let attribute = normalize_key(&get_str("attribute").unwrap_or_default());
            let phrase = get_str("phrase")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| attribute.clone());
            let raw_value = get("value").filter(|v| !v.is_null()).and_then(scalar_text);
            if subject.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "subject is required",
                    "subject",
                    None,
                );
            }
            if subject_type.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "subject_type is required",
                    "subject_type",
                    None,
                );
            }
            if attribute.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "attribute is required",
                    "attribute",
                    None,
                );
            }
            if raw_value.is_none() {
                push_err(
                    issues,
                    "missing_required_field",
                    "value is required",
                    "value",
                    None,
                );
            }
            let mut obj = Map::new();
            let explicit_kid = get_str("knowledge_id").filter(|s| !s.is_empty());
            let evidence_kid = evidence
                .get("knowledge_id")
                .and_then(scalar_text)
                .filter(|s| !s.is_empty());
            let record_id = get_str("record_id")
                .filter(|s| !s.is_empty())
                .or_else(|| explicit_kid.clone())
                .or(evidence_kid);
            if let Some(rid) = record_id {
                obj.insert("record_id".into(), Value::String(rid));
            }
            if let Some(ext) = get_str("external_id").filter(|s| !s.is_empty()) {
                obj.insert("external_id".into(), Value::String(ext));
            }
            if let Some(k) = explicit_kid {
                obj.insert("knowledge_id".into(), Value::String(k));
            }
            obj.insert("subject".into(), Value::String(subject));
            obj.insert("subject_type".into(), Value::String(subject_type));
            obj.insert("attribute".into(), Value::String(attribute));
            obj.insert("phrase".into(), Value::String(phrase));
            obj.insert("value".into(), Value::String(raw_value.unwrap_or_default()));
            obj.insert(
                "unit".into(),
                get_str("unit")
                    .filter(|s| !s.is_empty())
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            obj.insert(
                "when".into(),
                get_str("when")
                    .filter(|s| !s.is_empty())
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            obj.insert(
                "ended".into(),
                get_str("ended")
                    .filter(|s| !s.is_empty())
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            obj.insert("qualifiers".into(), qualifiers_value);
            obj.insert("evidence".into(), evidence_value);
            Value::Object(obj)
        }
        Role::BusinessRules => {
            let name = get_str("name")
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            if name.is_empty() || name.chars().count() > 80 {
                push_err(
                    issues,
                    "bad_rule_name",
                    "A rule needs a name of 1-80 characters.",
                    "name",
                    get("name").cloned(),
                );
            }
            let subject_type = normalize_key(&get_str("subject_type").unwrap_or_default());
            if subject_type.is_empty() {
                push_err(
                    issues,
                    "missing_required_field",
                    "subject_type is required",
                    "subject_type",
                    None,
                );
            }
            let conditions = match get("conditions") {
                Some(v) => {
                    parse_conditions(v, filename, file_position, resource_key, row_number, issues)
                }
                None => {
                    push_err(
                        issues,
                        "no_conditions",
                        "A rule needs at least one condition.",
                        "conditions",
                        None,
                    );
                    Vec::new()
                }
            };
            let conclusion = get("conclusion")
                .map(|v| {
                    parse_conclusion(v, filename, file_position, resource_key, row_number, issues)
                })
                .unwrap_or(Value::Null);
            json!({
                "rule_key": get_str("rule_key").filter(|s| !s.is_empty()),
                "name": name,
                "description": get_str("description").unwrap_or_default(),
                "subject_type": subject_type,
                "conditions": conditions,
                "conclusion": conclusion,
            })
        }
    };
    Some(record)
}

/// Existing-KB values for `scope = "kb"` foreign keys. Keys are
/// `(filename, resource_key, reference.fields)` and values are already in the
/// canonical single-field key form used by the validator (`["value"]` JSON).
pub type ForeignKeyLookups = HashMap<(String, String, Vec<String>), HashSet<String>>;

pub fn validate_run(
    files: &[UploadFile],
    resources: &[ResourceConfig],
    limits: PreviewLimits,
) -> RunValidation {
    validate_run_with_foreign_lookups(files, resources, limits, &ForeignKeyLookups::new())
}

pub fn validate_run_with_foreign_lookups(
    files: &[UploadFile],
    resources: &[ResourceConfig],
    limits: PreviewLimits,
    kb_foreign_lookups: &ForeignKeyLookups,
) -> RunValidation {
    let mut out = RunValidation::default();
    let mut file_formats: BTreeMap<String, Result<(FormatKind, Vec<Issue>), Issue>> =
        BTreeMap::new();
    let mut file_checked: BTreeSet<String> = BTreeSet::new();
    for r in resources.iter().filter(|r| !r.ignored) {
        if file_checked.insert(r.filename.clone()) {
            let Some(file) = parse_file_bytes(files, &r.filename) else {
                out.issues.push(Issue::error(
                    "file_missing",
                    format!("uploaded file {} is missing from blob", r.filename),
                ));
                continue;
            };
            let fmt = detect_format(&file.filename, &file.bytes);
            match &fmt {
                Err(issue) => {
                    let mut i = issue.clone();
                    i.file_position = Some(file.position);
                    i.filename = Some(file.filename.clone());
                    out.issues.push(i);
                }
                Ok((_, issues)) => {
                    for mut i in issues.clone() {
                        i.file_position = Some(file.position);
                        i.filename = Some(file.filename.clone());
                        out.issues.push(i);
                    }
                }
            }
            file_formats.insert(r.filename.clone(), fmt);
        }
    }
    // Preview bytes limit: raw bytes once per referenced file for CSV/TSV/JSON/
    // JSONL/XLS; decompressed selected-sheet XML bytes for XLSX/ODS (§7.1).
    let mut file_bytes_seen: HashSet<String> = HashSet::new();
    for r in resources.iter().filter(|r| !r.ignored) {
        let Some(f) = parse_file_bytes(files, &r.filename) else {
            continue;
        };
        let fmt = file_formats
            .get(&r.filename)
            .and_then(|v| v.as_ref().ok())
            .map(|(f, _)| *f);
        match fmt {
            Some(FormatKind::Xlsx | FormatKind::Ods) => {
                let sheet = r.sheet_name.clone().or_else(|| {
                    r.resource_key
                        .strip_prefix("sheet:")
                        .and_then(|rest| rest.split_once(':').map(|x| x.1))
                        .map(str::to_string)
                });
                let bytes = sheet
                    .and_then(|name| workbook_sheet_bytes(&f.bytes, fmt.unwrap(), &name))
                    .unwrap_or(f.bytes.len() as u64);
                out.bytes_read += bytes as usize;
            }
            _ => {
                if file_bytes_seen.insert(r.filename.clone()) {
                    out.bytes_read += f.bytes.len();
                }
            }
        }
    }
    if out.bytes_read > limits.max_bytes {
        out.limit_exceeded = true;
        out.limit_detail = Some(format!("bytes: {} > {}", out.bytes_read, limits.max_bytes));
        out.issues.clear();
        return out;
    }

    struct ResourceExtras {
        index: usize,
        canonical_targets: Vec<(i64, Map<String, Value>)>,
        schema_fields: Vec<Field>,
    }
    let mut extras: Vec<ResourceExtras> = Vec::new();

    for cfg in resources {
        let filename = cfg.filename.clone();
        let resource_key = cfg.resource_key.clone();
        let file_position = cfg
            .file_position
            .or_else(|| parse_file_bytes(files, &filename).map(|f| f.position))
            .unwrap_or(0);
        let mut resource_issues: Vec<Issue> = Vec::new();
        if matches!(cfg.sheet_state.as_deref(), Some("hidden" | "very_hidden")) {
            if cfg.ignored {
                let mut i = Issue::warning(
                    "sheet_hidden_ignored",
                    "hidden sheet ignored by default",
                )
                .at(&filename, Some(file_position), Some(&resource_key));
                i.sheet_name = cfg.sheet_name.clone();
                resource_issues.push(i);
            } else if cfg.role.is_some() {
                let mut i = Issue::info(
                    "hidden_sheet_selected",
                    "hidden sheet imported by explicit selection",
                )
                .at(&filename, Some(file_position), Some(&resource_key));
                i.sheet_name = cfg.sheet_name.clone();
                resource_issues.push(i);
            }
        }
        if cfg.ignored {
            out.issues.extend(resource_issues);
            out.resources.push(ValidatedResource {
                filename,
                file_position,
                resource_key,
                role: cfg.role,
                ignored: true,
                row_count: 0,
                records: Vec::new(),
                stats: RecordStats::default(),
            });
            continue;
        }
        if cfg.header_rows != 1 {
            resource_issues.push(
                Issue::error("unsupported_header_rows", "header_rows must be 1 in v1").at(
                    &filename,
                    Some(file_position),
                    Some(&resource_key),
                ),
            );
        }
        let format = match file_formats.get(&filename) {
            Some(Ok((f, _))) => *f,
            _ => {
                out.issues.extend(resource_issues);
                out.resources.push(ValidatedResource {
                    filename,
                    file_position,
                    resource_key,
                    role: cfg.role,
                    ignored: false,
                    row_count: 0,
                    records: Vec::new(),
                    stats: RecordStats::default(),
                });
                continue;
            }
        };
        let Some(file) = parse_file_bytes(files, &filename) else {
            continue;
        };
        let dialect = match cfg.dialect() {
            Ok(d) => d,
            Err(e) => {
                resource_issues.push(Issue::error("resource_dialect_invalid", e).at(
                    &filename,
                    Some(file_position),
                    Some(&resource_key),
                ));
                Dialect::from_value(&json!({})).unwrap()
            }
        };
        let mut schema = match cfg.schema() {
            Ok(s) => s,
            Err(e) => {
                resource_issues.push(Issue::error("resource_schema_invalid", e).at(
                    &filename,
                    Some(file_position),
                    Some(&resource_key),
                ));
                Schema::default()
            }
        };
        let mapping = match cfg.mapping() {
            Ok(m) => m,
            Err(e) => {
                resource_issues.push(Issue::error("resource_schema_invalid", e).at(
                    &filename,
                    Some(file_position),
                    Some(&resource_key),
                ));
                Mapping {
                    version: 1,
                    ..Default::default()
                }
            }
        };
        let parsed = match format {
            FormatKind::Json | FormatKind::Jsonl => read_json_resource(
                &file.bytes,
                format,
                &filename,
                file_position,
                &resource_key,
                cfg.source_path.as_deref(),
            ),
            FormatKind::Csv | FormatKind::Tsv => read_tabular(
                &file.bytes,
                format,
                &dialect,
                &filename,
                file_position,
                &resource_key,
            ),
            FormatKind::Xlsx | FormatKind::Xls | FormatKind::Ods => {
                let sheet = cfg.sheet_name.clone().or_else(|| {
                    cfg.resource_key
                        .strip_prefix("sheet:")
                        .and_then(|rest| rest.split_once(':').map(|x| x.1))
                        .map(str::to_string)
                });
                match sheet {
                    Some(name) => read_workbook_sheet(
                        &file.bytes,
                        format,
                        &name,
                        &dialect,
                        &filename,
                        file_position,
                        &resource_key,
                    ),
                    None => Err(Issue::error("workbook_corrupt", "missing sheet_name")),
                }
            }
        };
        let mut parsed = match parsed {
            Ok(p) => p,
            Err(mut i) => {
                if i.filename.is_none() {
                    i.filename = Some(filename.clone());
                    i.file_position = Some(file_position);
                    i.resource_key = Some(resource_key.clone());
                }
                resource_issues.push(i);
                out.issues.extend(resource_issues);
                out.resources.push(ValidatedResource {
                    filename,
                    file_position,
                    resource_key,
                    role: cfg.role,
                    ignored: false,
                    row_count: 0,
                    records: Vec::new(),
                    stats: RecordStats::default(),
                });
                continue;
            }
        };
        // Merge warnings (non-ignored).
        for m in &parsed.merges {
            let mut i = Issue::warning(
                "merged_cells_present",
                "merged cells are present; covered cells stay empty unless fill_merged is selected",
            )
            .at(&filename, Some(file_position), Some(&resource_key))
            .row(
                m.start_row as i64 + 1,
                Some(&col_name(m.start_col)),
                Some(json!({"range": m.a1()})),
            );
            i.sheet_name = cfg.sheet_name.clone();
            resource_issues.push(i);
        }
        for i in parsed.issues.drain(..) {
            let mut i = i;
            if i.filename.is_none() {
                i.filename = Some(filename.clone());
                i.file_position = Some(file_position);
                i.resource_key = Some(resource_key.clone());
            }
            if i.sheet_name.is_none() {
                i.sheet_name = cfg.sheet_name.clone();
            }
            resource_issues.push(i);
        }
        // Header checks for tabular resources
        if !parsed.is_objects {
            for i in header_warnings(&parsed.headers, &filename, file_position, &resource_key) {
                resource_issues.push(i);
            }
            if parsed.headers.is_empty() || parsed.headers.iter().all(|h| h.trim().is_empty()) {
                resource_issues.push(
                    Issue::error("header_missing", "header row is empty or missing").at(
                        &filename,
                        Some(file_position),
                        Some(&resource_key),
                    ),
                );
            }
        }
        if cfg.role.is_none() {
            resource_issues.push(
                Issue::error(
                    "resource_role_required",
                    "resource needs a role before preview",
                )
                .at(&filename, Some(file_position), Some(&resource_key)),
            );
            out.issues.extend(resource_issues);
            out.resources.push(ValidatedResource {
                filename,
                file_position,
                resource_key,
                role: None,
                ignored: false,
                row_count: parsed.rows.len(),
                records: Vec::new(),
                stats: RecordStats::default(),
            });
            continue;
        }
        let role = cfg.role.unwrap();
        if schema.fields.is_empty() && !parsed.headers.is_empty() {
            schema = auto_schema(role, &parsed.headers);
            if schema.fields.is_empty() {
                resource_issues.push(
                    Issue::error(
                        "resource_schema_invalid",
                        "no columns mapped to role targets",
                    )
                    .at(&filename, Some(file_position), Some(&resource_key)),
                );
            }
        }
        if schema.fields.is_empty() {
            resource_issues.push(
                Issue::error("resource_schema_invalid", "schema.fields is empty").at(
                    &filename,
                    Some(file_position),
                    Some(&resource_key),
                ),
            );
        }
        // Validate schema fields/transforms/targets
        let mut seen_source = HashSet::new();
        for f in &schema.fields {
            if !target_allowed(role, &f.target) {
                resource_issues.push(
                    Issue::error(
                        "unknown_field_target",
                        format!("target {} is not valid for role {}", f.target, role),
                    )
                    .at(&filename, Some(file_position), Some(&resource_key))
                    .row(1, Some(&f.source_name), None),
                );
            }
            if !parsed.is_objects {
                if !seen_source.insert(f.source_index) {
                    resource_issues.push(
                        Issue::error(
                            "resource_schema_invalid",
                            format!("duplicate source_index {} in schema", f.source_index),
                        )
                        .at(
                            &filename,
                            Some(file_position),
                            Some(&resource_key),
                        ),
                    );
                }
                if f.source_index >= parsed.headers.len() {
                    resource_issues.push(
                        Issue::error(
                            "resource_schema_invalid",
                            format!("source_index {} is beyond header columns", f.source_index),
                        )
                        .at(
                            &filename,
                            Some(file_position),
                            Some(&resource_key),
                        ),
                    );
                }
            }
            let fill_merged = f
                .transform
                .list()
                .iter()
                .any(|t| matches!(t, Transform::FillMerged { .. }));
            if fill_merged && (parsed.is_objects || f.transform.list().len() > 1) {
                resource_issues.push(
                    Issue::error(
                        "invalid_transform",
                        "fill_merged is a grid-level transform and cannot be combined with others",
                    )
                    .at(&filename, Some(file_position), Some(&resource_key))
                    .row(1, Some(&f.source_name), None),
                );
            }
            for t in f.transform.list() {
                if let Err(mut i) = validate_transform_shape(&t) {
                    i.filename = Some(filename.clone());
                    i.file_position = Some(file_position);
                    i.resource_key = Some(resource_key.clone());
                    i.column_name = Some(f.source_name.clone());
                    resource_issues.push(i);
                }
            }
        }
        // fill_merged grid transform (before row processing)
        if !parsed.is_objects {
            let mut grid: HashMap<(i64, usize), Value> = HashMap::new();
            for row in &parsed.rows {
                if let Some(cells) = row.value.as_array() {
                    for (c, v) in cells.iter().enumerate() {
                        if !v.is_null() {
                            grid.insert((row.row_number, c), v.clone());
                        }
                    }
                }
            }
            let mut filled_issues = Vec::new();
            for f in &schema.fields {
                let only_fill = f.transform.list().len() == 1
                    && matches!(f.transform.list()[0], Transform::FillMerged { .. });
                if !only_fill {
                    continue;
                }
                let direction = match &f.transform.list()[0] {
                    Transform::FillMerged { direction } => direction.clone(),
                    _ => unreachable!(),
                };
                for m in parsed.merges.clone() {
                    if !(m.start_col as usize..=m.end_col as usize).contains(&f.source_index) {
                        continue;
                    }
                    let anchor_row = m.start_row as i64 + 1;
                    let anchor = grid
                        .get(&(anchor_row, m.start_col as usize))
                        .cloned()
                        .unwrap_or(Value::Null);
                    if anchor.is_null() {
                        continue;
                    }
                    let mut count = 0usize;
                    for row in &mut parsed.rows {
                        let r0 = row.row_number - 1;
                        if r0 < m.start_row as i64 || r0 > m.end_row as i64 {
                            continue;
                        }
                        if row.row_number == anchor_row && f.source_index == m.start_col as usize {
                            continue;
                        }
                        let applies = match direction.as_str() {
                            "down" => f.source_index == m.start_col as usize,
                            "right" => r0 == m.start_row as i64,
                            _ => true,
                        };
                        if !applies {
                            continue;
                        }
                        if let Some(cells) = row.value.as_array_mut() {
                            if cells.get(f.source_index).is_none() {
                                while cells.len() <= f.source_index {
                                    cells.push(Value::Null);
                                }
                            }
                            if cells.get(f.source_index).is_none_or(|v| {
                                v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty())
                            }) {
                                cells[f.source_index] = anchor.clone();
                                count += 1;
                            }
                        }
                    }
                    if count > 0 {
                        filled_issues.push(
                            Issue::info(
                                "merged_cells_filled",
                                format!("fill_merged filled {count} covered cells"),
                            )
                            .at(&filename, Some(file_position), Some(&resource_key))
                            .row(
                                m.start_row as i64 + 1,
                                Some(&f.source_name),
                                Some(json!({"range": m.a1(), "filled": count})),
                            ),
                        );
                    }
                }
            }
            resource_issues.extend(filled_issues);
            // Rows retained only because they intersect a merged range are dropped
            // again when no fill_merged transform made them non-empty.
            if dialect.skip_empty_rows {
                parsed.rows.retain(|row| {
                    !row.value.as_array().is_some_and(|cells| {
                        cells
                            .iter()
                            .all(|v| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()))
                    })
                });
            }
        }
        // Preview row limit (data rows; header excluded, after fill_merged).
        if out.rows_read + parsed.rows.len() > limits.max_rows {
            out.limit_exceeded = true;
            out.limit_detail = Some(format!(
                "rows: {} > {}",
                out.rows_read + parsed.rows.len(),
                limits.max_rows
            ));
            out.issues.clear();
            return out;
        }
        out.rows_read += parsed.rows.len();
        // Primary/unique keys.
        let mut primary_fields: Vec<Field> = Vec::new();
        let mut primary_keys_set: HashSet<String> = HashSet::new();
        let primary_key_names = schema.primary_key.clone().unwrap_or_default();
        for name in &primary_key_names {
            if let Some(f) = resolve_field_name(name, &schema.fields) {
                primary_fields.push(f.clone());
            } else {
                resource_issues.push(
                    Issue::error(
                        "resource_schema_invalid",
                        format!("primary_key field {name} is not mapped"),
                    )
                    .at(&filename, Some(file_position), Some(&resource_key)),
                );
            }
        }
        let mut unique_specs: Vec<Vec<Field>> = Vec::new();
        for names in &schema.unique_keys {
            let mut fields = Vec::new();
            for n in names {
                if let Some(f) = resolve_field_name(n, &schema.fields) {
                    fields.push(f.clone());
                } else {
                    resource_issues.push(
                        Issue::error(
                            "resource_schema_invalid",
                            format!("unique_keys field {n} is not mapped"),
                        )
                        .at(
                            &filename,
                            Some(file_position),
                            Some(&resource_key),
                        ),
                    );
                }
            }
            if !fields.is_empty() {
                unique_specs.push(fields);
            }
        }
        let mut seen_unique_fields: HashMap<String, HashMap<String, i64>> = HashMap::new();
        let mut seen_unique_keys: Vec<HashSet<String>> = vec![HashSet::new(); unique_specs.len()];
        let mut records = Vec::new();
        let mut canonical_targets = Vec::new();
        let rows_total = parsed.rows.len();
        let mut row_errors = 0usize;
        let fields = schema.fields.clone();
        // Recognized mapped targets without a store column in this role are still
        // reported explicitly (never silently dropped).
        if role == Role::BusinessRules && fields.iter().any(|f| f.target == "review_status") {
            let mut i = Issue::warning(
                "field_not_applicable",
                "field review_status is recognized but not persisted for business rules",
            )
            .at(&filename, Some(file_position), Some(&resource_key));
            i.column_name = Some("review_status".into());
            resource_issues.push(i);
        }
        // Unrecognized JSON top-level fields -> aggregate field_not_persisted warning.
        if parsed.is_objects && !parsed.rows.is_empty() {
            let mut recognized_roots: HashSet<String> = fields
                .iter()
                .filter_map(|f| f.source_name.split('.').next().map(str::to_string))
                .collect();
            if role == Role::BusinessRules {
                recognized_roots.insert("expected_matches".into());
            }
            let mut reported: BTreeSet<String> = BTreeSet::new();
            for row in &parsed.rows {
                if let Some(obj) = row.value.as_object() {
                    for key in obj.keys() {
                        if !recognized_roots.contains(key) && reported.insert(key.clone()) {
                            let mut i = Issue::warning(
                                "field_not_persisted",
                                format!("field {key} is not persisted by the import contract"),
                            )
                            .at(
                                &filename,
                                Some(file_position),
                                Some(&resource_key),
                            );
                            i.column_name = Some(key.clone());
                            resource_issues.push(i);
                        }
                    }
                }
            }
        }
        for row in &parsed.rows {
            let issues_before = resource_issues
                .iter()
                .filter(|i| i.severity == Severity::Error)
                .count();
            let mut targets: Map<String, Value> = Map::new();
            let mut qualifiers_map: Map<String, Value> = Map::new();
            let mut evidence_map: Map<String, Value> = Map::new();
            let mut field_values: HashMap<String, Value> = HashMap::new();
            for f in &fields {
                let raw = row_field_value(row, f, &parsed);
                let missing = is_missing(raw.as_ref(), &f.missing_values)
                    && !f
                        .transform
                        .list()
                        .iter()
                        .any(|t| matches!(t, Transform::Constant { .. }));
                let transformed = match apply_transforms(
                    raw.as_ref(),
                    f,
                    &filename,
                    file_position,
                    &resource_key,
                    row.row_number,
                ) {
                    Ok(v) => v,
                    Err(mut i) => {
                        if i.sheet_name.is_none() {
                            i.sheet_name = cfg.sheet_name.clone();
                        }
                        resource_issues.push(i);
                        continue;
                    }
                };
                let effective_missing = if missing { None } else { transformed };
                if effective_missing.is_none() {
                    if f.required {
                        resource_issues.push(
                            Issue::error(
                                "missing_required_field",
                                format!("required field {} is missing", f.target),
                            )
                            .at(&filename, Some(file_position), Some(&resource_key))
                            .row(
                                row.row_number,
                                Some(&f.source_name),
                                None,
                            ),
                        );
                    }
                    continue;
                }
                let coerced = match coerce_value(
                    effective_missing,
                    f.field_type,
                    f,
                    &filename,
                    file_position,
                    &resource_key,
                    row.row_number,
                ) {
                    Ok(v) => v,
                    Err(mut i) => {
                        if i.sheet_name.is_none() {
                            i.sheet_name = cfg.sheet_name.clone();
                        }
                        resource_issues.push(i);
                        continue;
                    }
                };
                let seen = seen_unique_fields.entry(f.target.clone()).or_default();
                if let Err(mut i) = check_constraints(
                    coerced.as_ref(),
                    f,
                    seen,
                    &filename,
                    file_position,
                    &resource_key,
                    row.row_number,
                ) {
                    if i.sheet_name.is_none() {
                        i.sheet_name = cfg.sheet_name.clone();
                    }
                    resource_issues.push(i);
                    continue;
                }
                if let Some(val) = coerced.clone() {
                    field_values.insert(f.target.clone(), val.clone());
                    if let Some(rest) = f.target.strip_prefix("qualifiers.") {
                        merge_scalar_entry(
                            &mut qualifiers_map,
                            "qualifiers",
                            rest,
                            &val,
                            &filename,
                            file_position,
                            &resource_key,
                            row.row_number,
                            Some(&f.source_name),
                            &mut resource_issues,
                        );
                    } else if let Some(rest) = f.target.strip_prefix("evidence.") {
                        merge_scalar_entry(
                            &mut evidence_map,
                            "evidence",
                            rest,
                            &val,
                            &filename,
                            file_position,
                            &resource_key,
                            row.row_number,
                            Some(&f.source_name),
                            &mut resource_issues,
                        );
                    } else if f.target == "qualifiers"
                        && matches!(role, Role::RelationFacts | Role::AttributeFacts)
                    {
                        merge_scalar_object(
                            &mut qualifiers_map,
                            "qualifiers",
                            &val,
                            &filename,
                            file_position,
                            &resource_key,
                            row.row_number,
                            Some(&f.source_name),
                            &mut resource_issues,
                        );
                    } else if f.target == "evidence"
                        && matches!(role, Role::RelationFacts | Role::AttributeFacts)
                    {
                        merge_scalar_object(
                            &mut evidence_map,
                            "evidence",
                            &val,
                            &filename,
                            file_position,
                            &resource_key,
                            row.row_number,
                            Some(&f.source_name),
                            &mut resource_issues,
                        );
                    } else {
                        targets.entry(f.target.clone()).or_insert(val);
                    }
                }
            }
            if role == Role::RelationFacts {
                if let Some(value) = targets.get("value").filter(|v| !v.is_null()) {
                    if targets.get("object").is_some_and(|v| {
                        v.as_str().is_some_and(|s| !s.trim().is_empty()) && !v.is_null()
                    }) {
                        let mut i = Issue::warning(
                            "field_not_applicable",
                            "value is not applicable to a relation fact that carries an object",
                        )
                        .at(&filename, Some(file_position), Some(&resource_key))
                        .row(
                            row.row_number,
                            Some("value"),
                            Some(value.clone()),
                        );
                        if i.sheet_name.is_none() {
                            i.sheet_name = cfg.sheet_name.clone();
                        }
                        resource_issues.push(i);
                    }
                }
            }
            // mapping constants / defaults for absent targets
            for (k, v) in &mapping.constants {
                if let Some(rest) = k.strip_prefix("qualifiers.") {
                    if !v.is_null() && !qualifiers_map.contains_key(rest) {
                        merge_scalar_entry(
                            &mut qualifiers_map,
                            "qualifiers",
                            rest,
                            v,
                            &filename,
                            file_position,
                            &resource_key,
                            row.row_number,
                            Some(k),
                            &mut resource_issues,
                        );
                    }
                } else if let Some(rest) = k.strip_prefix("evidence.") {
                    if !v.is_null() && !evidence_map.contains_key(rest) {
                        merge_scalar_entry(
                            &mut evidence_map,
                            "evidence",
                            rest,
                            v,
                            &filename,
                            file_position,
                            &resource_key,
                            row.row_number,
                            Some(k),
                            &mut resource_issues,
                        );
                    }
                } else if targets.get(k).is_none_or(Value::is_null) {
                    targets.insert(k.clone(), v.clone());
                }
            }
            if let Some(map) = mapping
                .qualifiers
                .get("defaults")
                .and_then(Value::as_object)
            {
                for (k, v) in map {
                    if !qualifiers_map.contains_key(k) {
                        merge_scalar_entry(
                            &mut qualifiers_map,
                            "qualifiers",
                            k,
                            v,
                            &filename,
                            file_position,
                            &resource_key,
                            row.row_number,
                            None,
                            &mut resource_issues,
                        );
                    }
                }
            }
            // Primary key check / value
            let mut pk_values = Vec::new();
            let mut pk_missing = false;
            if !primary_fields.is_empty() {
                for f in &primary_fields {
                    let v = field_values.get(&f.target).cloned();
                    if v.as_ref().is_none_or(Value::is_null) {
                        pk_missing = true;
                    } else if let Some(v) = v {
                        pk_values.push(v);
                    }
                }
                if pk_missing {
                    resource_issues.push(
                        Issue::error("primary_key_missing", "primary key component is missing")
                            .at(&filename, Some(file_position), Some(&resource_key))
                            .row(row.row_number, None, None),
                    );
                } else {
                    let key = if pk_values.len() == 1 {
                        scalar_text(&pk_values[0]).unwrap_or_default()
                    } else {
                        canonical_json(&Value::Array(
                            pk_values
                                .iter()
                                .map(|v| Value::String(scalar_text(v).unwrap_or_default()))
                                .collect(),
                        ))
                    };
                    if let Some(prev) = primary_keys_set.get(&key) {
                        let _ = prev;
                        resource_issues.push(
                            Issue::error("duplicate_primary_key", "duplicate primary key")
                                .at(&filename, Some(file_position), Some(&resource_key))
                                .row(row.row_number, None, Some(Value::String(key))),
                        );
                    } else {
                        primary_keys_set.insert(key);
                    }
                }
            }
            // composite unique keys
            for (i, spec) in unique_specs.iter().enumerate() {
                let vals: Vec<String> = spec
                    .iter()
                    .map(|f| {
                        field_values
                            .get(&f.target)
                            .map(|v| scalar_text(v).unwrap_or_default())
                            .unwrap_or_default()
                    })
                    .collect();
                if vals.iter().any(|v| v.is_empty()) {
                    continue;
                }
                let key =
                    canonical_json(&Value::Array(vals.into_iter().map(Value::String).collect()));
                if seen_unique_keys[i].contains(&key) {
                    resource_issues.push(
                        Issue::error("constraint_unique_violation", "duplicate unique key")
                            .at(&filename, Some(file_position), Some(&resource_key))
                            .row(row.row_number, None, Some(Value::String(key))),
                    );
                } else {
                    seen_unique_keys[i].insert(key);
                }
            }
            let qualifiers_value = Value::Object(qualifiers_map);
            let qualifiers = normalize_scalar_map(
                Some(&qualifiers_value),
                "qualifiers",
                &filename,
                file_position,
                &resource_key,
                row.row_number,
                &mut resource_issues,
            );
            let evidence_value = Value::Object(evidence_map);
            let evidence = normalize_scalar_map(
                Some(&evidence_value),
                "evidence",
                &filename,
                file_position,
                &resource_key,
                row.row_number,
                &mut resource_issues,
            );
            let record = canonical_record(
                role,
                &targets,
                qualifiers,
                evidence,
                &filename,
                file_position,
                &resource_key,
                row.row_number,
                &mut resource_issues,
            );
            let errors_added = resource_issues
                .iter()
                .filter(|i| i.severity == Severity::Error)
                .count()
                > issues_before;
            if errors_added {
                row_errors += 1;
                continue;
            }
            if let Some(record) = record {
                let pk_override = if pk_values.len() == 1 {
                    scalar_text(&pk_values[0])
                } else if !pk_values.is_empty() {
                    Some(canonical_json(&Value::Array(
                        pk_values
                            .iter()
                            .map(|v| Value::String(scalar_text(v).unwrap_or_default()))
                            .collect(),
                    )))
                } else {
                    None
                };
                let record_key = record_key(role, &record, pk_override.as_deref());
                let content_sha256 = canonical_sha256(&record);
                let expected_matches = parsed
                    .is_objects
                    .then(|| {
                        row.value
                            .as_object()
                            .and_then(|o| o.get("expected_matches"))
                            .and_then(Value::as_u64)
                    })
                    .flatten();
                records.push(CanonicalRecord {
                    role,
                    row_number: row.row_number,
                    record_key,
                    content_sha256,
                    record,
                    expected_matches,
                });
                canonical_targets.push((row.row_number, targets));
            }
        }
        if rows_total == 0
            && !resource_issues
                .iter()
                .any(|i| i.severity == Severity::Error)
        {
            let mut i = if cfg.sheet_name.is_some() {
                Issue::warning("sheet_empty", "worksheet contains no data rows")
            } else {
                Issue::warning("empty_resource", "resource contains no data rows")
            }
            .at(&filename, Some(file_position), Some(&resource_key));
            i.sheet_name = cfg.sheet_name.clone();
            resource_issues.push(i);
        }
        for mut i in resource_issues.iter().cloned() {
            if i.sheet_name.is_none() {
                i.sheet_name = cfg.sheet_name.clone();
            }
            out.issues.push(i);
        }
        extras.push(ResourceExtras {
            index: out.resources.len(),
            canonical_targets,
            schema_fields: fields.clone(),
        });
        out.resources.push(ValidatedResource {
            filename,
            file_position,
            resource_key,
            role: Some(role),
            ignored: false,
            row_count: rows_total,
            stats: RecordStats {
                rows_read: rows_total,
                records: records.len(),
                errors: row_errors,
            },
            records,
        });
    }

    // Multiple resources mapped to the same role: schema compatibility signature.
    type RoleSignature = (
        String,
        String,
        BTreeSet<(String, String, bool)>,
        Vec<String>,
    );
    let mut role_sigs: HashMap<Role, RoleSignature> = HashMap::new();
    for res in out.resources.iter() {
        if res.ignored {
            continue;
        }
        let Some(role) = res.role else { continue };
        let cfg = resources
            .iter()
            .find(|r| r.filename == res.filename && r.resource_key == res.resource_key);
        let Some(cfg) = cfg else { continue };
        let schema = cfg.schema().unwrap_or_default();
        // Resources whose schema was auto-derived from headers (hidden/selected sheets
        // or unmapped tables) join the role stream after the explicit ones; skip them
        // in the mapped-schema compatibility signature.
        if schema.fields.is_empty() {
            continue;
        }
        let sig: BTreeSet<(String, String, bool)> = schema
            .fields
            .iter()
            .map(|f| (f.target.clone(), format!("{:?}", f.field_type), f.required))
            .collect();
        let pk = schema.primary_key.clone().unwrap_or_default();
        let label = format!("{}#{}", res.filename, res.resource_key);
        if let Some((sig0, pk0, _s, labels)) = role_sigs.get_mut(&role) {
            if *sig0 != format!("{:?}", sig) || *pk0 != format!("{:?}", pk) {
                out.issues.push(
                    Issue::error(
                        "multi_sheet_schema_incompatible",
                        format!(
                            "resources {} and {} map to role {} with different mapped schemas",
                            labels.join(", "),
                            label,
                            role
                        ),
                    )
                    .at(
                        &res.filename,
                        Some(res.file_position),
                        Some(&res.resource_key),
                    ),
                );
            }
            labels.push(label);
        } else {
            role_sigs.insert(
                role,
                (format!("{:?}", sig), format!("{:?}", pk), sig, vec![label]),
            );
        }
    }
    // Cross-resource foreign keys (run scope).
    for cfg in resources.iter().filter(|r| !r.ignored) {
        let Some(role) = cfg.role else { continue };
        let schema = cfg.schema().unwrap_or_default();
        if schema.foreign_keys.is_empty() {
            continue;
        }
        let Some(source_idx) = out
            .resources
            .iter()
            .position(|r| r.filename == cfg.filename && r.resource_key == cfg.resource_key)
        else {
            continue;
        };
        let source_extras_idx = extras.iter().position(|e| e.index == source_idx);
        for fk in &schema.foreign_keys {
            let target_idx = out.resources.iter().position(|r| {
                !r.ignored
                    && r.filename == fk.reference.filename
                    && r.resource_key == fk.reference.resource_key
            });
            let Some(target_idx) = target_idx else {
                out.issues.push(
                    Issue::error(
                        "foreign_key_reference_invalid",
                        format!(
                            "foreign key target {}#{} not found in run",
                            fk.reference.filename, fk.reference.resource_key
                        ),
                    )
                    .at(
                        &cfg.filename,
                        Some(source_idx as i32),
                        Some(&cfg.resource_key),
                    ),
                );
                continue;
            };
            let Some(target_extras) = extras.iter().find(|e| e.index == target_idx) else {
                continue;
            };
            let target_fields: Vec<Field> = fk
                .reference
                .fields
                .iter()
                .filter_map(|n| resolve_field_name(n, &target_extras.schema_fields).cloned())
                .collect();
            if target_fields.len() != fk.reference.fields.len() || target_fields.is_empty() {
                out.issues.push(
                    Issue::error(
                        "foreign_key_reference_invalid",
                        "foreign key target fields are not mapped",
                    )
                    .at(
                        &cfg.filename,
                        Some(cfg.file_position.unwrap_or(0)),
                        Some(&cfg.resource_key),
                    ),
                );
                continue;
            }
            let mut target_values: HashSet<String> = target_extras
                .canonical_targets
                .iter()
                .filter_map(|(_, targets)| {
                    let vals: Vec<String> = target_fields
                        .iter()
                        .map(|f| {
                            targets
                                .get(&f.target)
                                .map(|v| scalar_text(v).unwrap_or_default())
                                .unwrap_or_default()
                        })
                        .collect();
                    if vals.iter().any(|v| v.is_empty()) {
                        None
                    } else {
                        Some(canonical_json(&Value::Array(
                            vals.into_iter().map(Value::String).collect(),
                        )))
                    }
                })
                .collect();
            if fk.reference.scope == "kb" {
                if let Some(extra) = kb_foreign_lookups.get(&(
                    fk.reference.filename.clone(),
                    fk.reference.resource_key.clone(),
                    fk.reference.fields.clone(),
                )) {
                    target_values.extend(extra.iter().cloned());
                }
            }
            let source_fields: Vec<Field> = fk
                .fields
                .iter()
                .filter_map(|n| resolve_field_name(n, &schema.fields).cloned())
                .collect();
            if source_fields.len() != fk.fields.len() {
                out.issues.push(
                    Issue::error(
                        "foreign_key_reference_invalid",
                        "foreign key source fields are not mapped",
                    )
                    .at(
                        &cfg.filename,
                        Some(cfg.file_position.unwrap_or(0)),
                        Some(&cfg.resource_key),
                    ),
                );
                continue;
            }
            if let Some(source_extras) = source_extras_idx.and_then(|i| extras.get(i)) {
                for (row_number, targets) in &source_extras.canonical_targets {
                    let vals: Vec<String> = source_fields
                        .iter()
                        .map(|f| {
                            targets
                                .get(&f.target)
                                .map(|v| scalar_text(v).unwrap_or_default())
                                .unwrap_or_default()
                        })
                        .collect();
                    if vals.iter().any(|v| v.is_empty()) {
                        out.issues.push(
                            Issue::error("foreign_key_missing", "foreign key value is missing")
                                .at(
                                    &cfg.filename,
                                    Some(cfg.file_position.unwrap_or(0)),
                                    Some(&cfg.resource_key),
                                )
                                .row(*row_number, None, None),
                        );
                        continue;
                    }
                    let key = canonical_json(&Value::Array(
                        vals.into_iter().map(Value::String).collect(),
                    ));
                    if !target_values.contains(&key) {
                        out.issues.push(
                            Issue::error(
                                "foreign_key_missing",
                                "foreign key reference has no matching target row",
                            )
                            .at(
                                &cfg.filename,
                                Some(cfg.file_position.unwrap_or(0)),
                                Some(&cfg.resource_key),
                            )
                            .row(
                                *row_number,
                                None,
                                Some(Value::String(key)),
                            ),
                        );
                    }
                }
            }
            let _ = role;
        }
    }
    out
}
