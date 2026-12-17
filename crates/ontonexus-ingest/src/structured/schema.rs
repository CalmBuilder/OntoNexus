//! Role target vocabulary, standard bundle schemas and header-based schema inference.

use super::model::*;
use serde_json::Value;

pub fn target_specs(role: Role) -> &'static [(&'static str, FieldType, bool)] {
    use FieldType::*;
    match role {
        Role::OntologyClasses => &[
            ("key", String, true),
            ("label", String, true),
            ("description", String, false),
            ("parents", Json, false),
        ],
        Role::OntologyRelations => &[
            ("key", String, true),
            ("label", String, true),
            ("kind", String, false),
            ("temporal", String, false),
            ("description", String, false),
            ("domains", Json, false),
            ("ranges", Json, false),
            ("functional", Boolean, false),
            ("inverse_functional", Boolean, false),
            ("is_transitive", Boolean, false),
            ("is_symmetric", Boolean, false),
            ("is_asymmetric", Boolean, false),
            ("is_irreflexive", Boolean, false),
            ("inverse_of", String, false),
            ("sub_property_of", String, false),
            ("qualifiers", StringArray, false),
        ],
        Role::OntologyAttributes => &[
            ("key", String, true),
            ("label", String, true),
            ("datatype", String, true),
            ("unit", String, false),
            ("domains", Json, false),
            ("description", String, false),
        ],
        Role::Entities => &[
            ("record_id", String, false),
            ("external_id", String, false),
            ("name", String, true),
            ("type_key", String, true),
            ("aliases", Json, false),
        ],
        Role::RelationFacts => &[
            ("record_id", String, false),
            ("external_id", String, false),
            ("knowledge_id", String, false),
            ("subject", String, true),
            ("subject_type", String, true),
            ("subject_ref", String, false),
            ("predicate", String, true),
            ("phrase", String, false),
            ("object", String, false),
            ("object_type", String, false),
            ("object_ref", String, false),
            ("value", String, false),
            ("qualifiers", Json, false),
            ("evidence", Json, false),
            ("when", String, false),
            ("ended", String, false),
            ("marks", String, false),
            ("direction", String, false),
        ],
        Role::AttributeFacts => &[
            ("record_id", String, false),
            ("external_id", String, false),
            ("knowledge_id", String, false),
            ("subject", String, true),
            ("subject_type", String, true),
            ("subject_ref", String, false),
            ("attribute", String, true),
            ("phrase", String, false),
            ("value", String, true),
            ("unit", String, false),
            ("qualifiers", Json, false),
            ("evidence", Json, false),
            ("when", String, false),
            ("ended", String, false),
        ],
        Role::BusinessRules => &[
            ("rule_key", String, false),
            ("name", String, true),
            ("description", String, false),
            ("subject_type", String, true),
            ("conditions", Json, true),
            ("conclusion", Json, true),
            ("review_status", String, false),
        ],
    }
}

pub fn target_allowed(role: Role, target: &str) -> bool {
    if target.starts_with("qualifiers.") || target.starts_with("evidence.") {
        return true;
    }
    target_specs(role).iter().any(|(t, _, _)| *t == target)
}

pub fn target_type_required(role: Role, target: &str) -> Option<(FieldType, bool)> {
    target_specs(role)
        .iter()
        .find(|(t, _, _)| *t == target)
        .map(|(_, ty, req)| (*ty, *req))
}

fn normalize_header(h: &str) -> String {
    h.trim().to_ascii_lowercase().replace([' ', '-'], "_")
}

