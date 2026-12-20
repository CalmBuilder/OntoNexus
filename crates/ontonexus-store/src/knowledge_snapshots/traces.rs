//! Diagnostic only. An unmapped numeric tag never constitutes a prohibition
//! or permission. Only the frozen definition and supported inputs participate.
use super::extensions::choices;
use super::*;
use ontonexus_reason::{
    decision::{decide, Verdict},
    rules::{self, AttrFact, BusinessRule, Conclusion, Condition, Op, Operand, Side},
};
use std::collections::HashMap;

const ENGINE: &str = "numeric-check.v2";

fn uid(v: &Value) -> AppResult<Uuid> {
    v.as_str().and_then(|s| s.parse().ok()).ok_or_else(conflict)
}

const CANDIDATE_ENGINE: &str = "candidate-check.v1";
const TYPED_ENGINE: &str = "typed-check.v1";

fn approved_rule(
    t: &Value,
    typed: bool,
    units: &BTreeMap<Uuid, String>,
    vocabulary: &Value,
) -> Option<BusinessRule> {
    let d = &t["definition"];
    let raw = d["conditions"].as_array()?;
    if raw.is_empty()
        || t["enabled"] != true
        || !d["join_predicate_id"].is_null()
        || d["conclusion"] != "attribute"
    {
        return None;
    }
    let mut conditions = Vec::new();
    for c in raw {
        if Side::parse(c["side"].as_str()?)? != Side::X {
            return None;
        }
        let op = Op::parse(c["op"].as_str()?)?;
        let operand = crate::reasoning::parse_operand(op, Some(&c["operand"]))?;
        let predicate = uid(&c["predicate_id"]).ok()?;
        let unit = units.get(&predicate).map(String::as_str);
        let options = unit.and_then(|u| choices(vocabulary, u));
        if typed && (unit == Some("bool") || options.is_some()) {
            // Check the original JSON before parse_operand can stringify or trim it.
            let allowed = c["operand"].as_array()?;
            if !matches!(op, Op::In | Op::NotIn)
                || !allowed.iter().all(|v| {
                    if unit == Some("bool") {
                        v.is_boolean()
                    } else {
                        options.is_some_and(|values| values.contains(v))
                    }
                })
            {
                return None;
            }
        } else if !matches!(operand, Operand::Num(_) | Operand::Range(..)) {
            return None;
        }
        conditions.push(Condition {
            group: i32::try_from(c["group"].as_i64()?).ok()?,
            side: Side::X,
            predicate,
            op,
            operand,
        });
    }
    Some(BusinessRule {
        id: uid(&t["rule"]).ok()?,
        join_predicate: None,
        conclusion: Conclusion::Attribute {
            predicate: uid(&d["conclude_predicate_id"]).ok()?,
            value: d["conclude_value"].clone(),
        },
        conditions,
    })
}

type Inputs<'a> = BTreeMap<(Uuid, Uuid), (&'a Value, Vec<&'a Value>)>;

fn bound(v: &Value) -> AppResult<Option<i64>> {
    if v.is_null() {
        return Ok(None);
    }
    let date: DateTime<Utc> = serde_json::from_value(v.clone()).map_err(|_| conflict())?;
    Ok(Some(date.timestamp_micros()))
}

struct Evaluation<'a> {
    vocabulary: &'a Value,
    inputs: &'a Inputs<'a>,
    typed: bool,
    profile: Option<&'a ProfileInputs<'a>>,
    units: &'a BTreeMap<Uuid, String>,
}

