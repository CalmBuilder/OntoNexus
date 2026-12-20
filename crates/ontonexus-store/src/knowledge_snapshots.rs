//! A draft and its release are distinct immutable records. A replay never authorizes use.
pub(crate) mod extensions;
pub mod traces;
use crate::knowledge_checks::{simulated, Checks};
use crate::knowledge_reviews::{begin, conflict, field, items, Context, Item};
use chrono::{DateTime, NaiveDate, Utc};
use ontonexus_core::{AppError, AppResult};
use ontonexus_ingest::structured::canonical_sha256;
use ontonexus_reason::decision::{as_of, Check, Decision, Finding, Revision};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    purpose: String,
    scope: String,
    required: Vec<String>,
    signoff: String,
    revision_reason: Option<String>,
    previous_id: Option<Uuid>,
    decision: Option<DecisionPlan>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Role {
    Support,
    Prohibit,
    Review,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "schema", deny_unknown_fields)]
enum DecisionPlan {
    #[serde(rename = "candidates.v1")]
    Candidates {
        effects: BTreeMap<String, Role>,
        units: BTreeMap<Uuid, String>,
        // Each support digest identifies one action. A constraint may be shared.
        constraints: BTreeMap<String, Vec<String>>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        global: Vec<String>,
    },
    #[serde(rename = "typed.v1")]
    Typed {
        effects: BTreeMap<String, Role>,
        units: BTreeMap<Uuid, String>,
    },
    #[serde(rename = "numeric.v1")]
    Numeric {
        effects: BTreeMap<String, Role>,
        units: BTreeMap<Uuid, String>,
    },
    #[serde(rename = "revision.v1")]
    Revision {
        candidate: String,
        predicate: String,
        verified_through: NaiveDate,
        dates: BTreeMap<String, NaiveDate>,
    },
}

fn plan(m: &Value) -> AppResult<Option<DecisionPlan>> {
    serde_json::from_value(m["policy"]["decision"].clone()).map_err(|_| conflict())
}

impl DecisionPlan {
    fn valid(&self) -> bool {
        let sha = |s: &String| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        };
        match self {
            Self::Numeric { effects, units }
            | Self::Typed { effects, units }
            | Self::Candidates { effects, units, .. } => {
                if let Self::Candidates {
                    constraints,
                    global,
                    ..
                } = self
                {
                    if global.iter().collect::<BTreeSet<_>>().len() != global.len() {
                        return false;
                    }
                    let mut covered = BTreeSet::new();
                    for (support, guards) in constraints {
                        if global.iter().any(|sha| !guards.contains(sha))
                            || !matches!(effects.get(support), Some(Role::Support))
                            || guards.iter().collect::<BTreeSet<_>>().len() != guards.len()
                            || guards.iter().any(|g| {
                                !matches!(effects.get(g), Some(Role::Prohibit | Role::Review))
                            })
                        {
                            return false;
                        }
                        covered.insert(support);
                        covered.extend(guards);
                    }
                    if constraints.is_empty() || covered.len() != effects.len() {
                        return false;
                    }
                }
                !effects.is_empty()
                    && effects.keys().all(sha)
                    && !units.is_empty()
                    && units.iter().all(|(id, u)| !id.is_nil() && field(u, 128))
            }
            Self::Revision {
                candidate,
                predicate,
                verified_through,
                dates,
            } => {
                field(candidate, 256)
                    && field(predicate, 128)
                    && !dates.is_empty()
                    && dates.keys().all(sha)
                    && dates.values().all(|d| d <= verified_through)
                    && dates.values().collect::<BTreeSet<_>>().len() == dates.len()
            }
        }
    }
}

pub(crate) fn write_error(e: sqlx::Error) -> AppError {
    match &e {
        sqlx::Error::Database(db)
            if db.is_unique_violation()
                || db.is_foreign_key_violation()
                || db.code().as_deref() == Some("40001") =>
        {
            conflict()
        }
        _ => e.into(),
    }
}

