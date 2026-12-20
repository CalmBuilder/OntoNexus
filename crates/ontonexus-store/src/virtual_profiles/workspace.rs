//! Navigation metadata only. Report bodies, signatures and delivery content
//! must go through the original transaction checks on every open.
use crate::knowledge_reviews::begin;
use ontonexus_core::AppResult;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

pub async fn list(pool: &PgPool, kb: Uuid, actor: Uuid) -> AppResult<Value> {
    let mut tx = begin(pool, kb, actor).await?;
    let issuer: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM virtual_profile_issuers
        WHERE kb_id=$1 AND actor_id=$2 FOR SHARE)",
    )
    .bind(kb)
    .bind(actor)
    .fetch_one(&mut *tx)
    .await?;
    let catalog: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('scenario',scenario,'domain',domain,
        'display',coalesce((SELECT display FROM virtual_field_templates t WHERE t.kb_id=$1
                   AND t.scenario=virtual_scoped_features.scenario),'{}'::jsonb),
        'source_labels',coalesce(jsonb_object_agg(field_key,label) FILTER (WHERE label IS NOT NULL),'{}'::jsonb)
          ,'labels',coalesce(jsonb_object_agg(predicate_key,label) FILTER (WHERE label IS NOT NULL),'{}'::jsonb),
        'purposes',array_agg(DISTINCT purpose ORDER BY purpose))
        FROM virtual_scoped_features
        WHERE kb_id=$1 GROUP BY scenario,domain ORDER BY scenario",
    )
    .bind(kb)
    .fetch_all(&mut *tx)
    .await?;
    let members: Vec<Value> = if issuer {
        sqlx::query_scalar(
            "SELECT jsonb_build_object('id',u.id,'name',u.display_name,'email',u.email)
            FROM users u JOIN knowledge_bases k ON k.id=$1 JOIN workspaces w ON w.id=k.workspace_id
            LEFT JOIN kb_members m ON m.kb_id=k.id AND m.user_id=u.id
            WHERE u.id<>$2 AND u.deactivated_at IS NULL AND u.org_id=w.org_id
            AND (u.is_admin OR m.role='admin') ORDER BY u.display_name,u.id",
        )
        .bind(kb)
        .bind(actor)
        .fetch_all(&mut *tx)
        .await?
    } else {
        vec![]
    };
    let profiles: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('subject_id',h.subject_id,
        'profile_version',h.profile_version,'scenario',v.scenario,'created_at',v.created_at,
        'grants',coalesce(gs.grants,'[]'::jsonb))
        FROM virtual_profile_heads h JOIN virtual_profile_versions v USING(kb_id,subject_id,profile_version)
        LEFT JOIN LATERAL (
            SELECT jsonb_agg(jsonb_build_object('id',g.grant_version,'recipient',g.actor_id,
                'purpose',g.purpose,'operation',g.operation,'expires',g.expires_at,
                'active',g.valid_from<=now() AND now()<g.expires_at) ORDER BY g.valid_from) grants
            FROM virtual_profile_grants g WHERE g.kb_id=h.kb_id AND g.subject_id=h.subject_id
            AND g.profile_version=h.profile_version AND g.revoked_at IS NULL
            AND ($3 OR (g.actor_id=$2 AND g.valid_from<=now() AND now()<g.expires_at))
        ) gs ON true
        WHERE h.kb_id=$1 AND ($3 OR gs.grants IS NOT NULL) ORDER BY v.created_at DESC",
    )
        .bind(kb).bind(actor).bind(issuer).fetch_all(&mut *tx).await?;
    let snapshots: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id',s.id,'sha',s.snapshot_sha256,
        'purpose',p.purpose,'scenario',substr(p.scope,9),'created_at',s.recorded_at)
        FROM knowledge_snapshots s JOIN knowledge_policies p ON p.kb_id=s.kb_id
        AND p.id::text=s.manifest->'policy'->>'id'
        WHERE s.kb_id=$1 AND s.status='ready' AND p.scope LIKE 'virtual:%'
        AND p.decision->>'schema' IN ('numeric.v1','typed.v1','candidates.v1')
        AND NOT EXISTS(SELECT FROM knowledge_policies n WHERE n.kb_id=p.kb_id AND n.previous_id=p.id)
        ORDER BY s.recorded_at DESC",
    ).bind(kb).fetch_all(&mut *tx).await?;
    let runs: Vec<Value> = sqlx::query_scalar(
        "WITH active AS (
        SELECT g.* FROM virtual_profile_grants g JOIN virtual_profile_heads h USING(kb_id,subject_id,profile_version)
        WHERE g.kb_id=$1 AND g.revoked_at IS NULL AND g.valid_from<=now() AND now()<g.expires_at)
        SELECT jsonb_build_object('id',r.run_id,'mine',r.actor_id=$2,'subject_id',x.subject_id,
        'purpose',x.purpose,'submitted',r.submitted_at,'snapshot',r.snapshot_id,
        'review_id',v.review_id,'signed',v.signed_at,'published',p.published_at,
        'state',CASE WHEN p.run_id IS NOT NULL THEN 'published' WHEN v.run_id IS NOT NULL THEN v.decision
            WHEN d.run_id IS NOT NULL THEN 'pending' ELSE 'queued' END)
        FROM virtual_decision_requests r
        JOIN active x ON x.grant_version=r.execute_grant
        JOIN active a ON a.grant_version=r.read_grant
        LEFT JOIN virtual_decision_reports d ON d.kb_id=r.kb_id AND d.run_id=r.run_id
        LEFT JOIN virtual_decision_reviews v ON v.kb_id=r.kb_id AND v.run_id=r.run_id
        LEFT JOIN virtual_decision_publications p ON p.kb_id=r.kb_id AND p.run_id=r.run_id
        WHERE r.kb_id=$1 AND (r.actor_id=$2 OR (d.run_id IS NOT NULL AND p.run_id IS NULL
          AND (v.run_id IS NULL OR v.reviewer_id=$2)
          AND (SELECT count(DISTINCT g.operation) FROM active g WHERE g.subject_id=x.subject_id
            AND g.actor_id=$2 AND g.purpose=x.purpose AND g.operation IN ('read','review')
            AND (v.run_id IS NULL OR g.grant_version IN (v.read_grant,v.review_grant)))=2))
        ORDER BY r.submitted_at DESC",
    )
        .bind(kb).bind(actor).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    Ok(
        json!({"field_limit":super::catalog::field_limit(),"actor":actor,"issuer":issuer,"catalog":catalog,"members":members,"profiles":profiles,
        "snapshots":snapshots,"runs":runs}),
    )
}
