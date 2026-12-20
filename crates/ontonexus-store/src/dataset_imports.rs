//! Store layer for deterministic structured dataset imports (migration 0127).
//! SQL is confined here; server orchestration never writes raw SQL.

use ontonexus_core::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct DatasetImport {
    pub id: Uuid,
    pub kb_id: Uuid,
    pub name: String,
    pub mode: String,
    pub status: String,
    pub stage: Option<String>,
    pub source_id: Option<Uuid>,
    pub mapping_sha: String,
    pub validated_sha: Option<String>,
    pub options: Value,
    pub summary: Value,
    pub validation: Value,
    pub error: Option<String>,
    pub job_id: Option<i64>,
    pub imported_by: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub validated_at: Option<chrono::DateTime<chrono::Utc>>,
    pub started_at: Option<chrono::DateTime<chrono::Utc>>,
    pub finished_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct DatasetImportFile {
    pub id: Uuid,
    pub import_id: Uuid,
    pub position: i32,
    pub filename: String,
    pub format: String,
    pub byte_size: i64,
    pub sha256: String,
    pub status: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct DatasetImportResource {
    pub id: Uuid,
    pub import_id: Uuid,
    pub file_id: Uuid,
    pub position: i32,
    pub resource_key: String,
    pub source_path: Option<String>,
    pub sheet_name: Option<String>,
    pub sheet_index: Option<i32>,
    pub sheet_state: Option<String>,
    pub role: Option<String>,
    pub ignored: bool,
    pub header_rows: i32,
    pub dialect: Value,
    pub schema: Value,
    pub mapping: Value,
    pub row_count: Option<i64>,
    pub header_guess: Value,
    pub status: String,
    pub checkpoint: Value,
    pub stats: Value,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewImportResource {
    pub resource_key: String,
    pub source_path: Option<String>,
    pub sheet_name: Option<String>,
    pub sheet_index: Option<i32>,
    pub sheet_state: Option<String>,
    pub role: Option<String>,
    pub ignored: bool,
    pub header_rows: i32,
    pub dialect: Value,
    pub schema: Value,
    pub mapping: Value,
    pub row_count: Option<i64>,
    pub header_guess: Value,
}

#[derive(Debug, Clone)]
pub struct NewImportFile {
    pub filename: String,
    pub format: String,
    pub byte_size: i64,
    pub sha256: String,
    pub status: String,
    pub error: Option<String>,
    pub resources: Vec<NewImportResource>,
}

#[derive(Debug, Clone)]
pub struct NewIssue {
    pub id: Uuid,
    pub file_id: Option<Uuid>,
    pub resource_id: Option<Uuid>,
    pub sheet_name: Option<String>,
    pub row_number: Option<i64>,
    pub column_name: Option<String>,
    pub severity: String,
    pub code: String,
    pub message: String,
    pub raw: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct ResourceMappingUpdate {
    pub resource_id: Uuid,
    pub role: Option<String>,
    pub ignored: bool,
    pub header_rows: i32,
    pub dialect: Value,
    pub schema: Value,
    pub mapping: Value,
    pub row_count: Option<i64>,
    pub header_guess: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct PreviewResourceUpdate {
    pub resource_id: Uuid,
    pub status: String,
    pub stats: Value,
    pub row_count: Option<i64>,
    pub checkpoint: Option<Value>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct DatasetImportIssue {
    pub id: Uuid,
    pub import_id: Uuid,
    pub file_id: Option<Uuid>,
    pub resource_id: Option<Uuid>,
    pub sheet_name: Option<String>,
    pub row_number: Option<i64>,
    pub column_name: Option<String>,
    pub severity: String,
    pub code: String,
    pub message: String,
    pub raw: Option<Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct DatasetImportTemplate {
    pub id: Uuid,
    pub kb_id: Uuid,
    pub name: String,
    pub mapping: Value,
    pub created_by: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct RecordMapRow {
    pub id: Uuid,
    pub kb_id: Uuid,
    pub import_id: Uuid,
    pub resource_id: Uuid,
    pub row_number: i64,
    pub record_key: String,
    pub record_type: String,
    pub content_sha256: String,
    pub target_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactCorrection {
    pub record_type: String,
    pub record_key: String,
    pub previous_import_id: Uuid,
    pub previous_sha256: String,
    pub new_sha256: String,
    pub reason: String,
    pub actor_id: Uuid,
}

pub fn correction(options: &Value) -> AppResult<Option<FactCorrection>> {
    let Some(value) = options.get("correction") else {
        return Ok(None);
    };
    let invalid = || AppError::Validation("Invalid fact correction".into());
    let c: FactCorrection = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    if !matches!(c.record_type.as_str(), "relation_fact" | "attribute_fact")
        || c.record_key.trim().is_empty()
        || !crate::knowledge_reviews::field(&c.reason, 2000)
        || c.previous_sha256 == c.new_sha256
        || [&c.previous_sha256, &c.new_sha256]
            .iter()
            .any(|h| h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(invalid());
    }
    Ok(Some(c))
}

pub async fn correction_statement(pool: &PgPool, kb: Uuid, c: &FactCorrection) -> AppResult<Uuid> {
    let mut tx = crate::knowledge_reviews::begin(pool, kb, c.actor_id).await?;
    let statement = sqlx::query_scalar(
        "SELECT m.statement_id FROM dataset_import_record_map m
        JOIN dataset_imports b ON b.kb_id=m.kb_id AND b.id=m.import_id
        WHERE m.kb_id=$1 AND m.import_id=$2 AND m.record_type=$3 AND m.record_key=$4
          AND m.current_version AND m.content_sha256=$5 AND m.statement_id IS NOT NULL
          AND b.status='completed'",
    )
    .bind(kb)
    .bind(c.previous_import_id)
    .bind(&c.record_type)
    .bind(&c.record_key)
    .bind(&c.previous_sha256)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        AppError::Conflict(
            "Only a current, completed source with provenance can be corrected".into(),
        )
    })?;
    tx.commit().await?;
    Ok(statement)
}

pub struct RecordMapWrite {
    pub kb_id: Uuid,
    pub import_id: Uuid,
    pub resource_id: Uuid,
    pub row_number: i64,
    pub record_key: String,
    pub record_type: String,
    pub content_sha256: String,
    pub target_id: Uuid,
}

#[expect(
    clippy::too_many_arguments,
    reason = "Preserve the public import creation API"
)]
pub async fn create_import(
    pool: &PgPool,
    kb_id: Uuid,
    name: &str,
    mode: &str,
    mapping_sha: &str,
    options: Value,
    imported_by: Option<Uuid>,
    files: Vec<NewImportFile>,
) -> AppResult<(
    DatasetImport,
    Vec<DatasetImportFile>,
    Vec<DatasetImportResource>,
)> {
    let mut tx = pool.begin().await?;
    let import_id = Uuid::now_v7();
    let import: DatasetImport = sqlx::query_as(
        "INSERT INTO dataset_imports
            (id, kb_id, name, mode, status, mapping_sha, options, imported_by)
         VALUES ($1, $2, $3, $4, 'draft', $5, $6, $7)
         RETURNING *",
    )
    .bind(import_id)
    .bind(kb_id)
    .bind(name)
    .bind(mode)
    .bind(mapping_sha)
    .bind(options)
    .bind(imported_by)
    .fetch_one(&mut *tx)
    .await?;
    let mut out_files = Vec::new();
    let mut out_resources = Vec::new();
    for (fidx, f) in files.into_iter().enumerate() {
        let file_id = Uuid::now_v7();
        let file: DatasetImportFile = sqlx::query_as(
            "INSERT INTO dataset_import_files
                (id, import_id, position, filename, format, byte_size, sha256, status, error)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
             RETURNING *",
        )
        .bind(file_id)
        .bind(import_id)
        .bind(fidx as i32)
        .bind(&f.filename)
        .bind(&f.format)
        .bind(f.byte_size)
        .bind(&f.sha256)
        .bind(&f.status)
        .bind(&f.error)
        .fetch_one(&mut *tx)
        .await?;
        for (ridx, r) in f.resources.into_iter().enumerate() {
            let rid = Uuid::now_v7();
            let row: DatasetImportResource = sqlx::query_as(
                "INSERT INTO dataset_import_resources
                    (id, import_id, file_id, position, resource_key, source_path, sheet_name,
                     sheet_index, sheet_state, role, ignored, header_rows, dialect, schema,
                     mapping, row_count, header_guess, status)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,'discovered')
                 RETURNING *",
            )
            .bind(rid)
            .bind(import_id)
            .bind(file_id)
            .bind(ridx as i32)
            .bind(&r.resource_key)
            .bind(&r.source_path)
            .bind(&r.sheet_name)
            .bind(r.sheet_index)
            .bind(&r.sheet_state)
            .bind(&r.role)
            .bind(r.ignored)
            .bind(r.header_rows)
            .bind(&r.dialect)
            .bind(&r.schema)
            .bind(&r.mapping)
            .bind(r.row_count)
            .bind(&r.header_guess)
            .fetch_one(&mut *tx)
            .await?;
            out_resources.push(row);
        }
        out_files.push(file);
    }
    tx.commit().await?;
    Ok((import, out_files, out_resources))
}

pub async fn list_imports(
    pool: &PgPool,
    kb_id: Uuid,
    limit: i64,
    offset: i64,
) -> AppResult<(Vec<Value>, i64)> {
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM dataset_imports WHERE kb_id = $1")
        .bind(kb_id)
        .fetch_one(pool)
        .await?;
    let rows: Vec<DatasetImport> = sqlx::query_as(
        "SELECT * FROM dataset_imports WHERE kb_id = $1
         ORDER BY created_at DESC, id DESC LIMIT $2 OFFSET $3",
    )
    .bind(kb_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for r in rows {
        let name: Option<String> = match r.imported_by {
            Some(uid) => {
                sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
                    .bind(uid)
                    .fetch_optional(pool)
                    .await?
            }
            None => None,
        };
        let mut v = serde_json::to_value(&r).unwrap_or_else(|_| json!({}));
        v["imported_by_name"] = json!(name);
        out.push(v);
    }
    Ok((out, total))
}

pub async fn get_import(pool: &PgPool, kb_id: Uuid, import_id: Uuid) -> AppResult<DatasetImport> {
    sqlx::query_as("SELECT * FROM dataset_imports WHERE kb_id = $1 AND id = $2")
        .bind(kb_id)
        .bind(import_id)
        .fetch_optional(pool)
        .await?
        .ok_or(AppError::NotFound)
}

pub async fn get_import_actor_name(
    pool: &PgPool,
    user_id: Option<Uuid>,
) -> AppResult<Option<String>> {
    match user_id {
        Some(uid) => Ok(
            sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
                .bind(uid)
                .fetch_optional(pool)
                .await?,
        ),
        None => Ok(None),
    }
}

pub async fn list_files(pool: &PgPool, import_id: Uuid) -> AppResult<Vec<DatasetImportFile>> {
    Ok(
        sqlx::query_as("SELECT * FROM dataset_import_files WHERE import_id = $1 ORDER BY position")
            .bind(import_id)
            .fetch_all(pool)
            .await?,
    )
}

pub async fn list_resources(
    pool: &PgPool,
    import_id: Uuid,
) -> AppResult<Vec<DatasetImportResource>> {
    Ok(sqlx::query_as(
        "SELECT r.* FROM dataset_import_resources r
           JOIN dataset_import_files f ON f.id = r.file_id
          WHERE r.import_id = $1
          ORDER BY f.position, r.position, r.id",
    )
    .bind(import_id)
    .fetch_all(pool)
    .await?)
}

pub async fn update_import_mapping(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    options: Value,
    mapping_sha: &str,
    updates: Vec<ResourceMappingUpdate>,
) -> AppResult<DatasetImport> {
    let mut tx = pool.begin().await?;
    let current: Option<String> = sqlx::query_scalar(
        "SELECT status FROM dataset_imports WHERE kb_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(kb_id)
    .bind(import_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(status) = current else {
        return Err(AppError::NotFound);
    };
    if !matches!(status.as_str(), "draft" | "validated") {
        return Err(AppError::CodedConflict {
            code: "import_not_editable",
            message: "This import cannot be edited in its current state.".into(),
        });
    }
    for u in updates {
        sqlx::query(
            "UPDATE dataset_import_resources
                SET role = $3, ignored = $4, header_rows = $5, dialect = $6,
                    schema = $7, mapping = $8, row_count = COALESCE($9, row_count),
                    header_guess = COALESCE($10, header_guess), status = 'discovered',
                    checkpoint = '{}'::jsonb, stats = '{}'::jsonb, error = NULL
              WHERE id = $1 AND import_id = $2",
        )
        .bind(u.resource_id)
        .bind(import_id)
        .bind(u.role)
        .bind(u.ignored)
        .bind(u.header_rows)
        .bind(u.dialect)
        .bind(u.schema)
        .bind(u.mapping)
        .bind(u.row_count)
        .bind(u.header_guess)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("DELETE FROM dataset_import_issues WHERE import_id = $1")
        .bind(import_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE dataset_import_resources
            SET status = CASE WHEN ignored THEN 'skipped' ELSE 'discovered' END,
                checkpoint = '{}'::jsonb, stats = '{}'::jsonb, error = NULL
          WHERE import_id = $1",
    )
    .bind(import_id)
    .execute(&mut *tx)
    .await?;
    let import: DatasetImport = sqlx::query_as(
        "UPDATE dataset_imports
            SET status = 'draft', options = $3, mapping_sha = $4, validated_sha = NULL,
                validation = '{}'::jsonb, validated_at = NULL, error = NULL,
                job_id = NULL, started_at = NULL, finished_at = NULL, stage = NULL,
                updated_at = now()
          WHERE id = $1 AND kb_id = $2 RETURNING *",
    )
    .bind(import_id)
    .bind(kb_id)
    .bind(options)
    .bind(mapping_sha)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(import)
}

pub async fn replace_issues(
    pool: &PgPool,
    import_id: Uuid,
    issues: Vec<NewIssue>,
) -> AppResult<usize> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM dataset_import_issues WHERE import_id = $1")
        .bind(import_id)
        .execute(&mut *tx)
        .await?;
    let total = issues.len();
    for i in issues.into_iter().take(5000) {
        sqlx::query(
            "INSERT INTO dataset_import_issues
                (id, import_id, file_id, resource_id, sheet_name, row_number, column_name,
                 severity, code, message, raw)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
        )
        .bind(i.id)
        .bind(import_id)
        .bind(i.file_id)
        .bind(i.resource_id)
        .bind(i.sheet_name)
        .bind(i.row_number)
        .bind(i.column_name)
        .bind(i.severity)
        .bind(i.code)
        .bind(i.message)
        .bind(i.raw)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(total)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Store the entire preview and its expected mapping version atomically"
)]
pub async fn store_preview(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    expected_mapping_sha: &str,
    summary: Value,
    validation: Value,
    issues: Vec<NewIssue>,
    resources: Vec<PreviewResourceUpdate>,
) -> AppResult<DatasetImport> {
    let mut tx = pool.begin().await?;
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT status, mapping_sha FROM dataset_imports
          WHERE id = $1 AND kb_id = $2 FOR UPDATE",
    )
    .bind(import_id)
    .bind(kb_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((status, current_sha)) = row else {
        return Err(AppError::NotFound);
    };
    if !matches!(status.as_str(), "draft" | "validated") {
        return Err(AppError::CodedConflict {
            code: "import_not_editable",
            message: "This import cannot be previewed in its current state.".into(),
        });
    }
    if current_sha != expected_mapping_sha {
        return Err(AppError::CodedConflict {
            code: "import_mapping_changed",
            message: "Mapping changed during preview; preview again.".into(),
        });
    }
    sqlx::query("DELETE FROM dataset_import_issues WHERE import_id = $1")
        .bind(import_id)
        .execute(&mut *tx)
        .await?;
    for i in issues.into_iter().take(5000) {
        sqlx::query(
            "INSERT INTO dataset_import_issues
                (id, import_id, file_id, resource_id, sheet_name, row_number, column_name,
                 severity, code, message, raw)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
        )
        .bind(i.id)
        .bind(import_id)
        .bind(i.file_id)
        .bind(i.resource_id)
        .bind(i.sheet_name)
        .bind(i.row_number)
        .bind(i.column_name)
        .bind(i.severity)
        .bind(i.code)
        .bind(i.message)
        .bind(i.raw)
        .execute(&mut *tx)
        .await?;
    }
    for u in resources {
        let checkpoint = u.checkpoint;
        sqlx::query(
            "UPDATE dataset_import_resources
                SET status = $3, stats = $4, error = $5,
                    row_count = COALESCE($6, row_count),
                    checkpoint = COALESCE($7, checkpoint)
              WHERE id = $1 AND import_id = $2",
        )
        .bind(u.resource_id)
        .bind(import_id)
        .bind(u.status)
        .bind(u.stats)
        .bind(u.error)
        .bind(u.row_count)
        .bind(checkpoint)
        .execute(&mut *tx)
        .await?;
    }
    let import: DatasetImport = sqlx::query_as(
        "UPDATE dataset_imports
            SET status = 'validated', summary = $3, validation = $4,
                validated_sha = mapping_sha, validated_at = now(), error = NULL,
                updated_at = now()
          WHERE id = $1 AND kb_id = $2 RETURNING *",
    )
    .bind(import_id)
    .bind(kb_id)
    .bind(summary)
    .bind(validation)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(import)
}

pub struct IssuePageQuery<'a> {
    pub severity: Option<&'a str>,
    pub code: Option<&'a str>,
    pub resource_id: Option<Uuid>,
    pub page: i64,
    pub per: i64,
}

pub async fn page_issues(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    q: IssuePageQuery<'_>,
) -> AppResult<(Vec<Value>, i64)> {
    get_import(pool, kb_id, import_id).await?;
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM dataset_import_issues i
          WHERE i.import_id = $1
            AND ($2::text IS NULL OR i.severity = $2)
            AND ($3::text IS NULL OR i.code = $3)
            AND ($4::uuid IS NULL OR i.resource_id = $4)",
    )
    .bind(import_id)
    .bind(q.severity)
    .bind(q.code)
    .bind(q.resource_id)
    .fetch_one(pool)
    .await?;
    type ImportIssueRow = (
        Uuid,
        Option<Uuid>,
        Option<Uuid>,
        Option<String>,
        Option<i64>,
        Option<String>,
        String,
        String,
        String,
        Option<Value>,
        chrono::DateTime<chrono::Utc>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<ImportIssueRow> = sqlx::query_as(
        "SELECT i.id, i.file_id, i.resource_id, i.sheet_name, i.row_number, i.column_name,
                i.severity, i.code, i.message, i.raw, i.created_at, f.filename, r.resource_key
           FROM dataset_import_issues i
           LEFT JOIN dataset_import_files f ON f.id = i.file_id
           LEFT JOIN dataset_import_resources r ON r.id = i.resource_id
          WHERE i.import_id = $1
            AND ($2::text IS NULL OR i.severity = $2)
            AND ($3::text IS NULL OR i.code = $3)
            AND ($4::uuid IS NULL OR i.resource_id = $4)
          ORDER BY i.created_at, i.id
          LIMIT $5 OFFSET $6",
    )
    .bind(import_id)
    .bind(q.severity)
    .bind(q.code)
    .bind(q.resource_id)
    .bind(q.per)
    .bind(q.page * q.per)
    .fetch_all(pool)
    .await?;
    let out = rows
        .into_iter()
        .map(
            |(
                id,
                file_id,
                resource_id,
                sheet,
                row,
                col,
                sev,
                code,
                msg,
                raw,
                created,
                filename,
                rk,
            )| {
                json!({
                    "id": id, "import_id": import_id, "file_id": file_id,
                    "resource_id": resource_id, "sheet_name": sheet,
                    "row_number": row, "column_name": col, "severity": sev,
                    "code": code, "message": msg, "raw": raw, "created_at": created,
                    "filename": filename, "resource_key": rk,
                })
            },
        )
        .collect();
    Ok((out, total))
}

pub async fn list_all_issues(pool: &PgPool, import_id: Uuid) -> AppResult<Vec<DatasetImportIssue>> {
    Ok(sqlx::query_as(
        "SELECT * FROM dataset_import_issues WHERE import_id = $1 ORDER BY created_at, id",
    )
    .bind(import_id)
    .fetch_all(pool)
    .await?)
}

/// Idempotent per-run source creation. Locks the import row to serialize retries.
pub async fn ensure_source(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    source_name: &str,
) -> AppResult<Uuid> {
    let mut tx = pool.begin().await?;
    let row: Option<(Option<Uuid>,)> = sqlx::query_as(
        "SELECT source_id FROM dataset_imports WHERE kb_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(kb_id)
    .bind(import_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((existing,)) = row else {
        return Err(AppError::NotFound);
    };
    if let Some(id) = existing {
        tx.commit().await?;
        return Ok(id);
    }
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM sources
          WHERE kb_id = $1 AND kind = 'statements'
            AND config->>'structured_import_id' = $2 LIMIT 1",
    )
    .bind(kb_id)
    .bind(import_id.to_string())
    .fetch_optional(&mut *tx)
    .await?;
    let source_id = match found {
        Some(id) => id,
        None => {
            let id = Uuid::now_v7();
            sqlx::query(
                "INSERT INTO sources (id, kb_id, kind, name, config)
                 VALUES ($1, $2, 'statements', $3, $4)",
            )
            .bind(id)
            .bind(kb_id)
            .bind(source_name.trim())
            .bind(json!({"structured_import_id": import_id.to_string()}))
            .execute(&mut *tx)
            .await?;
            id
        }
    };
    sqlx::query("UPDATE dataset_imports SET source_id = $3, updated_at = now() WHERE id = $1 AND kb_id = $2")
        .bind(import_id)
        .bind(kb_id)
        .bind(source_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(source_id)
}

pub async fn save_record(pool: &PgPool, w: &RecordMapWrite) -> AppResult<()> {
    save_record_with_document(pool, None, None, w).await
}

pub async fn save_record_with_document(
    pool: &PgPool,
    document: Option<(Uuid, &str)>,
    revision: Option<&FactCorrection>,
    w: &RecordMapWrite,
) -> AppResult<()> {
    let revision =
        revision.filter(|c| c.record_type == w.record_type && c.record_key == w.record_key);
    let res = sqlx::query(
        "INSERT INTO dataset_import_record_map
            (id, kb_id, import_id, resource_id, row_number, record_key, record_type,
             content_sha256, target_id, statement_id, evidence_document_id, evidence_sha256,
             current_version,previous_import_id,previous_sha256,correction_reason,corrected_by)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)
         ON CONFLICT (import_id, resource_id, row_number, record_type, record_key)
         DO UPDATE SET content_sha256 = EXCLUDED.content_sha256, target_id = EXCLUDED.target_id",
    )
    .bind(Uuid::now_v7())
    .bind(w.kb_id)
    .bind(w.import_id)
    .bind(w.resource_id)
    .bind(w.row_number)
    .bind(&w.record_key)
    .bind(&w.record_type)
    .bind(&w.content_sha256)
    .bind(w.target_id)
    .bind(document.map(|_| w.target_id))
    .bind(document.map(|d| d.0))
    .bind(document.map(|d| d.1))
    .bind(revision.is_none())
    .bind(revision.map(|c| c.previous_import_id))
    .bind(revision.map(|c| &c.previous_sha256))
    .bind(revision.map(|c| &c.reason))
    .bind(revision.map(|c| c.actor_id))
    .execute(pool)
    .await;
    match res {
        Ok(_) => Ok(()),
        Err(sqlx::Error::Database(db)) if db.is_unique_violation() => {
            Err(AppError::CodedConflict {
                code: "record_key_conflict",
                message: "A data record with this record_key already exists in this KB.".into(),
            })
        }
        Err(e) => Err(AppError::Db(e)),
    }
}

/// Existing-KB scalar values usable by `scope = "kb"` foreign keys for one
/// canonical target of a role (empty when no lookup exists for that target).
pub async fn existing_kb_foreign_values(
    pool: &PgPool,
    kb_id: Uuid,
    role: &str,
    target: &str,
) -> AppResult<Vec<String>> {
    let record_key_values = |record_type: &'static str| {
        let pool = pool.clone();
        async move {
            let rows: Vec<String> = sqlx::query_scalar(
                "SELECT DISTINCT record_key FROM dataset_import_record_map
                  WHERE kb_id = $1 AND current_version AND record_type = $2",
            )
            .bind(kb_id)
            .bind(record_type)
            .fetch_all(&pool)
            .await?;
            Ok::<_, sqlx::Error>(rows)
        }
    };
    match (role, target) {
        ("ontology.classes", "key") => Ok(sqlx::query_scalar(
            "SELECT key FROM entity_types WHERE kb_id = $1 ORDER BY key",
        )
        .bind(kb_id)
        .fetch_all(pool)
        .await?),
        ("ontology.relations", "key") => Ok(sqlx::query_scalar(
            "SELECT key FROM relation_types WHERE kb_id = $1 AND kind = 'relation' ORDER BY key",
        )
        .bind(kb_id)
        .fetch_all(pool)
        .await?),
        ("ontology.attributes", "key") => Ok(sqlx::query_scalar(
            "SELECT key FROM relation_types WHERE kb_id = $1 AND kind = 'attribute' ORDER BY key",
        )
        .bind(kb_id)
        .fetch_all(pool)
        .await?),
        ("business_rules", "name") => Ok(sqlx::query_scalar(
            "SELECT name FROM attribute_rules WHERE kb_id = $1 ORDER BY name",
        )
        .bind(kb_id)
        .fetch_all(pool)
        .await?),
        ("business_rules", "rule_key") => Ok(record_key_values("rule").await?),
        ("entities", "record_id" | "external_id" | "knowledge_id") => {
            Ok(record_key_values("entity").await?)
        }
        ("entities", "name") => Ok(sqlx::query_scalar(
            "SELECT canonical_name FROM entities
              WHERE kb_id = $1 AND merged_into IS NULL AND description IS NULL
             UNION
             SELECT f.object_value->>'value' FROM facts f
               JOIN relation_types r ON r.id = f.predicate_id
              WHERE f.kb_id = $1 AND f.invalidated_at IS NULL
                AND r.kb_id = $1 AND r.builtin AND r.key = 'known_as'
                AND f.object_value IS NOT NULL",
        )
        .bind(kb_id)
        .fetch_all(pool)
        .await?),
        ("relation_facts", "record_id" | "external_id" | "knowledge_id") => {
            Ok(record_key_values("relation_fact").await?)
        }
        ("attribute_facts", "record_id" | "external_id" | "knowledge_id") => {
            Ok(record_key_values("attribute_fact").await?)
        }
        _ => Ok(Vec::new()),
    }
}

pub async fn find_record_map_rows(
    pool: &PgPool,
    kb_id: Uuid,
    record_types: &[&str],
) -> AppResult<Vec<RecordMapRow>> {
    if record_types.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<RecordMapRow> = sqlx::query_as(
        "SELECT id, kb_id, import_id, resource_id, row_number, record_key, record_type,
                content_sha256, target_id
           FROM dataset_import_record_map
          WHERE kb_id = $1 AND current_version AND record_type = ANY($2)",
    )
    .bind(kb_id)
    .bind(
        record_types
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>(),
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn link_fact_targets_to_typed(pool: &PgPool, import_id: Uuid) -> AppResult<u64> {
    let res = sqlx::query(
        "UPDATE dataset_import_record_map m
            SET target_id = t.id
           FROM typed_fact_sources s
           JOIN facts t ON t.id = s.fact_id AND t.layer = 'typed' AND t.invalidated_at IS NULL
          WHERE m.import_id = $1
            AND m.record_type IN ('relation_fact', 'attribute_fact')
            AND s.statement_id = m.target_id
            AND m.target_id <> t.id",
    )
    .bind(import_id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

pub async fn count_run_typed_statements(pool: &PgPool, source_id: Uuid) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(DISTINCT s.id)
           FROM facts s
           JOIN fact_evidence fe ON fe.fact_id = s.id
           JOIN chunks c ON c.id = fe.chunk_id
           JOIN documents d ON d.id = c.document_id
           JOIN typed_fact_sources tfs ON tfs.statement_id = s.id
           JOIN facts t ON t.id = tfs.fact_id AND t.layer = 'typed' AND t.invalidated_at IS NULL
          WHERE s.layer = 'open' AND s.invalidated_at IS NULL AND d.source_id = $1",
    )
    .bind(source_id)
    .fetch_one(pool)
    .await?)
}

pub async fn begin_commit(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    expected_mapping_sha: &str,
) -> AppResult<(DatasetImport, i64)> {
    let mut tx = pool.begin().await?;
    let row: Option<DatasetImport> =
        sqlx::query_as("SELECT * FROM dataset_imports WHERE kb_id = $1 AND id = $2 FOR UPDATE")
            .bind(kb_id)
            .bind(import_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(import) = row else {
        return Err(AppError::NotFound);
    };
    if matches!(import.status.as_str(), "queued" | "running") {
        return Err(AppError::CodedConflict {
            code: "import_already_running",
            message: "This import is already queued or running.".into(),
        });
    }
    if !matches!(import.status.as_str(), "validated" | "failed") {
        return Err(AppError::CodedConflict {
            code: "import_not_ready",
            message: "Preview must succeed before commit.".into(),
        });
    }
    if import.validated_sha.is_none()
        || import.validation.is_null()
        || import.validation.as_object().is_some_and(|m| m.is_empty())
    {
        return Err(AppError::CodedConflict {
            code: "import_not_ready",
            message: "Preview must succeed before commit.".into(),
        });
    }
    if import.mapping_sha != expected_mapping_sha
        || import.validated_sha.as_deref() != Some(import.mapping_sha.as_str())
    {
        return Err(AppError::CodedConflict {
            code: "import_mapping_changed",
            message: "The validated plan is stale; preview again.".into(),
        });
    }
    let error_issues = import
        .validation
        .pointer("/summary/issues/error")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let error_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM dataset_import_issues WHERE import_id = $1 AND severity = 'error'",
    )
    .bind(import_id)
    .fetch_one(&mut *tx)
    .await?;
    if error_issues > 0 || error_count > 0 {
        return Err(AppError::CodedConflict {
            code: "import_has_blockers",
            message: "Preview has blocking errors.".into(),
        });
    }
    let job_id = crate::jobs::enqueue_with_max_attempts_tx(
        &mut tx,
        "dataset_import_run",
        json!({"kb_id": kb_id, "import_id": import_id}),
        3,
    )
    .await?;
    let import: DatasetImport = sqlx::query_as(
        "UPDATE dataset_imports
            SET status = 'queued', job_id = $3, error = NULL, finished_at = NULL,
                updated_at = now()
          WHERE id = $1 AND kb_id = $2 RETURNING *",
    )
    .bind(import_id)
    .bind(kb_id)
    .bind(job_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((import, job_id))
}

/// Worker claim/resume guard: accepts queued and running (retry/orphan) only when
/// the job still matches the import's current job_id.
pub async fn mark_committing(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    job_id: i64,
    stage: &str,
) -> AppResult<Option<DatasetImport>> {
    let row: Option<DatasetImport> = sqlx::query_as(
        "UPDATE dataset_imports
            SET status = 'running',
                started_at = COALESCE(started_at, now()),
                stage = COALESCE(stage, $4),
                updated_at = now()
          WHERE kb_id = $1 AND id = $2 AND job_id = $3
            AND status IN ('queued', 'running')
          RETURNING *",
    )
    .bind(kb_id)
    .bind(import_id)
    .bind(job_id)
    .bind(stage)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn set_import_stage(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    job_id: i64,
    stage: &str,
) -> AppResult<bool> {
    let res = sqlx::query(
        "UPDATE dataset_imports
            SET stage = CASE
                    WHEN stage IS NULL THEN $4
                    WHEN array_position(ARRAY['plan_check','ontology','type_bindings',
                                             'statements','materialize','rules',
                                             'reasoning','done']::text[], $4)
                         >= array_position(ARRAY['plan_check','ontology','type_bindings',
                                                 'statements','materialize','rules',
                                                 'reasoning','done']::text[], stage)
                    THEN $4 ELSE stage END,
                updated_at = now()
          WHERE kb_id = $1 AND id = $2 AND job_id = $3 AND status = 'running'",
    )
    .bind(kb_id)
    .bind(import_id)
    .bind(job_id)
    .bind(stage)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}

#[derive(Debug, Clone, Serialize)]
pub struct FactInput {
    pub resource_id: Uuid,
    pub row_number: i64,
    pub record_type: String,
    pub record_key: String,
    pub content_sha256: String,
}

// Compare and swap only at completion. Cancellation or any failure rolls
// back both the change of current version and its audit event.
async fn activate_correction(
    conn: &mut sqlx::PgConnection,
    kb: Uuid,
    batch: Uuid,
    c: &FactCorrection,
) -> AppResult<()> {
    crate::knowledge_reviews::check_admin(conn, kb, c.actor_id).await?;
    let changed = sqlx::query(
        "UPDATE dataset_import_record_map m SET current_version=false
        FROM dataset_imports b WHERE m.kb_id=$1 AND m.record_type=$2 AND m.record_key=$3
        AND m.import_id=$4 AND m.content_sha256=$5 AND m.current_version
        AND b.id=m.import_id AND b.kb_id=m.kb_id AND b.status='completed'",
    )
    .bind(kb)
    .bind(&c.record_type)
    .bind(&c.record_key)
    .bind(c.previous_import_id)
    .bind(&c.previous_sha256)
    .execute(&mut *conn)
    .await?;
    let stale = || AppError::Conflict("Source version changed. Preview again.".into());
    if changed.rows_affected() != 1 {
        return Err(stale());
    }
    let activated = sqlx::query("UPDATE dataset_import_record_map SET current_version=true,corrected_at=clock_timestamp()
        WHERE kb_id=$1 AND import_id=$2 AND record_type=$3 AND record_key=$4
        AND content_sha256=$5 AND previous_import_id=$6 AND previous_sha256=$7
        AND corrected_by=$8 AND correction_reason=$9 AND NOT current_version AND corrected_at IS NULL")
        .bind(kb).bind(batch).bind(&c.record_type).bind(&c.record_key).bind(&c.new_sha256)
        .bind(c.previous_import_id).bind(&c.previous_sha256).bind(c.actor_id).bind(&c.reason)
        .execute(&mut *conn).await?;
    if activated.rows_affected() != 1 {
        return Err(stale());
    }
    crate::audit::record_on(conn,Some(kb),Some(c.actor_id),"knowledge.correct","dataset_import",
        Some(batch),json!({"previous_import_id":c.previous_import_id,
          "previous_sha256":c.previous_sha256,"new_sha256":c.new_sha256,"record_type":c.record_type})).await
}

pub async fn mark_completed(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    job_id: i64,
    summary: Value,
    inputs: &[FactInput],
) -> AppResult<bool> {
    let mut tx = pool.begin().await?;
    let res = sqlx::query(
        "UPDATE dataset_imports
            SET status = 'completed', stage = 'done', finished_at = now(),
                summary = $4, fact_input_count = $5, error = NULL, updated_at = now()
          WHERE kb_id = $1 AND id = $2 AND job_id = $3 AND status = 'running'",
    )
    .bind(kb_id)
    .bind(import_id)
    .bind(job_id)
    .bind(summary)
    .bind(inputs.len() as i64)
    .execute(&mut *tx)
    .await?;
    if res.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    let options: Value =
        sqlx::query_scalar("SELECT options FROM dataset_imports WHERE kb_id=$1 AND id=$2")
            .bind(kb_id)
            .bind(import_id)
            .fetch_one(&mut *tx)
            .await?;
    let revision = correction(&options)?;
    if let Some(c) = &revision {
        activate_correction(&mut tx, kb_id, import_id, c).await?;
    }
    for chunk in inputs.chunks(4096) {
        let inserted = sqlx::query(
            "INSERT INTO dataset_import_fact_inputs
             (kb_id,import_id,resource_id,row_number,record_type,record_key,content_sha256,
              file_sha256,origin_import_id,origin_resource_id,origin_row_number,
              statement_id,document_id,evidence_sha256,fact_id)
             SELECT $1,$2,i.resource_id,i.row_number,i.record_type,i.record_key,i.content_sha256,
                    f.sha256,m.import_id,m.resource_id,m.row_number,m.statement_id,
                    m.evidence_document_id,m.evidence_sha256,t.fact_id
               FROM jsonb_to_recordset($3) AS i(resource_id uuid,row_number bigint,
                    record_type text,record_key text,content_sha256 text)
               JOIN dataset_import_resources r ON r.import_id=$2 AND r.id=i.resource_id
               JOIN dataset_import_files f ON f.import_id=$2 AND f.id=r.file_id
               JOIN dataset_import_record_map m ON m.kb_id=$1 AND m.record_type=i.record_type
                AND m.record_type IN ('relation_fact','attribute_fact')
                AND m.current_version AND m.record_key=i.record_key AND m.content_sha256=i.content_sha256
               LEFT JOIN LATERAL (
                   SELECT (array_agg(a.id))[1] AS fact_id
                     FROM typed_fact_sources s JOIN facts a ON a.id=s.fact_id
                    WHERE s.statement_id=m.statement_id AND a.kb_id=$1
                      AND a.layer='typed' AND a.invalidated_at IS NULL
                   HAVING count(*)=1
               ) t ON true",
        )
        .bind(kb_id)
        .bind(import_id)
        .bind(sqlx::types::Json(chunk))
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() != chunk.len() as u64 {
            return Err(AppError::Conflict("Incomplete import fact mapping".into()));
        }
    }
    if let Some(c) = revision {
        let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM dataset_import_fact_inputs
            WHERE kb_id=$1 AND import_id=$2 AND origin_import_id=$2 AND record_type=$3
            AND record_key=$4 AND content_sha256=$5 AND fact_id IS NOT NULL
            AND document_id IS NOT NULL AND statement_id IS NOT NULL AND evidence_sha256 IS NOT NULL)")
            .bind(kb_id).bind(import_id).bind(c.record_type).bind(c.record_key).bind(c.new_sha256)
            .fetch_one(&mut *tx).await?;
        if !valid {
            return Err(AppError::Conflict(
                "Correction requires a typed fact with evidence".into(),
            ));
        }
    }
    tx.commit().await?;
    Ok(true)
}

pub async fn mark_failed(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    job_id: i64,
    stage: Option<&str>,
    error: &str,
) -> AppResult<bool> {
    let msg: String = error.chars().take(2000).collect();
    let res = sqlx::query(
        "UPDATE dataset_imports
            SET status = 'failed', stage = COALESCE($4, stage), finished_at = now(),
                error = $5, updated_at = now()
          WHERE kb_id = $1 AND id = $2 AND job_id = $3 AND status = 'running'",
    )
    .bind(kb_id)
    .bind(import_id)
    .bind(job_id)
    .bind(stage)
    .bind(msg)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn cancel_import(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
) -> AppResult<DatasetImport> {
    let mut tx = pool.begin().await?;
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM dataset_imports WHERE kb_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(kb_id)
    .bind(import_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(status) = status else {
        return Err(AppError::NotFound);
    };
    if !matches!(
        status.as_str(),
        "draft" | "validated" | "queued" | "running"
    ) {
        return Err(AppError::CodedConflict {
            code: "cancel_not_allowed",
            message: "This import cannot be canceled in its current state.".into(),
        });
    }
    let import: DatasetImport = sqlx::query_as(
        "UPDATE dataset_imports
            SET status = 'canceled', finished_at = now(), error = NULL, updated_at = now()
          WHERE kb_id = $1 AND id = $2 RETURNING *",
    )
    .bind(kb_id)
    .bind(import_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(import)
}

pub async fn set_resource_progress(
    pool: &PgPool,
    import_id: Uuid,
    resource_id: Uuid,
    status: &str,
    checkpoint: Value,
    stats: Value,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE dataset_import_resources
            SET status = $3, checkpoint = $4, stats = $5
          WHERE id = $1 AND import_id = $2",
    )
    .bind(resource_id)
    .bind(import_id)
    .bind(status)
    .bind(checkpoint)
    .bind(stats)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn record_exists_target(
    pool: &PgPool,
    import_id: Uuid,
    resource_id: Uuid,
    row_number: i64,
    record_type: &str,
) -> AppResult<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT target_id FROM dataset_import_record_map
          WHERE import_id = $1 AND resource_id = $2 AND row_number = $3 AND record_type = $4
          LIMIT 1",
    )
    .bind(import_id)
    .bind(resource_id)
    .bind(row_number)
    .bind(record_type)
    .fetch_optional(pool)
    .await?)
}

pub async fn list_templates(pool: &PgPool, kb_id: Uuid) -> AppResult<Vec<Value>> {
    let rows: Vec<DatasetImportTemplate> = sqlx::query_as(
        "SELECT * FROM dataset_import_templates WHERE kb_id = $1
         ORDER BY updated_at DESC, id DESC",
    )
    .bind(kb_id)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for r in rows {
        let name: Option<String> = match r.created_by {
            Some(uid) => {
                sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
                    .bind(uid)
                    .fetch_optional(pool)
                    .await?
            }
            None => None,
        };
        let mut v = serde_json::to_value(&r).unwrap_or_else(|_| json!({}));
        v["created_by_name"] = json!(name);
        out.push(v);
    }
    Ok(out)
}

pub async fn create_template(
    pool: &PgPool,
    kb_id: Uuid,
    name: &str,
    mapping: Value,
    created_by: Option<Uuid>,
) -> AppResult<Uuid> {
    let id = Uuid::now_v7();
    let res = sqlx::query(
        "INSERT INTO dataset_import_templates (id, kb_id, name, mapping, created_by)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(kb_id)
    .bind(name.trim())
    .bind(mapping)
    .bind(created_by)
    .execute(pool)
    .await;
    match res {
        Ok(_) => Ok(id),
        Err(sqlx::Error::Database(db)) if db.is_unique_violation() => {
            Err(AppError::CodedConflict {
                code: "template_name_conflict",
                message: "A template with this name already exists in this KB.".into(),
            })
        }
        Err(e) => Err(AppError::Db(e)),
    }
}

pub async fn delete_template(pool: &PgPool, kb_id: Uuid, template_id: Uuid) -> AppResult<()> {
    let res = sqlx::query("DELETE FROM dataset_import_templates WHERE kb_id = $1 AND id = $2")
        .bind(kb_id)
        .bind(template_id)
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

pub async fn find_open_fact_for_batch(
    pool: &PgPool,
    kb_id: Uuid,
    document_id: Uuid,
    subject_id: Uuid,
    phrase: &str,
    object_id: Option<Uuid>,
    object_value: Option<&Value>,
) -> AppResult<Option<Uuid>> {
    let ids: Vec<Uuid> = if let Some(oid) = object_id {
        sqlx::query_scalar(
            "SELECT DISTINCT s.id
               FROM facts s
               JOIN fact_evidence fe ON fe.fact_id = s.id
               JOIN chunks c ON c.id = fe.chunk_id
              WHERE s.kb_id = $1 AND c.document_id = $2 AND s.layer = 'open'
                AND s.invalidated_at IS NULL AND s.subject_id = $3
                AND s.phrase = $4 AND s.object_id = $5",
        )
        .bind(kb_id)
        .bind(document_id)
        .bind(subject_id)
        .bind(phrase)
        .bind(oid)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT DISTINCT s.id
               FROM facts s
               JOIN fact_evidence fe ON fe.fact_id = s.id
               JOIN chunks c ON c.id = fe.chunk_id
              WHERE s.kb_id = $1 AND c.document_id = $2 AND s.layer = 'open'
                AND s.invalidated_at IS NULL AND s.subject_id = $3
                AND s.phrase = $4 AND s.object_id IS NULL AND s.object_value = $5",
        )
        .bind(kb_id)
        .bind(document_id)
        .bind(subject_id)
        .bind(phrase)
        .bind(object_value.cloned().unwrap_or(Value::Null))
        .fetch_all(pool)
        .await?
    };
    if ids.len() == 1 {
        Ok(Some(ids[0]))
    } else if ids.is_empty() {
        Ok(None)
    } else {
        Err(AppError::invalid(
            "internal_import_invariant",
            "multiple open facts matched one imported record",
        ))
    }
}

pub async fn existing_open_statement_keys(pool: &PgPool, kb_id: Uuid) -> AppResult<Vec<Value>> {
    type OpenFactRow = (
        String,
        Option<Uuid>,
        String,
        Option<String>,
        Option<String>,
        Option<Value>,
    );
    let rows: Vec<OpenFactRow> = sqlx::query_as(
        "SELECT s.canonical_name, se.type_id, f.phrase,
                oe.canonical_name, oe.type_id::text, f.object_value
           FROM facts f
           JOIN entities se ON se.id = f.subject_id
           LEFT JOIN entities oe ON oe.id = f.object_id
          WHERE f.kb_id = $1 AND f.layer = 'open' AND f.invalidated_at IS NULL",
    )
    .bind(kb_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(subject, _st, phrase, object, _ot, value)| {
            json!({
                "subject": subject,
                "phrase": phrase,
                "object": object,
                "object_value": value,
            })
        })
        .collect())
}

pub async fn mark_resource_status(
    pool: &PgPool,
    import_id: Uuid,
    resource_id: Uuid,
    status: &str,
    error: Option<&str>,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE dataset_import_resources SET status = $3, error = $4 WHERE id = $1 AND import_id = $2",
    )
    .bind(resource_id)
    .bind(import_id)
    .bind(status)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn record_map_for_resource(
    pool: &PgPool,
    import_id: Uuid,
    resource_id: Uuid,
) -> AppResult<Vec<RecordMapRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM dataset_import_record_map
          WHERE import_id = $1 AND resource_id = $2 ORDER BY row_number",
    )
    .bind(import_id)
    .bind(resource_id)
    .fetch_all(pool)
    .await?)
}

pub async fn set_import_options(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    options: Value,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE dataset_imports SET options = $3, updated_at = now() WHERE kb_id = $1 AND id = $2",
    )
    .bind(kb_id)
    .bind(import_id)
    .bind(options)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, FromRow)]
pub struct LiveOpenIdentity {
    pub id: Uuid,
    pub subject_id: Uuid,
    pub phrase: String,
    pub object_id: Option<Uuid>,
    pub object_value: Option<Value>,
}

/// All live open statements for preview open-identity collision checks.
pub async fn live_open_identities(pool: &PgPool, kb_id: Uuid) -> AppResult<Vec<LiveOpenIdentity>> {
    Ok(sqlx::query_as(
        "SELECT id, subject_id, phrase, object_id, object_value
           FROM facts
          WHERE kb_id = $1 AND layer = 'open' AND invalidated_at IS NULL
            AND phrase IS NOT NULL",
    )
    .bind(kb_id)
    .fetch_all(pool)
    .await?)
}

/// Existing record_map row for a data record key in any import of this KB.
pub async fn find_data_record_map(
    pool: &PgPool,
    kb_id: Uuid,
    record_type: &str,
    record_key: &str,
) -> AppResult<Option<RecordMapRow>> {
    Ok(sqlx::query_as(
        "SELECT id, kb_id, import_id, resource_id, row_number, record_key, record_type,
                content_sha256, target_id
           FROM dataset_import_record_map
          WHERE kb_id = $1 AND current_version AND record_type = $2 AND record_key = $3
          LIMIT 1",
    )
    .bind(kb_id)
    .bind(record_type)
    .bind(record_key)
    .fetch_optional(pool)
    .await?)
}

pub async fn list_record_map_for_import(
    pool: &PgPool,
    import_id: Uuid,
) -> AppResult<Vec<RecordMapRow>> {
    Ok(sqlx::query_as(
        "SELECT id, kb_id, import_id, resource_id, row_number, record_key, record_type,
                content_sha256, target_id
           FROM dataset_import_record_map
          WHERE import_id = $1
          ORDER BY resource_id, row_number, record_type, record_key",
    )
    .bind(import_id)
    .fetch_all(pool)
    .await?)
}

/// Guarded import status read for worker cancellation boundaries.
pub async fn import_status(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
) -> AppResult<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT status FROM dataset_imports WHERE kb_id = $1 AND id = $2")
            .bind(kb_id)
            .bind(import_id)
            .fetch_optional(pool)
            .await?,
    )
}

pub async fn get_import_validation(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
) -> AppResult<Value> {
    Ok(
        sqlx::query_scalar("SELECT validation FROM dataset_imports WHERE kb_id = $1 AND id = $2")
            .bind(kb_id)
            .bind(import_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or(Value::Null),
    )
}

/// Find an open fact created by the same run's batch document (retry idempotency).
pub async fn find_open_fact_for_batch_document(
    pool: &PgPool,
    kb_id: Uuid,
    document_id: Uuid,
    subject_id: Uuid,
    phrase: &str,
    object_id: Option<Uuid>,
    object_value: Option<&Value>,
) -> AppResult<Option<Uuid>> {
    let ids: Vec<Uuid> = if let Some(oid) = object_id {
        sqlx::query_scalar(
            "SELECT DISTINCT s.id
               FROM facts s
               JOIN fact_evidence fe ON fe.fact_id = s.id
               JOIN chunks c ON c.id = fe.chunk_id
              WHERE s.kb_id = $1 AND c.document_id = $2 AND s.layer = 'open'
                AND s.invalidated_at IS NULL AND s.subject_id = $3
                AND s.phrase = $4 AND s.object_id = $5",
        )
        .bind(kb_id)
        .bind(document_id)
        .bind(subject_id)
        .bind(phrase)
        .bind(oid)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT DISTINCT s.id
               FROM facts s
               JOIN fact_evidence fe ON fe.fact_id = s.id
               JOIN chunks c ON c.id = fe.chunk_id
              WHERE s.kb_id = $1 AND c.document_id = $2 AND s.layer = 'open'
                AND s.invalidated_at IS NULL AND s.subject_id = $3
                AND s.phrase = $4 AND s.object_id IS NULL AND s.object_value = $5",
        )
        .bind(kb_id)
        .bind(document_id)
        .bind(subject_id)
        .bind(phrase)
        .bind(object_value.cloned().unwrap_or(Value::Null))
        .fetch_all(pool)
        .await?
    };
    if ids.len() == 1 {
        Ok(Some(ids[0]))
    } else if ids.is_empty() {
        Ok(None)
    } else {
        Err(AppError::invalid(
            "internal_import_invariant",
            "multiple open facts matched one imported record",
        ))
    }
}

pub async fn get_template(
    pool: &PgPool,
    kb_id: Uuid,
    template_id: Uuid,
) -> AppResult<DatasetImportTemplate> {
    sqlx::query_as("SELECT * FROM dataset_import_templates WHERE kb_id = $1 AND id = $2")
        .bind(kb_id)
        .bind(template_id)
        .fetch_optional(pool)
        .await?
        .ok_or(AppError::NotFound)
}

/// Returns the KB that owns a resource row, for 404 vs 422 distinction.
pub async fn resource_kb_id(pool: &PgPool, resource_id: Uuid) -> AppResult<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT import.kb_id
           FROM dataset_import_resources r
           JOIN dataset_imports import ON import.id = r.import_id
          WHERE r.id = $1",
    )
    .bind(resource_id)
    .fetch_optional(pool)
    .await?)
}

