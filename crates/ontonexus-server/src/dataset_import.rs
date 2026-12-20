//! 结构化数据集导入：上传发现、映射/模板、同步预览计划、后台提交。
//!
//! 契约见 `docs/design/structured-import-contract.md`。本模块不直接写 SQL：
//! 所有库内读写走 `ontonexus-store`，文件字节走 `state.blob`。

use crate::state::AppState;
use ontonexus_core::{AppError, AppResult};
use ontonexus_ingest::structured as st;
use ontonexus_store::dataset_imports::{
    self as imports_store, DatasetImport, DatasetImportFile, DatasetImportResource, NewImportFile,
    NewImportResource, NewIssue, PreviewResourceUpdate, ResourceMappingUpdate,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use uuid::Uuid;

const MAX_UPLOAD_TOTAL: usize = 100 * 1024 * 1024;

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn format_from_filename(filename: &str) -> Option<&'static str> {
    let ext = filename
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "json" => Some("json"),
        "jsonl" | "ndjson" => Some("jsonl"),
        "csv" => Some("csv"),
        "tsv" => Some("tsv"),
        "xlsx" => Some("xlsx"),
        "xls" => Some("xls"),
        "ods" => Some("ods"),
        _ => None,
    }
}

fn valid_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= st::MAX_FILENAME_BYTES
        && !name.contains('/')
        && !name.contains('\\')
        && !name.chars().any(|c| c.is_control())
        && name == name.trim()
}

