//! Canonical record identity, normalization and deterministic hashing.

use super::model::Role;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Same normalization as `ontonexus_store::resolution::normalize_name`: ideographic
/// space to ASCII space, fullwidth ASCII punctuation to halfwidth, collapse whitespace.
pub fn normalize_name(raw: &str) -> String {
    let mapped: String = raw
        .chars()
        .map(|c| match c {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .collect();
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Same as store `fold_markdown_markers` (whole-name `**`/`__`/backtick wrappers).
pub fn fold_markdown_markers(name: &str) -> &str {
    for marker in ["**", "__", "`"] {
        let Some(inner) = name
            .strip_prefix(marker)
            .and_then(|s| s.strip_suffix(marker))
        else {
            continue;
        };
        if inner.is_empty()
            || inner.trim() != inner
            || inner.contains(['*', '`'])
            || (marker != "`"
                && (inner.starts_with('_') || inner.ends_with('_') || inner.contains("__")))
        {
            return name;
        }
        let fold = match marker {
            "__" => !inner.chars().all(|c| c.is_alphanumeric() || c == '_'),
            "`" => {
                (inner.contains('/')
                    || (inner.contains('.') && inner.chars().any(char::is_alphabetic)))
                    && inner.chars().any(char::is_alphanumeric)
                    && !inner.ends_with('.')
                    && inner
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
            }
            _ => true,
        };
        return if fold { inner } else { name };
    }
    name
}

pub fn normalize_entity_name(raw: &str) -> String {
    let normalized = normalize_name(raw);
    fold_markdown_markers(&normalized).to_string()
}

pub fn normalize_key(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

pub fn sorted_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = Map::new();
            for k in keys {
                out.insert(k.clone(), sorted_value(&map[k]));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted_value).collect()),
        other => other.clone(),
    }
}

pub fn canonical_json(value: &Value) -> String {
    serde_json::to_string(&sorted_value(value)).unwrap_or_default()
}

pub fn canonical_sha256(value: &Value) -> String {
    sha256_hex(canonical_json(value).as_bytes())
}

/// SHA-256 over canonical compact JSON (keys sorted) used for mapping_sha.
pub fn value_sha256(value: &Value) -> String {
    canonical_sha256(value)
}

pub fn stringify_key_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        other => canonical_json(other),
    }
}

/// Contract §2.1: mapped primary key -> canonical id field -> role identity -> core hash.
pub fn record_key(role: Role, record: &Value, mapped_primary_key: Option<&str>) -> String {
    if let Some(pk) = mapped_primary_key.filter(|s| !s.trim().is_empty()) {
        return pk.trim().to_string();
    }
    let get_str = |key: &str| -> Option<String> {
        record
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    if matches!(
        role,
        Role::Entities | Role::RelationFacts | Role::AttributeFacts
    ) {
        for key in ["record_id", "external_id", "knowledge_id"] {
            if let Some(v) = get_str(key) {
                return v;
            }
        }
    }
    match role {
        Role::OntologyClasses | Role::OntologyRelations | Role::OntologyAttributes => {
            if let Some(k) = get_str("key") {
                return k;
            }
        }
        Role::BusinessRules => {
            if let Some(k) = get_str("rule_key").or_else(|| get_str("name")) {
                return k;
            }
        }
        _ => {}
    }
    let core = match role {
        Role::Entities => serde_json::json!({
            "name": record.get("name").cloned().unwrap_or(Value::Null),
            "type_key": record.get("type_key").cloned().unwrap_or(Value::Null),
        }),
        Role::RelationFacts => serde_json::json!({
            "subject": record.get("subject").cloned().unwrap_or(Value::Null),
            "subject_type": record.get("subject_type").cloned().unwrap_or(Value::Null),
            "predicate": record.get("predicate").cloned().unwrap_or(Value::Null),
            "phrase": record.get("phrase").cloned().unwrap_or(Value::Null),
            "object": record.get("object").cloned().unwrap_or(Value::Null),
            "object_type": record.get("object_type").cloned().unwrap_or(Value::Null),
            "value": record.get("value").cloned().unwrap_or(Value::Null),
            "when": record.get("when").cloned().unwrap_or(Value::Null),
            "ended": record.get("ended").cloned().unwrap_or(Value::Null),
            "marks": record.get("marks").cloned().unwrap_or(Value::Null),
            "direction": record.get("direction").cloned().unwrap_or(Value::Null),
        }),
        Role::AttributeFacts => serde_json::json!({
            "subject": record.get("subject").cloned().unwrap_or(Value::Null),
            "subject_type": record.get("subject_type").cloned().unwrap_or(Value::Null),
            "attribute": record.get("attribute").cloned().unwrap_or(Value::Null),
            "phrase": record.get("phrase").cloned().unwrap_or(Value::Null),
            "value": record.get("value").cloned().unwrap_or(Value::Null),
            "unit": record.get("unit").cloned().unwrap_or(Value::Null),
            "when": record.get("when").cloned().unwrap_or(Value::Null),
            "ended": record.get("ended").cloned().unwrap_or(Value::Null),
        }),
        _ => record.clone(),
    };
    format!("sha256:{}", canonical_sha256(&core))
}