pub async fn template_exists(pool: &PgPool, template_id: Uuid) -> AppResult<bool> {
    Ok(sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM dataset_import_templates WHERE id = $1)",
    )
    .bind(template_id)
    .fetch_one(pool)
    .await?)
}

pub async fn set_import_summary(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    summary: Value,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE dataset_imports SET summary = $3, updated_at = now()
          WHERE kb_id = $1 AND id = $2",
    )
    .bind(kb_id)
    .bind(import_id)
    .bind(summary)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, FromRow)]
pub struct LiveOpenIdentityScoped {
    pub id: Uuid,
    pub subject_id: Uuid,
    pub phrase: String,
    pub object_id: Option<Uuid>,
    pub object_value: Option<Value>,
    pub own: bool,
}

/// Live open identities, marking ones already evidenced by `own_source_id`
/// (partial retry of the same import run may reuse them).
pub async fn live_open_identities_for(
    pool: &PgPool,
    kb_id: Uuid,
    own_source_id: Option<Uuid>,
) -> AppResult<Vec<LiveOpenIdentityScoped>> {
    Ok(sqlx::query_as(
        "SELECT f.id, f.subject_id, f.phrase, f.object_id, f.object_value,
                ($2::uuid IS NOT NULL AND EXISTS (
                    SELECT 1 FROM fact_evidence fe
                      JOIN chunks c ON c.id = fe.chunk_id
                      JOIN documents d ON d.id = c.document_id
                     WHERE fe.fact_id = f.id AND d.source_id = $2
                )) AS own
           FROM facts f
          WHERE f.kb_id = $1 AND f.layer = 'open' AND f.invalidated_at IS NULL
            AND f.phrase IS NOT NULL",
    )
    .bind(kb_id)
    .bind(own_source_id)
    .fetch_all(pool)
    .await?)
}

