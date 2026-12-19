//! Translate one review-only rule to the standard mapped import format. No write,
//! approval or data connector. Every field starts as an unknown virtual sample.
use super::*;
use crate::knowledge_reviews::{conflict, field};
use ontonexus_reason::decision::Finding;
use std::collections::{BTreeMap, BTreeSet};

const PREFIX: &str = "review-only.v1:";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pack {
    version: String,
    scope: String,
    review: String,
    minimum_age: Option<u8>,
    sources: BTreeMap<String, (String, String)>,
    rules: Vec<Spec>,
}
#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    id: String,
    source: String,
    action: String,
    when: BTreeMap<String, String>,
    unless: BTreeMap<String, String>,
    window: String,
    text: String,
}
fn invalid() -> AppError {
    AppError::Validation("Invalid review package, fields or validity interval".into())
}
fn token(s: &str) -> bool {
    field(s, 48)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
pub(super) fn prepare(
    raw: Value,
    id: &str,
    from: DateTime<Utc>,
    until: DateTime<Utc>,
) -> AppResult<Value> {
    let digest = ontonexus_ingest::structured::canonical_sha256(&raw);
    let pack: Pack = serde_json::from_value(raw).map_err(|_| invalid())?;
    let ids: BTreeSet<_> = pack.rules.iter().map(|r| &r.id).collect();
    if pack.scope != "offline_review_only"
        || pack.review != "simulated"
        || !token(&pack.version)
        || pack
            .minimum_age
            .is_some_and(|age| !(1..=120).contains(&age))
        || from >= until
        || ids.len() != pack.rules.len()
    {
        return Err(invalid());
    }
    let r = pack.rules.iter().find(|r| r.id == id).ok_or_else(invalid)?;
    let (url, locator) = pack.sources.get(&r.source).ok_or_else(invalid)?;
    if !token(id)
        || !token(&r.action)
        || !token(&r.source)
        || !field(&r.text, 1000)
        || !field(locator, 512)
        || !field(url, 1024)
        || !url::Url::parse(url).is_ok_and(|u| {
            u.scheme() == "https"
                && u.has_host()
                && u.username().is_empty()
                && u.password().is_none()
        })
        || r.when.is_empty()
        || r.when.len() + r.unless.len() + usize::from(pack.minimum_age.is_some()) > 15
        || r.when.keys().any(|k| r.unless.contains_key(k))
    {
        return Err(invalid());
    }
    let mut gates = Vec::new();
    if let Some(age) = pack.minimum_age {
        gates.push((format!("age_at_least_{age}"), true));
    }
    gates.push((format!("window_{}", r.window), true));
    for (k, v) in &r.when {
        gates.push((format!("is_{k}_{v}"), true));
    }
    for (k, v) in &r.unless {
        if v != "yes" {
            return Err(invalid());
        }
        gates.push((format!("except_{k}"), false));
    }
    let mut keys = BTreeSet::new();
    let mut attrs = vec![
        json!({"key":"review_result","label":"Review","datatype":"text","domains":["review_sample"]}),
    ];
    let mut facts = vec![];
    let mut fields = vec![];
    let mut conditions = vec![];
    for (k, want) in gates {
        if Key::try_from(k.clone()).is_err() || !keys.insert(k.clone()) {
            return Err(invalid());
        }
        fields.push(json!({"source":k,"target":k,"kind":"boolean","unit":"bool","target_unit":"bool","sample":"missing"}));
        attrs.push(
            json!({"key":k,"label":k,"datatype":"bool","unit":"bool","domains":["review_sample"]}),
        );
        conditions.push(json!({"group":0,"predicate":k,"op":"in","operand":[want]}));
        facts.push(json!({"record_id":format!("{id}_{k}"),"subject":"review-mapping","subject_type":"review_sample","attribute":k,
            "phrase":format!("Mapping {k}"),"value":false,"evidence":{"source_url":url,"source_version":pack.version,
            "knowledge_id":id,"locator":locator}}));
    }
    let meta = json!({"version":pack.version,"pack_sha256":digest,"rule":r,"url":url,"locator":locator,
        "minimum_age":pack.minimum_age,"from":from,"until":until});
    let value = format!("{PREFIX}{meta}");
    let bundle = json!({"classes":[{"key":"review_sample","label":"Review sample"}],"attributes":attrs,
        "entities":[{"name":"review-mapping","type_key":"review_sample"}],"attribute_facts":facts,
        "business_rules":[{"rule_key":id,"name":format!("{} · {}",id,pack.version),"description":r.text,
        "subject_type":"review_sample","conditions":conditions,"conclusion":{"kind":"attribute","predicate":"review_result","value":value}}]});
    Ok(json!({"fields":fields,"bundle":bundle,"meta":meta}))
}

// A support assignment may group this check for display, but it can never
// authorize delivery. Freeze reasons in the signed report, not in UI state.
pub(crate) fn constrain(
    value: &Value,
    detail: &mut Value,
    finding: &mut Finding,
    at: Option<DateTime<Utc>>,
) -> AppResult<()> {
    let Some(raw) = value.as_str().and_then(|s| s.strip_prefix(PREFIX)) else {
        return Ok(());
    };
    let meta: Value = serde_json::from_str(raw).map_err(|_| conflict())?;
    // Imported bundles may also be edited outside the template dialog.
    // Reject malformed markers rather than falling back to an ordinary support.
    let _: Spec = serde_json::from_value(meta["rule"].clone()).map_err(|_| conflict())?;
    for key in ["version", "url", "locator", "pack_sha256"] {
        if !meta[key].is_string() {
            return Err(conflict());
        }
    }
    let date = |key: &str| {
        serde_json::from_value::<DateTime<Utc>>(meta[key].clone()).map_err(|_| conflict())
    };
    let (start, end) = (date("from")?, date("until")?);
    if start >= end {
        return Err(conflict());
    }
    let rows = detail["readings"].as_array().ok_or_else(conflict)?;
    let mismatch = |exception: bool| {
        rows.iter().any(|row| {
            row["field"]
                .as_str()
                .is_some_and(|k| k.starts_with("except_") == exception)
                && row["valid"] == true
                && row["value"] == exception
        })
    };
    let reason = if at.is_none() {
        "mapping_only"
    } else if at.is_some_and(|now| now < start) {
        "future"
    } else if at.is_some_and(|now| now >= end) {
        "expired"
    } else if mismatch(false) {
        "outside"
    } else if mismatch(true) {
        "exception"
    } else if detail["status"] == "missing" {
        "missing"
    } else if detail["status"] == "hit" && meta["rule"]["action"] == "hold" {
        "hold"
    } else {
        "review"
    };
    *finding = match reason {
        "missing" => Finding::Missing(detail["missing"].to_string()),
        "hold" => Finding::Prohibit,
        "review" if matches!(finding, Finding::Prohibit) => Finding::Prohibit,
        _ => Finding::Uncertain,
    };
    if matches!(reason, "future" | "expired" | "outside" | "mapping_only") {
        detail["status"] = json!("not_triggered");
    }
    detail["review_only"] = json!({"reason":reason,"meta":meta,"evaluated_at":at});
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generic_package_requires_scoped_simulation_and_valid_clock() {
        let a = "2026-01-01T00:00:00Z".parse().unwrap();
        let b = "2026-02-01T00:00:00Z".parse().unwrap();
        let mut pack = json!({"version":"plant-1","review":"simulated","scope":"offline_review_only",
          "sources":{"manual":["https://example.org/manual","3.2"]},
          "rules":[{"id":"inspection","source":"manual","when":{"motor":"off"},"unless":{"override":"yes"},
          "window":"shift","action":"check","text":"Check service record"}]});
        let out = prepare(pack.clone(), "inspection", a, b).unwrap();
        assert!(out["fields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["sample"] == "missing"));
        assert_eq!(out["fields"].as_array().unwrap().len(), 3);
        let value = &out["bundle"]["business_rules"][0]["conclusion"]["value"];
        for (at, reason) in [
            (None, "mapping_only"),
            (Some(a), "review"),
            (Some(b), "expired"),
        ] {
            let mut detail = json!({"status":"hit","readings":[]});
            let mut result = Finding::Support("candidate".into());
            constrain(value, &mut detail, &mut result, at).unwrap();
            assert_eq!(detail["review_only"]["reason"], reason);
            assert_eq!(result, Finding::Uncertain);
        }
        assert!(prepare(pack.clone(), "inspection", b, a).is_err());
        assert!(prepare(pack.clone(), "other", a, b).is_err());
        pack["review"] = json!("approved");
        assert!(prepare(pack, "inspection", a, b).is_err());
    }
}