pub(crate) async fn policy(conn: &mut PgConnection, kb: Uuid, c: &Context) -> AppResult<Value> {
    Ok(sqlx::query_scalar(
        "SELECT CASE WHEN p.decision IS NULL THEN to_jsonb(p)-'decision' ELSE to_jsonb(p) END FROM knowledge_policies p
        WHERE p.kb_id=$1 AND p.purpose=$2 AND p.scope=$3 AND NOT EXISTS
        (SELECT 1 FROM knowledge_policies n WHERE n.kb_id=p.kb_id AND n.previous_id=p.id)",
    )
    .bind(kb)
    .bind(&c.purpose)
    .bind(&c.scope)
    .fetch_optional(conn)
    .await?
    .unwrap_or(Value::Null))
}

// Revisions may extend a virtual checklist, never silently narrow it.
// A distinct scenario version is needed to replace mandatory object keys.
fn check_virtual_revision(old: &[String], plan: Option<Value>, p: &Policy) -> AppResult<()> {
    if old.iter().any(|key| p.required.binary_search(key).is_err()) {
        return Err(AppError::Validation(
            "Keep all mandatory objects or create a new scenario version".into(),
        ));
    }
    let Some(DecisionPlan::Candidates {
        effects,
        constraints,
        global,
        ..
    }) = plan
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| conflict())?
    else {
        return Ok(());
    };
    let Some(DecisionPlan::Candidates {
        effects: next,
        constraints: links,
        global: shared,
        ..
    }) = &p.decision
    else {
        return Err(AppError::Validation(
            "Cannot remove the candidate plan".into(),
        ));
    };
    let changed = effects
        .iter()
        .any(|(sha, role)| next.get(sha) != Some(role))
        || global.iter().any(|sha| !shared.contains(sha))
        || constraints.iter().any(|(id, guards)| {
            guards
                .iter()
                .any(|g| !links.get(id).is_some_and(|v| v.contains(g)))
        });
    if changed && p.revision_reason.is_none() {
        return Err(AppError::Validation(
            "Record why existing roles or constraints changed".into(),
        ));
    }
    Ok(())
}

pub async fn set_policy(pool: &PgPool, kb: Uuid, actor: Uuid, mut p: Policy) -> AppResult<Value> {
    let mut tx = begin(pool, kb, actor).await?;
    if !sqlx::query_scalar::<_, bool>("SELECT is_admin FROM users WHERE id=$1")
        .bind(actor)
        .fetch_one(&mut *tx)
        .await?
    {
        return Err(AppError::Forbidden);
    }
    if simulated(&p.signoff) && !simulated(&p.purpose) {
        return Err(AppError::Validation(
            "Simulation signoff requires a SIMULATION: purpose".into(),
        ));
    }
    p.required.sort();
    p.required.dedup();
    if !field(&p.purpose, 128)
        || !field(&p.scope, 256)
        || !field(&p.signoff, 512)
        || p.revision_reason.as_deref().is_some_and(|v| !field(v, 512))
        || (matches!(p.decision, Some(DecisionPlan::Candidates { .. }))
            && !p.scope.starts_with("virtual:"))
        || p.decision.as_ref().is_some_and(|d| !d.valid())
        || p.required.is_empty()
        || p.required.iter().any(|key| {
            !key.split_once(':').is_some_and(|(kind, id)| {
                matches!(kind, "relation_fact" | "attribute_fact" | "rule")
                    && Uuid::parse_str(id).is_ok_and(|u| !u.is_nil() && u.to_string() == id)
            })
        })
    {
        return Err(AppError::Validation(
            "Expected scope, purpose, signoff and mandatory object keys".into(),
        ));
    }
    if let Some(prev) = p.previous_id.filter(|_| p.scope.starts_with("virtual:")) {
        let (keys,plan):(Vec<String>,Option<Value>)=sqlx::query_as(
            "SELECT required,decision FROM knowledge_policies WHERE kb_id=$1 AND purpose=$2 AND scope=$3 AND id=$4")
            .bind(kb).bind(&p.purpose).bind(&p.scope).bind(prev)
            .fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
        check_virtual_revision(&keys, plan, &p)?;
    }
    let id = Uuid::now_v7();
    let row:Value=sqlx::query_scalar("INSERT INTO knowledge_policies AS p
        (id,kb_id,purpose,scope,required,signoff,actor_id,previous_id,decision) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)
        RETURNING to_jsonb(p)").bind(id).bind(kb).bind(p.purpose).bind(p.scope).bind(p.required)
        .bind(p.signoff).bind(actor).bind(p.previous_id).bind(p.decision.map(|d|json!(d))).fetch_one(&mut *tx).await.map_err(write_error)?;
    crate::audit::record_on(
        &mut tx,
        Some(kb),
        Some(actor),
        "knowledge.policy",
        "knowledge_policy",
        Some(id),
        json!({"previous_id":p.previous_id,"revision_reason":p.revision_reason}),
    )
    .await?;
    tx.commit().await?;
    Ok(row)
}