pub async fn is_import_active(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    job_id: i64,
) -> AppResult<bool> {
    Ok(sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM dataset_imports
                        WHERE kb_id = $1 AND id = $2 AND job_id = $3
                          AND status = 'running')",
    )
    .bind(kb_id)
    .bind(import_id)
    .bind(job_id)
    .fetch_one(pool)
    .await?)
}

/// Number of batch documents attached to an Import Run's source that are
/// soft-deleted or purged. Retrying a failed run must not resurrect evidence.
pub async fn count_deleted_run_documents(pool: &PgPool, source_id: Uuid) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM documents
          WHERE source_id = $1 AND (deleted_at IS NOT NULL OR purged_at IS NOT NULL)",
    )
    .bind(source_id)
    .fetch_one(pool)
    .await?)
}

/// Count committed fact record_map rows whose target is not a live fact or whose
/// evidence does not resolve to a document under this run's source.
pub async fn import_orphan_fact_target_count(
    pool: &PgPool,
    kb_id: Uuid,
    import_id: Uuid,
    source_id: Uuid,
) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*)
           FROM dataset_import_record_map m
          WHERE m.kb_id = $1 AND m.import_id = $2
            AND m.record_type IN ('relation_fact', 'attribute_fact')
            AND (
              NOT EXISTS (SELECT 1 FROM facts f
                           WHERE f.id = m.target_id AND f.kb_id = $1
                             AND f.invalidated_at IS NULL)
              OR NOT EXISTS (
                    SELECT 1 FROM fact_evidence fe
                      JOIN chunks c ON c.id = fe.chunk_id
                      JOIN documents d ON d.id = c.document_id
                     WHERE d.source_id = $3 AND d.kb_id=m.kb_id
                       AND d.deleted_at IS NULL AND d.purged_at IS NULL AND c.superseded_at IS NULL
                       AND (m.evidence_document_id IS NULL OR
                          (d.id=m.evidence_document_id AND d.sha256=m.evidence_sha256))
                       AND (fe.fact_id = m.target_id OR
                          (m.previous_import_id IS NOT NULL AND fe.fact_id=m.statement_id
                           AND EXISTS (SELECT 1 FROM typed_fact_sources link
                               JOIN facts stmt ON stmt.id=link.statement_id
                               WHERE link.statement_id=m.statement_id AND link.fact_id=m.target_id
                                 AND stmt.kb_id=m.kb_id AND stmt.invalidated_at IS NULL))))
            )",
    )
    .bind(kb_id)
    .bind(import_id)
    .bind(source_id)
    .fetch_one(pool)
    .await?)
}

