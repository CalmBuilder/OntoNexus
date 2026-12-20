//! Conflict groups are computed before pagination, within one purpose, scope and selection.
//! Freeze the relevant cardinality flags so historical replay does not read today's ontology.
use crate::knowledge_reviews::{Context, Item};
use ontonexus_core::AppResult;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgConnection;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub(crate) fn simulated(s: &str) -> bool {
    s.trim_start()
        .to_ascii_uppercase()
        .starts_with("SIMULATION:")
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Checks {
    functional: BTreeSet<String>,
    inverse: BTreeSet<String>,
    // Only categorical predicates declared by the frozen decision policy are
    // single-valued. Older snapshots did not enforce this constraint.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    categories: BTreeSet<String>,
}

impl Checks {
    fn for_policy(policy: &Value) -> Self {
        let mut checks = Self::default();
        let decision = &policy["decision"];
        if matches!(
            decision["schema"].as_str(),
            Some("typed.v1" | "candidates.v1")
        ) {
            if let Some(units) = decision["units"].as_object() {
                for (predicate, unit) in units {
                    if unit
                        .as_str()
                        .is_some_and(|u| matches!(u, "bool" | "state_v1") || u.starts_with("enum_"))
                    {
                        checks.categories.insert(predicate.clone());
                    }
                }
            }
        }
        checks
    }

    pub(crate) async fn load(
        conn: &mut PgConnection,
        kb: Uuid,
        items: &[Item],
        policy: &Value,
    ) -> AppResult<Self> {
        let ids: BTreeSet<_> = items
            .iter()
            .filter_map(|i| i.target["predicate"].as_str())
            .collect();
        let mut checks = Checks::for_policy(policy);
        for (id, forward, inverse) in sqlx::query_as::<_, (String, bool, bool)>(
            "SELECT id::text,functional,inverse_functional FROM relation_types
             WHERE kb_id=$1 AND (functional OR inverse_functional)",
        )
        .bind(kb)
        .fetch_all(conn)
        .await?
        {
            if ids.contains(id.as_str()) {
                if forward {
                    checks.functional.insert(id.clone());
                }
                if inverse {
                    checks.inverse.insert(id);
                }
            }
        }
        Ok(checks)
    }

    pub(crate) fn warnings(&self, c: &Context, policy: &Value, items: &[Item]) -> Vec<Value> {
        let mut warnings = Vec::new();
        if simulated(&c.purpose)
            || simulated(&c.scope)
            || policy["signoff"].as_str().is_some_and(simulated)
        {
            warnings.push(json!({"code":"simulation_only"}));
        }
        // One entry per source, including pending alternatives. An explicit refusal
        // or withdrawal is scoped to that source version and recorded in reviews.
        let mut groups: BTreeMap<String, BTreeMap<String, Vec<&str>>> = BTreeMap::new();
        for item in items {
            if !matches!(item.state.as_str(), "pending" | "approved") {
                continue;
            }
            let t = &item.target;
            let (Some(subject), Some(predicate)) = (t["subject"].as_str(), t["predicate"].as_str())
            else {
                continue;
            };
            let object = t["object"].as_str();
            let single_attribute = t["kind"] == "attribute_fact"
                && (t["datatype"] == "number" || self.categories.contains(predicate));
            let mut add = |key: String, value: String| {
                groups
                    .entry(key)
                    .or_default()
                    .entry(value)
                    .or_default()
                    .push(&item.target_sha256);
            };
            if single_attribute || self.functional.contains(predicate) {
                let value = match object {
                    Some(id) => id.to_owned(),
                    None => {
                        let v = &t["value"]["value"];
                        let repr = v.to_string();
                        let scalar = if v.is_number() {
                            repr.strip_suffix(".0").unwrap_or(&repr)
                        } else {
                            &repr
                        };
                        format!("{}:{}", t["unit"], scalar)
                    }
                };
                add(format!("subject:{subject}:{predicate}"), value);
            }
            if let Some(id) = object.filter(|_| self.inverse.contains(predicate)) {
                add(format!("object:{id}:{predicate}"), subject.to_owned());
            }
        }
        for (key, values) in groups {
            if values.len() > 1 {
                let sources: Vec<_> = values.into_values().flatten().collect();
                warnings.push(json!({"code":"knowledge_conflict","key":key,"sources":sources}));
            }
        }
        warnings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, subject: &str, object: &str) -> Item {
        serde_json::from_value(json!({
            "target_sha256":id,"state":"approved","review":null,
            "target":{"kind":"relation_fact","subject":subject,"object":object,"predicate":"p"}
        }))
        .unwrap()
    }

    fn warnings(checks: &Checks, items: &[Item]) -> Vec<Value> {
        let context = serde_json::from_value(json!({"purpose":"qa","scope":"fixture"})).unwrap();
        checks.warnings(&context, &Value::Null, items)
    }

    #[test]
    fn typed_conflicts_block_unresolved_alternatives_only_for_configured_fields() {
        let context = serde_json::from_value(json!({"purpose":"qa","scope":"fixture"})).unwrap();
        for (kind, unit, first, second) in [
            ("bool", "bool", json!(false), json!(true)),
            ("text", "state_v1", json!("running"), json!("fault")),
        ] {
            let mut items = [item("one", "s", "a"), item("two", "s", "b")];
            for i in &mut items {
                i.target = json!({"kind":"attribute_fact","subject":"s","predicate":"p","datatype":kind,
                    "unit":unit,"value":{"value":first}});
            }
            let policy = json!({"decision":{"schema":"typed.v1","units":{"p":unit}}});
            let checks = Checks::for_policy(&policy);
            items[1].state = "pending".into();
            assert!(checks.warnings(&context, &policy, &items).is_empty());
            items[1].target["value"]["value"] = second;
            let legacy: Checks =
                serde_json::from_value(json!({"functional":[],"inverse":[]})).unwrap();
            assert!(legacy.warnings(&context, &policy, &items).is_empty());
            assert!(Checks::for_policy(&Value::Null)
                .warnings(&context, &Value::Null, &items)
                .is_empty());
            let other = json!({"decision":{"schema":"typed.v1","units":{"other":unit}}});
            assert!(Checks::for_policy(&other)
                .warnings(&context, &other, &items)
                .is_empty());
            let warning = checks.warnings(&context, &policy, &items);
            assert_eq!(warning.len(), 1, "{kind}");
            assert_eq!(warning[0]["code"], "knowledge_conflict");
            assert_eq!(warning[0]["sources"].as_array().unwrap().len(), 2);
            let frozen: Checks = serde_json::from_value(json!(&checks)).unwrap();
            assert_eq!(frozen.warnings(&context, &policy, &items), warning);
            items[1].state = "rejected".into();
            assert!(checks.warnings(&context, &policy, &items).is_empty());
        }
    }

    #[test]
    fn only_declared_relationship_constraints_conflict() {
        let mut checks = Checks::default();
        let mut items = [
            item("one", "s", "a"),
            item("two", "s", "b"),
            item("three", "t", "b"),
        ];
        assert!(warnings(&checks, &items).is_empty());
        checks.functional.insert("p".into());
        checks.inverse.insert("p".into());
        let found = warnings(&checks, &items);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0]["sources"], json!(["two", "three"]));
        assert_eq!(found[1]["sources"], json!(["one", "two"]));
        items[1].state = "pending".into();
        assert_eq!(warnings(&checks, &items), found);
        for state in ["expired", "rejected", "inactive", "revoked"] {
            items[1].state = state.into();
            assert!(warnings(&checks, &items).is_empty());
        }
    }

    #[test]
    fn numeric_agreement_and_simulation_marker() {
        let checks = Checks::default();
        let mut items = [item("one", "s", "a"), item("two", "s", "b")];
        for i in &mut items {
            i.target = json!({"kind":"attribute_fact","subject":"s","predicate":"p","unit":"g","datatype":"number","value":{"value":3}});
        }
        items[1].target["value"]["value"] = json!(3.0);
        assert!(warnings(&checks, &items).is_empty());
        items[1].target["value"]["value"] = json!(3.01);
        assert_eq!(warnings(&checks, &items).len(), 1);
        items[1].target["subject"] = json!("other");
        assert!(warnings(&checks, &items).is_empty());
        assert!(simulated("  Simulation:demo"));
        assert!(!simulated("ordinary"));
    }
}