pub fn normalize_options(value: &Value) -> Value {
    let obj = value.as_object();
    let flag = |k: &str| {
        obj.and_then(|m| m.get(k))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    let mut normalized = json!({
        "update_ontology": flag("update_ontology"),
        "update_rules": flag("update_rules"),
    });
    if let Some(c) = value.get("correction").filter(|c| !c.is_null()) {
        normalized["correction"] = c.clone();
    }
    normalized
}

fn options_flag(options: &Value, key: &str) -> bool {
    options.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Contract §1.5 mapping hash: canonical compact JSON over files/resources/options.
pub fn mapping_sha(
    options: &Value,
    files: &[DatasetImportFile],
    resources: &[DatasetImportResource],
) -> String {
    let mut file_pos: HashMap<Uuid, i32> = HashMap::new();
    let mut fvals: Vec<&DatasetImportFile> = files.iter().collect();
    fvals.sort_by_key(|f| f.position);
    let files_json: Vec<Value> = fvals
        .iter()
        .map(|f| {
            file_pos.insert(f.id, f.position);
            json!({
                "position": f.position,
                "filename": f.filename,
                "sha256": f.sha256,
                "format": f.format,
            })
        })
        .collect();
    let mut rvals: Vec<&DatasetImportResource> = resources.iter().collect();
    rvals.sort_by_key(|r| {
        (
            file_pos.get(&r.file_id).copied().unwrap_or(i32::MAX),
            r.position,
        )
    });
    let resources_json: Vec<Value> = rvals
        .iter()
        .map(|r| {
            json!({
                "position": r.position,
                "resource_key": r.resource_key,
                "role": r.role,
                "ignored": r.ignored,
                "header_rows": r.header_rows,
                "dialect": r.dialect,
                "schema": r.schema,
                "mapping": r.mapping,
            })
        })
        .collect();
    let payload = json!({
        "version": 1,
        "options": normalize_options(options),
        "files": files_json,
        "resources": resources_json,
    });
    st::value_sha256(&payload)
}

// ---------------------------------------------------------------------------
// Views / samples
// ---------------------------------------------------------------------------

fn file_view(f: &DatasetImportFile) -> Value {
    json!({
        "id": f.id,
        "position": f.position,
        "filename": f.filename,
        "format": f.format,
        "byte_size": f.byte_size,
        "sha256": f.sha256,
        "status": f.status,
        "error": f.error,
    })
}

fn resource_view(r: &DatasetImportResource, sample: Option<Value>) -> Value {
    let mut v = json!({
        "id": r.id,
        "file_id": r.file_id,
        "position": r.position,
        "resource_key": r.resource_key,
        "source_path": r.source_path,
        "sheet_name": r.sheet_name,
        "sheet_index": r.sheet_index,
        "sheet_state": r.sheet_state,
        "role": r.role,
        "ignored": r.ignored,
        "header_rows": r.header_rows,
        "dialect": r.dialect,
        "schema": r.schema,
        "mapping": r.mapping,
        "row_count": r.row_count,
        "header_guess": r.header_guess,
        "status": r.status,
        "checkpoint": r.checkpoint,
        "stats": r.stats,
        "error": r.error,
    });
    if let Some(s) = sample {
        v["sample"] = s;
    }
    v
}

async fn load_file_bytes(
    state: &AppState,
    files: &[DatasetImportFile],
) -> AppResult<Vec<(Uuid, Vec<u8>)>> {
    let mut out = Vec::with_capacity(files.len());
    for f in files {
        let bytes = state.blob.get(&f.sha256).await.map_err(AppError::Other)?;
        out.push((f.id, bytes));
    }
    Ok(out)
}

/// Recompute discovery samples for resource views (≤20 rows) from uploaded blobs.
pub async fn resource_samples(
    state: &AppState,
    files: &[DatasetImportFile],
    resources: &[DatasetImportResource],
) -> AppResult<HashMap<(Uuid, String), Value>> {
    let mut out = HashMap::new();
    let mut file_by_id: HashMap<Uuid, &DatasetImportFile> = HashMap::new();
    for f in files {
        file_by_id.insert(f.id, f);
    }
    for f in files.iter().filter(|f| f.status != "duplicate") {
        let Ok(bytes) = state.blob.get(&f.sha256).await else {
            continue;
        };
        let upload = st::UploadFile {
            position: f.position,
            filename: f.filename.clone(),
            bytes,
        };
        let discovered = tokio::task::spawn_blocking(move || st::discover_file(&upload))
            .await
            .map_err(|e| AppError::Other(e.into()))?;
        for mut dr in discovered.resources {
            let key = (f.id, dr.resource_key.clone());
            if let Some(res) = resources
                .iter()
                .find(|r| r.file_id == f.id && r.resource_key == dr.resource_key)
            {
                add_mapped_rows(&mut dr.sample, res);
            }
            out.insert(key, dr.sample);
        }
    }
    let _ = file_by_id;
    Ok(out)
}

/// Build the `sample.mapped_rows` view from raw sample cells + the resource's
/// current schema (including constant transforms).
fn add_mapped_rows(sample: &mut Value, resource: &DatasetImportResource) {
    let Some(obj) = sample.as_object_mut() else {
        return;
    };
    let raw_rows = obj
        .get("raw_rows")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let schema = serde_json::from_value::<st::Schema>(resource.schema.clone()).unwrap_or_default();
    if schema.fields.is_empty() {
        obj.insert("mapped_rows".into(), json!([]));
        return;
    }
    let mut mapped = Vec::new();
    for row in raw_rows {
        let Some(cells) = row.as_array() else {
            continue;
        };
        let mut map = Map::new();
        for field in &schema.fields {
            let value = field
                .transform
                .list()
                .iter()
                .find_map(|t| match t {
                    st::Transform::Constant { value } => Some(value.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| {
                    cells
                        .get(field.source_index)
                        .cloned()
                        .unwrap_or(Value::Null)
                });
            if value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty()) {
                continue;
            }
            let target = field.target.trim();
            if target.is_empty() {
                continue;
            }
            if let Some(rest) = target.strip_prefix("qualifiers.") {
                map.entry("qualifiers".to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(q) = map.get_mut("qualifiers").and_then(Value::as_object_mut) {
                    q.insert(rest.to_string(), value);
                }
            } else if let Some(rest) = target.strip_prefix("evidence.") {
                map.entry("evidence".to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(e) = map.get_mut("evidence").and_then(Value::as_object_mut) {
                    e.insert(rest.to_string(), value);
                }
            } else {
                map.insert(target.to_string(), value);
            }
        }
        mapped.push(Value::Object(map));
    }
    obj.insert("mapped_rows".into(), Value::Array(mapped));
}

pub async fn import_detail(
    state: &AppState,
    kb_id: Uuid,
    import_id: Uuid,
    include_samples: bool,
) -> AppResult<Value> {
    let import = imports_store::get_import(&state.pool, kb_id, import_id).await?;
    let files = imports_store::list_files(&state.pool, import_id).await?;
    let resources = imports_store::list_resources(&state.pool, import_id).await?;
    let actor = imports_store::get_import_actor_name(&state.pool, import.imported_by).await?;
    let samples = if include_samples {
        resource_samples(state, &files, &resources).await?
    } else {
        HashMap::new()
    };
    let files_json: Vec<Value> = files.iter().map(file_view).collect();
    let resources_json: Vec<Value> = resources
        .iter()
        .map(|r| {
            let sample = samples.get(&(r.file_id, r.resource_key.clone())).cloned();
            resource_view(r, sample)
        })
        .collect();
    let validation = if import.validation.is_null()
        || import.validation.as_object().is_some_and(|m| m.is_empty())
    {
        Value::Null
    } else {
        import.validation.clone()
    };
    Ok(json!({
        "id": import.id,
        "kb_id": import.kb_id,
        "name": import.name,
        "mode": import.mode,
        "status": import.status,
        "stage": import.stage,
        "source_id": import.source_id,
        "mapping_sha": import.mapping_sha,
        "validated_sha": import.validated_sha,
        "options": import.options,
        "summary": import.summary,
        "validation": validation,
        "error": import.error,
        "job_id": import.job_id,
        "imported_by": import.imported_by,
        "imported_by_name": actor,
        "created_at": import.created_at,
        "updated_at": import.updated_at,
        "validated_at": import.validated_at,
        "started_at": import.started_at,
        "finished_at": import.finished_at,
        "files": files_json,
        "resources": resources_json,
    }))
}

// ---------------------------------------------------------------------------
// Upload / discovery
// ---------------------------------------------------------------------------

pub struct RawUpload {
    pub filename: String,
    pub bytes: Vec<u8>,
}

fn is_standard_bundle_upload(filename: &str, bytes: &[u8]) -> bool {
    let stem = filename
        .rsplit_once('.')
        .map(|(s, _)| s.to_ascii_lowercase())
        .unwrap_or_default();
    let ext = filename
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    let text = std::str::from_utf8(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes));
    match ext.as_str() {
        "json" => {
            let Ok(t) = text else { return false };
            let Ok(v) = serde_json::from_str::<Value>(t) else {
                return false;
            };
            match stem.as_str() {
                "ontology" => v.as_object().is_some_and(|m| {
                    m.get("classes").is_some_and(Value::is_array)
                        && m.get("relations").is_some_and(Value::is_array)
                        && m.get("attributes").is_some_and(Value::is_array)
                }),
                "business_rules" => v.as_object().is_some_and(|m| {
                    m.get("attribute_defs").is_some_and(Value::is_array)
                        || m.get("rule_defs").is_some_and(Value::is_array)
                }),
                "entities" => v.as_array().is_some(),
                _ => false,
            }
        }
        "jsonl" | "ndjson" => matches!(stem.as_str(), "knowledge_atoms" | "entity_attributes"),
        _ => false,
    }
}

fn provider_errors_upload(issues: &[st::Issue]) -> Option<String> {
    issues
        .iter()
        .find(|i| i.severity == st::Severity::Error)
        .map(|i| i.message.clone())
}

pub async fn create_import(
    state: &AppState,
    user_id: Uuid,
    kb_id: Uuid,
    name: Option<String>,
    mode: Option<String>,
    uploads: Vec<RawUpload>,
) -> AppResult<(Uuid, Value)> {
    if uploads.is_empty() {
        return Err(AppError::invalid(
            "no_files",
            "At least one file is required",
        ));
    }
    if uploads.len() > st::MAX_FILES {
        return Err(AppError::invalid(
            "too_many_files",
            format!("{} files; the limit is {}", uploads.len(), st::MAX_FILES),
        ));
    }
    let total: usize = uploads.iter().map(|u| u.bytes.len()).sum();
    if total > MAX_UPLOAD_TOTAL {
        return Err(AppError::invalid(
            "total_upload_too_large",
            format!("upload is {total} bytes; the limit is {MAX_UPLOAD_TOTAL}"),
        ));
    }
    let mut seen_sha: HashMap<String, Uuid> = HashMap::new();
    type PreparedUpload = (
        String,
        Vec<u8>,
        String,
        String,
        Option<st::DiscoveredFile>,
        bool,
    );
    let mut prepared: Vec<PreparedUpload> = Vec::new();
    for (idx, u) in uploads.into_iter().enumerate() {
        if u.bytes.is_empty() {
            return Err(AppError::invalid(
                "empty_file",
                format!("{}: file is empty", u.filename),
            ));
        }
        if u.bytes.len() > st::MAX_FILE_BYTES {
            return Err(AppError::invalid(
                "file_too_large",
                format!(
                    "{}: file is {} bytes; the limit is {}",
                    u.filename,
                    u.bytes.len(),
                    st::MAX_FILE_BYTES
                ),
            ));
        }
        if !valid_filename(&u.filename) {
            return Err(AppError::invalid(
                "bad_filename",
                format!("invalid filename: {:?}", u.filename),
            ));
        }
        let Some(format) = format_from_filename(&u.filename) else {
            return Err(AppError::invalid(
                "unsupported_file_format",
                format!("unsupported file format: {}", u.filename),
            ));
        };
        let sha = sha256_hex(&u.bytes);
        let duplicate = seen_sha.contains_key(&sha);
        if !duplicate {
            seen_sha.insert(sha.clone(), Uuid::nil());
        }
        let discovered = if duplicate {
            None
        } else {
            let upload = st::UploadFile {
                position: idx as i32,
                filename: u.filename.clone(),
                bytes: u.bytes.clone(),
            };
            Some(
                tokio::task::spawn_blocking(move || st::discover_file(&upload))
                    .await
                    .map_err(|e| AppError::Other(e.into()))?,
            )
        };
        prepared.push((
            u.filename,
            u.bytes,
            format.to_string(),
            sha,
            discovered,
            duplicate,
        ));
    }
    let resolved_mode = match mode.as_deref() {
        Some(m) if matches!(m, "bundle" | "mapped") => m.to_string(),
        Some(other) => {
            return Err(AppError::invalid(
                "bad_mode",
                format!("mode must be bundle or mapped, not {other:?}"),
            ))
        }
        None => {
            let standard = prepared
                .iter()
                .filter(|(_, _, _, _, _, dup)| !*dup)
                .all(|(filename, bytes, _, _, _, _)| is_standard_bundle_upload(filename, bytes));
            if standard {
                "bundle".into()
            } else {
                "mapped".into()
            }
        }
    };
    let default_name = prepared
        .first()
        .map(|(f, _, _, _, _, _)| f.clone())
        .unwrap_or_else(|| format!("数据集导入 {}", chrono::Utc::now().format("%Y-%m-%d")));
    let run_name = match name {
        Some(n) => {
            let t = n.trim();
            if t.is_empty() || t.chars().count() > 120 {
                return Err(AppError::invalid(
                    "bad_name",
                    "Dataset import name must be 1-120 characters",
                ));
            }
            t.to_string()
        }
        None => default_name.chars().take(120).collect(),
    };

    let mut new_files: Vec<NewImportFile> = Vec::new();
    let mut hash_files: Vec<DatasetImportFile> = Vec::new();
    let mut hash_resources: Vec<DatasetImportResource> = Vec::new();
    for (idx, (filename, bytes, format, sha, discovered, duplicate)) in
        prepared.into_iter().enumerate()
    {
        state
            .blob
            .put(&sha, &bytes)
            .await
            .map_err(AppError::Other)?;
        let file_id = Uuid::now_v7();
        let (status, error, resources) = if duplicate {
            ("duplicate".to_string(), None, Vec::new())
        } else {
            let d = discovered.expect("unique files were discovered");
            let err = provider_errors_upload(&d.issues);
            let resources: Vec<NewImportResource> = d
                .resources
                .into_iter()
                .map(|r| NewImportResource {
                    resource_key: r.resource_key,
                    source_path: r.source_path,
                    sheet_name: r.sheet_name,
                    sheet_index: r.sheet_index,
                    sheet_state: r.sheet_state,
                    role: r.role.map(|r| r.as_str().to_string()),
                    ignored: r.ignored,
                    header_rows: r.header_rows,
                    dialect: r.dialect,
                    schema: r.schema,
                    mapping: r.mapping,
                    row_count: r.row_count,
                    header_guess: r.header_guess,
                })
                .collect();
            let status = if err.is_some() && resources.is_empty() {
                "failed".to_string()
            } else {
                "discovered".to_string()
            };
            (status, err, resources)
        };
        let new_file = NewImportFile {
            filename: filename.clone(),
            format: format.clone(),
            byte_size: bytes.len() as i64,
            sha256: sha.clone(),
            status: status.clone(),
            error: error.clone(),
            resources: resources.clone(),
        };
        let rf = DatasetImportFile {
            id: file_id,
            import_id: Uuid::nil(),
            position: idx as i32,
            filename: filename.clone(),
            format,
            byte_size: bytes.len() as i64,
            sha256: sha.clone(),
            status: status.clone(),
            error: error.clone(),
        };
        hash_files.push(rf);
        for (ridx, r) in resources.iter().enumerate() {
            hash_resources.push(DatasetImportResource {
                id: Uuid::nil(),
                import_id: Uuid::nil(),
                file_id,
                position: ridx as i32,
                resource_key: r.resource_key.clone(),
                source_path: r.source_path.clone(),
                sheet_name: r.sheet_name.clone(),
                sheet_index: r.sheet_index,
                sheet_state: r.sheet_state.clone(),
                role: r.role.clone(),
                ignored: r.ignored,
                header_rows: r.header_rows,
                dialect: r.dialect.clone(),
                schema: r.schema.clone(),
                mapping: r.mapping.clone(),
                row_count: r.row_count,
                header_guess: r.header_guess.clone(),
                status: "discovered".into(),
                checkpoint: json!({}),
                stats: json!({}),
                error: None,
            });
        }
        new_files.push(new_file);
    }
    let options = normalize_options(&json!({}));
    let mapping_sha = mapping_sha(&options, &hash_files, &hash_resources);
    let (import, files, resources) = imports_store::create_import(
        &state.pool,
        kb_id,
        &run_name,
        &resolved_mode,
        &mapping_sha,
        options,
        Some(user_id),
        new_files,
    )
    .await?;
    let ignored = resources.iter().filter(|r| r.ignored).count();
    imports_store::set_import_summary(
        &state.pool,
        kb_id,
        import.id,
        json!({
            "files": files.len(),
            "resources": resources.len(),
            "ignored_resources": ignored,
        }),
    )
    .await?;
    let _ = ontonexus_store::audit::record(
        &state.pool,
        Some(kb_id),
        user_id,
        "dataset.import.created",
        "dataset_import",
        Some(import.id),
        json!({
            "name": run_name,
            "mode": resolved_mode,
            "files": files.iter().map(|f| json!({
                "filename": f.filename,
                "sha256": f.sha256,
                "byte_size": f.byte_size,
                "format": f.format,
            })).collect::<Vec<_>>(),
        }),
    )
    .await;
    let detail = import_detail(state, kb_id, import.id, true).await?;
    Ok((import.id, detail))
}

// ---------------------------------------------------------------------------
// Mapping PATCH + templates
// ---------------------------------------------------------------------------

fn mapping_error(
    code: &'static str,
    msg: impl Into<String>,
    detail: impl Into<String>,
) -> AppError {
    AppError::invalid_detail(code, msg, detail)
}

fn validate_transform_raw(value: &Value) -> AppResult<()> {
    if value.is_null() {
        return Ok(());
    }
    let list: Vec<&Value> = match value {
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![value],
        _ => {
            return Err(mapping_error(
                "bad_transform",
                "transform must be an object or an array of transforms",
                value.to_string(),
            ))
        }
    };
    let has_fill_merged = list.iter().any(|t| {
        t.as_object()
            .and_then(|o| o.get("kind"))
            .and_then(Value::as_str)
            == Some("fill_merged")
    });
    if has_fill_merged && list.len() > 1 {
        return Err(mapping_error(
            "bad_transform",
            "fill_merged cannot be combined with other transforms",
            value.to_string(),
        ));
    }
    for t in list {
        let Some(obj) = t.as_object() else {
            return Err(mapping_error(
                "bad_transform",
                "transform must be an object",
                t.to_string(),
            ));
        };
        let Some(kind) = obj.get("kind").and_then(Value::as_str) else {
            return Err(mapping_error(
                "bad_transform",
                "transform needs a kind",
                t.to_string(),
            ));
        };
        match kind {
            "trim" | "json_parse" => {}
            "split" => match obj.get("delimiter").and_then(Value::as_str) {
                Some(d) if !d.is_empty() => {}
                _ => {
                    return Err(mapping_error(
                        "bad_transform",
                        "split transform needs a non-empty delimiter",
                        t.to_string(),
                    ))
                }
            },
            "constant" => {
                if !obj.contains_key("value") {
                    return Err(mapping_error(
                        "bad_transform",
                        "constant transform needs a value",
                        t.to_string(),
                    ));
                }
            }
            "value_map" => {
                if !obj.get("map").is_some_and(Value::is_object) {
                    return Err(mapping_error(
                        "bad_transform",
                        "value_map transform needs a map object",
                        t.to_string(),
                    ));
                }
                if let Some(mode) = obj.get("on_unmapped").and_then(Value::as_str) {
                    if !matches!(mode, "keep" | "error" | "null") {
                        return Err(mapping_error(
                            "bad_transform",
                            "value_map.on_unmapped must be keep, error or null",
                            t.to_string(),
                        ));
                    }
                }
            }
            "fill_merged" => {
                if let Some(dir) = obj.get("direction").and_then(Value::as_str) {
                    if !matches!(dir, "down" | "right" | "down_then_right") {
                        return Err(mapping_error(
                            "bad_transform",
                            "fill_merged.direction must be down, right or down_then_right",
                            t.to_string(),
                        ));
                    }
                }
            }
            _ => {
                return Err(mapping_error(
                    "bad_transform",
                    format!("unknown transform kind {kind:?}"),
                    t.to_string(),
                ))
            }
        }
    }
    Ok(())
}

fn validate_schema_transforms_raw(schema: &Value) -> AppResult<()> {
    let Some(fields) = schema.get("fields").and_then(Value::as_array) else {
        return Ok(());
    };
    for f in fields {
        if let Some(t) = f.get("transform") {
            validate_transform_raw(t)?;
        }
    }
    Ok(())
}

fn validate_schema_keys(schema: &st::Schema, code: &'static str) -> AppResult<()> {
    let fail = |message: &str, detail: String| mapping_error(code, message, detail);
    if let Some(pk) = &schema.primary_key {
        if pk.is_empty() || pk.iter().any(|s| s.trim().is_empty()) {
            return Err(fail("primary_key must not be empty", json!(pk).to_string()));
        }
    }
    for uk in &schema.unique_keys {
        if uk.is_empty() || uk.iter().any(|s| s.trim().is_empty()) {
            return Err(fail(
                "unique_keys entries must not be empty",
                json!(uk).to_string(),
            ));
        }
    }
    for fk in &schema.foreign_keys {
        if fk.fields.is_empty() || fk.fields.iter().any(|s| s.trim().is_empty()) {
            return Err(fail(
                "foreign key fields must not be empty",
                json!(fk.fields).to_string(),
            ));
        }
        if fk.reference.filename.trim().is_empty() {
            return Err(fail(
                "foreign key reference filename must not be empty",
                fk.reference.filename.clone(),
            ));
        }
        if fk.reference.fields.is_empty() || fk.reference.fields.iter().any(|s| s.trim().is_empty())
        {
            return Err(fail(
                "foreign key reference fields must not be empty",
                json!(fk.reference.fields).to_string(),
            ));
        }
        if !matches!(fk.reference.scope.as_str(), "run" | "kb") {
            return Err(fail(
                "foreign key scope must be run or kb",
                fk.reference.scope.clone(),
            ));
        }
    }
    Ok(())
}

fn validate_schema_for_patch(schema: &st::Schema, role: Option<st::Role>) -> AppResult<()> {
    validate_schema_transforms_raw(&serde_json::to_value(schema).unwrap_or(Value::Null))?;
    validate_schema_keys(schema, "invalid_mapping")?;
    let mut seen = HashSet::new();
    for f in &schema.fields {
        if f.target.trim().is_empty() {
            return Err(mapping_error(
                "invalid_mapping",
                "schema field target must not be empty",
                f.source_name.clone(),
            ));
        }
        if let Some(role) = role {
            if !st::schema::target_allowed(role, &f.target) {
                return Err(mapping_error(
                    "invalid_mapping",
                    "schema field target is not valid for this role",
                    format!("{} for {}", f.target, role),
                ));
            }
        }
        if !seen.insert(f.source_index) {
            return Err(mapping_error(
                "invalid_mapping",
                format!("duplicate source_index {} in schema", f.source_index),
                f.source_name.clone(),
            ));
        }
        let transforms = f.transform.list();
        if transforms
            .iter()
            .any(|t| matches!(t, st::Transform::FillMerged { .. }))
            && transforms.len() > 1
        {
            return Err(mapping_error(
                "bad_transform",
                "fill_merged cannot be combined with other transforms",
                f.target.clone(),
            ));
        }
        for t in transforms {
            match t {
                st::Transform::Split { delimiter, .. } if delimiter.is_empty() => {
                    return Err(mapping_error(
                        "bad_transform",
                        "split delimiter cannot be empty",
                        f.target.clone(),
                    ))
                }
                st::Transform::ValueMap { on_unmapped, .. }
                    if !matches!(on_unmapped.as_str(), "keep" | "error" | "null") =>
                {
                    return Err(mapping_error(
                        "bad_transform",
                        "value_map.on_unmapped must be keep, error or null",
                        f.target.clone(),
                    ))
                }
                st::Transform::FillMerged { direction }
                    if !matches!(direction.as_str(), "down" | "right" | "down_then_right") =>
                {
                    return Err(mapping_error(
                        "bad_transform",
                        "fill_merged.direction must be down, right or down_then_right",
                        f.target.clone(),
                    ))
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn validate_mapping_json(value: &Value) -> AppResult<()> {
    if value.is_null() || value.as_object().is_some_and(|m| m.is_empty()) {
        return Ok(());
    }
    if let Some(v) = value.get("version") {
        if v.as_i64() != Some(1) {
            return Err(mapping_error(
                "invalid_mapping",
                "mapping version must be 1",
                v.to_string(),
            ));
        }
    }
    serde_json::from_value::<st::Mapping>(value.clone())
        .map(|_| ())
        .map_err(|e| {
            mapping_error(
                "invalid_mapping",
                "invalid resource mapping JSON",
                e.to_string(),
            )
        })
}

fn selector_role(selector: &Value) -> Option<st::Role> {
    selector
        .get("role")
        .and_then(Value::as_str)
        .and_then(st::Role::parse)
}

fn validate_template_mapping(value: &Value) -> AppResult<()> {
    let Some(obj) = value.as_object() else {
        return Err(mapping_error(
            "invalid_template",
            "template mapping must be a JSON object",
            "expected object",
        ));
    };
    if let Some(v) = obj.get("version") {
        if v.as_i64() != Some(1) {
            return Err(mapping_error(
                "invalid_template",
                "template version must be 1",
                v.to_string(),
            ));
        }
    }
    if let Some(selector) = obj.get("selector") {
        if !selector.is_object() {
            return Err(mapping_error(
                "invalid_template",
                "template selector must be an object",
                selector.to_string(),
            ));
        }
        if let Some(role) = selector.get("role") {
            let Some(role) = role.as_str() else {
                return Err(mapping_error(
                    "invalid_template",
                    "template selector role must be a string",
                    role.to_string(),
                ));
            };
            if st::Role::parse(role).is_none() {
                return Err(mapping_error(
                    "invalid_template",
                    "unknown template role",
                    role.to_string(),
                ));
            }
        }
        if let Some(pattern) = selector.get("sheet_name_pattern") {
            if !pattern.is_string() {
                return Err(mapping_error(
                    "invalid_template",
                    "selector sheet_name_pattern must be a string",
                    pattern.to_string(),
                ));
            }
        }
    }
    if let Some(d) = obj.get("dialect") {
        st::Dialect::from_value(d)
            .map_err(|e| mapping_error("invalid_template", "invalid template dialect", e))?;
    }
    if let Some(h) = obj.get("header_rows") {
        if h.as_i64() != Some(1) {
            return Err(mapping_error(
                "invalid_template",
                "template header_rows must be 1",
                h.to_string(),
            ));
        }
    }
    if let Some(schema_v) = obj.get("schema") {
        let Some(sobj) = schema_v.as_object() else {
            return Err(mapping_error(
                "invalid_template",
                "template schema must be an object",
                schema_v.to_string(),
            ));
        };
        let role = selector_role(&obj.get("selector").cloned().unwrap_or(Value::Null));
        if let Some(fields) = sobj.get("fields") {
            let Some(arr) = fields.as_array() else {
                return Err(mapping_error(
                    "invalid_template",
                    "template schema.fields must be an array",
                    fields.to_string(),
                ));
            };
            for (i, f) in arr.iter().enumerate() {
                let Some(fo) = f.as_object() else {
                    return Err(mapping_error(
                        "invalid_template",
                        "template field must be an object",
                        format!("fields[{i}]"),
                    ));
                };
                let source_name = fo
                    .get("source_name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or_default();
                if source_name.is_empty() {
                    return Err(mapping_error(
                        "invalid_template",
                        "template field needs source_name",
                        format!("fields[{i}]"),
                    ));
                }
                if let Some(t) = fo.get("target") {
                    if t.as_str().map(str::trim).unwrap_or_default().is_empty() {
                        return Err(mapping_error(
                            "invalid_template",
                            "template field target must not be empty",
                            format!("fields[{i}]"),
                        ));
                    }
                }
                let mut field_obj = fo.clone();
                field_obj
                    .entry("source_index".to_string())
                    .or_insert_with(|| json!(0));
                field_obj
                    .entry("target".to_string())
                    .or_insert_with(|| json!(source_name.to_ascii_lowercase()));
                field_obj
                    .entry("type".to_string())
                    .or_insert_with(|| json!("string"));
                let field: st::Field =
                    serde_json::from_value(Value::Object(field_obj)).map_err(|e| {
                        mapping_error(
                            "invalid_template",
                            "invalid template field",
                            format!("fields[{i}]: {e}"),
                        )
                    })?;
                if let Some(role) = role {
                    if !st::schema::target_allowed(role, &field.target) {
                        return Err(mapping_error(
                            "invalid_template",
                            "template field target is not valid for the selector role",
                            format!("{} for {}", field.target, role),
                        ));
                    }
                }
                let transforms = field.transform.list();
                if transforms
                    .iter()
                    .any(|t| matches!(t, st::Transform::FillMerged { .. }))
                    && transforms.len() > 1
                {
                    return Err(mapping_error(
                        "invalid_template",
                        "fill_merged cannot be combined with other transforms",
                        field.target,
                    ));
                }
                for t in transforms {
                    if let st::Transform::Split { delimiter, .. } = &t {
                        if delimiter.is_empty() {
                            return Err(mapping_error(
                                "invalid_template",
                                "split delimiter cannot be empty",
                                field.target,
                            ));
                        }
                    }
                    if let st::Transform::ValueMap { on_unmapped, .. } = &t {
                        if !matches!(on_unmapped.as_str(), "keep" | "error" | "null") {
                            return Err(mapping_error(
                                "invalid_template",
                                "value_map.on_unmapped must be keep, error or null",
                                field.target,
                            ));
                        }
                    }
                    if let st::Transform::FillMerged { direction } = &t {
                        if !matches!(direction.as_str(), "down" | "right" | "down_then_right") {
                            return Err(mapping_error(
                                "invalid_template",
                                "fill_merged.direction must be down, right or down_then_right",
                                field.target,
                            ));
                        }
                    }
                }
            }
        }
        // Validate schema-level keys/foreign keys with the same rules as PATCH.
        let mut schema_clone = schema_v.clone();
        if let Some(o) = schema_clone.as_object_mut() {
            if o.get("fields").is_none() {
                o.insert("fields".into(), json!([]));
            }
        }
        let normalized = {
            let mut s = schema_clone.clone();
            if let Some(arr) = s.get_mut("fields").and_then(Value::as_array_mut) {
                for f in arr.iter_mut() {
                    if let Some(o) = f.as_object_mut() {
                        let sn = o
                            .get("source_name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .trim()
                            .to_string();
                        o.entry("source_index".to_string())
                            .or_insert_with(|| json!(0));
                        o.entry("target".to_string())
                            .or_insert_with(|| json!(sn.to_ascii_lowercase()));
                        o.entry("type".to_string())
                            .or_insert_with(|| json!("string"));
                    }
                }
            }
            s
        };
        let schema: st::Schema = serde_json::from_value(normalized).map_err(|e| {
            mapping_error("invalid_template", "invalid template schema", e.to_string())
        })?;
        validate_schema_keys(&schema, "invalid_template")?;
    }
    if let Some(m) = obj.get("mapping") {
        validate_mapping_json(m).map_err(|e| match e {
            AppError::Invalid {
                message, detail, ..
            } => AppError::invalid_detail(
                "invalid_template",
                "invalid template mapping",
                detail.unwrap_or(message),
            ),
            other => other,
        })?;
    }
    Ok(())
}

fn headers_sha256(headers: &[String]) -> String {
    let normalized: Vec<String> = headers.iter().map(|h| h.trim().to_string()).collect();
    st::value_sha256(&json!(normalized))
}

fn headers_from_blob(
    bytes: &[u8],
    filename: &str,
    position: i32,
    source_path: Option<&str>,
    resource_key: &str,
    sheet_name: Option<&str>,
    dialect_value: &Value,
) -> Option<Vec<String>> {
    use ontonexus_ingest::structured::parser::{
        read_json_resource, read_tabular, read_workbook_sheet, FormatKind,
    };
    let (format, _) = st::detect_format(filename, bytes).ok()?;
    let dialect = st::Dialect::from_value(dialect_value).ok()?;
    let parsed = match format {
        FormatKind::Json | FormatKind::Jsonl => {
            read_json_resource(bytes, format, filename, position, resource_key, source_path).ok()?
        }
        FormatKind::Csv | FormatKind::Tsv => {
            read_tabular(bytes, format, &dialect, filename, position, resource_key).ok()?
        }
        FormatKind::Xlsx | FormatKind::Xls | FormatKind::Ods => {
            let sheet = sheet_name.map(str::to_string).or_else(|| {
                resource_key
                    .strip_prefix("sheet:")
                    .and_then(|rest| rest.split_once(':').map(|x| x.1))
                    .map(str::to_string)
            })?;
            read_workbook_sheet(
                bytes,
                format,
                &sheet,
                &dialect,
                filename,
                position,
                resource_key,
            )
            .ok()?
        }
    };
    let headers = if parsed.headers.is_empty() && parsed.is_objects {
        parsed
            .rows
            .first()
            .and_then(|r| r.value.as_object())
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default()
    } else {
        parsed.headers
    };
    Some(headers)
}

fn apply_template_to_resource(
    current: &DatasetImportResource,
    template: &Value,
    template_id: Uuid,
    effective_headers: &[String],
) -> AppResult<DatasetImportResource> {
    let mut next = current.clone();
    let obj = template.as_object().ok_or_else(|| {
        mapping_error(
            "invalid_template",
            "template mapping must be an object",
            "expected object",
        )
    })?;
    if let Some(d) = obj.get("dialect") {
        next.dialect = d.clone();
    }
    if let Some(hr) = obj.get("header_rows").and_then(Value::as_i64) {
        next.header_rows = hr as i32;
    }
    if let Some(m) = obj.get("mapping") {
        let mut merged = if m.is_object() { m.clone() } else { json!({}) };
        if let Some(o) = merged.as_object_mut() {
            let defaults = json!({"version": 1, "constants": {}, "qualifiers": {}, "evidence": {}, "options": {}});
            if let Some(dobj) = defaults.as_object() {
                for (k, v) in dobj {
                    o.entry(k.clone()).or_insert(v.clone());
                }
            }
            o.insert("options".into(), {
                let mut opt = o
                    .get("options")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                opt.insert("template_id".into(), Value::Null);
                Value::Object(opt)
            });
        }
        next.mapping = merged;
    }
    let current_headers: Vec<String> = effective_headers
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let mut header_idx: HashMap<String, usize> = HashMap::new();
    for (i, h) in current_headers.iter().enumerate() {
        if !h.is_empty() {
            header_idx.entry(h.clone()).or_insert(i);
            header_idx.entry(h.to_ascii_lowercase()).or_insert(i);
        }
    }
    let mut missing: Vec<String> = Vec::new();
    let mut used_indices: HashSet<usize> = HashSet::new();
    let mut new_fields: Vec<Value> = Vec::new();
    let template_fields = obj
        .get("schema")
        .and_then(|s| s.get("fields"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let template_names: HashSet<String> = template_fields
        .iter()
        .filter_map(|tf| tf.get("source_name").and_then(Value::as_str))
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    for tf in template_fields {
        let source_name = tf
            .get("source_name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let found = header_idx
            .get(&source_name)
            .or_else(|| header_idx.get(&source_name.to_ascii_lowercase()))
            .copied()
            .or_else(|| {
                tf.get("source_index")
                    .and_then(Value::as_u64)
                    .map(|i| i as usize)
                    .filter(|i| {
                        current_headers.get(*i).is_some_and(|h| h.trim().is_empty())
                            || current_headers.get(*i).is_some_and(|h| {
                                !template_names.contains(&h.trim().to_ascii_lowercase())
                            })
                    })
            });
        let Some(idx) = found else {
            missing.push(source_name.clone());
            continue;
        };
        used_indices.insert(idx);
        let mut field = Map::new();
        field.insert("source_index".into(), json!(idx));
        field.insert(
            "source_name".into(),
            json!(current_headers
                .get(idx)
                .cloned()
                .unwrap_or(source_name.clone())),
        );
        for (k, v) in tf.as_object().into_iter().flatten() {
            if k == "source_name" || k == "source_index" {
                continue;
            }
            field.insert(k.clone(), v.clone());
        }
        if !field.contains_key("target") {
            field.insert("target".into(), json!(source_name.to_ascii_lowercase()));
        }
        if !field.contains_key("type") {
            field.insert("type".into(), json!("string"));
        }
        if let Some(src_idx) = tf.get("source_index").and_then(Value::as_u64) {
            if found != Some(src_idx as usize) {
                field.insert("source_index".into(), json!(idx));
            }
        }
        new_fields.push(Value::Object(field));
    }
    let new_cols: Vec<String> = current_headers
        .iter()
        .enumerate()
        .filter(|(i, h)| !h.is_empty() && !used_indices.contains(i))
        .map(|(_, h)| h.clone())
        .filter(|h| !template_names.contains(&h.to_ascii_lowercase()))
        .collect();
    let schema_obj = obj.get("schema").and_then(Value::as_object);
    let mut next_schema = Map::new();
    next_schema.insert("fields".into(), Value::Array(new_fields));
    if let Some(so) = schema_obj {
        for (k, v) in so {
            if k == "fields" {
                continue;
            }
            next_schema.insert(k.clone(), v.clone());
        }
    }
    next.schema = Value::Object(next_schema);
    let headers_sha = headers_sha256(&current_headers);
    if let Some(m) = next.mapping.as_object_mut() {
        let opt = m.entry("options").or_insert_with(|| json!({}));
        if let Some(o) = opt.as_object_mut() {
            o.insert("template_id".into(), json!(template_id));
            o.insert(
                "schema_drift".into(),
                json!({
                    "headers_sha256": headers_sha,
                    "missing": missing,
                    "new_columns": new_cols,
                }),
            );
        }
    }
    Ok(next)
}

pub async fn patch_mapping(
    state: &AppState,
    kb_id: Uuid,
    import_id: Uuid,
    body: Value,
) -> AppResult<Value> {
    let import = imports_store::get_import(&state.pool, kb_id, import_id).await?;
    if !matches!(import.status.as_str(), "draft" | "validated") {
        return Err(AppError::CodedConflict {
            code: "import_not_editable",
            message: "This import cannot be edited in its current state.".into(),
        });
    }
    let mut files = imports_store::list_files(&state.pool, import_id).await?;
    let mut resources = imports_store::list_resources(&state.pool, import_id).await?;
    let mut options = normalize_options(&import.options);
    if let Some(opts) = body.get("options") {
        if !opts.is_null() {
            let Some(o) = opts.as_object() else {
                return Err(mapping_error(
                    "invalid_mapping",
                    "options must be an object",
                    opts.to_string(),
                ));
            };
            if let Some(c) = o.get("correction") {
                if c.is_null() {
                    options.as_object_mut().unwrap().remove("correction");
                } else {
                    options["correction"] = c.clone();
                    imports_store::correction(&options)?;
                }
            }
            for key in ["update_ontology", "update_rules"] {
                if let Some(v) = o.get(key) {
                    if !v.is_boolean() {
                        return Err(mapping_error(
                            "invalid_mapping",
                            format!("options.{key} must be boolean"),
                            v.to_string(),
                        ));
                    }
                    options[key] = v.clone();
                }
            }
        }
    }
    let updates_json = body
        .get("resources")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut merged_resource_map: HashMap<Uuid, DatasetImportResource> = HashMap::new();
    for u in updates_json {
        let Some(obj) = u.as_object() else {
            return Err(mapping_error(
                "invalid_mapping",
                "resource update must be an object",
                u.to_string(),
            ));
        };
        let Some(rid) = obj
            .get("resource_id")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<Uuid>().ok())
        else {
            return Err(AppError::invalid(
                "unknown_resource",
                "resource_id must be a UUID",
            ));
        };
        let Some(current) = resources.iter().find(|r| r.id == rid).cloned() else {
            if imports_store::resource_kb_id(&state.pool, rid)
                .await?
                .is_some()
            {
                return Err(AppError::NotFound);
            }
            return Err(AppError::invalid(
                "unknown_resource",
                "resource does not belong to this import",
            ));
        };
        let mut next = current.clone();
        if let Some(v) = obj.get("ignored") {
            let Some(b) = v.as_bool() else {
                return Err(mapping_error(
                    "invalid_mapping",
                    "ignored must be boolean",
                    v.to_string(),
                ));
            };
            next.ignored = b;
        }
        let role_supplied = obj.contains_key("role");
        if role_supplied {
            match obj.get("role") {
                None | Some(Value::Null) => {
                    next.role = None;
                }
                Some(Value::String(s)) => match st::Role::parse(s) {
                    Some(r) => next.role = Some(r.as_str().to_string()),
                    None => {
                        return Err(AppError::invalid(
                            "unknown_role",
                            format!("unknown role {s:?}"),
                        ))
                    }
                },
                Some(other) => {
                    return Err(AppError::invalid(
                        "unknown_role",
                        format!("role must be a string or null, got {other}"),
                    ))
                }
            }
        }
        if next.ignored {
            next.role = None;
            if role_supplied && !matches!(obj.get("role"), None | Some(Value::Null)) {
                // role supplied with ignored=true: clear stored role as contract says.
                next.role = None;
            }
        } else if next.role.is_none() {
            return Err(AppError::invalid(
                "unknown_role",
                "an active resource needs a role",
            ));
        }
        if obj.contains_key("header_rows") {
            let Some(n) = obj.get("header_rows").and_then(Value::as_i64) else {
                return Err(mapping_error(
                    "invalid_mapping",
                    "header_rows must be an integer",
                    obj.get("header_rows")
                        .cloned()
                        .unwrap_or(Value::Null)
                        .to_string(),
                ));
            };
            if n != 1 {
                return Err(AppError::invalid(
                    "unsupported_header_rows",
                    "header_rows must be 1 in v1",
                ));
            }
            next.header_rows = 1;
        }
        if obj.contains_key("dialect") {
            let dv = obj.get("dialect").cloned().unwrap_or_else(|| json!({}));
            st::Dialect::from_value(&dv)
                .map_err(|e| mapping_error("invalid_mapping", "invalid dialect", e))?;
            next.dialect = dv;
        }
        if obj.contains_key("schema") {
            let sv = obj.get("schema").cloned().unwrap_or_else(|| json!({}));
            if !sv.is_null() {
                validate_schema_transforms_raw(&sv)?;
            }
            let schema: st::Schema = if sv.is_null() || sv.as_object().is_some_and(|m| m.is_empty())
            {
                st::Schema::default()
            } else {
                serde_json::from_value(sv.clone()).map_err(|e| {
                    mapping_error("invalid_mapping", "invalid schema JSON", e.to_string())
                })?
            };
            let role = next.role.as_deref().and_then(st::Role::parse);
            validate_schema_for_patch(&schema, role)?;
            next.schema = sv;
        }
        if obj.contains_key("mapping") {
            let mv = obj.get("mapping").cloned().unwrap_or_else(|| json!({}));
            validate_mapping_json(&mv)?;
            next.mapping = mv;
        }
        if let Some(tid_v) = obj.get("template_id") {
            if !tid_v.is_null() {
                let Some(tid) = tid_v.as_str().and_then(|s| s.parse::<Uuid>().ok()) else {
                    return Err(mapping_error(
                        "invalid_template",
                        "template_id must be a UUID",
                        tid_v.to_string(),
                    ));
                };
                let template = imports_store::get_template(&state.pool, kb_id, tid)
                    .await
                    .map_err(|e| match e {
                        AppError::NotFound => AppError::NotFound,
                        other => other,
                    })?;
                validate_template_mapping(&template.mapping)?;
                // Header fingerprint/drift must reflect the dialect that will be
                // stored after this PATCH (template dialect, overridden by explicit
                // PATCH dialect). Otherwise confirming + changing header_start_row
                // in one request stores a hash for the wrong header row.
                let effective_dialect = if obj.contains_key("dialect") {
                    next.dialect.clone()
                } else if let Some(d) = template.mapping.get("dialect") {
                    d.clone()
                } else {
                    current.dialect.clone()
                };
                let fallback_headers: Vec<String> = current
                    .header_guess
                    .get("headers")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .map(|v| v.as_str().unwrap_or_default().trim().to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                let effective_headers =
                    if let Some(file) = files.iter().find(|f| f.id == current.file_id) {
                        if let Ok(bytes) = state.blob.get(&file.sha256).await {
                            headers_from_blob(
                                &bytes,
                                &file.filename,
                                file.position,
                                current.source_path.as_deref(),
                                &current.resource_key,
                                current.sheet_name.as_deref(),
                                &effective_dialect,
                            )
                            .unwrap_or_else(|| fallback_headers.clone())
                        } else {
                            fallback_headers.clone()
                        }
                    } else {
                        fallback_headers.clone()
                    };
                let mut applied = apply_template_to_resource(
                    &current,
                    &template.mapping,
                    tid,
                    &effective_headers,
                )?;
                applied.header_guess = json!({"headers": effective_headers});
                // Template selector can supply the role when the resource has none.
                if applied.role.is_none() {
                    if let Some(sel_role) = template
                        .mapping
                        .get("selector")
                        .and_then(|s| s.get("role"))
                        .and_then(Value::as_str)
                        .and_then(st::Role::parse)
                    {
                        applied.role = Some(sel_role.as_str().to_string());
                    }
                }
                // Apply supplied override fields after template? Contract PATCH entry with
                // template_id applies template; explicit fields in same entry usually absent.
                if obj.contains_key("dialect") {
                    applied.dialect = next.dialect.clone();
                }
                if obj.contains_key("schema") {
                    applied.schema = next.schema.clone();
                }
                if obj.contains_key("mapping") {
                    applied.mapping = next.mapping.clone();
                }
                if obj.contains_key("role") {
                    applied.role = next.role.clone();
                }
                if obj.contains_key("ignored") {
                    applied.ignored = next.ignored;
                }
                if obj.contains_key("header_rows") {
                    applied.header_rows = next.header_rows;
                }
                if obj
                    .get("confirm_schema_drift")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    let hs = applied
                        .mapping
                        .get("options")
                        .and_then(|o| o.get("schema_drift"))
                        .and_then(|d| d.get("headers_sha256"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    if let (Some(hs), Some(m)) = (hs, applied.mapping.as_object_mut()) {
                        if let Some(opt) = m.get_mut("options").and_then(Value::as_object_mut) {
                            opt.insert("drift_confirmed_headers_sha256".into(), json!(hs));
                        }
                    }
                }
                next = applied;
            }
        }
        // Recompute role/ignored invariants after template application.
        if next.ignored {
            next.role = None;
        } else if next.role.is_none() {
            return Err(AppError::invalid(
                "unknown_role",
                "an active resource needs a role",
            ));
        }
        next.status = "discovered".into();
        next.checkpoint = json!({});
        next.stats = json!({});
        next.error = None;
        if let Some(slot) = resources.iter_mut().find(|r| r.id == rid) {
            *slot = next.clone();
        }
        merged_resource_map.insert(rid, next.clone());
    }
    // Refresh header guesses for updated resources so template drift confirmation
    // tracks dialect/header_start_row changes.
    for r in resources.iter_mut() {
        if !merged_resource_map.contains_key(&r.id) {
            continue;
        }
        let Some(file) = files.iter().find(|f| f.id == r.file_id) else {
            continue;
        };
        let Ok(bytes) = state.blob.get(&file.sha256).await else {
            continue;
        };
        if let Some(headers) = headers_from_blob(
            &bytes,
            &file.filename,
            file.position,
            r.source_path.as_deref(),
            &r.resource_key,
            r.sheet_name.as_deref(),
            &r.dialect,
        ) {
            if let Some(hg) = r.header_guess.as_object_mut() {
                hg.insert("headers".into(), json!(headers));
            } else {
                r.header_guess = json!({"headers": headers});
            }
            if let Some(slot) = merged_resource_map.get_mut(&r.id) {
                *slot = r.clone();
            }
        }
    }
    let new_sha = mapping_sha(&options, &files, &resources);
    let updates: Vec<ResourceMappingUpdate> = resources
        .iter()
        .filter(|r| merged_resource_map.contains_key(&r.id))
        .map(|r| ResourceMappingUpdate {
            resource_id: r.id,
            role: r.role.clone(),
            ignored: r.ignored,
            header_rows: r.header_rows,
            dialect: r.dialect.clone(),
            schema: r.schema.clone(),
            mapping: r.mapping.clone(),
            row_count: r.row_count,
            header_guess: Some(r.header_guess.clone()),
        })
        .collect();
    let _ = &mut files;
    imports_store::update_import_mapping(
        &state.pool,
        kb_id,
        import_id,
        options.clone(),
        &new_sha,
        updates,
    )
    .await?;
    let resources_after = imports_store::list_resources(&state.pool, import_id).await?;
    let ignored = resources_after.iter().filter(|r| r.ignored).count();
    imports_store::set_import_summary(
        &state.pool,
        kb_id,
        import_id,
        json!({
            "files": files.len(),
            "resources": resources_after.len(),
            "ignored_resources": ignored,
        }),
    )
    .await?;
    import_detail(state, kb_id, import_id, true).await
}

pub async fn create_template(
    state: &AppState,
    kb_id: Uuid,
    user_id: Uuid,
    body: Value,
) -> AppResult<Uuid> {
    let Some(obj) = body.as_object() else {
        return Err(AppError::invalid(
            "invalid_template",
            "template body must be an object",
        ));
    };
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(AppError::invalid(
            "bad_name",
            "Template name must be 1-80 characters",
        ));
    }
    let Some(mapping) = obj.get("mapping") else {
        return Err(AppError::invalid(
            "invalid_template",
            "template needs mapping",
        ));
    };
    validate_template_mapping(mapping)?;
    imports_store::create_template(&state.pool, kb_id, name, mapping.clone(), Some(user_id)).await
}

// ---------------------------------------------------------------------------
// Preview / commit plan
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct ResMeta {
    pub resource_id: Uuid,
    pub filename: String,
    pub file_position: i32,
    pub resource_key: String,
    pub sheet_name: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Prov {
    pub meta: ResMeta,
    pub row_number: i64,
    pub record_key: String,
    pub content_sha256: String,
}

pub(crate) fn issue_at_meta(
    meta: &ResMeta,
    row: Option<i64>,
    column: Option<&str>,
    raw: Option<Value>,
    severity: st::Severity,
    code: &str,
    message: impl Into<String>,
) -> st::Issue {
    let mut i = st::Issue::new(severity, code, message).at(
        &meta.filename,
        Some(meta.file_position),
        Some(&meta.resource_key),
    );
    i.sheet_name = meta.sheet_name.clone();
    if let Some(r) = row {
        i.row_number = Some(r);
        i.column_name = column.map(str::to_string);
        i.raw = raw;
    } else if let Some(c) = column {
        i.column_name = Some(c.to_string());
    }
    i
}

fn placeholder_entity_uuid(name: &str, type_key: &str) -> Uuid {
    let mut h = Sha256::new();
    h.update(name.as_bytes());
    h.update([0u8]);
    h.update(type_key.as_bytes());
    let d = h.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&d[..16]);
    Uuid::from_bytes(bytes)
}

fn placeholder_ontology_uuid(namespace: &str, key: &str) -> Uuid {
    let mut h = Sha256::new();
    h.update(namespace.as_bytes());
    h.update([0u8]);
    h.update(key.as_bytes());
    let d = h.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&d[..16]);
    Uuid::from_bytes(bytes)
}

fn placeholder_rule_uuid(plan_order: usize, name: &str) -> Uuid {
    let mut h = Sha256::new();
    h.update((plan_order as u64).to_be_bytes());
    h.update(b"rule\0");
    h.update(name.as_bytes());
    let d = h.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&d[..16]);
    Uuid::from_bytes(bytes)
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct ClassPlan {
    pub key: String,
    pub label: String,
    pub description: String,
    pub parents: Vec<String>,
    pub action: String,
    pub existing_id: Option<Uuid>,
    pub preview_id: Uuid,
    pub builtin: bool,
    pub prov: Option<Prov>,
    pub conflict: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct PropertyPlan {
    pub category: &'static str, // "relations" | "attributes" (summary/diff bucket)
    pub key: String,
    pub label: String,
    pub description: String,
    pub kind: String,
    pub temporal: String,
    pub datatype: Option<String>,
    pub unit: Option<String>,
    pub domains: Vec<String>,
    pub ranges: Vec<String>,
    pub functional: bool,
    pub inverse_functional: bool,
    pub is_transitive: bool,
    pub is_symmetric: bool,
    pub is_asymmetric: bool,
    pub is_irreflexive: bool,
    pub inverse_of: Option<String>,
    pub sub_property_of: Option<String>,
    pub qualifiers: Vec<String>,
    pub action: String,
    pub existing_id: Option<Uuid>,
    pub preview_id: Uuid,
    pub builtin: bool,
    pub prov: Option<Prov>,
    pub conflict: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct EntityPlan {
    pub name: String,
    pub type_key: String,
    pub type_id: Uuid,
    pub preview_id: Uuid,
    pub existing_id: Option<Uuid>,
    pub action: String, // create|reuse|retype|conflict
    pub aliases: Vec<String>,
    pub explicit_provs: Vec<Prov>,
    pub first_fact_prov: Option<Prov>,
    pub conflict: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct FactPlan {
    pub prov: Prov,
    pub role: st::Role,
    pub record_type: String,
    pub record: Value,
    pub action: String, // create|duplicate_within|duplicate_already|conflict
    pub property_key: String,
    pub property_id: Uuid,
    pub property_kind: String,
    pub temporal: String,
    pub datatype: Option<String>,
    pub unit: Option<String>,
    pub phrase: String,
    pub direction: String,
    pub marks: Option<String>,
    pub subject_name: String,
    pub subject_type_key: String,
    pub subject_id: Uuid,
    pub object_name: Option<String>,
    pub object_type_key: Option<String>,
    pub object_id: Option<Uuid>,
    pub value_text: Option<String>,
    pub row_unit: Option<String>,
    pub typed_value: Option<Value>,
    pub when_text: Option<String>,
    pub ended_text: Option<String>,
    pub qualifiers: Map<String, Value>,
    pub evidence: Map<String, Value>,
    pub time: reusable_time::PreviewTimeValidity,
    pub typed: reusable_time::PreviewTimeValidity,
    pub open_only: bool,
    pub batch_index: Option<usize>,
}

mod reusable_time {
    pub(crate) use crate::time_resolution::PreviewTimeValidity;
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct PhrasePlan {
    pub phrase: String,
    pub subject_type_key: String,
    pub object_type_key: Option<String>,
    pub subject_type_id: Uuid,
    pub object_type_id: Option<Uuid>,
    pub object_is_value: bool,
    pub relation_type_id: Uuid,
    pub relation_key: String,
    pub direction: String,
    pub marks: Option<String>,
    pub action: String, // bind|noop_import|noop_person|conflict_run|conflict_person|conflict_import
    pub decision: Option<String>, // overwrite needed? "write" | "skip"
    pub existing_by: Option<String>,
    pub records: usize,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct RulePlan {
    pub prov: Prov,
    pub rule_key: Option<String>,
    pub name: String,
    pub description: String,
    pub subject_type_key: String,
    pub subject_type_id: Uuid,
    pub conclusion: String,
    pub conclude_type_id: Option<Uuid>,
    pub conclude_predicate_id: Option<Uuid>,
    pub conclude_value: Option<Value>,
    pub conditions: Vec<ontonexus_store::business_rules::ConditionInput>,
    pub action: String, // create|update|duplicate|conflict
    pub existing_id: Option<Uuid>,
    pub preview_id: Uuid,
    pub expected_matches: Option<u64>,
    pub computed_matches: Option<usize>,
    pub capped: usize,
    pub conflict: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct PlanData {
    pub mapping_sha: String,
    pub options: Value,
    pub parser: st::RunValidation,
    pub issues: Vec<st::Issue>,
    pub classes: Vec<ClassPlan>,
    pub properties: Vec<PropertyPlan>,
    pub entities: Vec<EntityPlan>,
    pub facts: Vec<FactPlan>,
    pub fact_inputs: Vec<imports_store::FactInput>,
    pub phrases: Vec<PhrasePlan>,
    pub rules: Vec<RulePlan>,
    pub summary: Value,
    pub diff: Value,
    pub validation: Value,
    pub issues_for_report: Vec<Value>,
    pub persisted_issues: Vec<NewIssue>,
    pub report_jsonl: Vec<u8>,
    pub report_sha256: String,
    pub report_bytes: usize,
    pub typed_statements: usize,
    pub open_statements: usize,
    pub expected_rule_matches: usize,
    pub rules_created: usize,
    pub entity_new: usize,
    pub entity_existing: usize,
    pub entity_retyped: usize,
    pub ontology_counts: Value,
    pub relation_fact_counts: Value,
    pub attribute_fact_counts: Value,
    pub duplicate_counts: Value,
    pub class_map: BTreeMap<String, ClassInfo>,
    pub property_map: BTreeMap<String, PropertyInfo>,
    pub rule_order: Vec<Uuid>,
    pub resource_committed: HashMap<Uuid, usize>,
    pub resource_duplicate: HashMap<Uuid, usize>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct ClassInfo {
    pub key: String,
    pub id: Uuid,
    pub label: String,
    pub description: String,
    pub parents: Vec<String>,
    pub existing_id: Option<Uuid>,
    pub builtin: bool,
    pub action: String,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct PropertyInfo {
    pub key: String,
    pub id: Uuid,
    pub label: String,
    pub description: String,
    pub kind: String,
    pub temporal: String,
    pub datatype: Option<String>,
    pub unit: Option<String>,
    pub domains: Vec<String>,
    pub ranges: Vec<String>,
    pub functional: bool,
    pub inverse_functional: bool,
    pub is_transitive: bool,
    pub is_symmetric: bool,
    pub is_asymmetric: bool,
    pub is_irreflexive: bool,
    pub inverse_of: Option<String>,
    pub sub_property_of: Option<String>,
    pub qualifiers: Vec<String>,
    pub existing_id: Option<Uuid>,
    pub builtin: bool,
    pub action: String,
}

#[allow(dead_code)]
pub(crate) struct OntologySnapshot {
    pub classes: Vec<ClassInfo>,
    pub properties: Vec<PropertyInfo>,
}

fn normal_key(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default()
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn string_array(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn bool_field(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn set_eq(a: &[String], b: &[String]) -> bool {
    let aset: BTreeSet<&String> = a.iter().collect();
    let bset: BTreeSet<&String> = b.iter().collect();
    aset == bset
}

fn nonempty_opt(s: Option<String>) -> Option<String> {
    s.map(|x| x.trim().to_string()).filter(|x| !x.is_empty())
}

/// Read existing ontology into `ClassInfo` / `PropertyInfo` keyed by key.
pub(crate) async fn load_ontology_snapshot(
    pool: &sqlx::PgPool,
    kb_id: Uuid,
) -> AppResult<OntologySnapshot> {
    let entity_views = ontonexus_store::ontology::entity_type_views(pool, kb_id).await?;
    let rel_views = ontonexus_store::ontology::relation_type_views(pool, kb_id).await?;
    let id_to_class: HashMap<Uuid, String> =
        entity_views.iter().map(|v| (v.id, v.key.clone())).collect();
    let id_to_prop: HashMap<Uuid, String> =
        rel_views.iter().map(|v| (v.id, v.key.clone())).collect();
    let classes = entity_views
        .iter()
        .map(|v| ClassInfo {
            key: v.key.clone(),
            id: v.id,
            label: v.label.clone(),
            description: v.description.clone(),
            parents: v
                .parents
                .iter()
                .filter_map(|id| id_to_class.get(id).cloned())
                .collect(),
            existing_id: Some(v.id),
            builtin: v.builtin,
            action: "existing".into(),
        })
        .collect();
    let properties = rel_views
        .iter()
        .map(|v| PropertyInfo {
            key: v.key.clone(),
            id: v.id,
            label: v.label.clone(),
            description: v.description.clone(),
            kind: v.kind.clone(),
            temporal: v.temporal.clone(),
            datatype: nonempty_opt(v.datatype.clone()),
            unit: nonempty_opt(v.unit.clone()),
            domains: v
                .domains
                .iter()
                .filter_map(|id| id_to_class.get(id).cloned())
                .collect(),
            ranges: v
                .ranges
                .iter()
                .filter_map(|id| id_to_class.get(id).cloned())
                .collect(),
            functional: v.functional,
            inverse_functional: v.inverse_functional,
            is_transitive: v.is_transitive,
            is_symmetric: v.is_symmetric,
            is_asymmetric: v.is_asymmetric,
            is_irreflexive: v.is_irreflexive,
            inverse_of: v.inverse_of.and_then(|id| id_to_prop.get(&id).cloned()),
            sub_property_of: v
                .sub_property_of
                .and_then(|id| id_to_prop.get(&id).cloned()),
            qualifiers: v
                .qualifiers
                .iter()
                .filter_map(|id| id_to_prop.get(id).cloned())
                .collect(),
            existing_id: Some(v.id),
            builtin: v.builtin,
            action: "existing".into(),
        })
        .collect();
    Ok(OntologySnapshot {
        classes,
        properties,
    })
}

/// Build the preview/commit plan from uploaded blobs + stored resources.
pub(crate) async fn build_plan(
    state: &AppState,
    kb_id: Uuid,
    import: &DatasetImport,
    files: &[DatasetImportFile],
    resources: &[DatasetImportResource],
    limits: st::PreviewLimits,
) -> AppResult<PlanData> {
    let file_by_id: HashMap<Uuid, &DatasetImportFile> = files.iter().map(|f| (f.id, f)).collect();
    let file_by_pos: HashMap<i32, &DatasetImportFile> =
        files.iter().map(|f| (f.position, f)).collect();
    let resource_by_key: HashMap<(Uuid, String), &DatasetImportResource> = resources
        .iter()
        .map(|r| ((r.file_id, r.resource_key.clone()), r))
        .collect();
    let bytes_by_id: HashMap<Uuid, Vec<u8>> =
        load_file_bytes(state, files).await?.into_iter().collect();
    let uploads: Vec<st::UploadFile> = files
        .iter()
        .map(|f| st::UploadFile {
            position: f.position,
            filename: f.filename.clone(),
            bytes: bytes_by_id.get(&f.id).cloned().unwrap_or_default(),
        })
        .collect();
    let mut resource_cfgs: Vec<st::ResourceConfig> = resources
        .iter()
        .map(|r| {
            let file = file_by_id.get(&r.file_id);
            st::ResourceConfig {
                filename: file.map(|f| f.filename.clone()).unwrap_or_default(),
                format: file.map(|f| f.format.clone()).unwrap_or_default(),
                resource_key: r.resource_key.clone(),
                source_path: r.source_path.clone(),
                role: r.role.as_deref().and_then(st::Role::parse),
                ignored: r.ignored,
                header_rows: r.header_rows,
                dialect: r.dialect.clone(),
                schema: r.schema.clone(),
                mapping: r.mapping.clone(),
                sheet_name: r.sheet_name.clone(),
                sheet_index: r.sheet_index,
                sheet_state: r.sheet_state.clone(),
                file_position: file.map(|f| f.position),
            }
        })
        .collect();
    // Convenience: a relation_facts table with a mapped `subject_ref` column and no
    // explicit foreign_keys resolves against the run's entities resource's
    // record_id/external_id primary key by default (contract multi_file fixture).
    let entity_target = resource_cfgs.iter().find_map(|c| {
        if c.ignored || c.role != Some(st::Role::Entities) {
            return None;
        }
        let schema: st::Schema = c.schema().ok()?;
        let has_key = schema
            .fields
            .iter()
            .any(|f| matches!(f.target.as_str(), "record_id" | "external_id"));
        has_key.then(|| (c.filename.clone(), c.resource_key.clone()))
    });
    if let Some((target_filename, target_resource)) = entity_target.clone() {
        for c in resource_cfgs.iter_mut() {
            if c.ignored || c.role != Some(st::Role::RelationFacts) {
                continue;
            }
            let Ok(mut schema) = c.schema() else { continue };
            if !schema.foreign_keys.is_empty() {
                continue;
            }
            let has_subject_ref = schema.fields.iter().any(|f| f.target == "subject_ref");
            if !has_subject_ref {
                continue;
            }
            let target_field = schema
                .fields
                .iter()
                .find(|f| f.target == "subject_ref")
                .map(|f| f.target.clone())
                .unwrap_or_else(|| "subject_ref".into());
            schema.foreign_keys.push(st::ForeignKey {
                fields: vec![target_field],
                reference: st::ForeignRef {
                    filename: target_filename.clone(),
                    resource_key: target_resource.clone(),
                    fields: vec!["record_id".into()],
                    scope: "run".into(),
                },
            });
            if let Ok(v) = serde_json::to_value(&schema) {
                c.schema = v;
            }
        }
    }
    // scope="kb" foreign keys: add existing-KB values the server can look up for
    // the target resource's role/canonical field (ontology keys, rule names/keys,
    // imported record_map keys, live entity names).
    let mut kb_lookups: st::ForeignKeyLookups = st::ForeignKeyLookups::new();
    for cfg in resource_cfgs.iter().filter(|c| !c.ignored) {
        let Ok(schema) = cfg.schema() else { continue };
        for fk in &schema.foreign_keys {
            if fk.reference.scope != "kb" || fk.reference.fields.is_empty() {
                continue;
            }
            let Some(target_cfg) = resource_cfgs.iter().find(|c| {
                !c.ignored
                    && c.filename == fk.reference.filename
                    && c.resource_key == fk.reference.resource_key
            }) else {
                continue;
            };
            let Some(role) = target_cfg.role else {
                continue;
            };
            let Ok(target_schema) = target_cfg.schema() else {
                continue;
            };
            let mut canonical_fields: Vec<String> = Vec::new();
            let mut resolved = true;
            for name in &fk.reference.fields {
                match target_schema
                    .fields
                    .iter()
                    .find(|f| f.target == *name || f.source_name == *name)
                {
                    Some(f) => canonical_fields.push(f.target.clone()),
                    None => {
                        resolved = false;
                        break;
                    }
                }
            }
            if !resolved || canonical_fields.len() != 1 {
                continue;
            }
            let values = imports_store::existing_kb_foreign_values(
                &state.pool,
                kb_id,
                role.as_str(),
                &canonical_fields[0],
            )
            .await?;
            if values.is_empty() {
                continue;
            }
            let lookup = kb_lookups
                .entry((
                    fk.reference.filename.clone(),
                    fk.reference.resource_key.clone(),
                    fk.reference.fields.clone(),
                ))
                .or_default();
            for value in values {
                let value = value.trim();
                if !value.is_empty() {
                    lookup.insert(st::canonical_json(&json!([value])));
                }
            }
        }
    }
    let parser =
        st::validate_run_with_foreign_lookups(&uploads, &resource_cfgs, limits, &kb_lookups);
    if parser.limit_exceeded {
        return Err(AppError::invalid_detail(
            "preview_limit_exceeded",
            "Preview exceeds the configured limit",
            parser
                .limit_detail
                .unwrap_or_else(|| "limit exceeded".into()),
        ));
    }
    let mut issues: Vec<st::Issue> = parser.issues.clone();
    // Duplicate file warning + discovery-level file issues for files without resources.
    for f in files {
        if f.status == "duplicate" {
            let mut i = st::Issue::warning(
                "duplicate_file_content",
                "duplicate file content in this import; only the first copy exposes resources",
            );
            i.filename = Some(f.filename.clone());
            i.file_position = Some(f.position);
            issues.push(i);
        } else if !resources.iter().any(|r| r.file_id == f.id) {
            if let Some(bytes) = bytes_by_id.get(&f.id) {
                let upload = st::UploadFile {
                    position: f.position,
                    filename: f.filename.clone(),
                    bytes: bytes.clone(),
                };
                let disc = tokio::task::spawn_blocking(move || st::discover_file(&upload))
                    .await
                    .map_err(|e| AppError::Other(e.into()))?;
                for mut i in disc.issues {
                    if i.filename.is_none() {
                        i.filename = Some(f.filename.clone());
                    }
                    if i.file_position.is_none() {
                        i.file_position = Some(f.position);
                    }
                    issues.push(i);
                }
            }
        }
    }

    let snapshot = load_ontology_snapshot(&state.pool, kb_id).await?;
    let options = normalize_options(&import.options);
    let update_ontology = options_flag(&options, "update_ontology");
    let update_rules = options_flag(&options, "update_rules");

    // Map validated resources to DB resource metadata in plan order.
    let mut meta_by_validated: Vec<Option<ResMeta>> = Vec::with_capacity(parser.resources.len());
    for vr in &parser.resources {
        let file = file_by_pos.get(&vr.file_position).copied();
        let db_res = file.and_then(|f| {
            resource_by_key
                .get(&(f.id, vr.resource_key.clone()))
                .copied()
        });
        meta_by_validated.push(match (file, db_res) {
            (Some(_), Some(r)) => Some(ResMeta {
                resource_id: r.id,
                filename: vr.filename.clone(),
                file_position: vr.file_position,
                resource_key: vr.resource_key.clone(),
                sheet_name: r.sheet_name.clone(),
            }),
            _ => None,
        });
    }

    // Validate each generated file once, before planning individual rows.
    // Mapping evidence still identifies the package if the rule was removed.
    let mut checked_packages = std::collections::HashSet::new();
    for (vr, meta) in parser.resources.iter().zip(&meta_by_validated) {
        let Some(meta) = meta else { continue };
        if vr.ignored || checked_packages.contains(&meta.file_position) {
            continue;
        }
        let marked = vr.records.iter().any(|row| {
            let r = &row.record;
            match vr.role {
                Some(st::Role::BusinessRules) => {
                    ontonexus_store::virtual_profiles::review_marked(&r["conclusion"]["value"])
                        || (r["subject_type"] == "review_sample"
                            && r["conclusion"]["predicate"] == "review_result")
                }
                Some(st::Role::AttributeFacts) => {
                    r["subject"] == "review-mapping" && r["subject_type"] == "review_sample"
                }
                _ => false,
            }
        });
        if marked {
            checked_packages.insert(meta.file_position);
            let bytes = file_by_pos
                .get(&meta.file_position)
                .and_then(|file| bytes_by_id.get(&file.id))
                .ok_or_else(|| AppError::Validation("Missing review package".into()))?;
            if !ontonexus_store::virtual_profiles::prepared_bundle(&state.pool, kb_id, bytes)
                .await?
            {
                issues.push(issue_at_meta(
                    meta,None,None,None,st::Severity::Error,
                    "review_package_mismatch",
                    "Prepare the original review package in this knowledge base and upload the unchanged bundle.",
                ));
            }
        }
    }

    // ---- Template schema drift checks ----
    for r in resources.iter().filter(|r| !r.ignored) {
        let Some(opts) = r.mapping.get("options").and_then(Value::as_object) else {
            continue;
        };
        let Some(drift) = opts.get("schema_drift").and_then(Value::as_object) else {
            continue;
        };
        let headers: Vec<String> = r
            .header_guess
            .get("headers")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|v| v.as_str().unwrap_or_default().trim().to_string())
                    .collect()
            })
            .unwrap_or_default();
        let current_sha = headers_sha256(&headers);
        let missing: Vec<String> = drift
            .get("missing")
            .or_else(|| drift.get("missing_columns"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let added: Vec<String> = drift
            .get("new_columns")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let file = file_by_id.get(&r.file_id);
        let meta = ResMeta {
            resource_id: r.id,
            filename: file.map(|f| f.filename.clone()).unwrap_or_default(),
            file_position: file.map(|f| f.position).unwrap_or(0),
            resource_key: r.resource_key.clone(),
            sheet_name: r.sheet_name.clone(),
        };
        for col in &missing {
            issues.push(issue_at_meta(
                &meta,
                None,
                Some(col),
                Some(json!({"column": col})),
                st::Severity::Warning,
                "schema_drift_missing_column",
                format!("template column {col} is missing from this resource"),
            ));
        }
        for col in &added {
            issues.push(issue_at_meta(
                &meta,
                None,
                Some(col),
                Some(json!({"column": col})),
                st::Severity::Info,
                "schema_drift_new_column",
                format!("resource has a column {col} not present in the template"),
            ));
        }
        if !missing.is_empty() || !added.is_empty() {
            let confirmed = opts
                .get("drift_confirmed_headers_sha256")
                .and_then(Value::as_str);
            if confirmed != Some(current_sha.as_str()) {
                issues.push(issue_at_meta(
                    &meta,
                    None,
                    None,
                    Some(json!({
                        "headers_sha256": current_sha,
                        "confirmed_headers_sha256": confirmed,
                    })),
                    st::Severity::Error,
                    "schema_drift_unconfirmed",
                    "schema drift must be confirmed for the current headers before import",
                ));
            }
        }
    }

    // ---- Attribute_facts cannot carry marks (mapping constants are ignored by the
    // canonical record shape, so validate them explicitly here). ----
    for r in resources
        .iter()
        .filter(|r| !r.ignored && r.role.as_deref() == Some("attribute_facts"))
    {
        if let Ok(m) = serde_json::from_value::<st::Mapping>(r.mapping.clone()) {
            if let Some(v) = m.constants.get("marks") {
                if !v.is_null() && v.as_str().is_some_and(|s| !s.trim().is_empty()) {
                    let file = file_by_id.get(&r.file_id);
                    let meta = ResMeta {
                        resource_id: r.id,
                        filename: file.map(|f| f.filename.clone()).unwrap_or_default(),
                        file_position: file.map(|f| f.position).unwrap_or(0),
                        resource_key: r.resource_key.clone(),
                        sheet_name: r.sheet_name.clone(),
                    };
                    issues.push(issue_at_meta(
                        &meta,
                        None,
                        Some("marks"),
                        Some(v.clone()),
                        st::Severity::Error,
                        "marks_not_applicable",
                        "marks apply only to state relations, not attribute facts",
                    ));
                }
            }
        }
    }

    // ---- Collect ontology raw records ----
    struct RawClass {
        prov: Prov,
        key: String,
        label: String,
        description: String,
        parents: Vec<String>,
    }
    struct RawProp {
        prov: Prov,
        category: &'static str,
        key: String,
        label: String,
        description: String,
        kind: String,
        temporal: String,
        datatype: Option<String>,
        unit: Option<String>,
        domains: Vec<String>,
        ranges: Vec<String>,
        functional: bool,
        inverse_functional: bool,
        is_transitive: bool,
        is_symmetric: bool,
        is_asymmetric: bool,
        is_irreflexive: bool,
        inverse_of: Option<String>,
        sub_property_of: Option<String>,
        qualifiers: Vec<String>,
    }
    let mut raw_classes: Vec<RawClass> = Vec::new();
    let mut raw_props: Vec<RawProp> = Vec::new();
    for (idx, vr) in parser.resources.iter().enumerate() {
        if vr.ignored {
            continue;
        }
        let Some(meta) = meta_by_validated[idx].clone() else {
            continue;
        };
        let Some(role) = vr.role else { continue };
        for rec in &vr.records {
            let prov = Prov {
                meta: meta.clone(),
                row_number: rec.row_number,
                record_key: rec.record_key.clone(),
                content_sha256: rec.content_sha256.clone(),
            };
            match role {
                st::Role::OntologyClasses => {
                    raw_classes.push(RawClass {
                        prov,
                        key: normal_key(&rec.record, "key"),
                        label: rec
                            .record
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .trim()
                            .to_string(),
                        description: rec
                            .record
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        parents: string_array(&rec.record, "parents"),
                    });
                }
                st::Role::OntologyRelations | st::Role::OntologyAttributes => {
                    let category = if role == st::Role::OntologyRelations {
                        "relations"
                    } else {
                        "attributes"
                    };
                    let is_attr_role = role == st::Role::OntologyAttributes;
                    let kind = if is_attr_role {
                        "attribute".to_string()
                    } else {
                        str_field(&rec.record, "kind").unwrap_or_else(|| "relation".into())
                    };
                    let temporal = if is_attr_role {
                        "state".to_string()
                    } else {
                        str_field(&rec.record, "temporal").unwrap_or_else(|| "state".into())
                    };
                    let raw_label = rec
                        .record
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    raw_props.push(RawProp {
                        prov,
                        category,
                        key: normal_key(&rec.record, "key"),
                        label: ontonexus_store::ontology::lower_camel(&raw_label),
                        description: rec
                            .record
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        kind,
                        temporal,
                        datatype: nonempty_opt(str_field(&rec.record, "datatype")),
                        unit: nonempty_opt(str_field(&rec.record, "unit")),
                        domains: string_array(&rec.record, "domains"),
                        ranges: if is_attr_role {
                            Vec::new()
                        } else {
                            string_array(&rec.record, "ranges")
                        },
                        functional: bool_field(&rec.record, "functional"),
                        inverse_functional: bool_field(&rec.record, "inverse_functional"),
                        is_transitive: bool_field(&rec.record, "is_transitive"),
                        is_symmetric: bool_field(&rec.record, "is_symmetric"),
                        is_asymmetric: bool_field(&rec.record, "is_asymmetric"),
                        is_irreflexive: bool_field(&rec.record, "is_irreflexive"),
                        inverse_of: nonempty_opt(str_field(&rec.record, "inverse_of"))
                            .map(|s| s.to_ascii_lowercase()),
                        sub_property_of: nonempty_opt(str_field(&rec.record, "sub_property_of"))
                            .map(|s| s.to_ascii_lowercase()),
                        qualifiers: string_array(&rec.record, "qualifiers"),
                    });
                }
                _ => {}
            }
        }
    }

    // ---- Plan classes ----
    let mut class_map: BTreeMap<String, ClassInfo> = snapshot
        .classes
        .iter()
        .map(|c| (c.key.clone(), c.clone()))
        .collect();
    let existing_classes: HashMap<String, ClassInfo> = snapshot
        .classes
        .iter()
        .map(|c| (c.key.clone(), c.clone()))
        .collect();
    let all_raw_class_keys: HashSet<String> = raw_classes.iter().map(|c| c.key.clone()).collect();
    let mut res_commit: HashMap<Uuid, usize> = HashMap::new();
    let mut res_dup: HashMap<Uuid, usize> = HashMap::new();
    let mut classes_plan: Vec<ClassPlan> = Vec::new();
    let mut seen_class_idx: HashMap<String, usize> = HashMap::new();
    let mut class_counts = json!({"create": 0, "update": 0, "duplicate": 0, "conflict": 0});

    for rc in raw_classes {
        if rc.key.is_empty() {
            continue;
        }
        if let Some(&first_idx) = seen_class_idx.get(&rc.key) {
            let first = &classes_plan[first_idx];
            let same = first.label == rc.label && set_eq(&first.parents, &rc.parents);
            if same {
                class_counts["duplicate"] =
                    json!(class_counts["duplicate"].as_i64().unwrap_or(0) + 1);
                *res_dup.entry(rc.prov.meta.resource_id).or_insert(0) += 1;
                issues.push(issue_at_meta(
                    &rc.prov.meta,
                    Some(rc.prov.row_number),
                    None,
                    Some(json!({"key": rc.key})),
                    st::Severity::Warning,
                    "ontology_duplicate_definition",
                    format!(
                        "ontology class {} is defined more than once in this run",
                        rc.key
                    ),
                ));
            } else {
                class_counts["conflict"] =
                    json!(class_counts["conflict"].as_i64().unwrap_or(0) + 1);
                issues.push(issue_at_meta(
                    &rc.prov.meta,
                    Some(rc.prov.row_number),
                    None,
                    Some(json!({"key": rc.key})),
                    st::Severity::Error,
                    "ontology_conflict_in_run",
                    format!(
                        "ontology class {} is defined differently more than once in this run",
                        rc.key
                    ),
                ));
            }
            continue;
        }
        // parents validation: keys must exist in planned classes or existing KB
        for p in &rc.parents {
            if p == &rc.key {
                issues.push(issue_at_meta(
                    &rc.prov.meta,
                    Some(rc.prov.row_number),
                    Some("parents"),
                    Some(json!({"key": rc.key, "parent": p})),
                    st::Severity::Error,
                    "self_parent",
                    "A class cannot be its own parent",
                ));
            } else if !all_raw_class_keys.contains(p) && !existing_classes.contains_key(p) {
                issues.push(issue_at_meta(
                    &rc.prov.meta,
                    Some(rc.prov.row_number),
                    Some("parents"),
                    Some(json!({"key": rc.key, "parent": p})),
                    st::Severity::Error,
                    "unknown_class_key",
                    format!("unknown parent class key {p}"),
                ));
            }
        }
        let existing = existing_classes.get(&rc.key).cloned();
        let mut action = "create".to_string();
        let mut existing_id = None;
        let mut builtin = false;
        let mut conflict = false;
        if let Some(ex) = &existing {
            existing_id = Some(ex.id);
            builtin = ex.builtin;
            let identical = ex.label == rc.label
                && ex.description == rc.description
                && set_eq(&ex.parents, &rc.parents);
            if identical {
                action = "duplicate".into();
                class_counts["duplicate"] =
                    json!(class_counts["duplicate"].as_i64().unwrap_or(0) + 1);
                *res_dup.entry(rc.prov.meta.resource_id).or_insert(0) += 1;
                issues.push(issue_at_meta(
                    &rc.prov.meta,
                    Some(rc.prov.row_number),
                    None,
                    Some(json!({"key": rc.key})),
                    st::Severity::Warning,
                    "ontology_duplicate_definition",
                    format!(
                        "ontology class {} already exists with the same definition",
                        rc.key
                    ),
                ));
            } else if ex.builtin {
                action = "conflict".into();
                conflict = true;
                class_counts["conflict"] =
                    json!(class_counts["conflict"].as_i64().unwrap_or(0) + 1);
                issues.push(issue_at_meta(
                    &rc.prov.meta,
                    Some(rc.prov.row_number),
                    None,
                    Some(json!({"key": rc.key})),
                    st::Severity::Error,
                    "builtin_immutable",
                    "built-in ontology definitions cannot be changed by import",
                ));
            } else if update_ontology {
                action = "update".into();
                class_counts["update"] = json!(class_counts["update"].as_i64().unwrap_or(0) + 1);
            } else {
                action = "conflict".into();
                conflict = true;
                class_counts["conflict"] =
                    json!(class_counts["conflict"].as_i64().unwrap_or(0) + 1);
                issues.push(issue_at_meta(
                    &rc.prov.meta,
                    Some(rc.prov.row_number),
                    None,
                    Some(json!({"key": rc.key})),
                    st::Severity::Error,
                    "ontology_conflict",
                    format!(
                        "ontology class {} already exists with a different definition",
                        rc.key
                    ),
                ));
            }
        } else {
            class_counts["create"] = json!(class_counts["create"].as_i64().unwrap_or(0) + 1);
        }
        let preview_id = existing_id.unwrap_or_else(|| placeholder_ontology_uuid("class", &rc.key));
        let prov = if matches!(action.as_str(), "create" | "update") {
            Some(rc.prov.clone())
        } else {
            None
        };
        if matches!(action.as_str(), "create" | "update") {
            *res_commit.entry(rc.prov.meta.resource_id).or_insert(0) += 1;
        }
        let plan = ClassPlan {
            key: rc.key.clone(),
            label: rc.label.clone(),
            description: rc.description.clone(),
            parents: rc.parents.clone(),
            action: action.clone(),
            existing_id,
            preview_id,
            builtin,
            prov,
            conflict,
        };
        let info = ClassInfo {
            key: rc.key.clone(),
            id: preview_id,
            label: rc.label.clone(),
            description: rc.description.clone(),
            parents: rc.parents.clone(),
            existing_id,
            builtin,
            action: action.clone(),
        };
        // First definition wins even if existing duplicate/conflict; map points to plan id.
        if !seen_class_idx.contains_key(&rc.key) {
            seen_class_idx.insert(rc.key.clone(), classes_plan.len());
            classes_plan.push(plan);
            class_map.insert(rc.key.clone(), info);
        }
    }
    // cycle detection over planned class definitions
    {
        let parent_of: HashMap<String, Vec<String>> = classes_plan
            .iter()
            .map(|c| (c.key.clone(), c.parents.clone()))
            .collect();
        let mut reported: HashSet<String> = HashSet::new();
        for c in &classes_plan {
            if c.parents.is_empty() || !matches!(c.action.as_str(), "create" | "update") {
                continue;
            }
            let mut stack: Vec<String> = c.parents.clone();
            let mut seen: HashSet<String> = HashSet::new();
            let mut cyclic = false;
            while let Some(p) = stack.pop() {
                if p == c.key {
                    cyclic = true;
                    break;
                }
                if !seen.insert(p.clone()) {
                    continue;
                }
                if let Some(ps) = parent_of.get(&p) {
                    stack.extend(ps.iter().cloned());
                } else if let Some(ex) = existing_classes.get(&p) {
                    stack.extend(ex.parents.iter().cloned());
                }
            }
            if cyclic && reported.insert(c.key.clone()) {
                if let Some(prov) = &c.prov {
                    issues.push(issue_at_meta(
                        &prov.meta,
                        Some(prov.row_number),
                        Some("parents"),
                        Some(json!({"key": c.key})),
                        st::Severity::Error,
                        "parent_cycle",
                        "class parent chain contains a cycle",
                    ));
                }
            }
        }
    }

    // ---- Plan properties ----
    let mut property_map: BTreeMap<String, PropertyInfo> = snapshot
        .properties
        .iter()
        .map(|p| (p.key.clone(), p.clone()))
        .collect();
    let existing_props: HashMap<String, PropertyInfo> = snapshot
        .properties
        .iter()
        .map(|p| (p.key.clone(), p.clone()))
        .collect();
    let all_raw_prop_keys: HashSet<String> = raw_props.iter().map(|p| p.key.clone()).collect();
    let mut props_plan: Vec<PropertyPlan> = Vec::new();
    let mut seen_prop_idx: HashMap<String, usize> = HashMap::new();
    let mut rel_counts = json!({"create": 0, "update": 0, "duplicate": 0, "conflict": 0});
    let mut attr_counts = json!({"create": 0, "update": 0, "duplicate": 0, "conflict": 0});

    for rp in raw_props {
        if rp.key.is_empty() {
            continue;
        }
        if let Some(&first_idx) = seen_prop_idx.get(&rp.key) {
            let first = &props_plan[first_idx];
            let same = first.kind == rp.kind
                && first.label == rp.label
                && first.temporal == rp.temporal
                && first.datatype == rp.datatype
                && first.unit == rp.unit
                && set_eq(&first.domains, &rp.domains)
                && set_eq(&first.ranges, &rp.ranges)
                && first.functional == rp.functional
                && first.inverse_functional == rp.inverse_functional
                && first.is_transitive == rp.is_transitive
                && first.is_symmetric == rp.is_symmetric
                && first.is_asymmetric == rp.is_asymmetric
                && first.is_irreflexive == rp.is_irreflexive
                && first.inverse_of == rp.inverse_of
                && first.sub_property_of == rp.sub_property_of
                && set_eq(&first.qualifiers, &rp.qualifiers);
            if same {
                let bucket = if rp.category == "relations" {
                    &mut rel_counts
                } else {
                    &mut attr_counts
                };
                bucket["duplicate"] = json!(bucket["duplicate"].as_i64().unwrap_or(0) + 1);
                *res_dup.entry(rp.prov.meta.resource_id).or_insert(0) += 1;
                issues.push(issue_at_meta(
                    &rp.prov.meta,
                    Some(rp.prov.row_number),
                    None,
                    Some(json!({"key": rp.key})),
                    st::Severity::Warning,
                    "ontology_duplicate_definition",
                    format!(
                        "ontology property {} is defined more than once in this run",
                        rp.key
                    ),
                ));
            } else {
                let bucket = if rp.category == "relations" {
                    &mut rel_counts
                } else {
                    &mut attr_counts
                };
                bucket["conflict"] = json!(bucket["conflict"].as_i64().unwrap_or(0) + 1);
                issues.push(issue_at_meta(
                    &rp.prov.meta,
                    Some(rp.prov.row_number),
                    None,
                    Some(json!({"key": rp.key})),
                    st::Severity::Error,
                    "ontology_conflict_in_run",
                    format!(
                        "ontology property {} is defined differently more than once in this run",
                        rp.key
                    ),
                ));
            }
            continue;
        }
        // Validate references against planned+existing classes/properties.
        let check_domain = |domains: &[String],
                            col: &str,
                            meta: &ResMeta,
                            row: i64,
                            key: &str,
                            issues: &mut Vec<st::Issue>| {
            for d in domains {
                let ok = all_raw_class_keys.contains(d) || existing_classes.contains_key(d);
                if !ok {
                    issues.push(issue_at_meta(
                        meta,
                        Some(row),
                        Some(col),
                        Some(json!({"key": key, "class": d})),
                        st::Severity::Error,
                        "unknown_class_key",
                        format!("unknown class key {d}"),
                    ));
                }
            }
        };
        let is_attr = rp.kind == "attribute";
        check_domain(
            &rp.domains,
            "domains",
            &rp.prov.meta,
            rp.prov.row_number,
            &rp.key,
            &mut issues,
        );
        if !rp.ranges.is_empty() {
            check_domain(
                &rp.ranges,
                "ranges",
                &rp.prov.meta,
                rp.prov.row_number,
                &rp.key,
                &mut issues,
            );
        }
        if is_attr && rp.domains.is_empty() {
            issues.push(issue_at_meta(
                &rp.prov.meta,
                Some(rp.prov.row_number),
                Some("domains"),
                Some(json!({"key": rp.key})),
                st::Severity::Error,
                "attr_needs_class",
                "An attribute needs a class (domain)",
            ));
        }
        if !matches!(rp.temporal.as_str(), "state" | "event" | "eternal") {
            issues.push(issue_at_meta(
                &rp.prov.meta,
                Some(rp.prov.row_number),
                Some("temporal"),
                Some(json!({"key": rp.key, "temporal": rp.temporal})),
                st::Severity::Error,
                "ontology_temporal_invalid",
                "temporal must be state / event / eternal",
            ));
        }
        if is_attr
            && !matches!(
                rp.datatype.as_deref(),
                Some("text" | "number" | "date" | "bool")
            )
        {
            issues.push(issue_at_meta(
                &rp.prov.meta,
                Some(rp.prov.row_number),
                Some("datatype"),
                Some(json!({"key": rp.key, "datatype": rp.datatype})),
                st::Severity::Error,
                "ontology_datatype_invalid",
                "datatype must be text / number / date / bool",
            ));
        }
        if is_attr && (rp.inverse_of.is_some() || rp.sub_property_of.is_some()) {
            issues.push(issue_at_meta(
                &rp.prov.meta,
                Some(rp.prov.row_number),
                Some("inverse_of"),
                Some(json!({"key": rp.key})),
                st::Severity::Error,
                "attr_has_no_link",
                "An attribute cannot have an inverse or a super-property",
            ));
        }
        for (field, target) in [
            ("inverse_of", rp.inverse_of.as_deref()),
            ("sub_property_of", rp.sub_property_of.as_deref()),
        ] {
            let Some(target) = target else { continue };
            if field == "sub_property_of" && target == rp.key {
                issues.push(issue_at_meta(
                    &rp.prov.meta,
                    Some(rp.prov.row_number),
                    Some(field),
                    Some(json!({"key": rp.key, "target": target})),
                    st::Severity::Error,
                    "sub_property_self",
                    "A relation cannot be its own super-property",
                ));
                continue;
            }
            let target_info = property_map.get(target);
            let planned_target = props_plan.iter().find(|p| p.key == target);
            let target_kind = planned_target
                .map(|p| p.kind.as_str())
                .or_else(|| target_info.map(|p| p.kind.as_str()));
            if !all_raw_prop_keys.contains(target) && !existing_props.contains_key(target) {
                issues.push(issue_at_meta(
                    &rp.prov.meta,
                    Some(rp.prov.row_number),
                    Some(field),
                    Some(json!({"key": rp.key, "target": target})),
                    st::Severity::Error,
                    "unknown_relation",
                    format!("unknown relation key {target}"),
                ));
            } else if target_kind == Some("attribute") {
                issues.push(issue_at_meta(
                    &rp.prov.meta,
                    Some(rp.prov.row_number),
                    Some(field),
                    Some(json!({"key": rp.key, "target": target})),
                    st::Severity::Error,
                    "link_target_is_attr",
                    "An attribute cannot be an inverse or a super-property",
                ));
            }
        }
        for q in &rp.qualifiers {
            if q == &rp.key {
                issues.push(issue_at_meta(
                    &rp.prov.meta,
                    Some(rp.prov.row_number),
                    Some("qualifiers"),
                    Some(json!({"key": rp.key, "qualifier": q})),
                    st::Severity::Error,
                    "qualifier_is_self",
                    "A relation cannot be its own qualifier",
                ));
                continue;
            }
            let target_kind = props_plan
                .iter()
                .find(|p| &p.key == q)
                .map(|p| p.kind.as_str())
                .or_else(|| property_map.get(q).map(|p| p.kind.as_str()));
            if target_kind != Some("attribute") {
                issues.push(issue_at_meta(
                    &rp.prov.meta,
                    Some(rp.prov.row_number),
                    Some("qualifiers"),
                    Some(json!({"key": rp.key, "qualifier": q})),
                    st::Severity::Error,
                    "qualifier_not_attribute",
                    "Every qualifier must be an attribute of this base",
                ));
            }
        }
        let existing = existing_props.get(&rp.key).cloned();
        let bucket = if rp.category == "relations" {
            &mut rel_counts
        } else {
            &mut attr_counts
        };
        let mut action = "create".to_string();
        let mut existing_id = None;
        let mut builtin = false;
        let mut conflict = false;
        if let Some(ex) = &existing {
            existing_id = Some(ex.id);
            builtin = ex.builtin;
            if ex.kind != rp.kind {
                action = "conflict".into();
                conflict = true;
                bucket["conflict"] = json!(bucket["conflict"].as_i64().unwrap_or(0) + 1);
                issues.push(issue_at_meta(
                    &rp.prov.meta,
                    Some(rp.prov.row_number),
                    None,
                    Some(json!({"key": rp.key})),
                    st::Severity::Error,
                    "ontology_kind_conflict",
                    format!(
                        "ontology property {} conflicts with the existing kind",
                        rp.key
                    ),
                ));
            } else {
                let identical = ex.label == rp.label
                    && ex.description == rp.description
                    && ex.temporal == rp.temporal
                    && ex.datatype == rp.datatype
                    && ex.unit == rp.unit
                    && set_eq(&ex.domains, &rp.domains)
                    && set_eq(&ex.ranges, &rp.ranges)
                    && ex.functional == rp.functional
                    && ex.inverse_functional == rp.inverse_functional
                    && ex.is_transitive == rp.is_transitive
                    && ex.is_symmetric == rp.is_symmetric
                    && ex.is_asymmetric == rp.is_asymmetric
                    && ex.is_irreflexive == rp.is_irreflexive
                    && ex.inverse_of == rp.inverse_of
                    && ex.sub_property_of == rp.sub_property_of
                    && set_eq(&ex.qualifiers, &rp.qualifiers);
                if identical {
                    action = "duplicate".into();
                    bucket["duplicate"] = json!(bucket["duplicate"].as_i64().unwrap_or(0) + 1);
                    *res_dup.entry(rp.prov.meta.resource_id).or_insert(0) += 1;
                    issues.push(issue_at_meta(
                        &rp.prov.meta,
                        Some(rp.prov.row_number),
                        None,
                        Some(json!({"key": rp.key})),
                        st::Severity::Warning,
                        "ontology_duplicate_definition",
                        format!(
                            "ontology property {} already exists with the same definition",
                            rp.key
                        ),
                    ));
                } else if ex.builtin {
                    action = "conflict".into();
                    conflict = true;
                    bucket["conflict"] = json!(bucket["conflict"].as_i64().unwrap_or(0) + 1);
                    issues.push(issue_at_meta(
                        &rp.prov.meta,
                        Some(rp.prov.row_number),
                        None,
                        Some(json!({"key": rp.key})),
                        st::Severity::Error,
                        "builtin_immutable",
                        "built-in ontology definitions cannot be changed by import",
                    ));
                } else if update_ontology {
                    action = "update".into();
                    bucket["update"] = json!(bucket["update"].as_i64().unwrap_or(0) + 1);
                } else {
                    action = "conflict".into();
                    conflict = true;
                    bucket["conflict"] = json!(bucket["conflict"].as_i64().unwrap_or(0) + 1);
                    issues.push(issue_at_meta(
                        &rp.prov.meta,
                        Some(rp.prov.row_number),
                        None,
                        Some(json!({"key": rp.key})),
                        st::Severity::Error,
                        "ontology_conflict",
                        format!(
                            "ontology property {} already exists with a different definition",
                            rp.key
                        ),
                    ));
                }
            }
        } else {
            bucket["create"] = json!(bucket["create"].as_i64().unwrap_or(0) + 1);
        }
        let preview_id = existing_id.unwrap_or_else(|| {
            placeholder_ontology_uuid(if is_attr { "attribute" } else { "relation" }, &rp.key)
        });
        let prov = if matches!(action.as_str(), "create" | "update") {
            Some(rp.prov.clone())
        } else {
            None
        };
        if matches!(action.as_str(), "create" | "update") {
            *res_commit.entry(rp.prov.meta.resource_id).or_insert(0) += 1;
        }
        let plan = PropertyPlan {
            category: rp.category,
            key: rp.key.clone(),
            label: rp.label.clone(),
            description: rp.description.clone(),
            kind: rp.kind.clone(),
            temporal: rp.temporal.clone(),
            datatype: rp.datatype.clone(),
            unit: rp.unit.clone(),
            domains: rp.domains.clone(),
            ranges: rp.ranges.clone(),
            functional: rp.functional,
            inverse_functional: rp.inverse_functional,
            is_transitive: rp.is_transitive,
            is_symmetric: rp.is_symmetric,
            is_asymmetric: rp.is_asymmetric,
            is_irreflexive: rp.is_irreflexive,
            inverse_of: rp.inverse_of.clone(),
            sub_property_of: rp.sub_property_of.clone(),
            qualifiers: rp.qualifiers.clone(),
            action: action.clone(),
            existing_id,
            preview_id,
            builtin,
            prov,
            conflict,
        };
        if !seen_prop_idx.contains_key(&rp.key) {
            seen_prop_idx.insert(rp.key.clone(), props_plan.len());
            props_plan.push(plan);
            property_map.insert(
                rp.key.clone(),
                PropertyInfo {
                    key: rp.key.clone(),
                    id: preview_id,
                    label: rp.label.clone(),
                    description: rp.description.clone(),
                    kind: rp.kind.clone(),
                    temporal: rp.temporal.clone(),
                    datatype: rp.datatype.clone(),
                    unit: rp.unit.clone(),
                    domains: rp.domains.clone(),
                    ranges: rp.ranges.clone(),
                    functional: rp.functional,
                    inverse_functional: rp.inverse_functional,
                    is_transitive: rp.is_transitive,
                    is_symmetric: rp.is_symmetric,
                    is_asymmetric: rp.is_asymmetric,
                    is_irreflexive: rp.is_irreflexive,
                    inverse_of: rp.inverse_of.clone(),
                    sub_property_of: rp.sub_property_of.clone(),
                    qualifiers: rp.qualifiers.clone(),
                    existing_id,
                    builtin,
                    action: action.clone(),
                },
            );
        }
    }
    // ---- Existing data records / live open identities ----
    let existing_data_rows = imports_store::find_record_map_rows(
        &state.pool,
        kb_id,
        &["entity", "relation_fact", "attribute_fact"],
    )
    .await?;
    let existing_data_map: HashMap<(String, String), imports_store::RecordMapRow> =
        existing_data_rows
            .into_iter()
            .filter(|r| r.import_id != import.id)
            .map(|r| ((r.record_type.clone(), r.record_key.clone()), r))
            .collect();
    let correction = imports_store::correction(&options)?;
    let previous_statement = match &correction {
        Some(c) => Some(imports_store::correction_statement(&state.pool, kb_id, c).await?),
        None => None,
    };
    let live_open_rows =
        imports_store::live_open_identities_for(&state.pool, kb_id, import.source_id).await?;
    let mut existing_open_keys = HashMap::new();
    for o in live_open_rows {
        if o.own {
            continue;
        }
        let object_part = if let Some(oid) = o.object_id {
            format!("e:{oid}")
        } else if let Some(v) = o.object_value {
            format!("v:{}", st::canonical_json(&v))
        } else {
            continue;
        };
        existing_open_keys.insert(
            format!(
                "{}\u{0}{}\u{0}{}",
                o.subject_id,
                o.phrase.trim(),
                object_part
            ),
            o.id,
        );
    }
    let mut seen_data: HashMap<(String, String), String> = HashMap::new();
    let mut seen_open: HashMap<String, Prov> = HashMap::new();
    let mut duplicate_within = 0usize;
    let mut duplicate_already = 0usize;
    let mut dup_by_type: BTreeMap<String, usize> = BTreeMap::new();
    let mut skipped_duplicates_total = 0usize;
    let bump_commit = |res: &ResMeta, map: &mut HashMap<Uuid, usize>| {
        *map.entry(res.resource_id).or_insert(0) += 1;
    };

    // ---- Entities ----
    let mut entity_plans: Vec<EntityPlan> = Vec::new();
    let mut entity_idx: HashMap<(String, String), usize> = HashMap::new();
    for (idx, vr) in parser.resources.iter().enumerate() {
        if vr.ignored || vr.role != Some(st::Role::Entities) {
            continue;
        }
        let Some(meta) = meta_by_validated[idx].clone() else {
            continue;
        };
        for rec in &vr.records {
            let prov = Prov {
                meta: meta.clone(),
                row_number: rec.row_number,
                record_key: rec.record_key.clone(),
                content_sha256: rec.content_sha256.clone(),
            };
            let name = rec
                .record
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            let type_key = normal_key(&rec.record, "type_key");
            if name.is_empty() {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("name"),
                    rec.record.get("name").cloned(),
                    st::Severity::Error,
                    "entity_name_required",
                    "Name cannot be empty",
                ));
                continue;
            }
            if name.chars().count() > 100 {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("name"),
                    Some(json!(name)),
                    st::Severity::Error,
                    "entity_name_too_long",
                    "Name is too long (max 100)",
                ));
                continue;
            }
            if !class_map.contains_key(&type_key) {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("type_key"),
                    Some(json!(type_key)),
                    st::Severity::Error,
                    "unknown_class_key",
                    format!("unknown class key {type_key}"),
                ));
                continue;
            }
            let data_key = ("entity".to_string(), rec.record_key.clone());
            if let Some(prev) = seen_data.get(&data_key) {
                if prev == &rec.content_sha256 {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        None,
                        Some(json!({"record_key": rec.record_key})),
                        st::Severity::Warning,
                        "record_duplicate_in_run",
                        "duplicate record key within this run; keeping the first",
                    ));
                    duplicate_within += 1;
                    skipped_duplicates_total += 1;
                    *dup_by_type.entry("entity".into()).or_insert(0) += 1;
                    *res_dup.entry(meta.resource_id).or_insert(0) += 1;
                } else {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        None,
                        Some(json!({"record_key": rec.record_key})),
                        st::Severity::Error,
                        "record_key_conflict",
                        "record key already used in this run with different content",
                    ));
                }
                continue;
            }
            let mut record_already_imported = false;
            if let Some(existing) = existing_data_map.get(&data_key) {
                if existing.content_sha256 == rec.content_sha256 {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        None,
                        Some(json!({"record_key": rec.record_key})),
                        st::Severity::Info,
                        "record_already_imported",
                        "record already imported with the same content",
                    ));
                    duplicate_already += 1;
                    skipped_duplicates_total += 1;
                    *dup_by_type.entry("entity".into()).or_insert(0) += 1;
                    *res_dup.entry(meta.resource_id).or_insert(0) += 1;
                    record_already_imported = true;
                } else {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        None,
                        Some(json!({"record_key": rec.record_key})),
                        st::Severity::Error,
                        "record_key_conflict",
                        "record key already exists in this KB with different content",
                    ));
                    continue;
                }
            }
            if !record_already_imported {
                seen_data.insert(data_key.clone(), rec.content_sha256.clone());
            } else {
                // Still record the hash for within-run duplicate detection.
                seen_data.insert(data_key.clone(), rec.content_sha256.clone());
            }
            let ekey = (name.clone(), type_key.clone());
            let aliases: Vec<String> = rec
                .record
                .get("aliases")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let slot = if let Some(&ei) = entity_idx.get(&ekey) {
                if !record_already_imported {
                    entity_plans[ei].explicit_provs.push(prov.clone());
                    for a in aliases {
                        if !entity_plans[ei].aliases.contains(&a) {
                            entity_plans[ei].aliases.push(a);
                        }
                    }
                }
                ei
            } else {
                let idx_new = entity_plans.len();
                let type_id = class_map
                    .get(&type_key)
                    .map(|c| c.id)
                    .unwrap_or_else(|| placeholder_ontology_uuid("class", &type_key));
                entity_plans.push(EntityPlan {
                    name: name.clone(),
                    type_key: type_key.clone(),
                    type_id,
                    preview_id: placeholder_entity_uuid(&name, &type_key),
                    existing_id: None,
                    action: "create".into(),
                    aliases,
                    explicit_provs: if record_already_imported {
                        Vec::new()
                    } else {
                        vec![prov.clone()]
                    },
                    first_fact_prov: None,
                    conflict: false,
                });
                entity_idx.insert(ekey, idx_new);
                idx_new
            };
            let _ = slot;
            if !record_already_imported {
                bump_commit(&meta, &mut res_commit);
            }
        }
    }
    // Implicit entities referenced by facts.
    for (idx, vr) in parser.resources.iter().enumerate() {
        if vr.ignored
            || !matches!(
                vr.role,
                Some(st::Role::RelationFacts | st::Role::AttributeFacts)
            )
        {
            continue;
        }
        let Some(meta) = meta_by_validated[idx].clone() else {
            continue;
        };
        let role = vr.role.unwrap();
        for rec in &vr.records {
            let prov = Prov {
                meta: meta.clone(),
                row_number: rec.row_number,
                record_key: rec.record_key.clone(),
                content_sha256: rec.content_sha256.clone(),
            };
            let ensure_ref =
                |name: &str,
                 type_key: &str,
                 entity_plans: &mut Vec<EntityPlan>,
                 entity_idx: &mut HashMap<(String, String), usize>,
                 class_map: &BTreeMap<String, ClassInfo>| {
                    if name.trim().is_empty() || type_key.trim().is_empty() {
                        return;
                    }
                    let key = (name.to_string(), type_key.to_string());
                    if let Some(&ei) = entity_idx.get(&key) {
                        if entity_plans[ei].first_fact_prov.is_none() {
                            entity_plans[ei].first_fact_prov = Some(prov.clone());
                        }
                        return;
                    }
                    let type_id = class_map
                        .get(type_key)
                        .map(|c| c.id)
                        .unwrap_or_else(|| placeholder_ontology_uuid("class", type_key));
                    let ei = entity_plans.len();
                    entity_plans.push(EntityPlan {
                        name: name.to_string(),
                        type_key: type_key.to_string(),
                        type_id,
                        preview_id: placeholder_entity_uuid(name, type_key),
                        existing_id: None,
                        action: "create".into(),
                        aliases: Vec::new(),
                        explicit_provs: Vec::new(),
                        first_fact_prov: Some(prov.clone()),
                        conflict: false,
                    });
                    entity_idx.insert(key, ei);
                };
            if let Some(subject) = rec.record.get("subject").and_then(Value::as_str) {
                if let Some(st_key) = rec.record.get("subject_type").and_then(Value::as_str) {
                    ensure_ref(
                        subject.trim(),
                        st_key.trim(),
                        &mut entity_plans,
                        &mut entity_idx,
                        &class_map,
                    );
                }
            }
            if role == st::Role::RelationFacts {
                if let Some(obj) = rec
                    .record
                    .get("object")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Some(ot) = rec
                        .record
                        .get("object_type")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        ensure_ref(obj, ot, &mut entity_plans, &mut entity_idx, &class_map);
                    }
                }
            }
        }
    }
    // Match/assure entity actions.
    let mut entity_new = 0usize;
    let mut entity_existing = 0usize;
    let mut entity_retyped = 0usize;
    for ep in entity_plans.iter_mut() {
        if !class_map.contains_key(&ep.type_key) {
            ep.action = "conflict".into();
            ep.conflict = true;
            continue;
        }
        let m = ontonexus_store::resolution::match_import_entity(
            &state.pool,
            kb_id,
            ep.type_id,
            &ep.name,
        )
        .await?;
        use ontonexus_store::resolution::ImportEntityAction;
        match m.action {
            ImportEntityAction::Create => {
                ep.action = "create".into();
                ep.preview_id = placeholder_entity_uuid(&ep.name, &ep.type_key);
                ep.existing_id = None;
                ep.conflict = false;
                entity_new += 1;
            }
            ImportEntityAction::Reuse => {
                ep.action = "reuse".into();
                ep.existing_id = m.entity_id;
                ep.preview_id = m
                    .entity_id
                    .unwrap_or_else(|| placeholder_entity_uuid(&ep.name, &ep.type_key));
                ep.conflict = false;
                entity_existing += 1;
            }
            ImportEntityAction::Retype => {
                ep.action = "retype".into();
                ep.existing_id = m.entity_id;
                ep.preview_id = m
                    .entity_id
                    .unwrap_or_else(|| placeholder_entity_uuid(&ep.name, &ep.type_key));
                ep.conflict = false;
                entity_retyped += 1;
            }
            ImportEntityAction::Ambiguous => {
                ep.action = "conflict".into();
                ep.conflict = true;
                if let Some(prov) = ep.explicit_provs.first().or(ep.first_fact_prov.as_ref()) {
                    issues.push(issue_at_meta(
                        &prov.meta,
                        Some(prov.row_number),
                        None,
                        Some(json!({"name": ep.name, "type_key": ep.type_key})),
                        st::Severity::Error,
                        "ambiguous_entity_match",
                        "multiple live entities match this name/type",
                    ));
                }
            }
        }
    }

    // ---- Facts ----
    let mut fact_inputs = Vec::new();
    let mut facts_plan: Vec<FactPlan> = Vec::new();
    let mut relation_fact_create = 0usize;
    let mut relation_fact_dup = 0usize;
    let mut attribute_fact_create = 0usize;
    let mut attribute_fact_dup = 0usize;
    let class_accepts =
        |child: &str, allowed: &[String], class_map: &BTreeMap<String, ClassInfo>| -> bool {
            if allowed.is_empty() {
                return true;
            }
            let mut stack = vec![child.to_string()];
            let mut seen = HashSet::new();
            while let Some(k) = stack.pop() {
                if !seen.insert(k.clone()) {
                    continue;
                }
                if allowed.iter().any(|a| a == &k) {
                    return true;
                }
                if let Some(ci) = class_map.get(&k) {
                    stack.extend(ci.parents.iter().cloned());
                }
            }
            false
        };
    let mut resource_fact_counts: HashMap<Uuid, (usize, usize)> = HashMap::new();
    for (idx, vr) in parser.resources.iter().enumerate() {
        if vr.ignored
            || !matches!(
                vr.role,
                Some(st::Role::RelationFacts | st::Role::AttributeFacts)
            )
        {
            continue;
        }
        let Some(meta) = meta_by_validated[idx].clone() else {
            continue;
        };
        let role = vr.role.unwrap();
        for rec in &vr.records {
            let prov = Prov {
                meta: meta.clone(),
                row_number: rec.row_number,
                record_key: rec.record_key.clone(),
                content_sha256: rec.content_sha256.clone(),
            };
            // Capture before either duplicate shortcut. A retry may reuse its own earlier writes.
            fact_inputs.push(imports_store::FactInput {
                resource_id: meta.resource_id,
                row_number: rec.row_number,
                record_type: role.record_type().to_owned(),
                record_key: rec.record_key.clone(),
                content_sha256: rec.content_sha256.clone(),
            });
            let is_attr = role == st::Role::AttributeFacts;
            let key_field = if is_attr { "attribute" } else { "predicate" };
            let prop_key = normal_key(&rec.record, key_field);
            let Some(prop) = property_map.get(&prop_key).cloned() else {
                let code = if is_attr {
                    "unknown_attribute_key"
                } else {
                    "unknown_relation_key"
                };
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some(key_field),
                    Some(json!(prop_key)),
                    st::Severity::Error,
                    code,
                    format!("unknown property key {prop_key}"),
                ));
                continue;
            };
            if is_attr && prop.kind != "attribute" {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("attribute"),
                    Some(json!(prop_key)),
                    st::Severity::Error,
                    "not_an_attribute",
                    "attribute_facts requires an attribute predicate",
                ));
                continue;
            }
            if !is_attr && prop.kind != "relation" {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("predicate"),
                    Some(json!(prop_key)),
                    st::Severity::Error,
                    "not_a_relation",
                    "relation_facts requires a relation predicate",
                ));
                continue;
            }
            let subject_name = rec
                .record
                .get("subject")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            let subject_type_key = normal_key(&rec.record, "subject_type");
            if !class_map.contains_key(&subject_type_key) {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("subject_type"),
                    Some(json!(subject_type_key)),
                    st::Severity::Error,
                    "unknown_class_key",
                    format!("unknown class key {subject_type_key}"),
                ));
                continue;
            }
            let object_name = if is_attr {
                None
            } else {
                rec.record
                    .get("object")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            };
            let object_type_key = if is_attr {
                None
            } else {
                rec.record
                    .get("object_type")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
            };
            if !is_attr {
                if object_name.is_none() {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("object"),
                        rec.record.get("object").cloned(),
                        st::Severity::Error,
                        "missing_required_field",
                        "relation fact needs object",
                    ));
                    continue;
                }
                let Some(ot) = object_type_key.as_ref() else {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("object_type"),
                        None,
                        st::Severity::Error,
                        "missing_required_field",
                        "relation fact needs object_type",
                    ));
                    continue;
                };
                if !class_map.contains_key(ot) {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("object_type"),
                        Some(json!(ot)),
                        st::Severity::Error,
                        "unknown_class_key",
                        format!("unknown class key {ot}"),
                    ));
                    continue;
                }
            }
            if !is_attr {
                if let (Some(obj), Some(ot)) = (&object_name, &object_type_key) {
                    if obj == &subject_name {
                        issues.push(issue_at_meta(
                            &meta,
                            Some(rec.row_number),
                            Some("object"),
                            Some(json!(obj)),
                            st::Severity::Error,
                            "self_loop_statement",
                            "self-referential statements are not allowed",
                        ));
                        continue;
                    }
                    let _ = ot;
                }
            }
            let direction = if is_attr {
                "forward".to_string()
            } else {
                let d = rec
                    .record
                    .get("direction")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("forward")
                    .to_string();
                if !matches!(d.as_str(), "forward" | "reverse") {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("direction"),
                        Some(json!(d)),
                        st::Severity::Error,
                        "resource_schema_invalid",
                        "direction must be forward or reverse",
                    ));
                    continue;
                }
                d
            };
            let marks: Option<String> = if is_attr {
                None
            } else {
                rec.record
                    .get("marks")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            };
            if !is_attr {
                if prop.temporal == "state" {
                    if marks.is_none() {
                        issues.push(issue_at_meta(
                            &meta,
                            Some(rec.row_number),
                            Some("marks"),
                            None,
                            st::Severity::Error,
                            "state_relation_marks_required",
                            "state relations require marks start|end|none",
                        ));
                        continue;
                    }
                } else if marks.is_some() {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("marks"),
                        Some(json!(marks)),
                        st::Severity::Error,
                        "marks_not_applicable",
                        "marks apply only to state relations",
                    ));
                    continue;
                }
            }
            // Domain/range check.
            if is_attr {
                if !class_accepts(&subject_type_key, &prop.domains, &class_map) {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("subject_type"),
                        Some(json!({"subject_type": subject_type_key, "domains": prop.domains})),
                        st::Severity::Error,
                        "domain_range_mismatch",
                        "subject type is outside this attribute's domain",
                    ));
                    continue;
                }
            } else {
                let ot = object_type_key.as_deref().unwrap_or_default();
                let (subj_allowed, obj_allowed) = if direction == "reverse" {
                    (&prop.ranges, &prop.domains)
                } else {
                    (&prop.domains, &prop.ranges)
                };
                if !class_accepts(&subject_type_key, subj_allowed, &class_map)
                    || !class_accepts(ot, obj_allowed, &class_map)
                {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        None,
                        Some(json!({
                            "subject_type": subject_type_key,
                            "object_type": ot,
                            "direction": direction,
                            "domains": prop.domains,
                            "ranges": prop.ranges,
                        })),
                        st::Severity::Error,
                        "domain_range_mismatch",
                        "fact types do not satisfy the relation's domain/range",
                    ));
                    continue;
                }
            }
            // Attribute value / unit checks.
            let raw_value_text = rec
                .record
                .get("value")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let row_unit = rec
                .record
                .get("unit")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let mut typed_value: Option<Value> = None;
            if is_attr {
                let Some(value_text) = raw_value_text.clone() else {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("value"),
                        None,
                        st::Severity::Error,
                        "missing_required_field",
                        "attribute fact needs value",
                    ));
                    continue;
                };
                let datatype = prop.datatype.as_deref().unwrap_or("text");
                if datatype == "number" {
                    match (&prop.unit, &row_unit) {
                        (Some(d), Some(u)) if d.trim() != u.trim() => {
                            issues.push(issue_at_meta(
                                &meta,
                                Some(rec.row_number),
                                Some("unit"),
                                Some(json!({"unit": u, "declared": d})),
                                st::Severity::Error,
                                "attribute_unit_mismatch",
                                "unit does not match the attribute's declared unit",
                            ));
                            continue;
                        }
                        (None, Some(u)) => {
                            issues.push(issue_at_meta(
                                &meta,
                                Some(rec.row_number),
                                Some("unit"),
                                Some(json!(u)),
                                st::Severity::Error,
                                "attribute_unit_not_declared",
                                "the attribute declares no unit",
                            ));
                            continue;
                        }
                        _ => {}
                    }
                } else if let Some(u) = &row_unit {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("unit"),
                        Some(json!(u)),
                        st::Severity::Warning,
                        "unit_not_applicable",
                        "unit is not applicable to a non-number attribute",
                    ));
                }
                let Some(read) = ontonexus_extract::attribute_value(
                    datatype,
                    prop.unit.as_deref(),
                    &Value::String(value_text.clone()),
                ) else {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("value"),
                        Some(json!(value_text)),
                        st::Severity::Error,
                        "attribute_value_unreadable",
                        "value cannot be read as this attribute's datatype",
                    ));
                    continue;
                };
                typed_value = Some(read);
            }
            let phrase = rec
                .record
                .get("phrase")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| prop_key.clone());
            let when_text = rec
                .record
                .get("when")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let ended_text = rec
                .record
                .get("ended")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let time_res = crate::time_resolution::preview_time_validity(
                when_text.as_deref(),
                ended_text.as_deref(),
            );
            if time_res.when_unresolved {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("when"),
                    when_text.as_ref().map(|s| json!(s)),
                    st::Severity::Warning,
                    "time_mention_unresolved",
                    "time expression is not a deterministic ISO day or zoned timestamp; it will stay grade C",
                ));
            }
            if time_res.ended_unresolved {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("ended"),
                    ended_text.as_ref().map(|s| json!(s)),
                    st::Severity::Warning,
                    "time_mention_unresolved",
                    "time expression is not a deterministic ISO day or zoned timestamp; it will stay grade C",
                ));
            }
            let span = ontonexus_store::materialize::span_of(
                is_attr,
                if is_attr {
                    true
                } else {
                    prop.temporal == "state"
                },
                marks.as_deref(),
                time_res.validity.from,
                time_res.validity.from_precision.as_deref(),
                time_res.validity.from_grade.as_deref(),
                time_res.validity.to,
                time_res.validity.to_precision.as_deref(),
                None,
            );
            let (open_only, typed) = match span {
                None => (true, reusable_time::PreviewTimeValidity::default()),
                Some(v) => (
                    false,
                    reusable_time::PreviewTimeValidity {
                        from: v.from,
                        from_precision: v.from_precision.map(str::to_string),
                        from_grade: v.from_grade.map(str::to_string),
                        to: v.to,
                        to_precision: v.to_precision.map(str::to_string),
                    },
                ),
            };
            if open_only {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("marks"),
                    Some(json!({"marks": marks, "phrase": phrase})),
                    st::Severity::Warning,
                    "open_statement_only",
                    "state relation with a single resolved moment and marks=none stays open-only",
                ));
            }
            // Data-record duplicate / conflict checks.
            let record_type = role.record_type().to_string();
            let data_key = (record_type.clone(), rec.record_key.clone());
            if let Some(prev) = seen_data.get(&data_key) {
                if prev == &rec.content_sha256 {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        None,
                        Some(json!({"record_key": rec.record_key})),
                        st::Severity::Warning,
                        "record_duplicate_in_run",
                        "duplicate record key within this run; keeping the first",
                    ));
                    duplicate_within += 1;
                    skipped_duplicates_total += 1;
                    *dup_by_type.entry(record_type.clone()).or_insert(0) += 1;
                    *res_dup.entry(meta.resource_id).or_insert(0) += 1;
                    if is_attr {
                        attribute_fact_dup += 1;
                    } else {
                        relation_fact_dup += 1;
                    }
                    *resource_fact_counts.entry(meta.resource_id).or_default() = (
                        resource_fact_counts
                            .get(&meta.resource_id)
                            .map(|x| x.0)
                            .unwrap_or(0),
                        resource_fact_counts
                            .get(&meta.resource_id)
                            .map(|x| x.1)
                            .unwrap_or(0)
                            + 1,
                    );
                } else {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        None,
                        Some(json!({"record_key": rec.record_key})),
                        st::Severity::Error,
                        "record_key_conflict",
                        "record key already used in this run with different content",
                    ));
                }
                continue;
            }
            let replacing = correction.as_ref().is_some_and(|c| {
                c.record_key == rec.record_key
                    && c.record_type == record_type
                    && c.new_sha256 == rec.content_sha256
            });
            if replacing && open_only {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    None,
                    None,
                    st::Severity::Error,
                    "record_key_conflict",
                    "A correction must produce a typed fact. Check the time and marks.",
                ));
                continue;
            }
            if let Some(existing) = existing_data_map.get(&data_key).filter(|_| !replacing) {
                if existing.content_sha256 == rec.content_sha256 {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        None,
                        Some(json!({"record_key": rec.record_key})),
                        st::Severity::Info,
                        "record_already_imported",
                        "record already imported with the same content",
                    ));
                    duplicate_already += 1;
                    skipped_duplicates_total += 1;
                    *dup_by_type.entry(record_type.clone()).or_insert(0) += 1;
                    *res_dup.entry(meta.resource_id).or_insert(0) += 1;
                    if is_attr {
                        attribute_fact_dup += 1;
                    } else {
                        relation_fact_dup += 1;
                    }
                    seen_data.insert(data_key, rec.content_sha256.clone());
                } else {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        None,
                        Some(json!({"record_key":rec.record_key,"record_type":record_type,
                            "previous_import_id":existing.import_id,"previous_sha256":existing.content_sha256,
                            "new_sha256":rec.content_sha256})),
                        st::Severity::Error,
                        "record_key_conflict",
                        "record key already exists in this KB with different content",
                    ));
                    seen_data.insert(data_key, rec.content_sha256.clone());
                }
                continue;
            }
            seen_data.insert(data_key, rec.content_sha256.clone());
            // Entity lookup for participants.
            let Some(&subj_ep_idx) =
                entity_idx.get(&(subject_name.clone(), subject_type_key.clone()))
            else {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("subject"),
                    Some(json!({"name": subject_name, "type_key": subject_type_key})),
                    st::Severity::Error,
                    "unknown_class_key",
                    "subject entity type is not resolvable",
                ));
                continue;
            };
            let subject_id = entity_plans[subj_ep_idx].preview_id;
            let (object_id, object_type_key_resolved) = if is_attr {
                (None, None)
            } else {
                let obj = object_name.as_deref().unwrap_or_default();
                let ot = object_type_key.as_deref().unwrap_or_default();
                let Some(&obj_ep_idx) = entity_idx.get(&(obj.to_string(), ot.to_string())) else {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("object"),
                        Some(json!({"name": obj, "type_key": ot})),
                        st::Severity::Error,
                        "unknown_class_key",
                        "object entity type is not resolvable",
                    ));
                    continue;
                };
                (
                    Some(entity_plans[obj_ep_idx].preview_id),
                    Some(ot.to_string()),
                )
            };
            // Open statement identity collision check.
            let attr_value_object = if is_attr {
                Some(json!({"value": raw_value_text.clone().unwrap_or_default()}))
            } else {
                None
            };
            let object_part = if let Some(oid) = object_id {
                format!("e:{oid}")
            } else if let Some(v) = &attr_value_object {
                format!("v:{}", st::canonical_json(v))
            } else {
                String::new()
            };
            let open_key = format!("{}\u{0}{}\u{0}{}", subject_id, phrase.trim(), object_part);
            // A locator-only correction may attach fresh evidence to its own
            // original statement. A collision with a different row still blocks.
            if let Some(id) = existing_open_keys.get(&open_key) {
                if !replacing || Some(*id) != previous_statement {
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        None,
                        Some(json!({"phrase": phrase, "subject": subject_name})),
                        st::Severity::Error,
                        "open_statement_conflict",
                        "a live open fact with this identity already exists",
                    ));
                    continue;
                }
            }
            if seen_open.contains_key(&open_key) {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    None,
                    Some(json!({"phrase": phrase, "subject": subject_name})),
                    st::Severity::Error,
                    "open_statement_conflict",
                    "two imported records share the same open-statement identity",
                ));
                continue;
            }
            seen_open.insert(open_key, prov.clone());
            let qualifiers: Map<String, Value> = rec
                .record
                .get("qualifiers")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let evidence: Map<String, Value> = rec
                .record
                .get("evidence")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if is_attr {
                attribute_fact_create += 1;
            } else {
                relation_fact_create += 1;
            }
            let entry = resource_fact_counts.entry(meta.resource_id).or_default();
            entry.0 += 1;
            bump_commit(&meta, &mut res_commit);
            facts_plan.push(FactPlan {
                prov,
                role,
                record_type: role.record_type().to_string(),
                record: rec.record.clone(),
                action: "create".into(),
                property_key: prop_key,
                property_id: prop.id,
                property_kind: prop.kind.clone(),
                temporal: prop.temporal.clone(),
                datatype: prop.datatype.clone(),
                unit: prop.unit.clone(),
                phrase: phrase.trim().to_string(),
                direction,
                marks,
                subject_name,
                subject_type_key,
                subject_id,
                object_name,
                object_type_key: object_type_key_resolved,
                object_id,
                value_text: raw_value_text,
                row_unit,
                typed_value,
                when_text,
                ended_text,
                qualifiers,
                evidence,
                time: time_res.validity,
                typed,
                open_only,
                batch_index: None,
            });
        }
    }

    if let Some(c) = &correction {
        if !fact_inputs.iter().any(|input| {
            input.record_type == c.record_type
                && input.record_key == c.record_key
                && input.content_sha256 == c.new_sha256
        }) {
            return Err(AppError::Conflict(
                "The proposed source content changed. Preview again.".into(),
            ));
        }
    }

    // ---- Phrase bindings plan ----
    let existing_bindings = ontonexus_store::phrase_bindings::bindings(&state.pool, kb_id).await?;
    let mut binding_map: HashMap<
        (String, Option<Uuid>, Option<Uuid>, bool),
        ontonexus_store::phrase_bindings::Binding,
    > = HashMap::new();
    for b in existing_bindings {
        binding_map.insert(b.key(), b);
    }
    struct Group {
        key: (String, Uuid, Option<Uuid>, bool),
        first: FactPlan,
        records: Vec<Prov>,
        conflict: bool,
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut group_idx: HashMap<(String, Uuid, Option<Uuid>, bool), usize> = HashMap::new();
    for fact in facts_plan.iter().filter(|f| f.action == "create") {
        let subject_type_id = class_map
            .get(&fact.subject_type_key)
            .map(|c| c.id)
            .unwrap_or(fact.subject_id);
        let object_is_value = fact.role == st::Role::AttributeFacts;
        let object_type_id = if object_is_value {
            None
        } else {
            fact.object_type_key
                .as_ref()
                .and_then(|k| class_map.get(k).map(|c| c.id))
        };
        let key = (
            ontonexus_store::phrase_bindings::normalize(&fact.phrase),
            subject_type_id,
            object_type_id,
            object_is_value,
        );
        if let Some(&gi) = group_idx.get(&key) {
            let g = &mut groups[gi];
            let same_target = g.first.property_id == fact.property_id
                && g.first.direction == fact.direction
                && g.first.marks == fact.marks;
            if !same_target {
                g.conflict = true;
                issues.push(issue_at_meta(
                    &fact.prov.meta,
                    Some(fact.prov.row_number),
                    Some("phrase"),
                    Some(json!({
                        "phrase": fact.phrase,
                        "property": fact.property_key,
                        "direction": fact.direction,
                        "marks": fact.marks,
                    })),
                    st::Severity::Error,
                    "binding_conflict",
                    "the same phrase signature has records with different target/direction/marks",
                ));
            }
            g.records.push(fact.prov.clone());
        } else {
            let gi = groups.len();
            group_idx.insert(key.clone(), gi);
            groups.push(Group {
                key,
                first: fact.clone(),
                records: vec![fact.prov.clone()],
                conflict: false,
            });
        }
    }
    let mut phrase_plans: Vec<PhrasePlan> = Vec::new();
    for g in groups {
        let first = &g.first;
        let (phrase_norm, subject_type_id, object_type_id, object_is_value) = g.key.clone();
        let relation_type_id = first.property_id;
        let direction = first.direction.clone();
        let marks = if first.role == st::Role::RelationFacts && first.temporal == "state" {
            first.marks.clone()
        } else {
            None
        };
        let mut action = "bind".to_string();
        let mut existing_by = None;
        let mut decision = Some("write".to_string());
        if g.conflict {
            action = "conflict_run".into();
            decision = Some("skip".into());
        } else if let Some(existing) =
            binding_map.get(&(g.key.0.clone(), Some(g.key.1), g.key.2, g.key.3))
        {
            existing_by = Some(existing.decided_by.clone());
            let same = existing.status == "bound"
                && existing.relation_type_id == Some(relation_type_id)
                && existing.direction.as_deref() == Some(direction.as_str())
                && existing.marks.as_deref() == marks.as_deref();
            match existing.decided_by.as_str() {
                "person" => {
                    if same {
                        action = "noop_person".into();
                        decision = Some("skip".into());
                    } else {
                        action = "conflict_person".into();
                        decision = Some("skip".into());
                        issues.push(issue_at_meta(
                            &first.prov.meta,
                            Some(first.prov.row_number),
                            Some("phrase"),
                            Some(json!({
                                "phrase": phrase_norm,
                                "property": first.property_key,
                                "existing_by": "person",
                            })),
                            st::Severity::Error,
                            "binding_conflict_person",
                            "a person decided this signature differently; import never overwrites",
                        ));
                    }
                }
                "import" => {
                    if same {
                        action = "noop_import".into();
                        decision = Some("skip".into());
                    } else {
                        action = "conflict_import".into();
                        decision = Some("skip".into());
                        issues.push(issue_at_meta(
                            &first.prov.meta,
                            Some(first.prov.row_number),
                            Some("phrase"),
                            Some(json!({
                                "phrase": phrase_norm,
                                "property": first.property_key,
                                "existing_by": "import",
                            })),
                            st::Severity::Error,
                            "binding_conflict_import",
                            "an existing import binding differs; v1 has no binding replace",
                        ));
                    }
                }
                _ => {
                    action = "bind".into();
                    decision = Some("write".into());
                }
            }
        }
        let subject_type_key = first.subject_type_key.clone();
        let object_type_key = first.object_type_key.clone();
        phrase_plans.push(PhrasePlan {
            phrase: phrase_norm,
            subject_type_key,
            object_type_key,
            subject_type_id,
            object_type_id,
            object_is_value,
            relation_type_id,
            relation_key: first.property_key.clone(),
            direction,
            marks,
            action,
            decision,
            existing_by,
            records: g.records.len(),
        });
    }

    // ---- Rules plan ----
    let existing_rules =
        ontonexus_store::business_rules::list_rule_definitions(&state.pool, kb_id).await?;
    let existing_rules_by_name: HashMap<
        String,
        ontonexus_store::business_rules::StoredRuleDefinition,
    > = existing_rules
        .into_iter()
        .map(|r| (r.name.clone(), r))
        .collect();
    let mut rules_plan: Vec<RulePlan> = Vec::new();
    let mut seen_rule_names: HashMap<String, usize> = HashMap::new();
    let mut rule_counts = json!({"create": 0, "update": 0, "duplicate": 0, "conflict": 0});
    let mut rule_plan_order = 0usize;
    for (idx, vr) in parser.resources.iter().enumerate() {
        if vr.ignored || vr.role != Some(st::Role::BusinessRules) {
            continue;
        }
        let Some(meta) = meta_by_validated[idx].clone() else {
            continue;
        };
        for rec in &vr.records {
            let prov = Prov {
                meta: meta.clone(),
                row_number: rec.row_number,
                record_key: rec.record_key.clone(),
                content_sha256: rec.content_sha256.clone(),
            };
            let name = rec
                .record
                .get("name")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let description = rec
                .record
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            let subject_type_key = normal_key(&rec.record, "subject_type");
            let Some(subject_class) = class_map.get(&subject_type_key).cloned() else {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("subject_type"),
                    Some(json!(subject_type_key)),
                    st::Severity::Error,
                    "unknown_class",
                    "That class is not in this base.",
                ));
                continue;
            };
            let Some(cond_arr) = rec.record.get("conditions").and_then(Value::as_array) else {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("conditions"),
                    None,
                    st::Severity::Error,
                    "no_conditions",
                    "A rule needs at least one condition.",
                ));
                continue;
            };
            let mut conditions: Vec<ontonexus_store::business_rules::ConditionInput> = Vec::new();
            let mut bad_ref = false;
            for c in cond_arr {
                let pred_key = c
                    .get("predicate")
                    .or_else(|| c.get("attribute_key"))
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();
                match property_map.get(&pred_key) {
                    Some(p) if p.kind == "attribute" => {
                        let op = c
                            .get("op")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let operand_raw = c.get("operand").cloned().unwrap_or(Value::Null);
                        let operand = if op == "present" || operand_raw.is_null() {
                            None
                        } else {
                            Some(operand_raw)
                        };
                        let group = c.get("group").and_then(Value::as_i64).unwrap_or(0) as i32;
                        let side = c
                            .get("side")
                            .and_then(Value::as_str)
                            .unwrap_or("x")
                            .trim()
                            .to_string();
                        conditions.push(ontonexus_store::business_rules::ConditionInput {
                            group,
                            predicate_id: p.id,
                            op,
                            operand,
                            side,
                        });
                    }
                    Some(_) => {
                        bad_ref = true;
                        issues.push(issue_at_meta(
                            &meta,
                            Some(rec.row_number),
                            Some("conditions"),
                            Some(json!(pred_key)),
                            st::Severity::Error,
                            "not_an_attribute",
                            "rule conditions must read attributes",
                        ));
                    }
                    None => {
                        bad_ref = true;
                        issues.push(issue_at_meta(
                            &meta,
                            Some(rec.row_number),
                            Some("conditions"),
                            Some(json!(pred_key)),
                            st::Severity::Error,
                            "unknown_predicate",
                            "That attribute is not in this base.",
                        ));
                    }
                }
            }
            if bad_ref {
                continue;
            }
            let Some(concl) = rec.record.get("conclusion").and_then(Value::as_object) else {
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    Some("conclusion"),
                    rec.record.get("conclusion").cloned(),
                    st::Severity::Error,
                    "bad_conclusion",
                    "A conclusion is a typing, an attribute, a computed attribute or a relation.",
                ));
                continue;
            };
            let kind = concl
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let mut conclude_type_id = None;
            let mut conclude_predicate_id = None;
            let mut conclude_value = None;
            let mut conclusion_ok = true;
            match kind.as_str() {
                "typing" => {
                    let class_key = concl
                        .get("class")
                        .or_else(|| concl.get("type_key"))
                        .or_else(|| concl.get("type"))
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_ascii_lowercase())
                        .unwrap_or_default();
                    match class_map.get(&class_key) {
                        Some(c) => conclude_type_id = Some(c.id),
                        None => {
                            conclusion_ok = false;
                            issues.push(issue_at_meta(
                                &meta,
                                Some(rec.row_number),
                                Some("conclusion"),
                                Some(json!(class_key)),
                                st::Severity::Error,
                                "unknown_class",
                                "That class is not in this base.",
                            ));
                        }
                    }
                }
                "attribute" => {
                    let pred_key = concl
                        .get("predicate")
                        .or_else(|| concl.get("attribute_key"))
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_ascii_lowercase())
                        .unwrap_or_default();
                    match property_map.get(&pred_key) {
                        Some(p) if p.kind == "attribute" => conclude_predicate_id = Some(p.id),
                        Some(_) => {
                            conclusion_ok = false;
                            issues.push(issue_at_meta(
                                &meta,
                                Some(rec.row_number),
                                Some("conclusion"),
                                Some(json!(pred_key)),
                                st::Severity::Error,
                                "not_an_attribute",
                                "attribute rule conclusion needs an attribute predicate",
                            ));
                        }
                        None => {
                            conclusion_ok = false;
                            issues.push(issue_at_meta(
                                &meta,
                                Some(rec.row_number),
                                Some("conclusion"),
                                Some(json!(pred_key)),
                                st::Severity::Error,
                                "unknown_predicate",
                                "That attribute is not in this base.",
                            ));
                        }
                    }
                    conclude_value = concl.get("value").cloned().filter(|v| !v.is_null());
                }
                "computed" | "relation" => {
                    conclusion_ok = false;
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("conclusion"),
                        Some(json!(kind)),
                        st::Severity::Error,
                        "unsupported_conclusion_kind",
                        format!("rule conclusion kind {kind} is not supported in v1"),
                    ));
                }
                _ => {
                    conclusion_ok = false;
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("conclusion"),
                        rec.record.get("conclusion").cloned(),
                        st::Severity::Error,
                        "bad_conclusion",
                        "A conclusion is a typing, an attribute, a computed attribute or a relation.",
                    ));
                }
            }
            if !conclusion_ok {
                continue;
            }
            let conclusion_input = ontonexus_store::business_rules::ConclusionInput {
                kind: kind.clone(),
                type_id: conclude_type_id,
                predicate_id: conclude_predicate_id,
                value: conclude_value.clone(),
                expr: None,
                join_predicate_id: None,
            };
            if let Err(e) = ontonexus_store::business_rules::validate_rule_shape(
                &name,
                &conditions,
                &conclusion_input,
                None,
            ) {
                let (code, msg) = match &e {
                    AppError::Invalid { code, message, .. } => (*code, message.clone()),
                    other => ("resource_schema_invalid", other.to_string()),
                };
                issues.push(issue_at_meta(
                    &meta,
                    Some(rec.row_number),
                    if code == "bad_rule_name" {
                        Some("name")
                    } else if code.contains("condition")
                        || code.starts_with("bad_o")
                        || code == "no_conditions"
                        || code == "bad_operand"
                    {
                        Some("conditions")
                    } else {
                        Some("conclusion")
                    },
                    None,
                    st::Severity::Error,
                    code,
                    msg,
                ));
                continue;
            }
            let definition = ontonexus_store::business_rules::planned_rule_definition(
                subject_class.id,
                &kind,
                conclude_type_id,
                conclude_predicate_id,
                conclude_value.clone(),
                None,
                None,
                &conditions,
            );
            let rule_key = rec
                .record
                .get("rule_key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(&first_idx) = seen_rule_names.get(&name) {
                let first = &rules_plan[first_idx];
                let first_def = ontonexus_store::business_rules::planned_rule_definition(
                    first.subject_type_id,
                    &first.conclusion,
                    first.conclude_type_id,
                    first.conclude_predicate_id,
                    first.conclude_value.clone(),
                    None,
                    None,
                    &first.conditions,
                );
                if first_def == definition {
                    rule_counts["duplicate"] =
                        json!(rule_counts["duplicate"].as_i64().unwrap_or(0) + 1);
                    skipped_duplicates_total += 1;
                    *res_dup.entry(meta.resource_id).or_insert(0) += 1;
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("name"),
                        Some(json!(name)),
                        st::Severity::Warning,
                        "rule_duplicate_in_run",
                        "rule with the same name and definition appears more than once in this run",
                    ));
                } else {
                    rule_counts["conflict"] =
                        json!(rule_counts["conflict"].as_i64().unwrap_or(0) + 1);
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("name"),
                        Some(json!(name)),
                        st::Severity::Error,
                        "rule_name_conflict_in_run",
                        "rule with the same name but a different definition appears more than once in this run",
                    ));
                }
                continue;
            }
            let existing = existing_rules_by_name.get(&name);
            let mut action = "create".to_string();
            let mut existing_id = None;
            let mut conflict = false;
            if let Some(ex) = existing {
                existing_id = Some(ex.id);
                if ex.definition == definition {
                    action = "duplicate".into();
                    rule_counts["duplicate"] =
                        json!(rule_counts["duplicate"].as_i64().unwrap_or(0) + 1);
                    skipped_duplicates_total += 1;
                    *res_dup.entry(meta.resource_id).or_insert(0) += 1;
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("name"),
                        Some(json!(name)),
                        st::Severity::Warning,
                        "rule_duplicate_definition",
                        "rule already exists with the same structural definition",
                    ));
                } else if update_rules {
                    action = "update".into();
                    rule_counts["update"] = json!(rule_counts["update"].as_i64().unwrap_or(0) + 1);
                } else {
                    action = "conflict".into();
                    conflict = true;
                    rule_counts["conflict"] =
                        json!(rule_counts["conflict"].as_i64().unwrap_or(0) + 1);
                    issues.push(issue_at_meta(
                        &meta,
                        Some(rec.row_number),
                        Some("name"),
                        Some(json!(name)),
                        st::Severity::Error,
                        "rule_name_conflict",
                        "rule with this name already exists with a different definition",
                    ));
                }
            } else {
                rule_counts["create"] = json!(rule_counts["create"].as_i64().unwrap_or(0) + 1);
            }
            let preview_id =
                existing_id.unwrap_or_else(|| placeholder_rule_uuid(rule_plan_order, &name));
            rule_plan_order += 1;
            if matches!(action.as_str(), "create" | "update") {
                bump_commit(&meta, &mut res_commit);
            }
            let expected_matches = rec.expected_matches;
            let ri = rules_plan.len();
            seen_rule_names.insert(name.clone(), ri);
            rules_plan.push(RulePlan {
                prov,
                rule_key,
                name,
                description,
                subject_type_key,
                subject_type_id: subject_class.id,
                conclusion: kind,
                conclude_type_id,
                conclude_predicate_id,
                conclude_value,
                conditions,
                action,
                existing_id,
                preview_id,
                expected_matches,
                computed_matches: None,
                capped: 0,
                conflict,
            });
        }
    }
    let _ = existing_rules_by_name;

    // ---- Shared rule preview evaluation ----
    let planned_has_typing = rules_plan
        .iter()
        .any(|r| r.conclusion == "typing" && matches!(r.action.as_str(), "create" | "update"));
    let pseudo_is_a = if planned_has_typing {
        Some(
            property_map
                .get("is_a")
                .map(|p| p.id)
                .unwrap_or_else(|| placeholder_ontology_uuid("relation", "is_a")),
        )
    } else {
        None
    };
    let overlay_classes: Vec<ontonexus_store::reasoning::PreviewClassInput> = classes_plan
        .iter()
        .filter(|c| matches!(c.action.as_str(), "create" | "update"))
        .map(|c| {
            let parents: Vec<Uuid> = c
                .parents
                .iter()
                .filter_map(|p| class_map.get(p).map(|i| i.id))
                .collect();
            ontonexus_store::reasoning::PreviewClassInput {
                id: c.preview_id,
                key: c.key.clone(),
                iri: None,
                parents,
            }
        })
        .collect();
    let overlay_entities: Vec<(Uuid, Uuid)> = entity_plans
        .iter()
        .filter(|e| !e.conflict)
        .map(|e| (e.preview_id, e.type_id))
        .collect();
    let mut overlay_facts: Vec<ontonexus_store::reasoning::PreviewFactInput> = Vec::new();
    for fact in facts_plan
        .iter()
        .filter(|f| f.action == "create" && !f.open_only)
    {
        let fact_id = placeholder_ontology_uuid(
            "fact",
            &format!(
                "{}:{}:{}:{}",
                fact.prov.meta.resource_id,
                fact.prov.row_number,
                fact.record_type,
                fact.prov.record_key
            ),
        );
        if fact.role == st::Role::AttributeFacts {
            let Some(value) = fact.typed_value.clone() else {
                continue;
            };
            overlay_facts.push(ontonexus_store::reasoning::PreviewFactInput {
                id: fact_id,
                subject_id: fact.subject_id,
                predicate_id: fact.property_id,
                object_id: None,
                value: Some(value),
                temporal: "state".into(),
                valid_from: fact.typed.from,
                valid_to: fact.typed.to,
                valid_from_precision: fact.typed.from_precision.clone(),
                valid_to_precision: fact.typed.to_precision.clone(),
            });
        } else if let Some(object_id) = fact.object_id {
            overlay_facts.push(ontonexus_store::reasoning::PreviewFactInput {
                id: fact_id,
                subject_id: fact.subject_id,
                predicate_id: fact.property_id,
                object_id: Some(object_id),
                value: None,
                temporal: fact.temporal.clone(),
                valid_from: fact.typed.from,
                valid_to: fact.typed.to,
                valid_from_precision: fact.typed.from_precision.clone(),
                valid_to_precision: fact.typed.to_precision.clone(),
            });
        }
    }
    let mut overlay_rules: Vec<ontonexus_store::reasoning::PreviewRuleInput> = Vec::new();
    for rule in rules_plan
        .iter()
        .filter(|r| matches!(r.action.as_str(), "create" | "update") && !r.conflict)
    {
        overlay_rules.push(ontonexus_store::reasoning::PreviewRuleInput {
            id: rule.existing_id.unwrap_or(rule.preview_id),
            existing_id: rule.existing_id,
            subject_type_id: rule.subject_type_id,
            conclusion: rule.conclusion.clone(),
            conclude_type_id: rule.conclude_type_id,
            conclude_predicate_id: rule.conclude_predicate_id,
            conclude_value: rule.conclude_value.clone(),
            conclude_expr: None,
            join_predicate_id: None,
            conditions: rule
                .conditions
                .iter()
                .map(|c| ontonexus_store::reasoning::PreviewRuleCondition {
                    group: c.group,
                    side: c.side.clone(),
                    predicate_id: c.predicate_id,
                    op: c.op.clone(),
                    operand: c.operand.clone(),
                })
                .collect(),
            enabled: true,
        });
    }
    let overlay = ontonexus_store::reasoning::PreviewOverlay {
        classes: overlay_classes,
        entity_types: overlay_entities,
        facts: overlay_facts,
        rules: overlay_rules,
        pseudo_is_a,
    };
    let preview_run =
        ontonexus_store::reasoning::preview_materialize(&state.pool, kb_id, &overlay).await?;
    let outcome_by_rule: HashMap<Uuid, (usize, usize)> = preview_run
        .rules
        .iter()
        .map(|r| (r.rule_id, (r.expected_matches, r.capped)))
        .collect();
    for rule in rules_plan.iter_mut() {
        let lookup_id = rule.existing_id.unwrap_or(rule.preview_id);
        if let Some((expected, capped)) = outcome_by_rule.get(&lookup_id).copied() {
            rule.computed_matches = Some(expected);
            rule.capped = capped;
        } else if rule.conflict {
            rule.computed_matches = None;
            rule.capped = 0;
        } else {
            rule.computed_matches = Some(0);
            rule.capped = 0;
        }
        if let (Some(src), Some(computed)) = (rule.expected_matches, rule.computed_matches) {
            if src != computed as u64 {
                issues.push(issue_at_meta(
                    &rule.prov.meta,
                    Some(rule.prov.row_number),
                    Some("expected_matches"),
                    Some(json!({"expected": src, "computed": computed})),
                    st::Severity::Warning,
                    "expected_matches_mismatch",
                    "expected_matches in the source differs from the preview computed matches",
                ));
            }
        }
    }

    // ---- Type binding decision checks (preview) ----
    {
        let existing_bindings =
            ontonexus_store::type_bindings::bindings(&state.pool, kb_id).await?;
        let by_word: HashMap<String, ontonexus_store::type_bindings::Binding> = existing_bindings
            .into_iter()
            .map(|b| (b.kind_word.clone(), b))
            .collect();
        let mut used_types: BTreeMap<String, String> = BTreeMap::new();
        for ep in &entity_plans {
            used_types
                .entry(ep.type_key.clone())
                .or_insert(ep.type_key.clone());
        }
        for r in &rules_plan {
            used_types
                .entry(r.subject_type_key.clone())
                .or_insert(r.subject_type_key.clone());
            if r.conclusion == "typing" {
                if let Some(tid) = r.conclude_type_id {
                    if let Some(ci) = class_map.values().find(|c| c.id == tid) {
                        used_types.entry(ci.key.clone()).or_insert(ci.key.clone());
                    }
                }
            }
        }
        for (type_key, _) in used_types {
            let Some(ci) = class_map.get(&type_key) else {
                continue;
            };
            let kind_word = ontonexus_store::type_bindings::normalize(&type_key);
            if let Some(existing) = by_word.get(&kind_word) {
                let same = existing.status == "bound" && existing.type_id == Some(ci.id);
                match existing.decided_by.as_str() {
                    "person" if !same => {
                        let mut i = st::Issue::error(
                            "type_binding_conflict_person",
                            "a person bound this kind word to a different class",
                        );
                        i.raw = Some(json!({"kind_word": kind_word, "class_key": type_key}));
                        issues.push(i);
                    }
                    "import" if !same => {
                        let mut i = st::Issue::error(
                            "type_binding_conflict",
                            "an existing import binding binds this kind word to a different class",
                        );
                        i.raw = Some(json!({"kind_word": kind_word, "class_key": type_key}));
                        issues.push(i);
                    }
                    _ => {}
                }
            }
        }
    }
    // ---- Batch compiler precheck (record_exceeds_batch_limit / entity_type_mismatch) ----
    {
        let mut by_resource: Vec<(Uuid, Vec<&FactPlan>)> = Vec::new();
        let mut idx_by_res: HashMap<Uuid, usize> = HashMap::new();
        for fact in facts_plan.iter().filter(|f| f.action == "create") {
            if let Some(&i) = idx_by_res.get(&fact.prov.meta.resource_id) {
                by_resource[i].1.push(fact);
            } else {
                let i = by_resource.len();
                idx_by_res.insert(fact.prov.meta.resource_id, i);
                by_resource.push((fact.prov.meta.resource_id, vec![fact]));
            }
        }
        for (rid, facts) in by_resource {
            if let Err(e) = compile_resource_batches(import.id, rid, &facts) {
                match e {
                    BatchError::Prov {
                        prov,
                        code,
                        message,
                    } => {
                        issues.push(issue_at_meta(
                            &prov.meta,
                            Some(prov.row_number),
                            None,
                            None,
                            st::Severity::Error,
                            code,
                            message,
                        ));
                    }
                    BatchError::At {
                        fact_index,
                        code,
                        message,
                    } => {
                        let prov = facts
                            .get(fact_index)
                            .map(|f| &f.prov)
                            .or_else(|| facts.first().map(|f| &f.prov));
                        if let Some(prov) = prov {
                            issues.push(issue_at_meta(
                                &prov.meta,
                                Some(prov.row_number),
                                None,
                                None,
                                st::Severity::Error,
                                code,
                                message,
                            ));
                        }
                    }
                }
            }
        }
    }

    // ---- Issue rows / report ----
    let mut issue_rows: Vec<Value> = Vec::new();
    let mut persisted_issues: Vec<NewIssue> = Vec::new();
    let mut issue_sev = json!({"error": 0, "warning": 0, "info": 0});
    let mut issue_by_code: BTreeMap<String, usize> = BTreeMap::new();
    let severity_str = |s: st::Severity| match s {
        st::Severity::Error => "error",
        st::Severity::Warning => "warning",
        st::Severity::Info => "info",
    };
    for issue in &issues {
        let id = Uuid::now_v7();
        let file = issue
            .file_position
            .and_then(|p| files.iter().find(|f| f.position == p))
            .or_else(|| {
                issue
                    .filename
                    .as_deref()
                    .and_then(|name| files.iter().find(|f| f.filename == name))
            });
        let file_id = file.map(|f| f.id);
        let resource_id = file.and_then(|f| {
            issue.resource_key.as_deref().and_then(|rk| {
                resources
                    .iter()
                    .find(|r| r.file_id == f.id && r.resource_key == rk)
                    .map(|r| r.id)
            })
        });
        let sev = severity_str(issue.severity);
        issue_sev[sev] = json!(issue_sev[sev].as_i64().unwrap_or(0) + 1);
        *issue_by_code.entry(issue.code.clone()).or_insert(0) += 1;
        let row = json!({
            "id": id,
            "import_id": import.id,
            "file_id": file_id,
            "resource_id": resource_id,
            "filename": issue.filename,
            "resource_key": issue.resource_key,
            "sheet_name": issue.sheet_name,
            "row_number": issue.row_number,
            "column_name": issue.column_name,
            "severity": sev,
            "code": issue.code,
            "message": issue.message,
            "raw": issue.raw,
        });
        if persisted_issues.len() < st::MAX_ISSUE_ROWS {
            persisted_issues.push(NewIssue {
                id,
                file_id,
                resource_id,
                sheet_name: issue.sheet_name.clone(),
                row_number: issue.row_number,
                column_name: issue.column_name.clone(),
                severity: sev.to_string(),
                code: issue.code.clone(),
                message: issue.message.clone(),
                raw: issue.raw.clone(),
            });
        }
        issue_rows.push(row);
    }
    let mut report_jsonl: Vec<u8> = Vec::new();
    for row in &issue_rows {
        report_jsonl.extend_from_slice(serde_json::to_string(row).unwrap_or_default().as_bytes());
        report_jsonl.push(b'\n');
    }
    let report_sha256 = sha256_hex(&report_jsonl);
    let report_bytes = report_jsonl.len();
    let error_count = issue_sev["error"].as_i64().unwrap_or(0);
    let warning_count = issue_sev["warning"].as_i64().unwrap_or(0);
    let info_count = issue_sev["info"].as_i64().unwrap_or(0);
    let valid = error_count == 0;

    // ---- Summary / diff / report ----
    let total_records: usize = parser.resources.iter().map(|r| r.records.len()).sum();
    let ontology_dup_total = class_counts["duplicate"].as_i64().unwrap_or(0)
        + rel_counts["duplicate"].as_i64().unwrap_or(0)
        + attr_counts["duplicate"].as_i64().unwrap_or(0);
    // skipped_duplicates_total already includes data-record and rule duplicates;
    // only ontology duplicates are excluded separately.
    let records_committed = total_records
        .saturating_sub(skipped_duplicates_total)
        .saturating_sub(ontology_dup_total as usize);
    let fact_dup_skipped = relation_fact_dup + attribute_fact_dup;
    let typed_statements = facts_plan
        .iter()
        .filter(|f| f.action == "create" && !f.open_only)
        .count();
    let open_statements = facts_plan
        .iter()
        .filter(|f| f.action == "create" && f.open_only)
        .count();
    let typed_relation_facts = facts_plan
        .iter()
        .filter(|f| f.action == "create" && f.role == st::Role::RelationFacts && !f.open_only)
        .count();
    let typed_attribute_facts = facts_plan
        .iter()
        .filter(|f| f.action == "create" && f.role == st::Role::AttributeFacts && !f.open_only)
        .count();
    let rules_created = rule_counts["create"].as_i64().unwrap_or(0) as usize;
    let expected_rule_matches: usize = rules_plan
        .iter()
        .filter(|r| !r.conflict && matches!(r.action.as_str(), "create" | "update" | "duplicate"))
        .map(|r| r.computed_matches.unwrap_or(0))
        .sum();
    let files_count = files.len();
    let resources_count = parser.resources.len();
    let ignored_resources = parser.resources.iter().filter(|r| r.ignored).count();
    let rows_read = parser.rows_read;
    let expected = json!({
        "typed_statements": typed_statements,
        "open_statements": open_statements,
        "typed_relation_facts": typed_relation_facts,
        "typed_attribute_facts": typed_attribute_facts,
        "rules_created": rules_created,
        "rule_matches": expected_rule_matches,
    });
    let ontology_summary = json!({
        "classes": class_counts,
        "relations": rel_counts,
        "attributes": attr_counts,
    });
    let validation_summary = json!({
        "files": files_count,
        "resources": resources_count,
        "ignored_resources": ignored_resources,
        "rows_read": rows_read,
        "records": total_records,
        "records_committed": records_committed,
        "records_duplicate_skipped": fact_dup_skipped,
        "expected": expected,
        "ontology": ontology_summary,
        "entities": {"new": entity_new, "existing": entity_existing, "retyped": entity_retyped},
        "relation_facts": {"create": relation_fact_create, "duplicate_skipped": relation_fact_dup},
        "attribute_facts": {"create": attribute_fact_create, "duplicate_skipped": attribute_fact_dup},
        "rules": rule_counts,
        "issues": {"error": error_count, "warning": warning_count, "info": info_count},
    });
    let import_summary = json!({
        "files": files_count,
        "resources": resources_count,
        "ignored_resources": ignored_resources,
        "records_read": total_records,
        "records_committed": records_committed,
        "records_duplicate_skipped": fact_dup_skipped,
        "expected": expected,
        "issues": {"error": error_count, "warning": warning_count, "info": info_count},
    });
    let diff = json!({
        "ontology": {
            "classes": classes_plan.iter().map(|c| json!({
                "key": c.key, "label": c.label, "action": c.action, "existing_id": c.existing_id,
            })).collect::<Vec<_>>(),
            "relations": props_plan.iter().filter(|p| p.category == "relations").map(|p| json!({
                "key": p.key, "label": p.label, "kind": p.kind, "action": p.action, "existing_id": p.existing_id,
            })).collect::<Vec<_>>(),
            "attributes": props_plan.iter().filter(|p| p.category == "attributes").map(|p| json!({
                "key": p.key, "label": p.label, "action": p.action, "existing_id": p.existing_id,
            })).collect::<Vec<_>>(),
        },
        "entities": {
            "new": entity_new,
            "existing": entity_existing,
            "retyped": entity_retyped,
            "samples": entity_plans.iter().take(20).map(|e| json!({
                "record_key": e.explicit_provs.first().map(|p| p.record_key.clone()).unwrap_or_else(|| e.name.clone()),
                "name": e.name,
                "type_key": e.type_key,
                "action": e.action,
                "existing_id": e.existing_id,
            })).collect::<Vec<_>>(),
        },
        "rules": rules_plan.iter().map(|r| json!({
            "rule_key": r.rule_key,
            "name": r.name,
            "action": r.action,
            "existing_id": r.existing_id,
        })).collect::<Vec<_>>(),
        "duplicates": {
            "within_run": duplicate_within,
            "already_imported": duplicate_already,
            "by_record_type": dup_by_type,
        },
    });
    let rules_report: Vec<Value> = rules_plan
        .iter()
        .map(|r| {
            json!({
                "rule_key": r.rule_key,
                "name": r.name,
                "action": r.action,
                "expected_matches": r.computed_matches.unwrap_or(0),
                "capped": r.capped,
            })
        })
        .collect();
    let issue_summary = json!({
        "total": issue_rows.len(),
        "persisted": persisted_issues.len(),
        "by_severity": issue_sev,
        "by_code": issue_by_code,
        "report_sha256": report_sha256,
        "report_bytes": report_bytes,
    });
    let generated_at = chrono::Utc::now();
    let validation = json!({
        "version": 1,
        "mapping_sha": import.mapping_sha,
        "generated_at": generated_at,
        "valid": valid,
        "limits": {
            "rows_read": parser.rows_read,
            "bytes_read": parser.bytes_read,
            "max_preview_rows": limits.max_rows,
            "max_preview_bytes": limits.max_bytes,
        },
        "summary": validation_summary,
        "diff": diff,
        "rules": rules_report,
        "issue_summary": issue_summary,
    });
    let _ = (
        existing_classes,
        existing_props,
        all_raw_class_keys,
        all_raw_prop_keys,
    );
    let _ = (existing_data_map, resource_fact_counts);
    let rule_order: Vec<Uuid> = rules_plan.iter().map(|r| r.preview_id).collect();
    Ok(PlanData {
        mapping_sha: import.mapping_sha.clone(),
        options,
        parser,
        issues,
        classes: classes_plan,
        properties: props_plan,
        entities: entity_plans,
        facts: facts_plan,
        fact_inputs,
        phrases: phrase_plans,
        rules: rules_plan,
        summary: import_summary,
        diff,
        validation,
        issues_for_report: issue_rows,
        persisted_issues,
        report_jsonl,
        report_sha256,
        report_bytes,
        typed_statements,
        open_statements,
        expected_rule_matches,
        rules_created,
        entity_new,
        entity_existing,
        entity_retyped,
        ontology_counts: ontology_summary,
        relation_fact_counts: json!({"create": relation_fact_create, "duplicate_skipped": relation_fact_dup}),
        attribute_fact_counts: json!({"create": attribute_fact_create, "duplicate_skipped": attribute_fact_dup}),
        duplicate_counts: json!({
            "within_run": duplicate_within,
            "already_imported": duplicate_already,
            "by_record_type": dup_by_type,
        }),
        class_map,
        property_map,
        rule_order,
        resource_committed: res_commit,
        resource_duplicate: res_dup,
    })
}

