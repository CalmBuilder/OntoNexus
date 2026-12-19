//! Document and push evidence goes through the same decisions as import rows.
use crate::knowledge_reviews::{begin, conflict};
use chrono::{DateTime, Utc};
use ontonexus_core::AppResult;
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

// Use the current version ledger, including when a chunk is reused across versions.
// A structured import's generated document must never bypass batch verification.
const LIVE: &str = "
 FROM documents d
 JOIN document_versions v ON v.document_id=d.id AND v.sha256=d.sha256
    AND v.version=(SELECT max(version) FROM document_versions WHERE document_id=d.id)
 LEFT JOIN sources src ON src.id=d.source_id AND src.kb_id=d.kb_id
 JOIN chunks ch ON ch.document_id=d.id AND ch.kb_id=d.kb_id AND ch.superseded_at IS NULL AND ch.doc_version=v.version
 JOIN fact_evidence fe ON fe.chunk_id=ch.id AND fe.document_id=d.id
 JOIN facts st ON st.id=fe.fact_id AND st.kb_id=d.kb_id AND st.layer='open' AND st.invalidated_at IS NULL
 JOIN typed_fact_sources t ON t.statement_id=st.id
 JOIN facts a ON a.id=t.fact_id AND a.kb_id=d.kb_id AND a.layer='typed' AND a.invalidated_at IS NULL
 JOIN relation_types r ON r.id=a.predicate_id AND r.kb_id=d.kb_id
 JOIN entities se ON se.id=a.subject_id AND se.kb_id=d.kb_id
 WHERE d.kb_id=$1 AND d.deleted_at IS NULL AND d.purged_at IS NULL AND d.missing_since IS NULL
 AND d.status='ready' AND d.graph_status='done'
 AND (d.source_id IS NULL OR (src.kind IN ('api','statements','upload','url','rss','watch_folder','custom') AND NOT (src.config ? 'structured_import_id')))
 AND NOT EXISTS (SELECT 1 FROM errata_actions ea WHERE ea.statement_id=st.id
    AND ea.predicate_id=a.predicate_id AND ea.status='applied' AND ea.action IN ('retract','revise'))
 AND NOT EXISTS (SELECT 1 FROM dataset_imports b WHERE b.source_id=d.source_id)
 AND NOT EXISTS (SELECT 1 FROM dataset_import_record_map m WHERE m.kb_id=d.kb_id AND m.evidence_document_id=d.id)";

pub async fn list(pool: &PgPool, kb: Uuid, actor: Uuid, offset: u32) -> AppResult<Value> {
    let mut tx = begin(pool, kb, actor).await?;
    let result = sqlx::query_scalar(&format!("WITH eligible AS (
        SELECT DISTINCT d.id,d.filename,coalesce(src.kind,'upload') AS kind,v.version
        {LIVE})
        SELECT jsonb_build_object('total',(SELECT count(*) FROM eligible),
          'documents',ARRAY(SELECT to_jsonb(e) FROM eligible e ORDER BY filename,id LIMIT 50 OFFSET $2))"))
        .bind(kb).bind(i64::from(offset)).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(result)
}

pub(crate) async fn targets(
    conn: &mut PgConnection,
    kb: Uuid,
    ids: &[Uuid],
    now: DateTime<Utc>,
) -> AppResult<Vec<(Option<Uuid>, Value, bool)>> {
    // Lock optional parents separately (Postgres cannot lock a nullable outer join).
    sqlx::query(
        "SELECT 1 FROM sources WHERE kb_id=$1 AND id IN
        (SELECT source_id FROM documents WHERE kb_id=$1 AND id=ANY($2)) FOR SHARE",
    )
    .bind(kb)
    .bind(ids)
    .execute(&mut *conn)
    .await
    .map_err(crate::knowledge_snapshots::write_error)?;
    let rows: Vec<(Uuid, Value, bool)> = sqlx::query_as(&format!(
        "WITH evidence AS (
          SELECT d.id, ch.id AS chunk, a.object_id,
           jsonb_build_object('kb_id',d.kb_id,'origin','document','document',d.id,
            'key',d.filename,'external_key',d.external_key,'source_id',d.source_id,
            'source_kind',coalesce(src.kind,'upload'),'content_sha256',d.sha256,
            'version',v.version,'doc_time',d.doc_time,'doc_time_source',d.doc_time_source,
            'kind',CASE WHEN a.object_id IS NULL THEN 'attribute_fact' ELSE 'relation_fact' END,
            'statement',st.id,'phrase',st.phrase,'fact',a.id,'subject',a.subject_id,
            'subject_name',se.canonical_name,'object',a.object_id,'value',a.object_value,
            'predicate',a.predicate_id,'predicate_key',r.key,'unit',r.unit,'datatype',r.datatype,
            'from',a.valid_from,'until',a.valid_to,'from_precision',a.valid_from_precision,
            'until_precision',a.valid_to_precision,'recorded_at',a.recorded_at,
            'temporal',r.temporal,'attested_from',a.attested_from,'attested_to',a.attested_to) AS target,
           jsonb_build_object('chunk',ch.id,'seq',ch.seq,'from',ch.char_start,'until',ch.char_end,
              'quote_start',fe.quote_start,'quote_end',fe.quote_end,'anchor',ch.anchor,
              'origin',ch.origin,'origin_model',ch.origin_model,'chunk_version',ch.doc_version,
              'text_sha256',encode(sha256(convert_to(ch.text,'UTF8')),'hex'),
              'evidence_sha256',encode(sha256(convert_to(to_jsonb(fe)::text,'UTF8')),'hex')) AS locator,
           ({holds} AND se.merged_into IS NULL) AS active
          {LIVE} AND d.id=ANY($2) FOR SHARE OF d,v,ch,fe,st,t,a,r,se
        )
        SELECT e.id,e.target || jsonb_build_object('object_name',oe.canonical_name,
                'source_evidence',jsonb_agg(e.locator ORDER BY e.chunk)),
               e.active AND (e.object_id IS NULL OR (oe.id IS NOT NULL AND oe.merged_into IS NULL))
        FROM evidence e LEFT JOIN LATERAL (
            SELECT id,canonical_name,merged_into FROM entities WHERE kb_id=$1 AND id=e.object_id FOR SHARE
        ) oe ON true
        GROUP BY e.id,e.target,e.active,e.object_id,oe.id,oe.canonical_name,oe.merged_into",
        holds=crate::world_axis::facts_hold_at("a",3)))
        .bind(kb).bind(ids).bind(now).fetch_all(conn).await.map_err(crate::knowledge_snapshots::write_error)?;
    if rows
        .iter()
        .map(|r| r.0)
        .collect::<std::collections::HashSet<_>>()
        .len()
        != ids.len()
    {
        return Err(conflict());
    }
    Ok(rows
        .into_iter()
        .map(|(_, target, active)| (None, target, active))
        .collect())
}
