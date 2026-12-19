//! Authenticated human review. No service-token or public graph entry point.
use super::graph_routes::require_kb;
use crate::{auth::AuthUser, error::ApiResult, state::AppState};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use ontonexus_core::models::Role;
use ontonexus_store::{
    knowledge_reviews::{self as reviews, Context, Decision},
    knowledge_snapshots,
};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    import_id: Option<Uuid>,
    document_ids: Option<String>,
    additional_import_ids: Option<String>,
    purpose: String,
    scope: String,
    #[serde(default)]
    offset: usize,
}
pub async fn list(
    State(s): State<AppState>,
    AuthUser(u): AuthUser,
    Path(kb): Path<Uuid>,
    Query(p): Query<Page>,
) -> ApiResult<Json<Value>> {
    require_kb(&s, &u, kb, Role::Admin).await?;
    let c = Context {
        import_id: p.import_id,
        additional_import_ids: parse_ids(p.additional_import_ids)?,
        document_ids: parse_ids(p.document_ids)?,
        purpose: p.purpose,
        scope: p.scope,
    };
    Ok(Json(reviews::list(&s.pool, kb, u.id, c, p.offset).await?))
}
pub async fn decide(
    State(s): State<AppState>,
    AuthUser(u): AuthUser,
    Path(kb): Path<Uuid>,
    Json(d): Json<Decision>,
) -> ApiResult<Json<Value>> {
    require_kb(&s, &u, kb, Role::Admin).await?;
    Ok(Json(reviews::decide(&s.pool, kb, u.id, d).await?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revocation {
    reason: String,
}
pub async fn revoke(
    State(s): State<AppState>,
    AuthUser(u): AuthUser,
    Path((kb, id)): Path<(Uuid, Uuid)>,
    Json(d): Json<Revocation>,
) -> ApiResult<Json<Value>> {
    require_kb(&s, &u, kb, Role::Admin).await?;
    Ok(Json(
        reviews::revoke(&s.pool, kb, u.id, id, d.reason).await?,
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    context: Context,
    parent_id: Option<Uuid>,
}
pub async fn create(
    State(s): State<AppState>,
    AuthUser(u): AuthUser,
    Path(kb): Path<Uuid>,
    Json(d): Json<Draft>,
) -> ApiResult<Json<Value>> {
    require_kb(&s, &u, kb, Role::Admin).await?;
    Ok(Json(
        knowledge_snapshots::create(&s.pool, kb, u.id, d.context, d.parent_id).await?,
    ))
}
pub async fn get(
    State(s): State<AppState>,
    AuthUser(u): AuthUser,
    Path((kb, id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<Value>> {
    require_kb(&s, &u, kb, Role::Admin).await?;
    Ok(Json(knowledge_snapshots::get(&s.pool, kb, u.id, id).await?))
}

pub async fn policy(
    State(s): State<AppState>,
    AuthUser(u): AuthUser,
    Path(kb): Path<Uuid>,
    Json(p): Json<knowledge_snapshots::Policy>,
) -> ApiResult<Json<Value>> {
    require_kb(&s, &u, kb, Role::Owner).await?;
    Ok(Json(
        knowledge_snapshots::set_policy(&s.pool, kb, u.id, p).await?,
    ))
}
pub async fn publish(
    State(s): State<AppState>,
    AuthUser(u): AuthUser,
    Path((kb, id)): Path<(Uuid, Uuid)>,
    Json(v): Json<knowledge_snapshots::Version>,
) -> ApiResult<Json<Value>> {
    require_kb(&s, &u, kb, Role::Admin).await?;
    Ok(Json(
        knowledge_snapshots::publish(&s.pool, kb, u.id, id, v).await?,
    ))
}
pub async fn validate(
    State(s): State<AppState>,
    AuthUser(u): AuthUser,
    Path((kb, id)): Path<(Uuid, Uuid)>,
    Json(v): Json<knowledge_snapshots::Version>,
) -> ApiResult<Json<Value>> {
    require_kb(&s, &u, kb, Role::Admin).await?;
    Ok(Json(
        knowledge_snapshots::validate(&s.pool, kb, u.id, id, v).await?,
    ))
}
pub async fn replay(
    State(s): State<AppState>,
    AuthUser(u): AuthUser,
    Path((kb, id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<Value>> {
    require_kb(&s, &u, kb, Role::Admin).await?;
    Ok(Json(
        knowledge_snapshots::replay(&s.pool, kb, u.id, id).await?,
    ))
}

fn parse_ids(csv: Option<String>) -> Result<Vec<Uuid>, ontonexus_core::AppError> {
    csv.iter()
        .flat_map(|s| s.split(','))
        .map(Uuid::parse_str)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ontonexus_core::AppError::Validation("Invalid source ID".into()))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct DocumentPage {
    offset: u32,
}

pub async fn documents(
    State(s): State<AppState>,
    AuthUser(u): AuthUser,
    Path(kb): Path<Uuid>,
    Query(p): Query<DocumentPage>,
) -> ApiResult<Json<Value>> {
    require_kb(&s, &u, kb, Role::Admin).await?;
    Ok(Json(
        ontonexus_store::knowledge_documents::list(&s.pool, kb, u.id, p.offset).await?,
    ))
}

pub async fn trace(
    State(s): State<AppState>,
    AuthUser(u): AuthUser,
    Path((kb, id)): Path<(Uuid, Uuid)>,
    Json(v): Json<knowledge_snapshots::Version>,
) -> ApiResult<Json<Value>> {
    require_kb(&s, &u, kb, Role::Admin).await?;
    Ok(Json(
        knowledge_snapshots::traces::run(&s.pool, kb, u.id, id, v).await?,
    ))
}

pub async fn trace_history(
    State(s): State<AppState>,
    AuthUser(u): AuthUser,
    Path((kb, id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<Value>> {
    require_kb(&s, &u, kb, Role::Admin).await?;
    Ok(Json(
        knowledge_snapshots::traces::historical(&s.pool, kb, u.id, id).await?,
    ))
}