// Preview persistence is added below.

/// Synchronous preview. Writes only draft import tables + issue-report blob.
pub async fn preview_import(state: &AppState, kb_id: Uuid, import_id: Uuid) -> AppResult<Value> {
    let import = imports_store::get_import(&state.pool, kb_id, import_id).await?;
    if !matches!(import.status.as_str(), "draft" | "validated") {
        return Err(AppError::CodedConflict {
            code: "import_not_editable",
            message: "This import cannot be previewed in its current state.".into(),
        });
    }
    let files = imports_store::list_files(&state.pool, import_id).await?;
    let resources = imports_store::list_resources(&state.pool, import_id).await?;
    let limits = st::PreviewLimits {
        max_rows: state.dataset_import_preview_max_rows,
        max_bytes: state.dataset_import_preview_max_bytes,
    };
    let plan = build_plan(state, kb_id, &import, &files, &resources, limits).await?;
    let expected_sha = import.mapping_sha.clone();
    state
        .blob
        .put(&plan.report_sha256, &plan.report_jsonl)
        .await
        .map_err(AppError::Other)?;
    let file_by_id: HashMap<Uuid, &DatasetImportFile> = files.iter().map(|f| (f.id, f)).collect();
    let mut resource_updates: Vec<PreviewResourceUpdate> = Vec::new();
    for r in &resources {
        let file = file_by_id.get(&r.file_id);
        let vr = file.and_then(|f| {
            plan.parser
                .resources
                .iter()
                .find(|vr| vr.file_position == f.position && vr.resource_key == r.resource_key)
        });
        let (status, stats, row_count) = if r.ignored || vr.is_some_and(|v| v.ignored) {
            (
                "skipped".to_string(),
                json!({"records_read": 0, "records_committed": 0, "records_duplicate_skipped": 0}),
                Some(0),
            )
        } else {
            let rows_read = vr.map(|v| v.stats.rows_read).unwrap_or(0);
            let committed = plan.resource_committed.get(&r.id).copied().unwrap_or(0);
            let dup = plan.resource_duplicate.get(&r.id).copied().unwrap_or(0);
            (
                "previewed".to_string(),
                json!({
                    "records_read": rows_read,
                    "records_committed": committed,
                    "records_duplicate_skipped": dup,
                }),
                vr.map(|v| v.row_count as i64),
            )
        };
        resource_updates.push(PreviewResourceUpdate {
            resource_id: r.id,
            status,
            stats,
            row_count,
            checkpoint: None,
            error: None,
        });
    }
    imports_store::store_preview(
        &state.pool,
        kb_id,
        import_id,
        &expected_sha,
        plan.summary.clone(),
        plan.validation.clone(),
        plan.persisted_issues.clone(),
        resource_updates,
    )
    .await?;
    import_detail(state, kb_id, import_id, true).await
}

