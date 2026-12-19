use super::graph_routes::require_kb;
use crate::{auth::AuthUser, error::ApiResult, state::AppState};
use axum::{
    extract::{Path, State},
    http::header,
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use ontonexus_core::models::Role;
use ontonexus_store::virtual_profiles::{apply, decisions, Command};
use uuid::Uuid;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/kbs/{id}/virtual-profiles", post(handle).get(workspace))
        .route("/kbs/{id}/virtual-profiles/decisions", post(decisions))
        .route("/kbs/{id}/virtual-profiles/decisions/reviews", post(review))
}

async fn handle(
    State(s): State<AppState>,
    AuthUser(user): AuthUser,
    Path(kb): Path<Uuid>,
    Json(cmd): Json<Command>,
) -> ApiResult<impl IntoResponse> {
    require_kb(&s, &user, kb, Role::Viewer).await?;
    let result = apply(&s.pool, kb, user.id, cmd).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(result)))
}

async fn decisions(
    State(s): State<AppState>,
    AuthUser(user): AuthUser,
    Path(kb): Path<Uuid>,
    Json(cmd): Json<decisions::Command>,
) -> ApiResult<impl IntoResponse> {
    if !s.decision_preview {
        return Err(ontonexus_core::AppError::NotFound.into());
    }
    require_kb(&s, &user, kb, Role::Admin).await?;
    let result = decisions::apply(&s.pool, kb, user.id, cmd).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(result)))
}

async fn review(
    State(s): State<AppState>,
    AuthUser(user): AuthUser,
    Path(kb): Path<Uuid>,
    Json(cmd): Json<decisions::reviews::Command>,
) -> ApiResult<impl IntoResponse> {
    if !s.decision_preview {
        return Err(ontonexus_core::AppError::NotFound.into());
    }
    require_kb(&s, &user, kb, Role::Admin).await?;
    let result = decisions::reviews::apply(&s.pool, kb, user.id, cmd).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(result)))
}

async fn workspace(
    State(s): State<AppState>,
    AuthUser(user): AuthUser,
    Path(kb): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    if !s.decision_preview {
        return Err(ontonexus_core::AppError::NotFound.into());
    }
    require_kb(&s, &user, kb, Role::Admin).await?;
    let result = ontonexus_store::virtual_profiles::workspace::list(&s.pool, kb, user.id).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(result)))
}