fn assemble(
    kb: Uuid,
    c: &Context,
    candidates: &[Item],
    policy: &Value,
    at: DateTime<Utc>,
    checks: Option<&Checks>,
) -> AppResult<Value> {
    let mut support: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    let mut excluded = BTreeMap::new();
    let mut present = BTreeSet::new();
    // Legacy records predate the checks. Only replay can omit them.
    let mut warnings = checks
        .map(|v| v.warnings(c, policy, candidates))
        .unwrap_or_default();
    let blocked: BTreeSet<&str> = warnings
        .iter()
        .filter_map(|w| w["sources"].as_array())
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    for item in candidates {
        let id = item.target["fact"]
            .as_str()
            .or_else(|| item.target["rule"].as_str())
            .ok_or_else(conflict)?;
        let key = format!(
            "{}:{}",
            item.target["kind"].as_str().ok_or_else(conflict)?,
            id
        );
        present.insert(key.clone());
        if blocked.contains(item.target_sha256.as_str()) {
            excluded.insert(&item.target_sha256, "conflict");
        } else if item.state == "approved" {
            support
                .entry(key)
                .or_default()
                .push(item.target_sha256.as_str());
        } else {
            excluded.insert(&item.target_sha256, item.state.as_str());
        }
    }

    if let Some(keys) = policy["required"].as_array().filter(|v| !v.is_empty()) {
        for required in keys {
            let key = required.as_str().ok_or_else(conflict)?;
            if !support.contains_key(key) {
                let code = if present.contains(key) {
                    "critical_unapproved"
                } else {
                    "critical_missing"
                };
                warnings.push(json!({"code":code,"key":key}));
            }
        }
    } else {
        warnings.push(json!({"code":"critical_constraints_not_verified"}));
    }
    if support.is_empty() {
        warnings.push(json!({"code":"no_approved_support"}));
    }
    Ok(
        json!({"schema":"knowledge.draft.v2","kb_id":kb,"context":c,"world_at":at,
        "recorded_at":at,"items":candidates,"support":support,"excluded":excluded,
        "policy":policy,"warnings":warnings,"checks_v1":checks}),
    )
}

async fn current(conn: &mut PgConnection, kb: Uuid, c: &Context) -> AppResult<Value> {
    let at: DateTime<Utc> = sqlx::query_scalar("SELECT transaction_timestamp()")
        .fetch_one(&mut *conn)
        .await?;
    let candidates = items(conn, kb, c).await?;
    let rules = policy(conn, kb, c).await?;
    let checks = Checks::load(conn, kb, &candidates, &rules).await?;
    let mut m = assemble(kb, c, &candidates, &rules, at, Some(&checks))?;
    // Pin enum membership and custom scale factors without copying sample readings.
    if let Some(scenario) = c.scope.strip_prefix("virtual:") {
        let specs: Vec<Value> = sqlx::query_scalar(
            "SELECT f-'sample'-'label' FROM virtual_field_templates
             CROSS JOIN LATERAL jsonb_array_elements(fields) f
             WHERE kb_id=$1 AND scenario=$2 AND purpose=$3 AND (f ? 'choices' OR f ? 'factor')
             ORDER BY f->>'target'",
        )
        .bind(kb)
        .bind(scenario)
        .bind(&c.purpose)
        .fetch_all(&mut *conn)
        .await?;
        if !specs.is_empty() {
            let mut vocabulary = json!({});
            for field in &specs {
                if let Some(choices) = field.get("choices") {
                    vocabulary[field["unit"].as_str().ok_or_else(conflict)?] = choices.clone();
                }
            }
            m["vocabulary"] = vocabulary;
            m["field_specs"] = json!(specs);
        }
    }
    // Rule applicability is part of this snapshot, not a live lookup at replay.
    let ids: BTreeSet<Uuid> = candidates
        .iter()
        .filter(|i| i.target["kind"] == "attribute_fact" && i.state == "approved")
        .filter_map(|i| i.target["subject"].as_str()?.parse().ok())
        .collect();
    let types: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT id,type_id FROM entities WHERE kb_id=$1 AND id=ANY($2) AND merged_into IS NULL",
    )
    .bind(kb)
    .bind(ids.into_iter().collect::<Vec<_>>())
    .fetch_all(conn)
    .await?;
    m["rule_subject_types"] = json!(types.into_iter().collect::<BTreeMap<_, _>>());
    Ok(m)
}