// ---------------------------------------------------------------------------
// Statement batch compiler (shared by preview precheck and commit)
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub(crate) enum BatchError {
    Prov {
        prov: Prov,
        code: &'static str,
        message: String,
    },
    At {
        fact_index: usize,
        code: &'static str,
        message: String,
    },
}

pub(crate) struct CompiledBatch {
    pub index: usize,
    pub external_id: String,
    pub payload: Value,
    pub fact_indices: Vec<usize>,
}

fn qualifier_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if f.fract() == 0.0 && f.abs() < 1e15 {
                    Some(format!("{}", f as i64))
                } else {
                    Some(n.to_string())
                }
            } else {
                Some(n.to_string())
            }
        }
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn fact_name_types(f: &FactPlan) -> Vec<(String, String)> {
    let mut out = vec![(f.subject_name.clone(), f.subject_type_key.clone())];
    if f.role == st::Role::RelationFacts {
        if let (Some(o), Some(ot)) = (&f.object_name, &f.object_type_key) {
            out.push((o.clone(), ot.clone()));
        }
    }
    out
}

#[expect(
    clippy::result_large_err,
    reason = "Keep batch provenance in the typed import error"
)]
fn build_batch_payload(
    import_id: Uuid,
    resource_id: Uuid,
    batch_index: usize,
    facts: &[&FactPlan],
) -> Result<(Value, Vec<u8>), BatchError> {
    let external_id = format!("dataset:{import_id}:{resource_id}:batch:{batch_index}");
    let mut e_list: Vec<Value> = Vec::new();
    let mut e_seen: HashMap<String, (String, String)> = HashMap::new();
    // First pass: build the canonical `e` list so every statement uses the exact
    // spelling listed there even when facts differ only by case/whitespace.
    for fact in facts {
        for (name, ty) in fact_name_types(fact) {
            let key = crate::extraction_open::name_key(&name);
            if let Some((_, existing_ty)) = e_seen.get(&key) {
                if existing_ty != &ty {
                    return Err(BatchError::Prov {
                        prov: fact.prov.clone(),
                        code: "entity_type_mismatch",
                        message: format!(
                            "entity {name:?} is used with two different type keys in one batch"
                        ),
                    });
                }
                continue;
            }
            e_seen.insert(key, (name.clone(), ty.clone()));
            e_list.push(json!([name, ty, 1]));
        }
    }
    let canonical_name = |name: &str| -> String {
        e_seen
            .get(&crate::extraction_open::name_key(name))
            .map(|(spelling, _)| spelling.clone())
            .unwrap_or_else(|| name.to_string())
    };
    let mut s_list: Vec<Value> = Vec::new();
    for fact in facts {
        let subject_slot = canonical_name(&fact.subject_name);
        let object_slot = if fact.role == st::Role::RelationFacts {
            fact.object_name
                .clone()
                .map(|o| Value::String(canonical_name(&o)))
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        let value_slot = if fact.role == st::Role::AttributeFacts {
            Value::String(fact.value_text.clone().unwrap_or_default())
        } else {
            Value::Null
        };
        let mut qual_map: BTreeMap<String, String> = BTreeMap::new();
        for (role, v) in &fact.qualifiers {
            let role = role.trim();
            if role.is_empty() {
                continue;
            }
            if let Some(text) = qualifier_text(v) {
                qual_map.insert(role.to_string(), text);
            }
        }
        for (key, v) in &fact.evidence {
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            if let Some(text) = qualifier_text(v) {
                qual_map.insert(format!("evidence.{key}"), text);
            }
        }
        let qualifiers = if qual_map.is_empty() {
            Value::Null
        } else {
            Value::Object(
                qual_map
                    .into_iter()
                    .map(|(k, v)| (k, Value::String(v)))
                    .collect(),
            )
        };
        s_list.push(json!([
            Value::Null,
            subject_slot,
            fact.phrase,
            object_slot,
            value_slot,
            qualifiers,
            fact.when_text
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
            fact.ended_text
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        ]));
    }
    let payload = json!({
        "external_id": external_id,
        "e": e_list,
        "s": s_list,
        "n": [],
    });
    let bytes = serde_json::to_vec(&payload).map_err(|e| BatchError::At {
        fact_index: 0,
        code: "internal_import_invariant",
        message: format!("cannot serialise statements payload: {e}"),
    })?;
    Ok((payload, bytes))
}

// A resource_key is local to its file. Two JSONL files can both be "table:0".
// Use the persisted resource UUID for both preview sizing and idempotent writes.
#[expect(
    clippy::result_large_err,
    reason = "Keep batch provenance in the typed import error"
)]
pub(crate) fn compile_resource_batches(
    import_id: Uuid,
    resource_id: Uuid,
    facts: &[&FactPlan],
) -> Result<Vec<CompiledBatch>, BatchError> {
    let mut batches: Vec<CompiledBatch> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut current_batch_index = 0usize;
    let finalize = |batch: &[usize],
                    index: usize,
                    batches: &mut Vec<CompiledBatch>|
     -> Result<(), BatchError> {
        if batch.is_empty() {
            return Ok(());
        }
        let refs: Vec<&FactPlan> = batch.iter().map(|&i| facts[i]).collect();
        let (payload, bytes) = build_batch_payload(import_id, resource_id, index, &refs)?;
        if bytes.len() > st::MAX_STATEMENTS_BYTES || refs.len() > st::MAX_STATEMENT_ITEMS {
            let prov = refs
                .last()
                .map(|f| f.prov.clone())
                .unwrap_or_else(|| refs[0].prov.clone());
            return Err(BatchError::Prov {
                prov,
                code: "record_exceeds_batch_limit",
                message: "a single record exceeds the statements batch byte limit".into(),
            });
        }
        crate::statements_push::validate_payload(&bytes).map_err(|e| BatchError::Prov {
            prov: refs[0].prov.clone(),
            code: if e.contains("limit is 65536") || e.contains("limit is 200") {
                "record_exceeds_batch_limit"
            } else {
                "internal_import_invariant"
            },
            message: format!("statements payload validation failed: {e}"),
        })?;
        let external_id = format!("dataset:{import_id}:{resource_id}:batch:{index}");
        batches.push(CompiledBatch {
            index,
            external_id,
            payload,
            fact_indices: batch.to_vec(),
        });
        Ok(())
    };

    for fi in 0..facts.len() {
        let fact = facts[fi];
        // Entity name/type conflicts with current batch: close it first.
        let mut type_conflict = false;
        let mut cur_names: HashMap<String, String> = HashMap::new();
        for &ci in &current {
            for (n, t) in fact_name_types(facts[ci]) {
                cur_names.insert(crate::extraction_open::name_key(&n), t);
            }
        }
        for (n, t) in fact_name_types(fact) {
            if cur_names
                .get(&crate::extraction_open::name_key(&n))
                .is_some_and(|x| x != &t)
            {
                type_conflict = true;
            }
        }
        if type_conflict && !current.is_empty() {
            finalize(&current, current_batch_index, &mut batches)?;
            current.clear();
            current_batch_index += 1;
        }
        if current.len() >= st::MAX_STATEMENT_ITEMS {
            finalize(&current, current_batch_index, &mut batches)?;
            current.clear();
            current_batch_index += 1;
        }
        let mut candidate = current.clone();
        candidate.push(fi);
        let built = {
            let refs: Vec<&FactPlan> = candidate.iter().map(|&i| facts[i]).collect();
            build_batch_payload(import_id, resource_id, current_batch_index, &refs)
        };
        let fits = match &built {
            Ok((_, bytes)) => bytes.len() <= st::MAX_STATEMENTS_BYTES,
            Err(_) => false,
        };
        if fits {
            current = candidate;
            continue;
        }
        // If the error is an entity self-conflict (no current batch), surface it.
        if current.is_empty() {
            return match built {
                Err(e) => Err(e),
                Ok(_) => Err(BatchError::Prov {
                    prov: fact.prov.clone(),
                    code: "record_exceeds_batch_limit",
                    message: "a single record exceeds the statements batch byte limit".into(),
                }),
            };
        }
        finalize(&current, current_batch_index, &mut batches)?;
        current.clear();
        current_batch_index += 1;
        // Try record alone.
        let refs_single = [fact];
        match build_batch_payload(import_id, resource_id, current_batch_index, &refs_single) {
            Ok((_, bytes)) if bytes.len() <= st::MAX_STATEMENTS_BYTES => {
                current.push(fi);
            }
            Ok(_) => {
                return Err(BatchError::Prov {
                    prov: fact.prov.clone(),
                    code: "record_exceeds_batch_limit",
                    message: "a single record exceeds the statements batch byte limit".into(),
                });
            }
            Err(e) => return Err(e),
        }
    }
    finalize(&current, current_batch_index, &mut batches)?;
    Ok(batches)
}

