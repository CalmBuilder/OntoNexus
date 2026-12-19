//! 结构化数据集导入 API（契约 §5）。会话认证；写操作 Editor，读操作 Viewer。

use axum::extract::multipart::MultipartRejection;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use ontonexus_core::models::Role;
use ontonexus_core::AppError;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::graph_routes::require_kb;
use crate::auth::AuthUser;
use crate::dataset_import::{self as svc, RawUpload};
use crate::error::ApiResult;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

pub async fn list(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(kb_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    require_kb(&state, &user, kb_id, Role::Viewer).await?;
    let limit = q.limit.unwrap_or(20).clamp(1, 50);
    let offset = q.offset.unwrap_or(0).max(0);
    let (imports, total) =
        ontonexus_store::dataset_imports::list_imports(&state.pool, kb_id, limit, offset).await?;
    Ok(Json(json!({"imports": imports, "total": total})))
}

pub async fn create(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(kb_id): Path<Uuid>,
    multipart: Result<Multipart, MultipartRejection>,
) -> ApiResult<Json<Value>> {
    require_kb(&state, &user, kb_id, Role::Editor).await?;
    let mut multipart = multipart
        .map_err(|e| AppError::invalid_detail("bad_upload", "Malformed upload", e.to_string()))?;
    let mut name: Option<String> = None;
    let mut mode: Option<String> = None;
    let mut files: Vec<RawUpload> = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::invalid_detail("bad_upload", "Malformed upload", e.to_string()))?
    {
        let field_name = field.name().unwrap_or_default().to_string();
        if field_name == "name" || field_name == "mode" {
            let text = field.text().await.map_err(|e| {
                AppError::invalid_detail("bad_upload", "Malformed upload", e.to_string())
            })?;
            if field_name == "name" {
                name = Some(text);
            } else {
                mode = Some(text.trim().to_string());
            }
            continue;
        }
        let Some(filename) = field.file_name().map(String::from) else {
            continue;
        };
        let bytes = field.bytes().await.map_err(|e| {
            AppError::invalid_detail("upload_read_failed", "Failed to read upload", e.to_string())
        })?;
        files.push(RawUpload {
            filename,
            bytes: bytes.to_vec(),
        });
    }
    let (id, detail) = svc::create_import(&state, user.id, kb_id, name, mode, files).await?;
    let _ = id;
    Ok(Json(json!({"import": detail})))
}

#[derive(Deserialize)]
pub struct DetailQuery {
    #[serde(default)]
    pub include_samples: Option<bool>,
}

pub async fn get_one(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((kb_id, import_id)): Path<(Uuid, Uuid)>,
    Query(q): Query<DetailQuery>,
) -> ApiResult<Json<Value>> {
    require_kb(&state, &user, kb_id, Role::Viewer).await?;
    let detail =
        svc::import_detail(&state, kb_id, import_id, q.include_samples.unwrap_or(false)).await?;
    Ok(Json(json!({"import": detail})))
}

pub async fn patch_mapping(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((kb_id, import_id)): Path<(Uuid, Uuid)>,
    body: Result<Json<Value>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    require_kb(&state, &user, kb_id, Role::Editor).await?;
    let Json(body) = body.map_err(|e| {
        AppError::invalid_detail("invalid_mapping", "Invalid mapping JSON", e.to_string())
    })?;
    let mut body = body;
    if let Some(c) = body.pointer_mut("/options/correction") {
        require_kb(&state, &user, kb_id, Role::Admin).await?;
        if let Some(obj) = c.as_object_mut() {
            obj.insert("actor_id".into(), json!(user.id));
        }
    }
    let detail = svc::patch_mapping(&state, kb_id, import_id, body).await?;
    Ok(Json(json!({"import": detail})))
}

