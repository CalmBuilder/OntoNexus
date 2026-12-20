//! Shared statements-payload validation + import-mode ingest helper.

use crate::state::AppState;
use chrono::{DateTime, Utc};
use ontonexus_core::AppError;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(crate) const STATEMENTS_MAX_BYTES: usize = 64 * 1024;
pub(crate) const STATEMENTS_MAX_ITEMS: usize = 200;
const STATEMENTS_ENVELOPE: [&str; 6] = ["external_id", "doc_time", "deleted", "e", "s", "n"];

#[derive(Clone, Deserialize)]
pub(crate) struct StatementsBody {
    pub external_id: String,
    #[serde(default)]
    pub doc_time: Option<DateTime<Utc>>,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub e: Value,
    #[serde(default)]
    pub s: Value,
    #[serde(default)]
    pub n: Value,
}

/// Same validation/serialization as the HTTP statements push endpoint.
pub(crate) fn validate_payload(raw: &[u8]) -> Result<(StatementsBody, Option<String>), String> {
    if raw.len() > STATEMENTS_MAX_BYTES {
        return Err(format!(
            "payload is {} bytes; the limit is {STATEMENTS_MAX_BYTES}",
            raw.len()
        ));
    }
    let value: Value =
        serde_json::from_slice(raw).map_err(|e| format!("Invalid JSON payload: {e}"))?;
    let Some(map) = value.as_object() else {
        return Err("the payload must be a JSON object".into());
    };
    if let Some(extra) = map
        .keys()
        .find(|k| !STATEMENTS_ENVELOPE.contains(&k.as_str()))
    {
        return Err(format!(
            "unknown key {extra:?}: the contract has no slot for it (allowed: external_id, doc_time, deleted, e, s, n)"
        ));
    }
    let body: StatementsBody =
        serde_json::from_value(value).map_err(|e| format!("Invalid payload: {e}"))?;
    if body.external_id.trim().is_empty() {
        return Err("external_id is required".into());
    }
    if body.deleted {
        return Ok((body, None));
    }
    let arrays = [("e", &body.e), ("s", &body.s), ("n", &body.n)];
    for (key, v) in arrays {
        if !v.is_array() {
            return Err(format!("{key} must be an array"));
        }
    }
    let statements = body.s.as_array().expect("checked above");
    if statements.is_empty() {
        return Err("s must hold at least one statement".into());
    }
    if statements.len() > STATEMENTS_MAX_ITEMS {
        return Err(format!(
            "{} statements; the limit is {STATEMENTS_MAX_ITEMS} per push",
            statements.len()
        ));
    }
    for (i, item) in statements.iter().enumerate() {
        let Some(arr) = item.as_array() else {
            return Err(format!("s[{i}] must be an array of eight slots"));
        };
        if arr.len() != 8 {
            return Err(format!(
                "s[{i}] has {} slots; the contract has eight",
                arr.len()
            ));
        }
        if !arr[0].is_null() {
            return Err(format!(
                "s[{i}][0] (quote) must be null: the item is its own evidence"
            ));
        }
        if !arr[5].is_null() && !arr[5].is_object() {
            return Err(format!("s[{i}][5] (qualifiers) must be an object or null"));
        }
    }
    for (i, item) in body.n.as_array().expect("checked above").iter().enumerate() {
        let Some(arr) = item.as_array() else {
            return Err(format!("n[{i}] must be an array"));
        };
        if arr.len() > 2 && !arr[2].is_null() {
            return Err(format!("n[{i}][2] (quote) must be null"));
        }
    }
    let mut stored = serde_json::Map::new();
    stored.insert("external_id".into(), json!(body.external_id.trim()));
    if let Some(at) = body.doc_time {
        stored.insert("doc_time".into(), json!(at));
    }
    stored.insert("e".into(), body.e.clone());
    stored.insert("s".into(), body.s.clone());
    stored.insert("n".into(), body.n.clone());
    let content = serde_json::to_string_pretty(&Value::Object(stored))
        .map_err(|e| format!("cannot serialise the contract: {e}"))?;
    let parsed = ontonexus_extract::open::parse_open_response(&content)
        .map_err(|e| format!("the contract does not parse: {e}"))?;
    if parsed.skipped > 0 {
        return Err(format!(
            "{} item(s) are malformed for the contract (e: [name, kind, named]; s: [null, subject, phrase, object, value, qualifiers, when, ended]; n: [entity, name, null])",
            parsed.skipped
        ));
    }
    if parsed.statements.is_empty() {
        return Err("no statement survived parsing".into());
    }
    let listed: std::collections::HashSet<String> = parsed
        .entities
        .iter()
        .map(|e| crate::extraction_open::name_key(&e.name))
        .collect();
    for (i, st) in parsed.statements.iter().enumerate() {
        if !listed.contains(&crate::extraction_open::name_key(&st.subject)) {
            return Err(format!(
                "s[{i}][1] (subject) {:?} is not a thing listed in e",
                st.subject
            ));
        }
    }
    for (i, n) in parsed.names.iter().enumerate() {
        if !listed.contains(&crate::extraction_open::name_key(&n.entity)) {
            return Err(format!(
                "n[{i}][0] (entity) {:?} is not a thing listed in e",
                n.entity
            ));
        }
    }
    Ok((body, Some(content)))
}

fn sha_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) struct ImportIngestOutcome {
    pub document_id: Uuid,
}

/// Import-mode ingest: same identity/versioning semantics without enqueuing jobs or
/// resurrecting soft-deleted/purged evidence.
#[expect(
    clippy::too_many_arguments,
    reason = "Keep the import source identity separate from the uploaded content and metadata"
)]
pub(crate) async fn ingest_for_import(
    state: &AppState,
    kb_id: Uuid,
    source_id: Uuid,
    external_key: &str,
    filename: &str,
    mime: &str,
    content: &[u8],
    doc_time: Option<DateTime<Utc>>,
) -> anyhow::Result<ImportIngestOutcome> {
    if content.is_empty() {
        return Err(
            AppError::invalid("internal_import_invariant", "empty statements content").into(),
        );
    }
    let sha256 = sha_hex(content);
    if let Some(doc) =
        ontonexus_store::documents::find_by_external_key(&state.pool, source_id, external_key)
            .await?
    {
        if doc.deleted_at.is_some() || doc.purged_at.is_some() {
            return Err(AppError::invalid(
                "import_evidence_deleted",
                "matching import batch document was deleted or purged",
            )
            .into());
        }
        if doc.sha256 == sha256 {
            return Ok(ImportIngestOutcome {
                document_id: doc.id,
            });
        }
        state
            .blob
            .put(&sha256, content)
            .await
            .map_err(AppError::Other)?;
        ontonexus_store::documents::replace_content_for_import(
            &state.pool,
            doc.id,
            filename,
            mime,
            content.len() as i64,
            &sha256,
            doc_time,
        )
        .await?;
        return Ok(ImportIngestOutcome {
            document_id: doc.id,
        });
    }
    state
        .blob
        .put(&sha256, content)
        .await
        .map_err(AppError::Other)?;
    let doc = ontonexus_store::documents::create_with_version_and_processing_for_import(
        &state.pool,
        kb_id,
        filename,
        mime,
        content.len() as i64,
        &sha256,
        Some(source_id),
        doc_time,
        Some(external_key),
    )
    .await?;
    Ok(ImportIngestOutcome {
        document_id: doc.id,
    })
}
