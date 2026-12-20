//! Only linked by explicit benchmark features. No HTTP entry point.
use super::*;
#[cfg(feature = "uci287-bench")]
impl Projection {
    pub(in crate::virtual_profiles) fn bind_walk(&mut self, value: Value) -> AppResult<()> {
        let f = &mut self.0[0];
        if f.field_key != "uci287_duration"
            || f.predicate_key != "walk_minutes"
            || f.kind != "decimal"
            || f.unit.as_deref() != Some("min")
            || f.target_unit != "min"
            || f.raw_value.is_some()
            || f.converted.is_some()
        {
            return Err(AppError::Forbidden);
        }
        f.raw_value = Some(value.clone());
        f.converted = Some(value);
        Ok(())
    }
}

// Bound to one isolated benchmark execution. Never store observations in a
// shared template, accept them in an API, or override an existing sample.
#[cfg(feature = "rehab-bench")]
pub mod rehab {
    use super::*;
    use ontonexus_core::profile_access::Binding;
    use std::collections::BTreeMap;

    pub struct Observation {
        pub kb: Uuid,
        pub actor: Uuid,
        pub subject: Uuid,
        pub version: Uuid,
        pub snapshot: Uuid,
        pub fields: BTreeMap<String, Option<bool>>,
        pub source: String,
    }
    tokio::task_local! {pub static OBSERVATION:Observation;}
    pub(in crate::virtual_profiles) fn project(
        b: Binding<'_>,
        snapshot: Uuid,
        mut data: Projection,
    ) -> AppResult<(Projection, Option<Value>)> {
        let proof = OBSERVATION
            .try_with(|o| {
                if (
                    b.scope.kb,
                    b.scope.actor,
                    b.scope.subject,
                    b.profile_version,
                    b.scope.purpose,
                    snapshot,
                ) != (o.kb, o.actor, o.subject, o.version, "activity", o.snapshot)
                    || data.0.len() != o.fields.len()
                {
                    return Err(AppError::Forbidden);
                }
                for field in &mut data.0 {
                    if field.kind != "boolean"
                        || field.field_key != field.predicate_key
                        || field.unit.as_deref() != Some("bool")
                        || field.target_unit != "bool"
                        || field.raw_value.is_some()
                        || field.converted.is_some()
                    {
                        return Err(AppError::Forbidden);
                    }
                    let reading = o
                        .fields
                        .get(&field.field_key)
                        .ok_or(AppError::Forbidden)?
                        .map(Value::Bool);
                    field.raw_value = reading.clone();
                    field.converted = reading;
                }
                Ok(json!({"source_sha256":o.source,"purpose":"public_case_retrospective_only"}))
            })
            .ok()
            .transpose()?;
        Ok((data, proof))
    }
}

pub(in crate::virtual_profiles) fn project(
    b: ontonexus_core::profile_access::Binding<'_>,
    _snapshot: Uuid,
    data: Projection,
) -> AppResult<(Projection, Option<Value>)> {
    #[cfg(feature = "uci287-bench")]
    if let Some(proof) = crate::virtual_profiles::uci287::provenance() {
        #[cfg(feature = "rehab-bench")]
        if rehab::OBSERVATION.try_with(|_| ()).is_ok() {
            return Err(AppError::Forbidden);
        }
        return Ok((
            crate::virtual_profiles::uci287::project(b, data)?,
            Some(proof),
        ));
    }
    #[cfg(feature = "rehab-bench")]
    return rehab::project(b, _snapshot, data);
    #[cfg(not(feature = "rehab-bench"))]
    Ok((data, None))
}