pub async fn preview(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((kb_id, import_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<Value>> {
    require_kb(&state, &user, kb_id, Role::Editor).await?;
    let detail = svc::preview_import(&state, kb_id, import_id).await?;
    Ok(Json(json!({"import": detail})))
}

#[derive(Deserialize)]
pub struct IssuesQuery {
    #[serde(default)]
    pub severity: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub resource_id: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub per: Option<String>,
}

pub async fn issues(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((kb_id, import_id)): Path<(Uuid, Uuid)>,
    Query(q): Query<IssuesQuery>,
) -> ApiResult<Json<Value>> {
    require_kb(&state, &user, kb_id, Role::Viewer).await?;
    let severity = q
        .severity
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(s) = severity {
        if !matches!(s, "error" | "warning" | "info") {
            return Err(AppError::invalid(
                "bad_issue_filter",
                "severity must be error, warning or info",
            )
            .into());
        }
    }
    let code = q.code.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let resource_id = match q
        .resource_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(
            raw.parse::<Uuid>()
                .map_err(|_| AppError::invalid("bad_issue_filter", "resource_id must be a UUID"))?,
        ),
        None => None,
    };
    let parse_int = |raw: Option<&str>, field: &str| -> ApiResult<Option<i64>> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => s.parse::<i64>().map(Some).map_err(|_| {
                AppError::invalid("bad_issue_filter", format!("{field} must be an integer")).into()
            }),
            None => Ok(None),
        }
    };
    let page = parse_int(q.page.as_deref(), "page")?.unwrap_or(0).max(0);
    let per = parse_int(q.per.as_deref(), "per")?
        .unwrap_or(20)
        .clamp(1, 100);
    let (rows, total) = ontonexus_store::dataset_imports::page_issues(
        &state.pool,
        kb_id,
        import_id,
        ontonexus_store::dataset_imports::IssuePageQuery {
            severity,
            code,
            resource_id,
            page,
            per,
        },
    )
    .await?;
    Ok(Json(json!({
        "issues": rows,
        "total": total,
        "page": page,
        "per": per,
    })))
}

#[derive(Deserialize)]
pub struct DownloadQuery {
    #[serde(default)]
    pub format: Option<String>,
}

fn csv_cell(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub async fn issues_download(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((kb_id, import_id)): Path<(Uuid, Uuid)>,
    Query(q): Query<DownloadQuery>,
) -> ApiResult<Response> {
    require_kb(&state, &user, kb_id, Role::Viewer).await?;
    let format = q.format.as_deref().unwrap_or("jsonl").trim();
    if !matches!(format, "jsonl" | "csv") {
        return Err(AppError::invalid("bad_format", "format must be jsonl or csv").into());
    }
    let import =
        ontonexus_store::dataset_imports::get_import(&state.pool, kb_id, import_id).await?;
    let sha = import
        .validation
        .pointer("/issue_summary/report_sha256")
        .and_then(Value::as_str)
        .map(str::to_string);
    let Some(sha) = sha else {
        return Err(AppError::NotFound.into());
    };
    let raw = state.blob.get(&sha).await.map_err(AppError::Other)?;
    let bytes = if format == "jsonl" {
        raw
    } else {
        let header = "id,import_id,file_id,resource_id,filename,resource_key,sheet_name,row_number,column_name,severity,code,message,raw";
        let mut out = String::new();
        out.push_str(header);
        out.push('\n');
        for line in raw.split(|b| *b == b'\n') {
            if line.is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            let get = |k: &str| -> String {
                match v.get(k) {
                    None | Some(Value::Null) => String::new(),
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                }
            };
            let raw_text = match v.get("raw") {
                None | Some(Value::Null) => String::new(),
                Some(raw_v) => serde_json::to_string(raw_v).unwrap_or_default(),
            };
            let cols = [
                get("id"),
                get("import_id"),
                get("file_id"),
                get("resource_id"),
                get("filename"),
                get("resource_key"),
                get("sheet_name"),
                get("row_number"),
                get("column_name"),
                get("severity"),
                get("code"),
                get("message"),
                raw_text,
            ];
            out.push_str(
                &cols
                    .iter()
                    .map(|c| csv_cell(c))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            out.push('\n');
        }
        out.into_bytes()
    };
    let content_type = if format == "jsonl" {
        "application/x-ndjson; charset=utf-8"
    } else {
        "text/csv; charset=utf-8"
    };
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    let disposition =
        format!("attachment; filename=\"dataset-import-{import_id}-issues.{format}\"");
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition)
            .map_err(|_| anyhow::anyhow!("invalid content-disposition"))?,
    );
    Ok((StatusCode::OK, headers, bytes).into_response())
}