// The evaluator normally deduplicates equal conclusions across OR groups.
// Evaluate each group separately to retain every independent proof.
fn evaluate(
    subject: Uuid,
    rule: &BusinessRule,
    t: &Value,
    context: &Evaluation<'_>,
    role: Role,
    report: &mut rules::RuleReport,
) -> AppResult<(Value, Finding)> {
    let Evaluation {
        vocabulary,
        inputs,
        typed,
        profile,
        units,
    } = *context;
    let mut groups = BTreeMap::<i32, Vec<Condition>>::new();
    let mut facts = BTreeMap::new();
    let mut spans = HashMap::new();
    let mut readings = Vec::new();
    let mut missing = BTreeSet::new();
    let mut sources = BTreeSet::new();
    for (index, c) in rule.conditions.iter().enumerate() {
        groups.entry(c.group).or_default().push(c.clone());
        let expected = units.get(&c.predicate);
        let mut reading = json!({"condition":t["definition"]["conditions"][index],"expected_unit":expected,"valid":false});
        if let Some(profile) = profile {
            // The approved example supplies ONLY the field mapping. Its number,
            // evidence and validity interval are never a profile observation.
            let anchor = inputs.get(&(subject, c.predicate));
            let key = anchor.and_then(|(t, _)| t["predicate_key"].as_str());
            let sample = key.and_then(|k| profile.fields.get(k));
            let unit = sample.map(|s| s.target_unit);
            let quantity = sample.and_then(|s| s.value);
            let compatible = match (typed, expected.map(String::as_str)) {
                (true, Some("bool")) => "boolean",
                (true, Some(u)) if choices(vocabulary, u).is_some() => "enum",
                _ => "number",
            };
            let issue = if sample.is_none() {
                Some("unmapped")
            } else if unit.is_none()
                || unit != expected.map(String::as_str)
                || anchor.and_then(|(t, _)| t["unit"].as_str()) != unit
            {
                Some("unit_mismatch")
            } else if sample.is_some_and(|s| match s.kind {
                "integer" | "decimal" => compatible != "number",
                kind => kind != compatible,
            }) {
                Some("type_mismatch")
            } else if expected
                .and_then(|u| choices(vocabulary, u))
                .is_some_and(|vs| quantity.is_some_and(|v| !vs.contains(v)))
            {
                Some("type_mismatch")
            } else if quantity.is_none() {
                Some("missing_value")
            } else {
                None
            };
            reading = json!({"condition":reading["condition"],"expected_unit":expected,
                "field":key,"unit":unit,"value":quantity,"issue":issue,"valid":issue.is_none(),
                "mapping_sources":anchor.map(|(_,refs)|refs),"origin":"virtual_profile",
                "input_id":c.predicate});
            if let Some(s) = sample {
                if Some(s.source) != key {
                    reading["source_field"] = json!(s.source);
                }
                if s.kind != "integer" || s.unit != unit {
                    reading["kind"] = json!(s.kind);
                    reading["source_unit"] = json!(s.unit);
                    reading["source_value"] = json!(s.raw);
                }
            }
            if issue.is_none() {
                facts.insert(
                    c.predicate,
                    AttrFact {
                        id: c.predicate,
                        subject: profile.subject,
                        predicate: c.predicate,
                        value: json!(quantity),
                    },
                );
                spans.insert(c.predicate, (None, None));
            }
        } else if let Some((fact, refs)) = inputs.get(&(subject, c.predicate)) {
            let value = &fact["value"]["value"];
            let unit = &fact["unit"];
            let valid_type = if typed {
                match expected.map(String::as_str) {
                    Some("bool") => fact["datatype"] == "bool" && value.is_boolean(),
                    Some(u) if choices(vocabulary, u).is_some() => {
                        fact["datatype"] == "text"
                            && choices(vocabulary, u).is_some_and(|vs| vs.contains(value))
                    }
                    _ => fact["datatype"] == "number" && value.is_number(),
                }
            } else {
                value.is_number()
            };
            let valid = valid_type
                && unit
                    .as_str()
                    .is_some_and(|u| !u.trim().is_empty() && expected.is_none_or(|e| e == u));
            if typed && !valid {
                return Err(conflict());
            }
            reading = json!({"condition":reading["condition"],"expected_unit":expected,"valid":valid,
                "sources":refs,"record_key":fact["key"],"evidence":fact["source_evidence"],"field":fact["predicate_key"],
                "value":value,"unit":unit,"fact":fact["fact"],"from":fact["from"],"until":fact["until"]});
            for sha in refs {
                sources.insert(sha.as_str().ok_or_else(conflict)?);
            }
            if valid {
                let id = uid(&fact["fact"])?;
                facts.insert(
                    c.predicate,
                    AttrFact {
                        id,
                        subject,
                        predicate: c.predicate,
                        value: value.clone(),
                    },
                );
                spans.insert(id, (bound(&fact["from"])?, bound(&fact["until"])?));
            }
        }
        if reading["valid"] != true {
            missing.insert(c.predicate);
        }
        readings.push(reading);
    }
    let facts = facts.into_values().collect::<Vec<_>>();
    let mut proofs = Vec::new();
    let mut premises = BTreeSet::new();
    let mut capped = 0;
    for (group, conditions) in groups {
        let part = BusinessRule {
            conditions,
            id: rule.id,
            conclusion: rule.conclusion.clone(),
            join_predicate: None,
        };
        let (hits, stats) = rules::evaluate(&[part], &facts, &spans, &[]);
        capped += stats.capped;
        for hit in hits {
            premises.extend(hit.premises.iter().copied());
            proofs.push(json!({"group":group,"premises":hit.premises}));
        }
    }
    report.capped += capped;
    let (status, finding) = if !proofs.is_empty() {
        (
            "hit",
            match role {
                Role::Support => {
                    Finding::Support(profile.map_or(subject, |p| p.subject).to_string())
                }
                Role::Prohibit => Finding::Prohibit,
                Role::Review => Finding::Uncertain,
            },
        )
    } else if !missing.is_empty() {
        ("missing", Finding::Missing(json!(missing).to_string()))
    } else if capped > 0 {
        ("truncated", Finding::Uncertain)
    } else {
        ("not_triggered", Finding::NotTriggered)
    };
    let mut detail = readings[0].clone();
    let extra = json!({"rule":rule.id,"name":t["name"],"version":t["version"],"role":role,
        "premises":premises,"proofs":proofs,"sources":sources,"status":status,"readings":readings,"missing":missing});
    detail
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    Ok((detail, finding))
}

