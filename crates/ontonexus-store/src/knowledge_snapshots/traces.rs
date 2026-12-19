//! Diagnostic only. A numeric tag or caution never constitutes a prohibition
//! or permission. Only the frozen definition and supported inputs participate.
use super::*;
use ontonexus_reason::{
    decision::{decide, Verdict},
    rules::{self, AttrFact, BusinessRule, Conclusion, Condition, Op, Operand, Side},
};
use std::collections::HashMap;

const ENGINE: &str = "numeric-check.v1";

fn uid(v: &Value) -> AppResult<Uuid> {
    v.as_str().and_then(|s| s.parse().ok()).ok_or_else(conflict)
}

fn numeric_rule(t: &Value) -> Option<BusinessRule> {
    let d = &t["definition"];
    let [c] = d["conditions"].as_array()?.as_slice() else {
        return None;
    };
    if t["enabled"] != true
        || !d["join_predicate_id"].is_null()
        || d["conclusion"] != "attribute"
        || Side::parse(c["side"].as_str()?)? != Side::X
    {
        return None;
    }
    let op = Op::parse(c["op"].as_str()?)?;
    let operand = crate::reasoning::parse_operand(op, Some(&c["operand"]))?;
    if !matches!(operand, Operand::Num(_) | Operand::Range(..)) {
        return None;
    }
    Some(BusinessRule {
        id: uid(&t["rule"]).ok()?,
        join_predicate: None,
        conclusion: Conclusion::Attribute {
            predicate: uid(&d["conclude_predicate_id"]).ok()?,
            value: d["conclude_value"].clone(),
        },
        conditions: vec![Condition {
            group: 0,
            side: Side::X,
            predicate: uid(&c["predicate_id"]).ok()?,
            op,
            operand,
        }],
    })
}