/// Read a completed run and recheck the live provenance in one database snapshot.
/// Missing links (including legacy imports) fail closed. This grants no approval.
pub async fn verified_fact_batch(
    pool: &PgPool,
    kb: Uuid,
    batch: Uuid,
) -> AppResult<ontonexus_reason::knowledge::VerifiedBatch> {
    verified_fact_batch_on(&mut *pool.acquire().await?, kb, batch).await
}

pub(crate) async fn verified_fact_batch_on(
    conn: &mut sqlx::PgConnection,
    kb: Uuid,
    batch: Uuid,
) -> AppResult<ontonexus_reason::knowledge::VerifiedBatch> {
    use ontonexus_reason::knowledge::{reconcile, Evidence, FactKey, Origin};

    #[derive(FromRow)]
    struct Link {
        fact_input_count: i64,
        resource_id: Uuid,
        row_number: i64,
        record_type: String,
        record_key: String,
        content: Vec<u8>,
        origin_resource_id: Uuid,
        statement_id: Uuid,
        fact_id: Uuid,
        document_id: Uuid,
        digest: Vec<u8>,
    }
    // Structured imports store one pretty-printed JSON payload per document.
    // ingest::normalize appends exactly one LF. Verify once per document, not
    // once per fact, and never trim arbitrary bytes from the original payload.
    let links = sqlx::query_as::<_,Link>(
        "WITH passages AS MATERIALIZED (
            SELECT d.id,d.source_id,d.sha256,c.id AS chunk_id,c.doc_version
            FROM (SELECT DISTINCT document_id FROM dataset_import_fact_inputs
                  WHERE kb_id=$1 AND import_id=$2) selected
            JOIN documents d ON d.id=selected.document_id AND d.kb_id=$1
            JOIN chunks c ON c.document_id=d.id AND c.kb_id=d.kb_id
                AND c.superseded_at IS NULL AND c.seq=0
            JOIN document_versions v ON v.document_id=d.id AND v.version=c.doc_version
                AND v.sha256=d.sha256
            WHERE d.deleted_at IS NULL AND d.purged_at IS NULL AND d.missing_since IS NULL
              AND d.status='ready' AND d.graph_status='done'
              AND NOT EXISTS (SELECT 1 FROM document_versions newer
                  WHERE newer.document_id=d.id AND newer.version>v.version)
              AND NOT EXISTS (SELECT 1 FROM chunks extra WHERE extra.document_id=d.id
                  AND extra.superseded_at IS NULL AND extra.id<>c.id)
              AND right(c.text,1)=chr(10)
              AND encode(sha256(convert_to(left(c.text,-1),'UTF8')),'hex')=d.sha256
         )
         SELECT b.fact_input_count,i.resource_id,i.row_number,i.record_type,i.record_key,
                decode(i.content_sha256,'hex') AS content,i.origin_resource_id,i.statement_id,
                i.fact_id,i.document_id,decode(i.evidence_sha256,'hex') AS digest
           FROM dataset_imports b
           JOIN dataset_import_fact_inputs i ON i.import_id=b.id AND i.kb_id=b.kb_id
           JOIN dataset_import_resources r ON r.id=i.resource_id AND r.import_id=b.id
           JOIN dataset_import_files f ON f.id=r.file_id AND f.import_id=b.id AND f.sha256=i.file_sha256
           JOIN dataset_import_record_map m ON m.kb_id=b.kb_id AND m.import_id=i.origin_import_id
            AND m.resource_id=i.origin_resource_id AND m.row_number=i.origin_row_number
            AND m.record_key=i.record_key AND m.record_type=i.record_type
            AND m.content_sha256=i.content_sha256 AND m.statement_id=i.statement_id
            AND m.evidence_document_id=i.document_id AND m.evidence_sha256=i.evidence_sha256
           JOIN dataset_imports src ON src.id=m.import_id AND src.kb_id=b.kb_id
           JOIN passages d ON d.id=i.document_id AND d.sha256=i.evidence_sha256
            AND d.source_id=src.source_id
           JOIN fact_evidence e ON e.fact_id=i.statement_id AND e.chunk_id=d.chunk_id
            AND e.document_id=d.id AND e.doc_version=d.doc_version
           JOIN facts s ON s.id=i.statement_id AND s.kb_id=b.kb_id
            AND s.layer='open' AND s.invalidated_at IS NULL
           JOIN typed_fact_sources t ON t.statement_id=s.id AND t.fact_id=i.fact_id
           JOIN facts a ON a.id=t.fact_id AND a.kb_id=b.kb_id
            AND a.layer='typed' AND a.invalidated_at IS NULL
          WHERE b.kb_id=$1 AND b.id=$2 AND b.status='completed' AND b.fact_input_count>0",
    ).bind(kb).bind(batch).fetch_all(conn).await?;
    let invalid = || AppError::Conflict("Incomplete or stale fact provenance".into());
    if links
        .first()
        .is_none_or(|l| l.fact_input_count != links.len() as i64)
    {
        return Err(invalid());
    }
    let mut expected = Vec::with_capacity(links.len());
    let mut mapped = Vec::with_capacity(links.len());
    for l in links {
        let key = match l.record_type.as_str() {
            "attribute_fact" => FactKey::Attribute(l.record_key),
            "relation_fact" => FactKey::Relation(l.record_key),
            _ => return Err(invalid()),
        };
        let row = Origin {
            kb,
            batch,
            resource: l.resource_id,
            row: l.row_number as u64,
            key: key.clone(),
            content_sha256: l.content.try_into().map_err(|_| invalid())?,
            source_version: l.origin_resource_id,
        };
        let evidence = Evidence {
            kb,
            key,
            content_sha256: row.content_sha256,
            source_version: l.origin_resource_id,
            statement: l.statement_id,
            fact: l.fact_id,
            document_version: l.document_id,
            evidence_sha256: l.digest.try_into().map_err(|_| invalid())?,
        };
        expected.push(row.clone());
        mapped.push((row, evidence));
    }
    reconcile(kb, batch, true, &expected, &mapped).map_err(|_| invalid())
}