async fn save(
    conn: &mut PgConnection,
    kb: Uuid,
    actor: Uuid,
    parent: Option<Uuid>,
    manifest: &Value,
) -> AppResult<Value> {
    let hash = canonical_sha256(manifest);
    let id = Uuid::now_v7();
    let status = if manifest["schema"] == "knowledge.ready.v1" {
        "ready"
    } else {
        "draft"
    };
    sqlx::query("INSERT INTO knowledge_snapshots(id,kb_id,parent_id,actor_id,manifest,snapshot_sha256,status)
        VALUES ($1,$2,$3,$4,$5,$6,$7)")
        .bind(id).bind(kb).bind(parent).bind(actor).bind(manifest).bind(&hash).bind(status)
        .execute(&mut *conn).await.map_err(write_error)?;
    let summary = json!({"id":id,"parent_id":parent,"status":status,"snapshot_sha256":hash,
        "supported_objects":manifest["support"].as_object().ok_or_else(conflict)?.len(),
        "excluded_sources":manifest["excluded"].as_object().ok_or_else(conflict)?.len(),
        "warnings":manifest["warnings"],"policy_id":manifest["policy"]["id"]});
    let action = if status == "ready" {
        "knowledge.publish"
    } else {
        "knowledge.snapshot"
    };
    crate::audit::record_on(
        conn,
        Some(kb),
        Some(actor),
        action,
        "knowledge_snapshot",
        Some(id),
        summary.clone(),
    )
    .await?;
    Ok(summary)
}

pub async fn create(
    pool: &PgPool,
    kb: Uuid,
    actor: Uuid,
    c: Context,
    parent: Option<Uuid>,
) -> AppResult<Value> {
    let mut tx = begin(pool, kb, actor).await?;
    if let Some(pid) = parent {
        sqlx::query(
            "SELECT id FROM knowledge_snapshots WHERE kb_id=$1 AND id=$2
            AND manifest->'context'->>'purpose'=$3 AND manifest->'context'->>'scope'=$4",
        )
        .bind(kb)
        .bind(pid)
        .bind(&c.purpose)
        .bind(&c.scope)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AppError::NotFound)?;
    }
    let c = c.normalized();
    let manifest = current(&mut tx, kb, &c).await?;
    let summary = save(&mut tx, kb, actor, parent, &manifest).await?;
    tx.commit().await?;
    Ok(summary)
}

async fn read(conn: &mut PgConnection, kb: Uuid, id: Uuid) -> AppResult<Value> {
    let row: Value = sqlx::query_scalar(
        "SELECT to_jsonb(s) FROM knowledge_snapshots s WHERE kb_id=$1 AND id=$2",
    )
    .bind(kb)
    .bind(id)
    .fetch_optional(conn)
    .await?
    .ok_or(AppError::NotFound)?;
    if row["snapshot_sha256"] != canonical_sha256(&row["manifest"])
        || row["manifest"]["kb_id"] != json!(kb)
    {
        return Err(conflict());
    }
    Ok(row)
}