fn compute(m: &Value) -> AppResult<Value> {
    let mut inputs = BTreeMap::new();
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
        if is_rule {
            let Some(rule) = numeric_rule(t) else {
                skipped.push(json!({"rule":id,"reason":"unsupported"}));
                continue;
            };
            rules.push((rule, t, sha));
        } else {
            let key = (uid(&t["subject"])?, uid(&t["predicate"])?);
            let entry = inputs.entry(key).or_insert_with(|| (t, Vec::new()));
            if entry.0["fact"] != t["fact"] {
                return Err(conflict());
            }
            entry.1.push(sha);
        }
    }
    let names: BTreeMap<_, _> = inputs
        .iter()
        .map(|((subject, _), (t, _))| (*subject, &t["subject_name"]))
        .collect();
    let types: BTreeMap<Uuid, Option<Uuid>> =
        serde_json::from_value(m["rule_subject_types"].clone()).map_err(|_| conflict())?;
    if names.keys().any(|id| !types.contains_key(id)) {
        return Err(conflict());
    }
    if names.len().saturating_mul(rules.len()) > 10000 {
        return Err(AppError::Validation(
            "At most 10000 subject-rule pairs per preview".into(),
        ));
    }
    let mut rows = Vec::new();
    for (subject, name) in names {
        let mut checks = vec![];
        let mut required = vec![];
        let mut reasons = vec![];
        let mut report = rules::RuleReport::default();
        for (rule, t, sha) in &rules {
            let ty = uid(&t["definition"]["subject_type_id"])?;
            if types[&subject] != Some(ty) {
                continue;
            }
            let id = t["rule"].as_str().ok_or_else(conflict)?;
            required.push(id);
            let condition = &rule.conditions[0];
            let mut detail = json!({"rule":id,"name":t["name"],"version":t["version"],"sha256":sha,
                "condition":t["definition"]["conditions"][0],"premises":[],"sources":[],"status":"missing"});
            let finding = if let Some((fact, sources)) = inputs.get(&(subject, condition.predicate))
            {
                detail["sources"] = json!(sources);
                detail["record_key"] = fact["key"].clone();
                detail["evidence"] = fact["source_evidence"].clone();
                detail["field"] = fact["predicate_key"].clone();
                detail["value"] = fact["value"]["value"].clone();
                detail["unit"] = fact["unit"].clone();
                detail["fact"] = fact["fact"].clone();
                if !detail["value"].is_number()
                    || !detail["unit"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty())
                {
                    Finding::Missing("number_or_unit".into())
                } else {
                    let f = AttrFact {
                        id: uid(&fact["fact"])?,
                        subject,
                        predicate: condition.predicate,
                        value: detail["value"].clone(),
                    };
                    // No entry means invalid premises. Explicit null bounds mean open ends.
                    let bound = |v: &Value| -> AppResult<Option<i64>> {
                        if v.is_null() {
                            return Ok(None);
                        }
                        let date: DateTime<Utc> =
                            serde_json::from_value(v.clone()).map_err(|_| conflict())?;
                        Ok(Some(date.timestamp_micros()))
                    };
                    let span = (bound(&fact["from"])?, bound(&fact["until"])?);
                    let spans = HashMap::from([(f.id, span)]);
                    detail["from"] = fact["from"].clone();
                    detail["until"] = fact["until"].clone();
                    let (hits, stats) =
                        rules::evaluate(std::slice::from_ref(rule), &[f], &spans, &[]);
                    report.capped += stats.capped;
                    if let Some(hit) = hits.first() {
                        detail["premises"] = json!(hit.premises);
                        detail["status"] = json!("hit");
                        Finding::Uncertain
                    } else if stats.capped > 0 {
                        detail["status"] = json!("truncated");
                        Finding::Uncertain
                    } else {
                        detail["status"] = json!("not_triggered");
                        Finding::NotTriggered
                    }
                }
            } else {
                Finding::Missing(condition.predicate.to_string())
            };
            checks.push(Check {
                id: id.into(),
                version: sha.as_str().ok_or_else(conflict)?.into(),
                finding,
            });
            reasons.push(detail);
        }
        if checks.is_empty() {
            continue;
        }
        let d = decide(&subject.to_string(), &required, checks, &report).map_err(|_| conflict())?;
        let verdict = match d.verdict {
            Verdict::NeedsData => "needs_data",
            Verdict::NeedsReview => "needs_review",
            _ => return Err(conflict()),
        };
        rows.push(json!({"subject":subject,"name":name,"verdict":verdict,"checks":reasons,"capped":d.capped}));
    }
    Ok(json!({"engine":ENGINE,"diagnostic_only":true,"items":rows,"skipped":skipped,"allowed":[]}))
}

async fn load(conn: &mut PgConnection, kb: Uuid, id: Uuid, sha: &str) -> AppResult<Option<Value>> {
    let row:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(t) FROM knowledge_rule_traces t WHERE kb_id=$1 AND snapshot_id=$2 AND engine=$3")
        .bind(kb).bind(id).bind(ENGINE).fetch_optional(conn).await?;
    if let Some(r) = &row {
        if r["result_sha256"] != canonical_sha256(&r["result"])
            || r["result"]["snapshot_sha256"] != sha
            || r["result"]["snapshot_id"] != json!(id)
            || r["result"]["engine"] != ENGINE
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
    let hash = canonical_sha256(&result);
    let run = Uuid::now_v7();
    let insert=sqlx::query("INSERT INTO knowledge_rule_traces(id,kb_id,snapshot_id,actor_id,engine,result,result_sha256)
        VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING")
        .bind(run).bind(kb).bind(id).bind(actor).bind(ENGINE).bind(&result).bind(&hash)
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
    let row = load(&mut tx, kb, id, &sha).await?.ok_or_else(conflict)?;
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
    let row = load(
        &mut tx,
        kb,
        id,
        snapshot["snapshot_sha256"].as_str().ok_or_else(conflict)?,
    )
    .await?;
    tx.commit().await?;
    Ok(row.unwrap_or(Value::Null))
}
