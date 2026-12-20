//! Human review of a specific version of a fact source or rule. Never changes graph confidence.
use chrono::{DateTime, Utc};
use ontonexus_core::{AppError, AppResult};
use ontonexus_ingest::structured::canonical_sha256;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Context {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub document_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_import_ids: Vec<Uuid>,
    pub purpose: String,
    pub scope: String,
}

impl Context {
    pub(crate) fn batches(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.import_id
            .into_iter()
            .chain(self.additional_import_ids.iter().copied())
    }

    // A batch selection is a set. Keep the original single-batch wire format.
    pub(crate) fn normalized(mut self) -> Self {
        let mut ids: Vec<_> = self.batches().collect();
        ids.sort_unstable();
        ids.dedup();
        self.import_id = ids.first().copied();
        self.additional_import_ids = ids.into_iter().skip(1).collect();
        self.document_ids.sort_unstable();
        self.document_ids.dedup();
        self
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub context: Context,
    pub target_sha256: String,
    pub previous_id: Option<Uuid>,
    pub decision: String,
    pub reason: String,
    pub valid_until: Option<DateTime<Utc>>,
}

pub(crate) fn conflict() -> AppError {
    AppError::Conflict("Knowledge version or review changed. Refresh before submitting.".into())
}

pub(crate) async fn begin(
    pool: &PgPool,
    kb: Uuid,
    actor: Uuid,
) -> AppResult<Transaction<'static, Postgres>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL TIME ZONE 'UTC'")
        .execute(&mut *tx)
        .await?;
    check_admin(&mut tx, kb, actor).await?;
    Ok(tx)
}

