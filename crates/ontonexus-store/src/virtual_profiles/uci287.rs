//! Opt-in, task-local test input. No HTTP input, file reader or global fallback.
//! The caller creates a separate profile with a missing duration for every series.
use super::catalog::Projection;
use ontonexus_core::{profile_access::Binding, AppError, AppResult};
use serde_json::{json, Value};
use uuid::Uuid;

pub struct Observation {
    pub kb: Uuid,
    pub subject: Uuid,
    pub version: Uuid,
    pub actor: Uuid,
    pub samples: u64,
    pub prefix: bool,
    pub source_sha256: String,
}

tokio::task_local! { pub static OBSERVATION: Observation; }

pub(super) fn project(b: Binding<'_>, mut data: Projection) -> AppResult<Projection> {
    if let Ok(result) = OBSERVATION.try_with(|o| {
        if (
            b.scope.kb,
            b.scope.subject,
            b.profile_version,
            b.scope.actor,
            b.scope.purpose,
        ) != (o.kb, o.subject, o.version, o.actor, "activity")
            || !(1..4492800).contains(&o.samples)
            || data.0.len() != 1
        {
            return Err(AppError::Forbidden);
        }
        // Nine decimal places keep JSON and JSONB digests stable, well below one sample.
        let minutes = (o.samples as f64 / 3120.0 * 1e9).round() / 1e9;
        data.bind_walk(json!(minutes))
    }) {
        result?;
    }
    Ok(data)
}

pub(super) fn provenance() -> Option<Value> {
    OBSERVATION
        .try_with(|o| {
            json!({"dataset":"doi:10.24432/C56P5J","source_sha256":o.source_sha256,
        "label":4,"hz":52,"samples":o.samples,"prefix":o.prefix,"purpose":"offline_engineering_only"})
        })
        .ok()
}