pub async fn commit(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((kb_id, import_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_kb(&state, &user, kb_id, Role::Editor).await?;
    let import =
        ontonexus_store::dataset_imports::get_import(&state.pool, kb_id, import_id).await?;
    if import.options.get("correction").is_some() {
        require_kb(&state, &user, kb_id, Role::Admin).await?;
    }
    if matches!(import.status.as_str(), "queued" | "running") {
        return Err(AppError::CodedConflict {
            code: "import_already_running",
            message: "This import is already queued or running.".into(),
        }
        .into());
    }
    if !matches!(import.status.as_str(), "validated" | "failed") {
        return Err(AppError::CodedConflict {
            code: "import_not_ready",
            message: "Preview must succeed before commit.".into(),
        }
        .into());
    }
    if import.validated_sha.is_none()
        || import.validation.is_null()
        || import.validation.as_object().is_some_and(|m| m.is_empty())
    {
        return Err(AppError::CodedConflict {
            code: "import_not_ready",
            message: "Preview must succeed before commit.".into(),
        }
        .into());
    }
    let files = ontonexus_store::dataset_imports::list_files(&state.pool, import_id).await?;
    let resources =
        ontonexus_store::dataset_imports::list_resources(&state.pool, import_id).await?;
    let computed = svc::mapping_sha(&import.options, &files, &resources);
    if computed != import.mapping_sha
        || import.validated_sha.as_deref() != Some(import.mapping_sha.as_str())
    {
        return Err(AppError::CodedConflict {
            code: "import_mapping_changed",
            message: "The validated plan is stale; preview again.".into(),
        }
        .into());
    }
    let (import, job_id) =
        ontonexus_store::dataset_imports::begin_commit(&state.pool, kb_id, import_id, &computed)
            .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "import_id": import.id,
            "status": import.status,
            "job_id": job_id,
        })),
    ))
}

pub async fn cancel(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((kb_id, import_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<Value>> {
    require_kb(&state, &user, kb_id, Role::Editor).await?;
    let import =
        ontonexus_store::dataset_imports::cancel_import(&state.pool, kb_id, import_id).await?;
    Ok(Json(json!({
        "import_id": import.id,
        "status": import.status,
    })))
}

pub async fn templates(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(kb_id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    require_kb(&state, &user, kb_id, Role::Viewer).await?;
    let templates = ontonexus_store::dataset_imports::list_templates(&state.pool, kb_id).await?;
    Ok(Json(json!({"templates": templates})))
}

pub async fn create_template(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(kb_id): Path<Uuid>,
    body: Result<Json<Value>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    require_kb(&state, &user, kb_id, Role::Editor).await?;
    let Json(body) = body.map_err(|e| {
        AppError::invalid_detail("invalid_template", "Invalid template JSON", e.to_string())
    })?;
    let id = svc::create_template(&state, kb_id, user.id, body).await?;
    Ok(Json(json!({"id": id})))
}

pub async fn delete_template(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((kb_id, template_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<Value>> {
    require_kb(&state, &user, kb_id, Role::Editor).await?;
    ontonexus_store::dataset_imports::delete_template(&state.pool, kb_id, template_id).await?;
    Ok(Json(json!({"ok": true})))
}
