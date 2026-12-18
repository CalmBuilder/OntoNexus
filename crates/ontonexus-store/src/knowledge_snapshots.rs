//! Immutable review drafts only. No decision service may consume them as ready knowledge.
use crate::knowledge_reviews::{begin, conflict, items, Context};
use ontonexus_core::{AppError, AppResult};
use ontonexus_ingest::structured::canonical_sha256;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::BTreeMap;
use uuid::Uuid;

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
    let candidates = items(&mut tx, kb, &c).await?;
    let mut support: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    let mut excluded = BTreeMap::new();
    for item in &candidates {
        if item.state == "approved" {
            let id = item.target["fact"]
                .as_str()
                .or_else(|| item.target["rule"].as_str())
                .ok_or_else(conflict)?;
            let key = format!(
                "{}:{}",
                item.target["kind"].as_str().ok_or_else(conflict)?,
                id
            );
            support
                .entry(key)
                .or_default()
                .push(item.target_sha256.as_str());
        } else {
            excluded.insert(&item.target_sha256, &item.state);
        }
    }
    let at: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT transaction_timestamp()")
        .fetch_one(&mut *tx)
        .await?;
    let manifest = json!({"schema":"knowledge.draft.v1","kb_id":kb,"context":c,"world_at":at,
        "recorded_at":at,"items":candidates,"support":support,"excluded":excluded,
        "warnings":["critical_constraints_not_verified"]});
    let hash = canonical_sha256(&manifest);
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO knowledge_snapshots(id,kb_id,parent_id,actor_id,manifest,snapshot_sha256)
        VALUES ($1,$2,$3,$4,$5,$6)",
    )
    .bind(id)
    .bind(kb)
    .bind(parent)
    .bind(actor)
    .bind(manifest)
    .bind(&hash)
    .execute(&mut *tx)
    .await?;
    let summary = json!({"id":id,"parent_id":parent,"status":"draft","snapshot_sha256":hash,
                       "supported_objects":support.len(),"excluded_sources":excluded.len()});
    crate::audit::record_on(
        &mut tx,
        Some(kb),
        Some(actor),
        "knowledge.snapshot",
        "knowledge_snapshot",
        Some(id),
        summary.clone(),
    )
    .await?;
    tx.commit().await?;
    Ok(summary)
}

pub async fn get(pool: &PgPool, kb: Uuid, actor: Uuid, id: Uuid) -> AppResult<Value> {
    let mut tx = begin(pool, kb, actor).await?;
    let row: Value = sqlx::query_scalar(
        "SELECT to_jsonb(s) FROM knowledge_snapshots s WHERE kb_id=$1 AND id=$2",
    )
    .bind(kb)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;
    if row["snapshot_sha256"] != canonical_sha256(&row["manifest"]) {
        return Err(conflict());
    }
    tx.commit().await?;
    Ok(row)
}