// ---------------------------------------------------------------------------
// Commit worker
// ---------------------------------------------------------------------------

fn terminal(code: &'static str, message: impl Into<String>) -> anyhow::Error {
    let msg: String = message.into();
    anyhow::anyhow!("{code}: {msg}").context(ontonexus_core::Terminal)
}

fn fail_app(e: AppError) -> anyhow::Error {
    match e {
        AppError::Invalid { code, message, .. } => terminal(code, message),
        AppError::Validation(m) => terminal("plan_invalid", m),
        AppError::Conflict(m) => terminal("plan_invalid", m),
        AppError::CodedConflict { code, message } => terminal(code, message),
        AppError::NotFound => terminal("plan_invalid", "referenced row is not available"),
        other => other.into(),
    }
}

fn resolve_axioms(
    plan: &PropertyPlan,
    existing: Option<&PropertyInfo>,
    real_prop_ids: &HashMap<String, Uuid>,
) -> AppResult<ontonexus_core::models::RelationAxioms> {
    let link_id = |key: &Option<String>| -> AppResult<Option<Uuid>> {
        match key {
            None => Ok(None),
            Some(k) => real_prop_ids.get(k).copied().map(Some).ok_or_else(|| {
                AppError::invalid("plan_invalid", format!("unknown relation link {k}"))
            }),
        }
    };
    let inverse_of = if plan.inverse_of.is_some() {
        link_id(&plan.inverse_of)?
    } else {
        match existing.and_then(|e| e.inverse_of.as_ref()) {
            Some(k) => real_prop_ids.get(k).copied(),
            None => None,
        }
    };
    let sub_property_of = if plan.sub_property_of.is_some() {
        link_id(&plan.sub_property_of)?
    } else {
        match existing.and_then(|e| e.sub_property_of.as_ref()) {
            Some(k) => real_prop_ids.get(k).copied(),
            None => None,
        }
    };
    Ok(ontonexus_core::models::RelationAxioms {
        functional: plan.functional,
        inverse_functional: plan.inverse_functional,
        transitive: plan.is_transitive,
        symmetric: plan.is_symmetric,
        asymmetric: plan.is_asymmetric,
        irreflexive: plan.is_irreflexive,
        inverse_of,
        sub_property_of,
    })
}