pub(crate) struct ProfileInputs<'a> {
    pub subject: Uuid,
    pub fields: BTreeMap<&'a str, crate::virtual_profiles::Measurement<'a>>,
}

pub(super) fn compute(m: &Value) -> AppResult<Value> {
    compute_inner(m, None)
}

pub(crate) fn compute_profile(m: &Value, profile: &ProfileInputs<'_>) -> AppResult<Value> {
    compute_inner(m, Some(profile))
}

fn compute_inner(m: &Value, profile: Option<&ProfileInputs<'_>>) -> AppResult<Value> {
    let plan = plan(m)?;
    let mut groups = None;
    if matches!(plan, Some(DecisionPlan::Candidates { .. }))
        && !plan.as_ref().is_some_and(DecisionPlan::valid)
    {
        return Err(conflict());
    }
    let (effects, units, typed) = match plan {
        Some(DecisionPlan::Candidates {
            effects,
            units,
            constraints,
            ..
        }) => {
            groups = Some(constraints);
            (effects, units, true)
        }
        Some(DecisionPlan::Typed { effects, units }) => (effects, units, true),
        Some(DecisionPlan::Numeric { effects, units }) => (effects, units, false),
        Some(DecisionPlan::Revision { .. }) => return Err(conflict()),
        None => Default::default(),
    };
    let engine = if groups.is_some() {
        CANDIDATE_ENGINE
    } else if typed {
        TYPED_ENGINE
    } else {
        ENGINE
    };
    let configured = !effects.is_empty();
    let required_keys: BTreeSet<_> = m["policy"]["required"]
        .as_array()
        .ok_or_else(conflict)?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let mut inputs = BTreeMap::new();
    let mut mappings = BTreeSet::new();
    let mut rules = Vec::new();
    let mut skipped = Vec::new();
    for item in m["items"].as_array().ok_or_else(conflict)? {
        let t = &item["target"];
        let sha = &item["target_sha256"];
        let is_rule = t["kind"] == "rule";
        if !is_rule && t["kind"] != "attribute_fact" {
            continue;
        }
        let id = uid(if is_rule { &t["rule"] } else { &t["fact"] })?;
        let key = format!("{}:{id}", t["kind"].as_str().ok_or_else(conflict)?);
        if !m["support"][&key]
            .as_array()
            .is_some_and(|a| a.contains(sha))
        {
            if is_rule {
                skipped.push(json!({"rule":id,"reason":"unapproved"}));
            }
            continue;
        }
        if configured && !required_keys.contains(key.as_str()) {
            return Err(conflict());
        }
        if is_rule {
            let Some(rule) = approved_rule(t, typed, &units, &m["vocabulary"]) else {
                skipped.push(json!({"rule":id,"reason":"unsupported"}));
                continue;
            };
            rules.push((rule, t, sha));
        } else {
            let key = (uid(&t["subject"])?, uid(&t["predicate"])?);
            if let Some(sources) = t["source_evidence"].as_array() {
                for source in sources {
                    if let (Some(id), Some(version), Some(url), Some(locator)) = (
                        source["knowledge_id"].as_str(),
                        source["source_version"].as_str(),
                        source["source_url"].as_str(),
                        source["locator"].as_str(),
                    ) {
                        mappings.insert((key.1, id, version, url, locator));
                    }
                }
            }
            let entry = inputs.entry(key).or_insert_with(|| (t, Vec::new()));
            if entry.0["fact"] != t["fact"] {
                return Err(conflict());
            }
            entry.1.push(sha);
        }
    }
    if configured {
        // Two rules can share a fact, never each other's approval for its source.
        for (rule, target, _) in &rules {
            let value = &target["definition"]["conclude_value"];
            if let Some(extension) = extensions::resolve(value) {
                extension.verify(value, rule, &mappings)?;
            }
        }
        let predicates: BTreeSet<_> = rules
            .iter()
            .flat_map(|(r, _, _)| r.conditions.iter().map(|c| c.predicate))
            .collect();
        if !skipped.is_empty()
            || rules.len() != effects.len()
            || inputs.is_empty()
            || rules
                .iter()
                .any(|(_, _, sha)| !sha.as_str().is_some_and(|s| effects.contains_key(s)))
            || predicates.into_iter().ne(units.keys().copied())
        {
            return Err(conflict());
        }
    }
    let names: BTreeMap<_, _> = inputs
        .iter()
        .map(|((subject, _), (t, _))| (*subject, &t["subject_name"]))
        .collect();
    let types: BTreeMap<Uuid, Option<Uuid>> =
        serde_json::from_value(m["rule_subject_types"].clone()).map_err(|_| conflict())?;
    // Only one approved example may define a virtual subject's field map.
    if (profile.is_some() || groups.is_some()) && (!configured || names.len() != 1) {
        return Err(conflict());
    }
    if names.keys().any(|id| !types.contains_key(id)) {
        return Err(conflict());
    }
    if names
        .len()
        .saturating_mul(rules.iter().map(|(r, _, _)| r.conditions.len()).sum())
        > 10000
    {
        return Err(AppError::Validation(
            "At most 10000 subject-condition pairs per preview".into(),
        ));
    }
    let context = Evaluation {
        vocabulary: &m["vocabulary"],
        inputs: &inputs,
        typed,
        profile,
        units: &units,
    };
    let evaluated_at = profile.map(|_| Utc::now());
    let mut rows = Vec::new();
    let mut allowed = Vec::new();
    // Resolve only frozen rule digests, never labels or caller-supplied subsets.
    let by_sha: BTreeMap<_, _> = rules
        .iter()
        .map(|r| (r.2.as_str().unwrap_or_default(), r))
        .collect();
    let mut batches = Vec::new();
    if let Some(groups) = &groups {
        if rules.iter().map(|r| r.0.id).collect::<BTreeSet<_>>().len() != rules.len() {
            return Err(conflict());
        }
        let mut pairs = 0usize;
        for (support, guards) in groups {
            let mut batch = Vec::new();
            for sha in std::iter::once(support).chain(guards) {
                let rule = *by_sha.get(sha.as_str()).ok_or_else(conflict)?;
                pairs = pairs.saturating_add(rule.0.conditions.len());
                if pairs > 10000 {
                    return Err(conflict());
                }
                batch.push(rule);
            }
            batches.push(batch);
        }
    } else {
        batches.push(rules.iter().collect());
    }
    for (subject, name) in names {
        for batch in &batches {
            let candidate = if groups.is_some() {
                batch[0].0.id
            } else {
                profile.map_or(subject, |p| p.subject)
            };
            let mut checks = vec![];
            let mut required = vec![];
            let mut reasons = vec![];
            let mut report = rules::RuleReport::default();
            for &(rule, t, sha) in batch {
                let ty = uid(&t["definition"]["subject_type_id"])?;
                if types[&subject] != Some(ty) {
                    continue;
                }
                let id = t["rule"].as_str().ok_or_else(conflict)?;
                required.push(id);
                let role = effects
                    .get(sha.as_str().ok_or_else(conflict)?)
                    .copied()
                    .unwrap_or(Role::Review);
                let (mut detail, mut finding) =
                    evaluate(subject, rule, t, &context, role, &mut report)?;
                let value = &t["definition"]["conclude_value"];
                if let Some(extension) = extensions::resolve(value) {
                    extension.apply(value, &mut detail, &mut finding, evaluated_at)?;
                }
                detail["sha256"] = (*sha).clone();
                if profile.is_some() && detail["status"] == "hit" {
                    detail["conclusion"] = json!({"predicate":t["definition"]["conclude_predicate_id"],
                    "value":t["definition"]["conclude_value"]});
                }
                checks.push(Check {
                    id: id.into(),
                    version: sha.as_str().ok_or_else(conflict)?.into(),
                    finding: match finding {
                        Finding::Support(_) if groups.is_some() => {
                            Finding::Support(candidate.to_string())
                        }
                        other => other,
                    },
                });
                reasons.push(detail);
            }
            if configured && checks.len() != batch.len() {
                return Err(conflict());
            }
            if checks.is_empty() {
                continue;
            }
            let subject = candidate;
            let d =
                decide(&subject.to_string(), &required, checks, &report).map_err(|_| conflict())?;
            let verdict = match d.verdict {
                Verdict::NeedsData => "needs_data",
                Verdict::NeedsReview => "needs_review",
                Verdict::Allow => {
                    allowed.push(subject);
                    "allow"
                }
                Verdict::Exclude => "exclude",
            };
            if groups.is_some() {
                rows.push(
                    json!({"subject":subject,"name":batch[0].1["name"],"verdict":verdict,
                "checks":reasons,"capped":d.capped,"effect":d.effect}),
                );
                continue;
            }
            if profile.is_some() {
                // A candidate is never a delivery authorization. Keep this out of
                // the public diagnostic cache and do not return the example name.
                return Ok(json!({"engine":engine,"policy_id":m["policy"]["id"],
                "candidate":subject,"verdict":verdict,"checks":reasons,"capped":d.capped}));
            }
            rows.push(json!({"subject":subject,"name":name,"verdict":verdict,"checks":reasons,"capped":d.capped,"effect":d.effect}));
        }
    }
    if let (Some(profile), Some(_)) = (profile, groups) {
        return Ok(
            json!({"engine":engine,"policy_id":m["policy"]["id"],"profile":profile.subject,"items":rows}),
        );
    }
    Ok(
        json!({"engine":engine,"diagnostic_only":true,"items":rows,"skipped":skipped,"allowed":allowed,"policy_id":m["policy"]["id"]}),
    )
}