/// Map a table header to a canonical role target if it is a known field/alias.
pub fn target_for_header(role: Role, header: &str) -> Option<(String, FieldType, bool)> {
    let h = normalize_header(header);
    if h.is_empty() {
        return None;
    }
    let h = match h.as_str() {
        "名称" => "name".to_string(),
        "类型键" | "类别键" | "类型" => "type_key".to_string(),
        "记录id" | "记录编号" | "编号" => "record_id".to_string(),
        "主语" | "主体" => "subject".to_string(),
        "主语类型" | "主体类型" => "subject_type".to_string(),
        "谓语" | "谓词" => "predicate".to_string(),
        "名" | "名称 " => "name".to_string(),
        "对象" | "宾语" => "object".to_string(),
        "对象类型" | "宾语类型" => "object_type".to_string(),
        "属性" | "属性键" => "attribute".to_string(),
        "属性值" | "值" => "value".to_string(),
        "单位" => "unit".to_string(),
        "键" => "key".to_string(),
        "标签" => "label".to_string(),
        "说明" | "描述" => "description".to_string(),
        "父类" => "parents".to_string(),
        "规则名" => "name".to_string(),
        "条件" => "conditions".to_string(),
        "结论" => "conclusion".to_string(),
        "短语" => "phrase".to_string(),
        _ => h,
    };
    if let Some(rest) = h.strip_prefix("qualifiers_") {
        if !rest.is_empty() {
            return Some((format!("qualifiers.{rest}"), FieldType::String, false));
        }
    }
    if let Some(rest) = h.strip_prefix("evidence_") {
        if !rest.is_empty() {
            return Some((format!("evidence.{rest}"), FieldType::String, false));
        }
    }
    let alias = match (role, h.as_str()) {
        (Role::OntologyClasses, "parent") => "parents",
        (Role::BusinessRules, "subject_type_key") => "subject_type",
        (Role::RelationFacts, "attribute") if false => "predicate",
        _ => h.as_str(),
    };
    if let Some((target, ty, req)) = target_specs(role).iter().find(|(t, _, _)| *t == alias) {
        return Some((target.to_string(), *ty, *req));
    }
    match role {
        Role::RelationFacts => match alias {
            "relation" | "predicate_id" => Some(("predicate".into(), FieldType::String, true)),
            "subject_graph" => Some(("subject".into(), FieldType::String, true)),
            "subject_name" => Some(("subject".into(), FieldType::String, true)),
            "object_name" => Some(("object".into(), FieldType::String, false)),
            _ => None,
        },
        Role::AttributeFacts => match alias {
            "attribute_key" => Some(("attribute".into(), FieldType::String, true)),
            "attribute_name" => Some(("attribute".into(), FieldType::String, true)),
            "subject_graph" => Some(("subject".into(), FieldType::String, true)),
            _ => None,
        },
        Role::Entities => match alias {
            "record_key" | "id" => Some(("record_id".into(), FieldType::String, false)),
            "type" => Some(("type_key".into(), FieldType::String, true)),
            _ => None,
        },
        Role::BusinessRules => match alias {
            "rule_name" => Some(("name".into(), FieldType::String, true)),
            _ => None,
        },
        Role::OntologyRelations | Role::OntologyAttributes => {
            if alias == "temporal" || alias == "kind" {
                Some((alias.to_string(), FieldType::String, false))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn field_type_for_header(role: Role, header: &str, default: FieldType) -> FieldType {
    let h = normalize_header(header);
    use FieldType::*;
    match h.as_str() {
        "qualifiers" if role == Role::OntologyRelations => StringArray,
        "aliases" | "parents" | "parent" | "domains" | "ranges" | "qualifiers" | "evidence"
        | "conditions" | "conclusion" => Json,
        "functional" | "inverse_functional" | "is_transitive" | "is_symmetric"
        | "is_asymmetric" | "is_irreflexive" => Boolean,
        _ => {
            if h.starts_with("qualifiers.") || h.starts_with("evidence.") {
                String
            } else {
                default
            }
        }
    }
}

/// Build a schema from physical headers and a role. Unrecognized columns are ignored
/// (the user can map them explicitly through PATCH mapping).
pub fn auto_schema(role: Role, headers: &[String]) -> Schema {
    let mut fields = Vec::new();
    for (idx, header) in headers.iter().enumerate() {
        let Some((target, ty, required)) = target_for_header(role, header) else {
            continue;
        };
        let field_type = field_type_for_header(role, header, ty);
        fields.push(Field {
            source_index: idx,
            source_name: header.clone(),
            target,
            field_type,
            required,
            missing_values: vec!["".into()],
            transform: TransformInput::default(),
            constraints: Constraints::default(),
        });
    }
    let primary_key = if fields.iter().any(|f| f.target == "record_id") {
        Some(vec!["record_id".to_string()])
    } else {
        None
    };
    Schema {
        fields,
        primary_key,
        unique_keys: Vec::new(),
        foreign_keys: Vec::new(),
    }
}

fn explicit_field(
    source_index: usize,
    source_name: &str,
    target: &str,
    field_type: FieldType,
    required: bool,
) -> Field {
    Field {
        source_index,
        source_name: source_name.to_string(),
        target: target.to_string(),
        field_type,
        required,
        missing_values: vec!["".into()],
        transform: TransformInput::default(),
        constraints: Constraints::default(),
    }
}

/// Fixed canonical schema for the standard Kangyang/bundle JSON roles.
pub fn standard_schema(role: Role, table: &str) -> Vec<Field> {
    use FieldType::*;
    let mut f = Vec::new();
    let mut push = |name: &str, target: &str, ty: FieldType, req: bool| {
        let idx = f.len();
        f.push(explicit_field(idx, name, target, ty, req));
    };
    match (role, table) {
        (Role::OntologyClasses, _) => {
            push("key", "key", String, true);
            push("label", "label", String, true);
            push("description", "description", String, false);
            push("parents", "parents", Json, false);
        }
        (Role::OntologyRelations, _) => {
            push("key", "key", String, true);
            push("label", "label", String, true);
            push("kind", "kind", String, false);
            push("temporal", "temporal", String, false);
            push("description", "description", String, false);
            push("domains", "domains", Json, false);
            push("ranges", "ranges", Json, false);
            push("functional", "functional", Boolean, false);
            push("inverse_functional", "inverse_functional", Boolean, false);
            push("is_transitive", "is_transitive", Boolean, false);
            push("is_symmetric", "is_symmetric", Boolean, false);
            push("is_asymmetric", "is_asymmetric", Boolean, false);
            push("is_irreflexive", "is_irreflexive", Boolean, false);
            push("inverse_of", "inverse_of", String, false);
            push("sub_property_of", "sub_property_of", String, false);
            push("qualifiers", "qualifiers", StringArray, false);
        }
        (Role::OntologyAttributes, "attribute_defs") => {
            push("key", "key", String, true);
            push("label", "label", String, true);
            push("datatype", "datatype", String, true);
            push("unit", "unit", String, false);
            // `attribute_defs` carries one class key, normalised into domains[0]
            // (coerced specially in validate::coerce_value for this source/target).
            push("subject_type", "domains", Json, false);
            push("description", "description", String, false);
        }
        (Role::OntologyAttributes, _) => {
            push("key", "key", String, true);
            push("label", "label", String, true);
            push("datatype", "datatype", String, true);
            push("unit", "unit", String, false);
            push("domains", "domains", Json, false);
            push("description", "description", String, false);
        }
        (Role::Entities, _) => {
            push("name", "name", String, true);
            push("type_key", "type_key", String, true);
            push("aliases", "aliases", Json, false);
        }
        (Role::RelationFacts, "knowledge_atoms") => {
            push("knowledge_id", "record_id", String, false);
            push("subject.name", "subject", String, true);
            push("subject.type_key", "subject_type", String, true);
            push("predicate", "predicate", String, true);
            push("predicate_label", "phrase", String, false);
            push("object.name", "object", String, false);
            push("object.type_key", "object_type", String, false);
            push("value", "value", String, false);
            push("knowledge_text", "evidence.quote", String, false);
            push("qualifiers", "qualifiers", Json, false);
            push("evidence", "evidence", Json, false);
        }
        (Role::RelationFacts, _) => {
            push("knowledge_id", "record_id", String, false);
            push("subject.name", "subject", String, true);
            push("subject.type_key", "subject_type", String, true);
            push("predicate", "predicate", String, true);
            push("predicate_label", "phrase", String, false);
            push("object.name", "object", String, false);
            push("object.type_key", "object_type", String, false);
            push("value", "value", String, false);
            push("qualifiers", "qualifiers", Json, false);
            push("evidence", "evidence", Json, false);
        }
        (Role::AttributeFacts, "entity_attributes") => {
            push("attribute_id", "record_id", String, false);
            push("subject_graph", "subject", String, false);
            push("subject", "subject", String, false);
            push("subject_type", "subject_type", String, true);
            push("attribute_key", "attribute", String, true);
            push("attribute_label", "phrase", String, false);
            push("value", "value", String, true);
            push("unit", "unit", String, false);
            push("source_name", "evidence.source_name", String, false);
            push("source_url", "evidence.source_url", String, false);
            push("source_version", "evidence.source_version", String, false);
            push("source_locator", "evidence.locator", String, false);
            push("raw_value", "evidence.raw_value", String, false);
            push("knowledge_id", "evidence.knowledge_id", String, false);
        }
        (Role::AttributeFacts, _) => {
            push("attribute_id", "record_id", String, false);
            push("subject_graph", "subject", String, false);
            push("subject", "subject", String, false);
            push("subject_type", "subject_type", String, true);
            push("attribute_key", "attribute", String, true);
            push("attribute_label", "phrase", String, false);
            push("value", "value", String, true);
            push("unit", "unit", String, false);
            push("qualifiers", "qualifiers", Json, false);
            push("evidence", "evidence", Json, false);
        }
        (Role::BusinessRules, _) => {
            push("rule_key", "rule_key", String, false);
            push("name", "name", String, true);
            push("description", "description", String, false);
            push("subject_type_key", "subject_type", String, true);
            push("conditions", "conditions", Json, true);
            push("conclusion", "conclusion", Json, true);
        }
    }
    f
}

pub fn standard_mapping() -> Value {
    serde_json::json!({"version":1,"constants":{},"qualifiers":{},"evidence":{},"options":{}})
}

pub fn infer_role_from_name(name: &str) -> Option<Role> {
    let stem = name.to_ascii_lowercase();
    let stem = stem.rsplit('/').next().unwrap_or(&stem);
    let base = stem.split('.').next().unwrap_or(stem);
    if base.starts_with("attribute_fact") || base.starts_with("entity_attribute") {
        return Some(Role::AttributeFacts);
    }
    if base.starts_with("business_rule") || base.starts_with("rule") {
        return Some(Role::BusinessRules);
    }
    if base.starts_with("relation_fact") || base == "facts" || base == "fact" {
        return Some(Role::RelationFacts);
    }
    if base.starts_with("entit") {
        return Some(Role::Entities);
    }
    if base.starts_with("relation") {
        return Some(Role::OntologyRelations);
    }
    if base.starts_with("attribute") {
        return Some(Role::OntologyAttributes);
    }
    if base.starts_with("class") {
        return Some(Role::OntologyClasses);
    }
    None
}