pub async fn run_commit_job(
    state: &AppState,
    job: &ontonexus_store::jobs::Job,
    kb_id: Uuid,
    import_id: Uuid,
) -> anyhow::Result<()> {
    let Some(_claimed) =
        imports_store::mark_committing(&state.pool, kb_id, import_id, job.id, "plan_check").await?
    else {
        return Ok(());
    };
    let result = commit_inner(state, job, kb_id, import_id).await;
    match result {
        Ok(()) => Ok(()),
        Err(e) => {
            let is_term = ontonexus_core::is_terminal(&e);
            let exhausted = job.attempts >= job.max_attempts;
            if is_term || exhausted {
                if let Ok(import) = imports_store::get_import(&state.pool, kb_id, import_id).await {
                    if import.status == "running" && import.job_id == Some(job.id) {
                        let stage = import.stage.clone();
                        let msg: String = format!("{e:#}").chars().take(2000).collect();
                        let changed = imports_store::mark_failed(
                            &state.pool,
                            kb_id,
                            import_id,
                            job.id,
                            stage.as_deref(),
                            &msg,
                        )
                        .await
                        .unwrap_or(false);
                        if changed {
                            let _ = ontonexus_store::audit::record_opt(
                                &state.pool,
                                Some(kb_id),
                                import.imported_by,
                                "dataset.import.failed",
                                "dataset_import",
                                Some(import_id),
                                json!({
                                    "mapping_sha": import.mapping_sha,
                                    "stage": stage,
                                    "error": msg,
                                }),
                            )
                            .await;
                        }
                    }
                }
            }
            Err(e)
        }
    }
}