async fn load(
    conn: &mut PgConnection,
    kb: Uuid,
    id: Uuid,
    sha: &str,
    engine: &str,
) -> AppResult<Option<Value>> {
    let row:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(t) FROM knowledge_rule_traces t WHERE kb_id=$1 AND snapshot_id=$2 AND engine=$3")
        .bind(kb).bind(id).bind(engine).fetch_optional(conn).await?;
    if let Some(r) = &row {
        if r["result_sha256"] != canonical_sha256(&r["result"])
            || r["result"]["snapshot_sha256"] != sha
            || r["result"]["snapshot_id"] != json!(id)
            || r["result"]["engine"] != engine
        {
            return Err(conflict());
        }
    }
    Ok(row)
}

pub async fn run(pool: &PgPool, kb: Uuid, actor: Uuid, id: Uuid, v: Version) -> AppResult<Value> {
    let mut tx = begin(pool, kb, actor).await?;
    let sha = v.snapshot_sha256.clone();
    let live = lock_ready(&mut tx, kb, id, v).await?;
    let mut result = compute(&live)?;
    result["snapshot_sha256"] = json!(sha);
    result["snapshot_id"] = json!(id);
    let engine = result["engine"].as_str().ok_or_else(conflict)?;
    let hash = canonical_sha256(&result);
    let run = Uuid::now_v7();
    let insert=sqlx::query("INSERT INTO knowledge_rule_traces(id,kb_id,snapshot_id,actor_id,engine,result,result_sha256)
        VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING")
        .bind(run).bind(kb).bind(id).bind(actor).bind(engine).bind(&result).bind(&hash)
        .execute(&mut *tx).await.map_err(write_error)?;
    if insert.rows_affected() == 1 {
        crate::audit::record_on(
            &mut tx,
            Some(kb),
            Some(actor),
            "knowledge.rule_trace",
            "knowledge_rule_trace",
            Some(run),
            json!({"snapshot_id":id,"result_sha256":hash}),
        )
        .await?;
    }
    let row = load(&mut tx, kb, id, &sha, engine)
        .await?
        .ok_or_else(conflict)?;
    if row["result_sha256"] != hash {
        return Err(conflict());
    }
    check_clocks(&mut tx, kb, id).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn historical(pool: &PgPool, kb: Uuid, actor: Uuid, id: Uuid) -> AppResult<Value> {
    let mut tx = begin(pool, kb, actor).await?;
    let snapshot = read(&mut tx, kb, id).await?;
    let sha = snapshot["snapshot_sha256"].as_str().ok_or_else(conflict)?;
    let mut row = load(&mut tx, kb, id, sha, CANDIDATE_ENGINE).await?;
    if row.is_none() {
        row = load(&mut tx, kb, id, sha, TYPED_ENGINE).await?;
    }
    if row.is_none() {
        row = load(&mut tx, kb, id, sha, ENGINE).await?;
    }
    if row.is_none() {
        row = load(&mut tx, kb, id, sha, "numeric-check.v1").await?;
    }
    tx.commit().await?;
    Ok(row.unwrap_or(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_dictionary_is_snapshot_scoped() {
        let predicate = Uuid::now_v7();
        let units = BTreeMap::from([(predicate, "enum_risk".to_owned())]);
        let rule = json!({"enabled":true,"rule":Uuid::now_v7(),
            "definition":{"conclusion":"attribute","conclude_predicate_id":Uuid::now_v7(),
                "conditions":[{"side":"x","group":0,"predicate_id":predicate,"op":"in","operand":["high"]}]}});
        for (v, valid) in [
            (json!({"enum_risk":["low","high"]}), true),
            (json!({"enum_risk":["low","normal"]}), false),
            (Value::Null, false),
        ] {
            assert_eq!(approved_rule(&rule, true, &units, &v).is_some(), valid);
        }
    }

    #[test]
    fn typed_sets_never_coerce_or_widen_numeric_plans() {
        let predicate = Uuid::now_v7();
        for (unit, op, operand, accepted) in [
            ("bool", "in", json!([false]), true),
            ("bool", "not_in", json!([true]), true),
            ("bool", "in", json!(["false"]), false),
            ("bool", "in", json!([0]), false),
            ("bool", "gte", json!(1), false),
            ("state_v1", "not_in", json!(["fault", "idle"]), true),
            ("state_v1", "in", json!(["running", "other"]), false),
            ("state_v1", "in", json!([" running "]), false),
            ("state_v1", "in", json!([]), false),
        ] {
            let units = BTreeMap::from([(predicate, unit.to_owned())]);
            let rule = json!({"enabled":true,"rule":Uuid::now_v7(),
                "definition":{"conclusion":"attribute","conclude_predicate_id":Uuid::now_v7(),
                    "conditions":[{"side":"x","group":0,"predicate_id":predicate,
                      "op":op,"operand":operand}]}});
            assert_eq!(
                approved_rule(&rule, true, &units, &Value::Null).is_some(),
                accepted,
                "{rule}"
            );
            if matches!(op, "in" | "not_in") {
                assert!(approved_rule(&rule, false, &units, &Value::Null).is_none());
            }
        }
    }
}