/// Historical evidence only. Never consult the current graph to reconstruct a past result.
pub async fn get(pool: &PgPool, kb: Uuid, actor: Uuid, id: Uuid) -> AppResult<Value> {
    let mut tx = begin(pool, kb, actor).await?;
    let row = read(&mut tx, kb, id).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn replay(pool: &PgPool, kb: Uuid, actor: Uuid, id: Uuid) -> AppResult<Value> {
    let row = get(pool, kb, actor, id).await?;
    let m = &row["manifest"];
    let c = serde_json::from_value(m["context"].clone()).map_err(|_| conflict())?;
    let frozen: Vec<Item> = serde_json::from_value(m["items"].clone()).map_err(|_| conflict())?;
    let at = serde_json::from_value(m["world_at"].clone()).map_err(|_| conflict())?;
    let checks: Option<Checks> =
        serde_json::from_value(m["checks_v1"].clone()).map_err(|_| conflict())?;
    let rebuilt = assemble(kb, &c, &frozen, &m["policy"], at, checks.as_ref())?;
    if rebuilt["support"] != m["support"]
        || rebuilt["excluded"] != m["excluded"]
        || (m["schema"] != "knowledge.draft.v1" && rebuilt["warnings"] != m["warnings"])
    {
        return Err(conflict());
    }
    Ok(
        json!({"id":id,"historical_only":true,"snapshot_sha256":row["snapshot_sha256"],
        "world_at":m["world_at"],"recorded_at":m["recorded_at"],"support":rebuilt["support"],
        "excluded":rebuilt["excluded"],"warnings":m["warnings"]}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Version {
    pub snapshot_sha256: String,
}

/// Hold the current graph rows while sealing a version. Reviews and policy changes
/// are serialized by the KB fence. A concurrent change causes 409, never a retry
/// with different input under the old draft hash.
async fn lock_sources(conn: &mut PgConnection, kb: Uuid, batch: Uuid) -> AppResult<()> {
    // A new batch can be much larger than PostgreSQL's per-KB estimate.
    // Lock its mappings first. Keep entity and predicate lookups independent
    // so an unlucky join order cannot cross all entities with all statements.
    sqlx::query(
        "WITH inputs AS MATERIALIZED (
            SELECT statement_id, fact_id, document_id FROM dataset_import_fact_inputs
            WHERE kb_id=$1 AND import_id=$2 FOR SHARE
        ), mapped AS MATERIALIZED (
            SELECT a.subject_id, a.object_id, a.predicate_id
            FROM inputs i JOIN facts a ON a.id=i.fact_id AND a.kb_id=$1
            JOIN facts s ON s.id=i.statement_id AND s.kb_id=$1
            JOIN typed_fact_sources t ON t.fact_id=a.id AND t.statement_id=s.id
            FOR SHARE OF a,s,t
        ), endpoints AS (
            SELECT 1 FROM entities e WHERE kb_id=$1 AND e.id IN
              (SELECT subject_id FROM mapped UNION ALL SELECT object_id FROM mapped)
            FOR SHARE
        ), predicates AS (
            SELECT 1 FROM relation_types WHERE kb_id=$1 AND id IN (SELECT predicate_id FROM mapped)
            FOR SHARE
        ), evidence AS MATERIALIZED (
            SELECT ch.document_id, ch.doc_version FROM inputs i
            JOIN fact_evidence fe ON fe.fact_id=i.statement_id
            JOIN chunks ch ON ch.id=fe.chunk_id AND ch.document_id=i.document_id
            FOR SHARE OF fe,ch
        ), versions AS (
            SELECT 1 FROM evidence e
            JOIN documents d ON d.id=e.document_id AND d.kb_id=$1
            JOIN document_versions v ON v.document_id=d.id AND v.version=e.doc_version
            FOR SHARE OF d,v
        ), qualifiers AS (
            SELECT 1 FROM inputs i JOIN statement_qualifiers q ON q.fact_id=i.statement_id
            JOIN chunks ch ON ch.id=q.chunk_id AND ch.document_id=i.document_id
            FOR SHARE OF q
        )
        SELECT (SELECT count(*) FROM endpoints), (SELECT count(*) FROM predicates),
               (SELECT count(*) FROM versions), (SELECT count(*) FROM qualifiers)",
    )
    .bind(kb)
    .bind(batch)
    .execute(&mut *conn)
    .await
    .map_err(write_error)?;
    Ok(())
}

pub(crate) async fn history(
    conn: &mut PgConnection,
    kb: Uuid,
    c: &Context,
) -> AppResult<Vec<Value>> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('id',id,'recorded_at',recorded_at,'snapshot_sha256',snapshot_sha256,
        'revision',CASE WHEN manifest#>>'{policy,decision,schema}'='revision.v1'
          THEN (manifest#>'{policy,decision}')-'dates' END)
        FROM knowledge_snapshots WHERE kb_id=$1 AND status='ready' AND manifest->'context'=$2
        ORDER BY recorded_at DESC,id DESC LIMIT 30")
        .bind(kb).bind(json!(c)).fetch_all(conn).await?)
}

async fn checked(
    conn: &mut PgConnection,
    kb: Uuid,
    id: Uuid,
    v: Version,
    expected: &str,
) -> AppResult<Value> {
    let row = read(conn, kb, id).await?;
    let m = &row["manifest"];
    if row["snapshot_sha256"] != v.snapshot_sha256
        || m["schema"] != expected
        || m["warnings"] != json!([])
        || m["policy"].is_null()
    {
        return Err(conflict());
    }
    let c: Context = serde_json::from_value(m["context"].clone()).map_err(|_| conflict())?;
    for batch in c.batches() {
        lock_sources(conn, kb, batch).await?;
    }
    sqlx::query("SELECT 1 FROM attribute_rules WHERE kb_id=$1 FOR SHARE")
        .bind(kb)
        .execute(&mut *conn)
        .await
        .map_err(write_error)?;
    let mut live = current(conn, kb, &c).await?;
    if m.get("rule_subject_types").is_some() {
        if live["rule_subject_types"] != m["rule_subject_types"] {
            return Err(conflict());
        }
    } else if expected == "knowledge.ready.v1" {
        // Legacy releases remain readable, but cannot supply a frozen rule scope.
        live["rule_subject_types"] = Value::Null;
    }
    for key in [
        "policy",
        "items",
        "support",
        "excluded",
        "warnings",
        "vocabulary",
        "field_specs",
    ] {
        if live[key] != m[key] {
            return Err(conflict());
        }
    }
    Ok(live)
}

pub async fn publish(
    pool: &PgPool,
    kb: Uuid,
    actor: Uuid,
    id: Uuid,
    v: Version,
) -> AppResult<Value> {
    let mut tx = begin(pool, kb, actor).await?;
    let mut manifest = checked(&mut tx, kb, id, v, "knowledge.draft.v2").await?;
    match plan(&manifest)? {
        Some(
            DecisionPlan::Numeric { .. }
            | DecisionPlan::Typed { .. }
            | DecisionPlan::Candidates { .. },
        ) => {
            traces::compute(&manifest)?;
        }
        Some(DecisionPlan::Revision {
            verified_through, ..
        }) => {
            revision_at(&manifest, verified_through)?;
        }
        None => {}
    }
    manifest["schema"] = json!("knowledge.ready.v1");
    let result = save(&mut tx, kb, actor, Some(id), &manifest).await?;
    check_clocks(&mut tx, kb, id).await?;
    tx.commit().await?;
    Ok(result)
}

// Waiting for source locks or the KB fence can cross a review deadline or a
// fact's validity boundary. Compare both clocks after the last lock wait.
pub(crate) async fn check_clocks(conn: &mut PgConnection, kb: Uuid, id: Uuid) -> AppResult<()> {
    let (start, end): (DateTime<Utc>, DateTime<Utc>) =
        sqlx::query_as("SELECT transaction_timestamp(),clock_timestamp()")
            .fetch_one(&mut *conn)
            .await?;
    let changed: bool = sqlx::query_scalar(&format!(
        "SELECT EXISTS(
            SELECT 1 FROM jsonb_array_elements(s.manifest->'items') i
            WHERE i->>'state'='approved' AND (i->'review'->>'valid_until')::timestamptz <= $4
         ) OR EXISTS(
            SELECT 1 FROM jsonb_array_elements(s.manifest->'items') i
            JOIN facts a ON a.id=(i->'target'->>'fact')::uuid AND a.kb_id=s.kb_id
            WHERE ({before}) IS DISTINCT FROM ({after})
         ) FROM knowledge_snapshots s WHERE s.kb_id=$1 AND s.id=$2",
        before = crate::world_axis::facts_hold_at("a", 3),
        after = crate::world_axis::facts_hold_at("a", 4)
    ))
    .bind(kb)
    .bind(id)
    .bind(start)
    .bind(end)
    .fetch_one(conn)
    .await?;
    if changed {
        return Err(conflict());
    }
    Ok(())
}

/// A later caller must perform this check inside its own transaction before binding a run.
pub async fn validate(
    pool: &PgPool,
    kb: Uuid,
    actor: Uuid,
    id: Uuid,
    v: Version,
) -> AppResult<Value> {
    with_ready(pool, kb, actor, id, v, |_| {
        Ok(json!({"id":id,"valid":true}))
    })
    .await
}

async fn with_ready<T>(
    pool: &PgPool,
    kb: Uuid,
    actor: Uuid,
    id: Uuid,
    v: Version,
    evaluate: impl FnOnce(&Value) -> AppResult<T>,
) -> AppResult<T> {
    let mut tx = begin(pool, kb, actor).await?;
    let live = lock_ready(&mut tx, kb, id, v).await?;
    let result = evaluate(&live)?;
    tx.commit().await?;
    Ok(result)
}

pub(crate) async fn lock_ready(
    tx: &mut PgConnection,
    kb: Uuid,
    id: Uuid,
    v: Version,
) -> AppResult<Value> {
    let live = checked(tx, kb, id, v, "knowledge.ready.v1").await?;
    // Publishing advances this row via trigger. Validation has no write, so
    // lock it explicitly to detect concurrent revocations under repeatable read.
    sqlx::query("SELECT revision FROM knowledge_fences WHERE kb_id=$1 FOR SHARE")
        .bind(kb)
        .fetch_optional(&mut *tx)
        .await
        .map_err(write_error)?
        .ok_or_else(conflict)?;
    check_clocks(tx, kb, id).await?;
    Ok(live)
}

/// Read-only engineering preview for a policy covering exactly one chain.
/// No archived snapshot, user-supplied approval or fallback to a revoked fact.
pub async fn preview_revisions(
    pool: &PgPool,
    kb: Uuid,
    actor: Uuid,
    id: Uuid,
    v: Version,
    day: NaiveDate,
) -> AppResult<Decision> {
    with_ready(pool, kb, actor, id, v, |m| revision_at(m, day)).await
}

fn revision_at(m: &Value, day: NaiveDate) -> AppResult<Decision> {
    let Some(DecisionPlan::Revision {
        candidate,
        predicate,
        verified_through,
        dates,
    }) = plan(m)?
    else {
        return Err(conflict());
    };
    let required = m["policy"]["required"].as_array().ok_or_else(conflict)?;
    let items = m["items"].as_array().ok_or_else(conflict)?;
    if day > verified_through || required.len() != dates.len() || items.len() != required.len() {
        return Err(conflict());
    }
    let mut chain = Vec::new();
    for item in items {
        let t = &item["target"];
        let sha = item["target_sha256"].as_str().ok_or_else(conflict)?;
        let key = format!(
            "attribute_fact:{}",
            t["fact"].as_str().ok_or_else(conflict)?
        );
        if t["kind"] != "attribute_fact"
            || t["predicate_key"] != predicate
            || m["support"][&key] != json!([sha])
        {
            return Err(conflict());
        }
        let value = t["value"]["value"].as_str().ok_or_else(conflict)?;
        chain.push(Revision {
            candidate: candidate.clone(),
            effective: *dates.get(sha).ok_or_else(conflict)?,
            check: Check {
                id: key,
                version: sha.into(),
                finding: Finding::Support(value.into()),
            },
        });
    }
    let keys = required
        .iter()
        .map(|k| k.as_str().ok_or_else(conflict))
        .collect::<AppResult<Vec<_>>>()?;
    as_of(&candidate, day, &keys, chain).map_err(|_| conflict())
}

#[cfg(test)]
mod revision_tests {
    use super::*;

    #[test]
    fn revision_plan_requires_exact_field_and_target() {
        let sha = "a".repeat(64);
        let day = "2020-06-01".parse().unwrap();
        let mut m = json!({
            "policy":{"required":["attribute_fact:one"],"decision":{
                "schema":"revision.v1","candidate":"HQ/13.2","predicate":"exercise_deadline",
                "verified_through":"2020-06-15","dates":{(sha.clone()):"2020-05-26"}}},
            "items":[{"target_sha256":sha,"target":{"kind":"attribute_fact","fact":"one",
                "predicate_key":"exercise_deadline","value":{"value":"2020-06-09"}}}],
            "support":{"attribute_fact:one":[sha]}
        });
        assert_eq!(
            revision_at(&m, day).unwrap().effect.as_deref(),
            Some("2020-06-09")
        );
        m["policy"]["decision"]["predicate"] = json!("exercise_dead");
        assert!(revision_at(&m, day).is_err());
        m["policy"]["decision"]["predicate"] = json!("exercise_deadline");
        m["policy"]["decision"]["dates"] = json!({("b".repeat(64)):"2020-05-26"});
        assert!(revision_at(&m, day).is_err());
    }
}