async fn set_stage_checked(
    state: &AppState,
    kb_id: Uuid,
    import_id: Uuid,
    job_id: i64,
    stage: &str,
) -> anyhow::Result<bool> {
    imports_store::set_import_stage(&state.pool, kb_id, import_id, job_id, stage)
        .await
        .map_err(fail_app)
}

async fn commit_inner(
    state: &AppState,
    job: &ontonexus_store::jobs::Job,
    kb_id: Uuid,
    import_id: Uuid,
) -> anyhow::Result<()> {
    use ontonexus_core::models::{Proposer, RelationAxioms};

    let pool = &state.pool;
    let import = imports_store::get_import(pool, kb_id, import_id)
        .await
        .map_err(fail_app)?;
    let files = imports_store::list_files(pool, import_id)
        .await
        .map_err(fail_app)?;
    let resources = imports_store::list_resources(pool, import_id)
        .await
        .map_err(fail_app)?;
    let correction = imports_store::correction(&import.options).map_err(fail_app)?;
    let computed = mapping_sha(&import.options, &files, &resources);
    let stored_validation = import.validation.clone();
    let validation_version = stored_validation.get("version").and_then(Value::as_i64);
    let stored_errors = stored_validation
        .pointer("/summary/issues/error")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if import.validated_sha.as_deref() != Some(import.mapping_sha.as_str())
        || computed != import.mapping_sha
    {
        return Err(terminal(
            "import_mapping_changed",
            "validated mapping hash no longer matches the stored plan",
        ));
    }
    if validation_version != Some(1) {
        return Err(terminal(
            "plan_invalid",
            "stored validation report is missing or has an unsupported version",
        ));
    }
    if stored_errors > 0 {
        return Err(terminal(
            "import_has_blockers",
            "preview has blocking errors",
        ));
    }
    if !set_stage_checked(state, kb_id, import_id, job.id, "plan_check").await? {
        return Ok(());
    }
    let limits = st::PreviewLimits {
        max_rows: state.dataset_import_preview_max_rows,
        max_bytes: state.dataset_import_preview_max_bytes,
    };
    let plan = build_plan(state, kb_id, &import, &files, &resources, limits)
        .await
        .map_err(fail_app)?;
    if let Some(err) = plan
        .issues
        .iter()
        .find(|i| i.severity == st::Severity::Error)
    {
        let code = match err.code.as_str() {
            "record_key_conflict" => "record_key_conflict",
            "binding_conflict_person" | "binding_conflict_import" | "binding_conflict" => {
                "binding_write_blocked"
            }
            "import_evidence_deleted" => "import_evidence_deleted",
            code if code.starts_with("type_binding_conflict") => "binding_write_blocked",
            _ => "import_has_blockers",
        };
        return Err(terminal(code, format!("{}: {}", err.code, err.message)));
    }

    if let Some(existing_source_id) = import.source_id {
        let deleted_docs = imports_store::count_deleted_run_documents(pool, existing_source_id)
            .await
            .map_err(fail_app)?;
        if deleted_docs > 0 {
            return Err(terminal(
                "import_evidence_deleted",
                format!("{deleted_docs} import batch document(s) were deleted or purged"),
            ));
        }
    }

    // ---- Stage 2: ontology + type bindings ----
    if !set_stage_checked(state, kb_id, import_id, job.id, "ontology").await? {
        return Ok(());
    }
    let entity_views = ontonexus_store::ontology::entity_type_views(pool, kb_id)
        .await
        .map_err(fail_app)?;
    let mut real_class_ids: HashMap<String, Uuid> =
        entity_views.iter().map(|v| (v.key.clone(), v.id)).collect();
    let existing_shape: HashMap<Uuid, String> = entity_views
        .iter()
        .map(|v| (v.id, v.shape.clone()))
        .collect();
    let existing_class_meta: HashMap<Uuid, (String, Vec<Uuid>)> = entity_views
        .iter()
        .map(|v| (v.id, (v.description.clone(), v.parents.clone())))
        .collect();

    // Classes: create all new classes first (without parents), then apply parents/updates.
    for c in plan
        .classes
        .iter()
        .filter(|c| c.action == "create" && !c.conflict)
    {
        let id = ontonexus_store::ontology::create_entity_type(
            pool,
            kb_id,
            &c.key,
            &c.label,
            ontonexus_store::palette::color_for_key(&c.key),
            "circle",
            &[],
            &c.description,
        )
        .await
        .map_err(fail_app)?;
        real_class_ids.insert(c.key.clone(), id);
    }
    for c in plan
        .classes
        .iter()
        .filter(|c| matches!(c.action.as_str(), "create" | "update") && !c.conflict)
    {
        let Some(id) = real_class_ids.get(&c.key).copied() else {
            return Err(terminal(
                "plan_invalid",
                format!("class {} has no resolved id", c.key),
            ));
        };
        let mut parents: Vec<Uuid> = c
            .parents
            .iter()
            .map(|p| {
                real_class_ids.get(p).copied().ok_or_else(|| {
                    terminal("plan_invalid", format!("unknown parent class key {p}"))
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut description = c.description.clone();
        if c.action == "update" {
            if let Some((existing_desc, existing_parents)) = existing_class_meta.get(&id) {
                if parents.is_empty() {
                    parents = existing_parents.clone();
                }
                if description.is_empty() {
                    description = existing_desc.clone();
                }
            }
        }
        if c.action == "update" || !parents.is_empty() {
            ontonexus_store::ontology::update_entity_type(
                pool,
                kb_id,
                id,
                &c.label,
                None,
                existing_shape
                    .get(&id)
                    .map(String::as_str)
                    .unwrap_or("circle"),
                &parents,
                &description,
            )
            .await
            .map_err(fail_app)?;
        }
        if let Some(prov) = &c.prov {
            imports_store::save_record(
                pool,
                &imports_store::RecordMapWrite {
                    kb_id,
                    import_id,
                    resource_id: prov.meta.resource_id,
                    row_number: prov.row_number,
                    record_key: prov.record_key.clone(),
                    record_type: "entity_type".into(),
                    content_sha256: prov.content_sha256.clone(),
                    target_id: id,
                },
            )
            .await
            .map_err(fail_app)?;
        }
    }

    // Properties: first create new props (links/qualifiers deferred), then update all
    // planned props with merged fields + resolved links/qualifiers.
    let current_snapshot = load_ontology_snapshot(pool, kb_id)
        .await
        .map_err(fail_app)?;
    let mut real_prop_ids: HashMap<String, Uuid> = current_snapshot
        .properties
        .iter()
        .map(|p| (p.key.clone(), p.id))
        .collect();
    let existing_props: HashMap<String, PropertyInfo> = current_snapshot
        .properties
        .into_iter()
        .map(|p| (p.key.clone(), p))
        .collect();
    for p in plan
        .properties
        .iter()
        .filter(|p| p.action == "create" && !p.conflict)
    {
        let domains: Vec<Uuid> = p
            .domains
            .iter()
            .map(|k| {
                real_class_ids
                    .get(k)
                    .copied()
                    .ok_or_else(|| terminal("plan_invalid", format!("unknown class key {k}")))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let ranges: Vec<Uuid> = p
            .ranges
            .iter()
            .map(|k| {
                real_class_ids
                    .get(k)
                    .copied()
                    .ok_or_else(|| terminal("plan_invalid", format!("unknown class key {k}")))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let ax = RelationAxioms::default();
        let id = ontonexus_store::ontology::create_relation_type(
            pool,
            kb_id,
            &p.key,
            &p.label,
            &p.temporal,
            ax,
            &p.description,
            &p.kind,
            &domains,
            &ranges,
            p.datatype.as_deref(),
            p.unit.as_deref(),
        )
        .await
        .map_err(fail_app)?;
        real_prop_ids.insert(p.key.clone(), id);
    }
    for p in plan
        .properties
        .iter()
        .filter(|p| matches!(p.action.as_str(), "create" | "update") && !p.conflict)
    {
        let Some(id) = real_prop_ids.get(&p.key).copied() else {
            return Err(terminal(
                "plan_invalid",
                format!("property {} has no resolved id", p.key),
            ));
        };
        let existing = existing_props.get(&p.key);
        let description = if p.description.is_empty() {
            existing.map(|e| e.description.clone()).unwrap_or_default()
        } else {
            p.description.clone()
        };
        let datatype = p
            .datatype
            .clone()
            .or_else(|| existing.and_then(|e| e.datatype.clone()));
        let unit = p
            .unit
            .clone()
            .or_else(|| existing.and_then(|e| e.unit.clone()));
        let domain_keys: Vec<String> =
            if p.domains.is_empty() && existing.is_some_and(|e| !e.domains.is_empty()) {
                existing.unwrap().domains.clone()
            } else {
                p.domains.clone()
            };
        let range_keys: Vec<String> =
            if p.ranges.is_empty() && existing.is_some_and(|e| !e.ranges.is_empty()) {
                existing.unwrap().ranges.clone()
            } else {
                p.ranges.clone()
            };
        let domains: Vec<Uuid> = domain_keys
            .iter()
            .map(|k| {
                real_class_ids
                    .get(k)
                    .copied()
                    .ok_or_else(|| terminal("plan_invalid", format!("unknown class key {k}")))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let ranges: Vec<Uuid> = range_keys
            .iter()
            .map(|k| {
                real_class_ids
                    .get(k)
                    .copied()
                    .ok_or_else(|| terminal("plan_invalid", format!("unknown class key {k}")))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let ax = if p.kind == "attribute" {
            RelationAxioms::default()
        } else {
            resolve_axioms(p, existing, &real_prop_ids).map_err(fail_app)?
        };
        let domains_opt = Some(domains.as_slice());
        let ranges_opt = if p.kind == "attribute" {
            None
        } else {
            Some(ranges.as_slice())
        };
        ontonexus_store::ontology::update_relation_type(
            pool,
            kb_id,
            id,
            &p.label,
            &p.temporal,
            ax,
            &description,
            datatype.as_deref(),
            unit.as_deref(),
            domains_opt,
            ranges_opt,
        )
        .await
        .map_err(fail_app)?;
        if p.kind == "relation" {
            let qkeys: Vec<String> =
                if p.qualifiers.is_empty() && existing.is_some_and(|e| !e.qualifiers.is_empty()) {
                    existing.unwrap().qualifiers.clone()
                } else {
                    p.qualifiers.clone()
                };
            let qids: Vec<Uuid> = qkeys
                .iter()
                .map(|k| {
                    real_prop_ids.get(k).copied().ok_or_else(|| {
                        terminal("plan_invalid", format!("unknown qualifier key {k}"))
                    })
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            ontonexus_store::ontology::set_relation_qualifiers(pool, kb_id, id, &qids)
                .await
                .map_err(fail_app)?;
        }
        if let Some(prov) = &p.prov {
            let record_type = if p.kind == "attribute" {
                "attribute_type"
            } else {
                "relation_type"
            };
            imports_store::save_record(
                pool,
                &imports_store::RecordMapWrite {
                    kb_id,
                    import_id,
                    resource_id: prov.meta.resource_id,
                    row_number: prov.row_number,
                    record_key: prov.record_key.clone(),
                    record_type: record_type.into(),
                    content_sha256: prov.content_sha256.clone(),
                    target_id: id,
                },
            )
            .await
            .map_err(fail_app)?;
        }
    }

    if !set_stage_checked(state, kb_id, import_id, job.id, "type_bindings").await? {
        return Ok(());
    }
    let has_committed = plan
        .classes
        .iter()
        .any(|c| matches!(c.action.as_str(), "create" | "update") && !c.conflict)
        || plan
            .properties
            .iter()
            .any(|p| matches!(p.action.as_str(), "create" | "update") && !p.conflict)
        || plan
            .entities
            .iter()
            .any(|e| !e.conflict && !e.explicit_provs.is_empty())
        || plan.facts.iter().any(|f| f.action == "create")
        || plan
            .rules
            .iter()
            .any(|r| matches!(r.action.as_str(), "create" | "update") && !r.conflict);
    if has_committed {
        let existing_bindings = ontonexus_store::type_bindings::bindings(pool, kb_id)
            .await
            .map_err(fail_app)?;
        let by_word: HashMap<String, ontonexus_store::type_bindings::Binding> = existing_bindings
            .into_iter()
            .map(|b| (b.kind_word.clone(), b))
            .collect();
        let mut used_types: BTreeSet<String> = BTreeSet::new();
        for ep in &plan.entities {
            if !ep.conflict {
                used_types.insert(ep.type_key.clone());
            }
        }
        for r in &plan.rules {
            if r.conflict {
                continue;
            }
            used_types.insert(r.subject_type_key.clone());
            if r.conclusion == "typing" {
                if let Some(tid) = r.conclude_type_id {
                    if let Some(ci) = plan.class_map.values().find(|c| c.id == tid) {
                        used_types.insert(ci.key.clone());
                    }
                }
            }
        }
        for type_key in used_types {
            let Some(class_id) = real_class_ids.get(&type_key).copied() else {
                continue;
            };
            let kind_word = ontonexus_store::type_bindings::normalize(&type_key);
            if let Some(existing) = by_word.get(&kind_word) {
                let same = existing.status == "bound" && existing.type_id == Some(class_id);
                if matches!(existing.decided_by.as_str(), "person" | "import") && same {
                    continue;
                }
                if matches!(existing.decided_by.as_str(), "person" | "import") && !same {
                    return Err(terminal(
                        "binding_write_blocked",
                        format!("type binding conflict for {kind_word}"),
                    ));
                }
            }
            let words = vec![type_key.clone()];
            let written = ontonexus_store::type_bindings::bind_import(
                pool,
                kb_id,
                &kind_word,
                &words,
                Some(class_id),
                "bound",
                &json!({"import": {"class_key": type_key}}),
            )
            .await
            .map_err(fail_app)?;
            if !written {
                return Err(terminal(
                    "binding_write_blocked",
                    format!("type binding write was blocked for {kind_word}"),
                ));
            }
        }
    }

    if !has_committed && import.source_id.is_none() {
        // All-duplicate zero-write run: no source, no docs, no entity/fact/rule writes.
        for stage in ["statements", "materialize", "rules", "reasoning"] {
            if !set_stage_checked(state, kb_id, import_id, job.id, stage).await? {
                return Ok(());
            }
        }
        let summary = if import.summary.is_object() {
            import.summary.clone()
        } else {
            json!({})
        };
        let completed = imports_store::mark_completed(
            pool,
            kb_id,
            import_id,
            job.id,
            summary.clone(),
            &plan.fact_inputs,
        )
        .await
        .map_err(fail_app)?;
        if completed {
            let _ = ontonexus_store::audit::record_opt(
                pool,
                Some(kb_id),
                import.imported_by,
                "dataset.import.committed",
                "dataset_import",
                Some(import_id),
                json!({
                    "mapping_sha": import.mapping_sha,
                    "source_id": Value::Null,
                    "summary": summary,
                }),
            )
            .await;
            state.emit_source(kb_id);
            state.emit_graph(kb_id);
            state.emit_review(kb_id);
        }
        return Ok(());
    }

    if !set_stage_checked(state, kb_id, import_id, job.id, "statements").await? {
        return Ok(());
    }
    let source_name = format!("结构化导入 · {}", import.name);
    let source_id = imports_store::ensure_source(pool, kb_id, import_id, &source_name)
        .await
        .map_err(fail_app)?;
    let source = ontonexus_store::sources::get(pool, source_id)
        .await
        .map_err(fail_app)?;

    // Entity assurance (all planned entities; deterministic helpers).
    let mut entity_ids: HashMap<(String, String), Uuid> = HashMap::new();
    for ep in &plan.entities {
        if ep.conflict {
            continue;
        }
        let Some(type_id) = real_class_ids.get(&ep.type_key).copied() else {
            return Err(terminal(
                "plan_invalid",
                format!("entity type key {} is unresolved", ep.type_key),
            ));
        };
        let (entity_id, _action) = ontonexus_store::resolution::ensure_import_entity(
            pool,
            kb_id,
            type_id,
            &ep.type_key,
            &ep.name,
            &ep.aliases,
        )
        .await
        .map_err(fail_app)?;
        entity_ids.insert((ep.name.clone(), ep.type_key.clone()), entity_id);
        for prov in &ep.explicit_provs {
            imports_store::save_record(
                pool,
                &imports_store::RecordMapWrite {
                    kb_id,
                    import_id,
                    resource_id: prov.meta.resource_id,
                    row_number: prov.row_number,
                    record_key: prov.record_key.clone(),
                    record_type: "entity".into(),
                    content_sha256: prov.content_sha256.clone(),
                    target_id: entity_id,
                },
            )
            .await
            .map_err(fail_app)?;
        }
    }
    // Entity-only resource checkpoints.
    for r in resources.iter().filter(|r| !r.ignored) {
        if r.role.as_deref() != Some("entities") {
            continue;
        }
        let count = plan
            .entities
            .iter()
            .flat_map(|e| e.explicit_provs.iter())
            .filter(|p| p.meta.resource_id == r.id)
            .count();
        let batch_index = if count == 0 {
            Value::Null
        } else {
            json!(((count - 1) / st::MAX_STATEMENT_ITEMS) as i64)
        };
        let now = chrono::Utc::now().to_rfc3339();
        let checkpoint = json!({
            "batch_index": batch_index,
            "record_counts": {"entity": count},
            "updated_at": now,
        });
        let stats = json!({
            "records_committed": count,
            "records_duplicate_skipped": plan.resource_duplicate.get(&r.id).copied().unwrap_or(0),
        });
        imports_store::set_resource_progress(pool, import_id, r.id, "done", checkpoint, stats)
            .await
            .map_err(fail_app)?;
    }

    // Statement resource batches.
    for r in resources.iter().filter(|r| !r.ignored) {
        if !matches!(
            r.role.as_deref(),
            Some("relation_facts" | "attribute_facts")
        ) {
            continue;
        }
        let facts: Vec<&FactPlan> = plan
            .facts
            .iter()
            .filter(|f| f.action == "create" && f.prov.meta.resource_id == r.id)
            .collect();
        if facts.is_empty() {
            imports_store::mark_resource_status(pool, import_id, r.id, "done", None)
                .await
                .map_err(fail_app)?;
            continue;
        }
        let last_committed = r.checkpoint.get("batch_index").and_then(Value::as_i64);
        let batches = compile_resource_batches(import_id, r.id, &facts).map_err(|e| match e {
            BatchError::Prov {
                prov,
                code,
                message,
            } => {
                let _ = prov;
                terminal(code, message)
            }
            BatchError::At { code, message, .. } => terminal(code, message),
        })?;
        let mut cumulative: BTreeMap<String, i64> = r
            .checkpoint
            .get("record_counts")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_i64().map(|n| (k.clone(), n)))
                    .collect()
            })
            .unwrap_or_default();
        for batch in batches {
            if last_committed.is_some_and(|last| batch.index as i64 <= last) {
                continue;
            }
            if !imports_store::is_import_active(pool, kb_id, import_id, job.id)
                .await
                .map_err(fail_app)?
            {
                return Ok(());
            }
            let compact = serde_json::to_vec(&batch.payload)
                .map_err(|e| terminal("internal_import_invariant", e.to_string()))?;
            let (body, content) =
                crate::statements_push::validate_payload(&compact).map_err(|e| {
                    terminal(
                        "internal_import_invariant",
                        format!("statements payload validation failed: {e}"),
                    )
                })?;
            let external_id = body.external_id.trim().to_string();
            if external_id != batch.external_id {
                return Err(terminal(
                    "internal_import_invariant",
                    "compiled batch external_id drifted",
                ));
            }
            let external_key = crate::pushed_keys::pushed_key(&source, &external_id);
            let filename = format!("{external_id}.json");
            let content = content.ok_or_else(|| {
                terminal(
                    "internal_import_invariant",
                    "statements payload was tombstoned",
                )
            })?;
            let outcome = crate::statements_push::ingest_for_import(
                state,
                kb_id,
                source_id,
                &external_key,
                &filename,
                "application/json",
                content.as_bytes(),
                None,
            )
            .await
            .map_err(|e| {
                let msg = format!("{e:#}");
                let invalid_code = e.downcast_ref::<AppError>().and_then(|err| match err {
                    AppError::Invalid { code, .. } => Some(*code),
                    _ => None,
                });
                if invalid_code == Some("import_evidence_deleted")
                    || msg.contains("import_evidence_deleted")
                {
                    terminal("import_evidence_deleted", msg)
                } else if msg.contains("statements payload validation failed") {
                    terminal("internal_import_invariant", msg)
                } else {
                    e
                }
            })?;
            let doc_id = outcome.document_id;
            let doc = ontonexus_store::documents::get(pool, doc_id)
                .await
                .map_err(fail_app)?;
            if doc.deleted_at.is_some() || doc.purged_at.is_some() {
                return Err(terminal(
                    "import_evidence_deleted",
                    "import batch document was deleted or purged",
                ));
            }
            if doc.status != "ready" || doc.chunk_count == 0 {
                crate::pipeline::process_import_statements_document(state, doc_id).await?;
            }
            let doc = ontonexus_store::documents::get(pool, doc_id)
                .await
                .map_err(fail_app)?;
            if doc.deleted_at.is_some() || doc.purged_at.is_some() {
                return Err(terminal(
                    "import_evidence_deleted",
                    "import batch document was deleted or purged",
                ));
            }
            let unextracted = ontonexus_store::documents::chunks_for_extraction(pool, doc_id)
                .await
                .map_err(fail_app)?;
            if doc.graph_status != "done" || !unextracted.is_empty() {
                crate::extraction::extract_import_document(state, doc_id, Proposer::default())
                    .await?;
            }
            let doc = ontonexus_store::documents::get(pool, doc_id)
                .await
                .map_err(fail_app)?;
            if doc.deleted_at.is_some() || doc.purged_at.is_some() {
                return Err(terminal(
                    "import_evidence_deleted",
                    "import batch document was deleted or purged",
                ));
            }
            crate::time_resolution::resolve_import_document(state, doc_id).await?;
            for &fi in &batch.fact_indices {
                let fact = facts[fi];
                let Some(subject_id) = entity_ids
                    .get(&(fact.subject_name.clone(), fact.subject_type_key.clone()))
                    .copied()
                else {
                    return Err(terminal(
                        "internal_import_invariant",
                        "batch fact subject entity is missing",
                    ));
                };
                let object_id = if fact.role == st::Role::RelationFacts {
                    let obj = fact.object_name.clone().unwrap_or_default();
                    let ot = fact.object_type_key.clone().unwrap_or_default();
                    Some(entity_ids.get(&(obj, ot)).copied().ok_or_else(|| {
                        terminal(
                            "internal_import_invariant",
                            "batch fact object entity is missing",
                        )
                    })?)
                } else {
                    None
                };
                let object_value = if fact.role == st::Role::AttributeFacts {
                    Some(json!({"value": fact.value_text.clone().unwrap_or_default()}))
                } else {
                    None
                };
                let open_id = imports_store::find_open_fact_for_batch_document(
                    pool,
                    kb_id,
                    doc_id,
                    subject_id,
                    fact.phrase.trim(),
                    object_id,
                    object_value.as_ref(),
                )
                .await
                .map_err(fail_app)?
                .ok_or_else(|| {
                    terminal(
                        "internal_import_invariant",
                        "imported batch record did not resolve to a live open fact",
                    )
                })?;
                imports_store::save_record_with_document(
                    pool,
                    Some((doc_id, &doc.sha256)),
                    correction.as_ref(),
                    &imports_store::RecordMapWrite {
                        kb_id,
                        import_id,
                        resource_id: fact.prov.meta.resource_id,
                        row_number: fact.prov.row_number,
                        record_key: fact.prov.record_key.clone(),
                        record_type: fact.record_type.clone(),
                        content_sha256: fact.prov.content_sha256.clone(),
                        target_id: open_id,
                    },
                )
                .await
                .map_err(fail_app)?;
                let c = cumulative.entry(fact.record_type.clone()).or_insert(0);
                *c += 1;
            }
            let now = chrono::Utc::now().to_rfc3339();
            let checkpoint = json!({
                "batch_index": batch.index as i64,
                "record_counts": cumulative,
                "updated_at": now,
            });
            let committed: i64 = cumulative.values().sum();
            let stats = json!({
                "records_committed": committed,
                "records_duplicate_skipped": plan
                    .resource_duplicate
                    .get(&r.id)
                    .copied()
                    .unwrap_or(0),
            });
            imports_store::set_resource_progress(
                pool, import_id, r.id, "running", checkpoint, stats,
            )
            .await
            .map_err(fail_app)?;
            state.emit_document(kb_id, doc_id);
        }
        imports_store::mark_resource_status(pool, import_id, r.id, "done", None)
            .await
            .map_err(fail_app)?;
    }

    // ---- Stage 4: phrase bindings + materialize ----
    if !set_stage_checked(state, kb_id, import_id, job.id, "materialize").await? {
        return Ok(());
    }
    let current_bindings = ontonexus_store::phrase_bindings::bindings(pool, kb_id)
        .await
        .map_err(fail_app)?;
    let mut binding_map: HashMap<
        (String, Option<Uuid>, Option<Uuid>, bool),
        ontonexus_store::phrase_bindings::Binding,
    > = HashMap::new();
    for b in current_bindings {
        binding_map.insert(b.key(), b);
    }
    for p in &plan.phrases {
        if p.action.starts_with("conflict") {
            return Err(terminal(
                "binding_write_blocked",
                format!("phrase binding conflict for {}", p.phrase),
            ));
        }
        let Some(subject_type_id) = real_class_ids.get(&p.subject_type_key).copied() else {
            return Err(terminal(
                "plan_invalid",
                "phrase subject class is unresolved",
            ));
        };
        let object_type_id = if p.object_is_value {
            None
        } else {
            let key = p.object_type_key.as_deref().unwrap_or_default();
            Some(
                real_class_ids
                    .get(key)
                    .copied()
                    .ok_or_else(|| terminal("plan_invalid", "phrase object class is unresolved"))?,
            )
        };
        let Some(relation_type_id) = real_prop_ids.get(&p.relation_key).copied() else {
            return Err(terminal(
                "plan_invalid",
                format!("phrase property {} is unresolved", p.relation_key),
            ));
        };
        let lookup_key = (
            p.phrase.clone(),
            Some(subject_type_id),
            object_type_id,
            p.object_is_value,
        );
        let existing = binding_map.get(&lookup_key);
        let same = |b: &ontonexus_store::phrase_bindings::Binding| {
            b.status == "bound"
                && b.relation_type_id == Some(relation_type_id)
                && b.direction.as_deref() == Some(p.direction.as_str())
                && b.marks.as_deref() == p.marks.as_deref()
        };
        if let Some(b) = existing {
            if matches!(b.decided_by.as_str(), "person" | "import") {
                if same(b) {
                    continue;
                }
                return Err(terminal(
                    "binding_write_blocked",
                    format!("existing {} phrase binding differs", b.decided_by),
                ));
            }
        }
        let sig = ontonexus_store::phrase_bindings::PhraseSignature {
            phrase: p.phrase.clone(),
            subject_type_id: Some(subject_type_id),
            subject_type_key: None,
            object_type_id,
            object_type_key: None,
            object_is_value: p.object_is_value,
            count: p.records as i64,
            examples: Vec::new(),
            quotes: Vec::new(),
            example_statement_ids: Vec::new(),
        };
        let votes = json!({
            "import": {
                "property_key": p.relation_key,
                "direction": p.direction,
                "marks": p.marks,
            }
        });
        let written = ontonexus_store::phrase_bindings::decide(
            pool,
            kb_id,
            &sig,
            ontonexus_store::phrase_bindings::Decision {
                relation_type_id: Some(relation_type_id),
                direction: Some(p.direction.as_str()),
                status: "bound",
                votes: &votes,
                decided_by: "import",
                basis: None,
                marks: p.marks.as_deref(),
                marks_asked: false,
            },
        )
        .await
        .map_err(fail_app)?;
        if !written {
            return Err(terminal(
                "binding_write_blocked",
                format!("phrase binding write was blocked for {}", p.phrase),
            ));
        }
    }
    ontonexus_store::materialize::materialize(pool, kb_id)
        .await
        .map_err(fail_app)?;
    let expected_typed = stored_validation
        .pointer("/summary/expected/typed_statements")
        .and_then(Value::as_u64)
        .unwrap_or(0) as i64;
    let actual_typed = imports_store::count_run_typed_statements(pool, source_id)
        .await
        .map_err(fail_app)?;
    if actual_typed != expected_typed {
        return Err(terminal(
            "typed_count_mismatch",
            format!("typed statements {actual_typed} != expected {expected_typed}"),
        ));
    }
    imports_store::link_fact_targets_to_typed(pool, import_id)
        .await
        .map_err(fail_app)?;
    let orphans = imports_store::import_orphan_fact_target_count(pool, kb_id, import_id, source_id)
        .await
        .map_err(fail_app)?;
    if orphans > 0 {
        return Err(terminal(
            "internal_import_invariant",
            format!("{orphans} import fact record_map rows have no live target/evidence"),
        ));
    }

    // ---- Stage 5: rules + reasoning ----
    if !set_stage_checked(state, kb_id, import_id, job.id, "rules").await? {
        return Ok(());
    }
    let class_id_to_key: HashMap<Uuid, String> = plan
        .class_map
        .values()
        .map(|c| (c.id, c.key.clone()))
        .collect();
    let prop_id_to_key: HashMap<Uuid, String> = plan
        .property_map
        .values()
        .map(|p| (p.id, p.key.clone()))
        .collect();
    let mut current_rules = ontonexus_store::business_rules::list_rule_definitions(pool, kb_id)
        .await
        .map_err(fail_app)?;
    for r in plan
        .rules
        .iter()
        .filter(|r| matches!(r.action.as_str(), "create" | "update") && !r.conflict)
    {
        let subject_type_id = real_class_ids
            .get(&r.subject_type_key)
            .copied()
            .ok_or_else(|| terminal("plan_invalid", "rule subject class is unresolved"))?;
        let map_pred = |preview_id: Uuid| -> anyhow::Result<Uuid> {
            let key = prop_id_to_key.get(&preview_id).ok_or_else(|| {
                terminal(
                    "plan_invalid",
                    format!("rule predicate {preview_id} is unresolved"),
                )
            })?;
            real_prop_ids
                .get(key)
                .copied()
                .ok_or_else(|| terminal("plan_invalid", format!("rule predicate {key} missing")))
        };
        let mapped_conditions: Vec<ontonexus_store::business_rules::ConditionInput> = r
            .conditions
            .iter()
            .map(|c| {
                Ok(ontonexus_store::business_rules::ConditionInput {
                    group: c.group,
                    predicate_id: map_pred(c.predicate_id)?,
                    op: c.op.clone(),
                    operand: c.operand.clone(),
                    side: c.side.clone(),
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let conclude_type_id = r
            .conclude_type_id
            .map(|id| {
                let key = class_id_to_key.get(&id).ok_or_else(|| {
                    terminal("plan_invalid", "rule conclusion class is unresolved")
                })?;
                real_class_ids
                    .get(key)
                    .copied()
                    .ok_or_else(|| terminal("plan_invalid", "rule conclusion class missing"))
            })
            .transpose()?;
        let conclude_predicate_id = r.conclude_predicate_id.map(map_pred).transpose()?;
        let conclusion_input = ontonexus_store::business_rules::ConclusionInput {
            kind: r.conclusion.clone(),
            type_id: conclude_type_id,
            predicate_id: conclude_predicate_id,
            value: r.conclude_value.clone(),
            expr: None,
            join_predicate_id: None,
        };
        let planned_def = ontonexus_store::business_rules::planned_rule_definition(
            subject_type_id,
            &r.conclusion,
            conclude_type_id,
            conclude_predicate_id,
            r.conclude_value.clone(),
            None,
            None,
            &mapped_conditions,
        );
        let existing = current_rules.iter().find(|x| x.name == r.name);
        let rule_id: Uuid = match r.action.as_str() {
            "create" => {
                if let Some(ex) = existing {
                    if ex.definition == planned_def {
                        let _ = ex.id;
                        continue;
                    }
                    return Err(terminal(
                        "rule_name_conflict",
                        format!(
                            "rule {} was created concurrently with a different definition",
                            r.name
                        ),
                    ));
                }
                let id = ontonexus_store::business_rules::create(
                    pool,
                    kb_id,
                    &r.name,
                    &r.description,
                    subject_type_id,
                    &r.conclusion,
                    conclude_type_id,
                    conclude_predicate_id,
                    r.conclude_value.clone(),
                    None,
                    None,
                    &mapped_conditions,
                )
                .await
                .map_err(fail_app)?;
                current_rules.push(ontonexus_store::business_rules::StoredRuleDefinition {
                    id,
                    name: r.name.clone(),
                    description: r.description.clone(),
                    subject_type_id,
                    conclusion: r.conclusion.clone(),
                    conclude_type_id,
                    conclude_predicate_id,
                    conclude_value: r.conclude_value.clone(),
                    conclude_expr: None,
                    join_predicate_id: None,
                    enabled: true,
                    version_id: None,
                    conditions: mapped_conditions.clone(),
                    definition: planned_def.clone(),
                });
                id
            }
            "update" => {
                let rule_id = existing
                    .map(|e| e.id)
                    .or(r.existing_id)
                    .ok_or_else(|| terminal("plan_invalid", "rule update target missing"))?;
                if existing.is_some_and(|e| e.definition == planned_def) {
                    continue;
                }
                ontonexus_store::business_rules::update(
                    pool,
                    kb_id,
                    rule_id,
                    None,
                    Some(&r.description),
                    Some(true),
                    Some(&mapped_conditions),
                    Some(&conclusion_input),
                )
                .await
                .map_err(fail_app)?;
                if let Some(slot) = current_rules.iter_mut().find(|x| x.id == rule_id) {
                    slot.definition = planned_def.clone();
                    slot.description = r.description.clone();
                    slot.conditions = mapped_conditions.clone();
                } else {
                    current_rules.push(ontonexus_store::business_rules::StoredRuleDefinition {
                        id: rule_id,
                        name: r.name.clone(),
                        description: r.description.clone(),
                        subject_type_id,
                        conclusion: r.conclusion.clone(),
                        conclude_type_id,
                        conclude_predicate_id,
                        conclude_value: r.conclude_value.clone(),
                        conclude_expr: None,
                        join_predicate_id: None,
                        enabled: true,
                        version_id: None,
                        conditions: mapped_conditions.clone(),
                        definition: planned_def.clone(),
                    });
                }
                rule_id
            }
            _ => continue,
        };
        imports_store::save_record(
            pool,
            &imports_store::RecordMapWrite {
                kb_id,
                import_id,
                resource_id: r.prov.meta.resource_id,
                row_number: r.prov.row_number,
                record_key: r.prov.record_key.clone(),
                record_type: "rule".into(),
                content_sha256: r.prov.content_sha256.clone(),
                target_id: rule_id,
            },
        )
        .await
        .map_err(fail_app)?;
    }

    if !set_stage_checked(state, kb_id, import_id, job.id, "reasoning").await? {
        return Ok(());
    }
    let report = ontonexus_store::reasoning::materialize(pool, kb_id)
        .await
        .map_err(fail_app)?;
    let rules_list = ontonexus_store::business_rules::list(pool, kb_id)
        .await
        .map_err(fail_app)?;
    let derived_by_name: HashMap<String, i64> = rules_list
        .iter()
        .filter_map(|r| {
            Some((
                r.get("name")?.as_str()?.to_string(),
                r.get("derived_count")?.as_i64()?,
            ))
        })
        .collect();
    let mut per_rule = Map::new();
    if let Some(expected_rules) = stored_validation.get("rules").and_then(Value::as_array) {
        for item in expected_rules {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let expected = item
                .get("expected_matches")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let actual = derived_by_name.get(&name).copied().ok_or_else(|| {
                terminal(
                    "rule_preview_mismatch",
                    format!("previewed rule {name} is missing after commit"),
                )
            })?;
            if actual != expected {
                return Err(terminal(
                    "rule_preview_mismatch",
                    format!("rule {name} derived count {actual} != expected {expected}"),
                ));
            }
            per_rule.insert(name, json!(actual));
        }
    }
    let mut summary = if import.summary.is_object() {
        import.summary.clone()
    } else {
        json!({})
    };
    if let Some(obj) = summary.as_object_mut() {
        obj.insert("rules".into(), json!(report.attribute_rules));
        obj.insert("hits".into(), json!(report.rule_hits));
        obj.insert("capped".into(), json!(report.rule_capped));
        obj.insert("inserted".into(), json!(report.inserted));
        obj.insert("invalidated".into(), json!(report.invalidated));
        obj.insert("rounds".into(), json!(report.rule_rounds));
        obj.insert("rounds_capped".into(), json!(report.rule_rounds_capped));
        obj.insert("per_rule".into(), Value::Object(per_rule));
    }
    for r in resources.iter().filter(|r| !r.ignored) {
        if !matches!(
            r.role.as_deref(),
            Some("relation_facts" | "attribute_facts" | "entities")
        ) {
            imports_store::mark_resource_status(pool, import_id, r.id, "done", None)
                .await
                .map_err(fail_app)?;
        }
    }
    let completed = imports_store::mark_completed(
        pool,
        kb_id,
        import_id,
        job.id,
        summary.clone(),
        &plan.fact_inputs,
    )
    .await
    .map_err(fail_app)?;
    if completed {
        let _ = ontonexus_store::audit::record_opt(
            pool,
            Some(kb_id),
            import.imported_by,
            "dataset.import.committed",
            "dataset_import",
            Some(import_id),
            json!({
                "mapping_sha": import.mapping_sha,
                "source_id": source_id,
                "summary": summary,
            }),
        )
        .await;
        state.emit_source(kb_id);
        state.emit_graph(kb_id);
        state.emit_review(kb_id);
    }
    Ok(())
}