pub(crate) async fn check_admin(conn: &mut PgConnection, kb: Uuid, actor: Uuid) -> AppResult<()> {
    // Recheck session privileges inside the transaction, holding the grant until commit.
    let admin: bool = sqlx::query_scalar(
        "SELECT is_admin FROM users WHERE id=$1 AND deactivated_at IS NULL FOR SHARE",
    )
    .bind(actor)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(AppError::Forbidden)?;
    if !admin
        && sqlx::query(
            "SELECT 1 FROM kb_members WHERE kb_id=$1 AND user_id=$2 AND role='admin' FOR SHARE",
        )
        .bind(kb)
        .bind(actor)
        .fetch_optional(&mut *conn)
        .await?
        .is_none()
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

pub(crate) fn field(s: &str, max: usize) -> bool {
    !s.is_empty() && s.trim() == s && s.chars().count() <= max && !s.contains('\0')
}

#[derive(Serialize, Deserialize)]
pub struct Item {
    // Audit a decision against a selected batch containing this row, even
    // when its original evidence came from a different (reused) import.
    #[serde(skip)]
    selected_import: Option<Uuid>,
    pub target_sha256: String,
    pub target: Value,
    pub review: Option<Value>,
    pub state: String,
}

pub(crate) async fn items(conn: &mut PgConnection, kb: Uuid, c: &Context) -> AppResult<Vec<Item>> {
    if !field(&c.purpose, 128) || !field(&c.scope, 256) {
        return Err(AppError::Validation("Invalid purpose or scope".into()));
    }
    let mut remaining = HashMap::new();
    let batches: Vec<_> = c.batches().collect();
    if batches.is_empty() && c.document_ids.is_empty() {
        return Err(AppError::Validation("Select an import or document".into()));
    }
    for &batch in &batches {
        let verified = crate::dataset_imports::verified_fact_batch_on(conn, kb, batch).await?;
        remaining.insert(batch, verified.evidence_count());
    }
    // The origin, not the duplicate upload, determines the identity of an approval.
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT transaction_timestamp()")
        .fetch_one(&mut *conn)
        .await?;
    let mut rows: Vec<(Option<Uuid>, Value, bool)> = sqlx::query_as(&format!(
        "SELECT DISTINCT i.import_id, jsonb_build_object(
             'kb_id',i.kb_id,'kind',i.record_type,'key',i.record_key,'content_sha256',i.content_sha256,
             'source_import',i.origin_import_id,'resource',i.origin_resource_id,'row',i.origin_row_number,
             'document',i.document_id,'evidence_sha256',i.evidence_sha256,
             'source_evidence',ARRAY(
                 SELECT jsonb_object_agg(substr(q.role,10),q.value)
                 FROM statement_qualifiers q
                 JOIN chunks ch ON ch.id=q.chunk_id AND ch.document_id=i.document_id
                 JOIN fact_evidence fe ON fe.fact_id=q.fact_id AND fe.chunk_id=ch.id
                 WHERE q.fact_id=i.statement_id AND ch.superseded_at IS NULL
                   AND q.role IN ('evidence.source_name','evidence.source_url','evidence.source_version',
                                  'evidence.locator','evidence.evidence_level','evidence.knowledge_id')
                 GROUP BY ch.id ORDER BY ch.id),
             'statement',i.statement_id,'fact',a.id,'subject',a.subject_id,'subject_name',se.canonical_name,
             'predicate',a.predicate_id,'predicate_key',r.key,'unit',r.unit,'datatype',r.datatype,
             'object',a.object_id,'object_name',oe.canonical_name,'value',a.object_value,
             'from',a.valid_from,'until',a.valid_to,'from_precision',a.valid_from_precision,
             'until_precision',a.valid_to_precision,'recorded_at',a.recorded_at,
             'temporal',r.temporal,'attested_from',a.attested_from,'attested_to',a.attested_to)
             || CASE WHEN m.previous_import_id IS NULL THEN '{{}}'::jsonb ELSE
                jsonb_build_object('correction',jsonb_build_object(
                    'previous_import_id',m.previous_import_id,'previous_sha256',m.previous_sha256,
                    'previous_fact',(SELECT prev.fact_id FROM dataset_import_fact_inputs prev
                        WHERE prev.kb_id=m.kb_id AND prev.import_id=m.previous_import_id
                          AND prev.record_type=m.record_type AND prev.record_key=m.record_key
                          AND prev.content_sha256=m.previous_sha256
                        ORDER BY prev.resource_id,prev.row_number LIMIT 1),
                    'reason',m.correction_reason,'actor_id',m.corrected_by,'at',m.corrected_at)) END,
             (m.current_version AND {holds} AND se.merged_into IS NULL
              AND (a.object_id IS NULL OR (oe.id IS NOT NULL AND oe.merged_into IS NULL)))
         FROM dataset_import_fact_inputs i
         JOIN dataset_import_record_map m ON m.kb_id=i.kb_id AND m.import_id=i.origin_import_id
           AND m.resource_id=i.origin_resource_id AND m.row_number=i.origin_row_number
           AND m.record_type=i.record_type AND m.record_key=i.record_key
         JOIN facts a ON a.id=i.fact_id AND a.kb_id=i.kb_id
         JOIN entities se ON se.id=a.subject_id AND se.kb_id=i.kb_id
         LEFT JOIN entities oe ON oe.id=a.object_id AND oe.kb_id=i.kb_id
         JOIN relation_types r ON r.id=a.predicate_id AND r.kb_id=i.kb_id
         WHERE i.kb_id=$1 AND i.import_id=ANY($2)
         UNION ALL
         SELECT NULL::uuid,jsonb_build_object('kb_id',r.kb_id,'kind','rule','rule',r.id,'name',r.name,
             'version',v.id,'definition',v.definition,'enabled',r.enabled,'updated_at',r.updated_at),
             r.enabled AND v.id IS NOT NULL
         FROM attribute_rules r LEFT JOIN attribute_rule_versions v
           ON v.kb_id=r.kb_id AND v.rule_id=r.id AND v.superseded_at IS NULL
         WHERE r.kb_id=$1 AND (
            NOT $4 OR NOT starts_with(COALESCE(v.definition->>'conclude_value',''),$5)
            OR NOT EXISTS (SELECT 1 FROM dataset_import_record_map rm
                WHERE rm.kb_id=r.kb_id AND rm.record_type='rule' AND rm.target_id=r.id)
            OR EXISTS (SELECT 1 FROM dataset_import_record_map rm
                WHERE rm.kb_id=r.kb_id AND rm.record_type='rule' AND rm.target_id=r.id
                  AND (rm.import_id=ANY($2) OR EXISTS (
                      SELECT 1 FROM dataset_import_fact_inputs i
                      JOIN statement_qualifiers q ON q.fact_id=i.statement_id
                        AND q.role='evidence.knowledge_id' AND q.value=to_jsonb(rm.record_key)
                      WHERE i.kb_id=$1 AND i.import_id=ANY($2)
                        AND i.origin_import_id=rm.import_id)))
         )",holds=crate::world_axis::facts_hold_at("a",3)))
        .bind(kb).bind(&batches).bind(now)
        // Only imported review-only rules follow virtual batch selection. Keep
        // ordinary and untracked guards. Reuploads reuse original evidence.
        .bind(c.scope.starts_with("virtual:") && !batches.is_empty())
        .bind(crate::virtual_profiles::package::PREFIX).fetch_all(&mut *conn).await?;
    // Check each batch before collapsing reuploads. Never let a second
    // batch compensate for a missing row in the first.
    for (batch, _, _) in &rows {
        if let Some(id) = batch {
            let count = remaining.get_mut(id).ok_or_else(conflict)?;
            *count = count.checked_sub(1).ok_or_else(conflict)?;
        }
    }
    if remaining.values().any(|n| *n != 0) {
        return Err(conflict());
    }
    if !c.document_ids.is_empty() {
        rows.extend(crate::knowledge_documents::targets(conn, kb, &c.document_ids, now).await?);
    }
    let reviews:HashMap<String,(Value,String)>=sqlx::query_as::<_,(String,Value,String)>(
        "SELECT r.target_sha256,to_jsonb(r)-'target',
            CASE WHEN r.valid_until<=now() THEN 'expired' ELSE r.decision END
         FROM knowledge_reviews r WHERE r.kb_id=$1 AND r.purpose=$2 AND r.scope=$3
           AND NOT EXISTS(SELECT 1 FROM knowledge_reviews n WHERE n.kb_id=r.kb_id AND n.previous_id=r.id)")
        .bind(kb).bind(&c.purpose).bind(&c.scope).fetch_all(&mut *conn).await?
        .into_iter().map(|(k,v,s)|(k,(v,s))).collect();
    let mut result = Vec::with_capacity(rows.len());
    for (selected_import, mut target, mut active) in rows {
        if crate::virtual_profiles::review_marked(&target["definition"]["conclude_value"]) {
            match crate::virtual_profiles::package::receipts::verify(
                conn,
                kb,
                serde_json::from_value(target["rule"].clone()).map_err(|_| conflict())?,
                &target["definition"],
            )
            .await
            {
                Ok(digest) => target["prepared_rule_sha256"] = json!(digest),
                // Pre-receipt packages remain visible but cannot inherit approval.
                Err(AppError::Conflict(_)) => active = false,
                Err(e) => return Err(e),
            }
        }
        let target_sha256 = canonical_sha256(&target);
        let (review, mut state) = reviews
            .get(&target_sha256)
            .map(|(v, s)| (Some(v.clone()), s.clone()))
            .unwrap_or((None, "pending".into()));
        if !active {
            state = "inactive".into();
        }
        result.push(Item {
            selected_import,
            target_sha256,
            target,
            review,
            state,
        });
    }
    result.sort_unstable_by(|a, b| {
        a.target_sha256
            .cmp(&b.target_sha256)
            .then(a.selected_import.cmp(&b.selected_import))
    });
    result.dedup_by(|a, b| a.target_sha256 == b.target_sha256);
    Ok(result)
}

pub async fn list(
    pool: &PgPool,
    kb: Uuid,
    actor: Uuid,
    c: Context,
    offset: usize,
) -> AppResult<Value> {
    let mut tx = begin(pool, kb, actor).await?;
    let c = c.normalized();
    let all = items(&mut tx, kb, &c).await?;
    let total = all.len();
    let policy = crate::knowledge_snapshots::policy(&mut tx, kb, &c).await?;
    let history = crate::knowledge_snapshots::history(&mut tx, kb, &c).await?;
    let checks = crate::knowledge_checks::Checks::load(&mut tx, kb, &all, &policy).await?;
    let mut warnings = checks.warnings(&c, &policy, &all);
    if !warnings.is_empty() {
        // Keep pagination out of immutable manifests. Every decision still uses the full hash.
        let offsets: HashMap<_, _> = all
            .iter()
            .enumerate()
            .map(|(n, i)| (i.target_sha256.as_str(), n))
            .collect();
        for warning in &mut warnings {
            if let Some(sources) = warning["sources"].as_array() {
                let positions: Vec<_> = sources
                    .iter()
                    .map(|s| s.as_str().and_then(|id| offsets.get(id)))
                    .collect();
                warning["offsets"] = json!(positions);
            }
        }
    }
    let page: Vec<_> = all.into_iter().skip(offset).take(100).collect();
    tx.commit().await?;
    Ok(
        json!({"context":c,"total":total,"items":page,"policy":policy,"history":history,"warnings":warnings}),
    )
}

pub async fn decide(pool: &PgPool, kb: Uuid, actor: Uuid, d: Decision) -> AppResult<Value> {
    if !matches!(d.decision.as_str(), "approved" | "rejected")
        || (d.valid_until.is_some() && d.decision != "approved")
    {
        return Err(AppError::Validation("Invalid knowledge decision".into()));
    }
    let mut tx = begin(pool, kb, actor).await?;
    let mut d = d;
    d.context = d.context.normalized();
    let item = items(&mut tx, kb, &d.context)
        .await?
        .into_iter()
        .find(|i| i.target_sha256 == d.target_sha256)
        .ok_or_else(conflict)?;
    if item
        .review
        .as_ref()
        .map(|v| &v["id"])
        .cloned()
        .unwrap_or(Value::Null)
        != json!(d.previous_id)
        || (d.decision == "approved" && item.state == "inactive")
    {
        return Err(conflict());
    }
    if item.target["kind"] != "rule" {
        d.context.import_id = item.selected_import;
    }
    append(tx, kb, actor, d, item.target).await
}

pub async fn revoke(
    pool: &PgPool,
    kb: Uuid,
    actor: Uuid,
    rid: Uuid,
    reason: String,
) -> AppResult<Value> {
    let mut tx = begin(pool, kb, actor).await?;
    // A stale/deleted source must not prevent revocation.
    let (import_id, purpose, scope, target_sha256, target): (
        Option<Uuid>,
        String,
        String,
        String,
        Value,
    ) = sqlx::query_as(
        "SELECT import_id,purpose,scope,target_sha256,target FROM knowledge_reviews
          WHERE kb_id=$1 AND id=$2 AND decision='approved'",
    )
    .bind(kb)
    .bind(rid)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;
    append(
        tx,
        kb,
        actor,
        Decision {
            context: Context {
                additional_import_ids: Vec::new(),
                document_ids: Vec::new(),
                import_id,
                purpose,
                scope,
            },
            target_sha256,
            previous_id: Some(rid),
            decision: "revoked".into(),
            reason,
            valid_until: None,
        },
        target,
    )
    .await
}

async fn append(
    mut tx: Transaction<'_, Postgres>,
    kb: Uuid,
    actor: Uuid,
    d: Decision,
    target: Value,
) -> AppResult<Value> {
    if !field(&d.reason, 2000) || d.valid_until.is_some_and(|end| end <= Utc::now()) {
        return Err(AppError::Validation("Invalid reason or expiry".into()));
    }
    let id = Uuid::now_v7();
    let row:Option<Value>=sqlx::query_scalar(
        "INSERT INTO knowledge_reviews AS r
        (id,kb_id,import_id,purpose,scope,target_sha256,target,decision,previous_id,actor_id,reason,valid_until)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
         ON CONFLICT DO NOTHING RETURNING to_jsonb(r)-'target'")
        .bind(id).bind(kb).bind(d.context.import_id).bind(&d.context.purpose).bind(&d.context.scope)
        .bind(&d.target_sha256).bind(target).bind(&d.decision).bind(d.previous_id).bind(actor)
        .bind(d.reason).bind(d.valid_until).fetch_optional(&mut *tx).await
        .map_err(|e|match &e {sqlx::Error::Database(db) if db.code().as_deref()==Some("40001")=>conflict(),_=>e.into()})?;
    let row = row.ok_or_else(conflict)?;
    crate::audit::record_on(
        &mut tx,
        Some(kb),
        Some(actor),
        "knowledge.review",
        "knowledge_review",
        Some(id),
        json!({"decision":d.decision,"target_sha256":d.target_sha256,"previous_id":d.previous_id}),
    )
    .await?;
    tx.commit().await?;
    Ok(row)
}
