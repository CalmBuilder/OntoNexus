//! The catalog describes allowed fields. Only the synthetic source supplies
//! values. A future real source needs a separate, explicitly authorized path.
use ontonexus_core::{AppError, AppResult};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgConnection;
use uuid::Uuid;

#[derive(Deserialize, serde::Serialize)]
#[serde(try_from = "String")]
pub struct Key(String);

impl TryFrom<String> for Key {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() <= 64
            && value.starts_with(|c: char| c.is_ascii_lowercase())
            && value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            Ok(Self(value))
        } else {
            Err("invalid catalog key")
        }
    }
}

impl Key {
    pub(super) fn name(&self) -> &str {
        &self.0
    }
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    source: Key,
    target: Key,
    unit: Key,
    sample: Sample,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<Key>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_unit: Option<Key>,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Sample {
    Zero,
    Low,
    High,
    Missing,
    Tenth,
    Half,
    Fraction,
    Yes,
    No,
    Idle,
    Running,
    Fault,
}

pub(super) async fn define(
    c: &mut PgConnection,
    kb: Uuid,
    actor: Uuid,
    scenario: Key,
    domain: Key,
    purpose: Key,
    fields: Vec<Mapping>,
) -> AppResult<Value> {
    crate::knowledge_reviews::check_admin(&mut *c, kb, actor).await?;
    let fields = json!(fields);
    let result = sqlx::query(
        "INSERT INTO virtual_field_templates(kb_id,scenario,domain,purpose,fields,created_by)
        VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING",
    )
    .bind(kb)
    .bind(scenario.name())
    .bind(domain.name())
    .bind(purpose.name())
    .bind(fields)
    .bind(actor)
    .execute(c)
    .await
    .map_err(
        |e| match e.as_database_error().and_then(|d| d.code()).as_deref() {
            Some("23514") => AppError::Validation(
                "Invalid template version, field type, sample, unit conversion or duplicate field"
                    .into(),
            ),
            _ => e.into(),
        },
    )?;
    if result.rows_affected() != 1 {
        return Err(AppError::Conflict("Template version already exists".into()));
    }
    Ok(json!({"scenario":scenario.name()}))
}

pub(super) async fn domain(c: &mut PgConnection, kb: Uuid, scenario: &Key) -> AppResult<String> {
    sqlx::query_scalar("SELECT domain FROM virtual_scoped_features WHERE kb_id=$2 AND scenario=$1")
        .bind(scenario.name())
        .bind(kb)
        .fetch_optional(c)
        .await?
        .ok_or_else(|| AppError::Validation("Unknown virtual scenario".into()))
}

pub(super) async fn same_domain(
    c: &mut PgConnection,
    kb: Uuid,
    subject: Uuid,
    version: Uuid,
    domain: &str,
) -> AppResult<()> {
    sqlx::query(
        "SELECT 1 FROM virtual_profile_versions JOIN virtual_scoped_features USING(kb_id,scenario)
         WHERE kb_id=$1 AND subject_id=$2 AND profile_version=$3 AND domain=$4",
    )
    .bind(kb)
    .bind(subject)
    .bind(version)
    .bind(domain)
    .fetch_optional(c)
    .await?
    .ok_or_else(|| AppError::Conflict("Stale or incompatible profile".into()))?;
    Ok(())
}

#[derive(sqlx::FromRow)]
pub(super) struct Feature {
    field_key: String,
    predicate_key: String,
    unit: Option<String>,
    kind: String,
    target_unit: String,
    raw_value: Option<Value>,
    converted: Option<Value>,
}

impl Feature {
    // Preserve the original read response. A quantity without a unit cannot
    // be used as a measurement and must never be silently converted to zero.
    fn value(&self) -> Value {
        match self.unit.as_deref() {
            Some(_) => json!(self.raw_value),
            None => Value::Null,
        }
    }
}

pub(crate) struct Measurement<'a> {
    pub source: &'a str,
    pub kind: &'a str,
    pub unit: Option<&'a str>,
    pub target_unit: &'a str,
    pub value: Option<&'a Value>,
    pub raw: Option<&'a Value>,
}

pub(super) struct Projection(pub(super) Vec<Feature>);

impl Projection {
    pub(super) fn read(&self) -> Value {
        Value::Object(
            self.0
                .iter()
                .map(|f| (f.field_key.clone(), f.value()))
                .collect(),
        )
    }
    pub(super) fn measurements(&self) -> std::collections::BTreeMap<&str, Measurement<'_>> {
        self.0
            .iter()
            .map(|f| {
                (
                    f.predicate_key.as_str(),
                    Measurement {
                        source: &f.field_key,
                        kind: &f.kind,
                        unit: f.unit.as_deref(),
                        target_unit: &f.target_unit,
                        value: f.converted.as_ref(),
                        raw: f.raw_value.as_ref(),
                    },
                )
            })
            .collect()
    }

    pub(super) fn field_count(&self) -> i32 {
        self.0.len() as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_measurements_are_distinct_from_zero() {
        let mut field = Feature {
            field_key: "reading".into(),
            predicate_key: "reading".into(),
            unit: None,
            kind: "integer".into(),
            target_unit: "min".into(),
            raw_value: Some(json!(12)),
            converted: None,
        };
        assert_eq!(field.value(), Value::Null);
        field.unit = Some("min".into());
        field.raw_value = None;
        assert_eq!(field.value(), Value::Null);
        field.raw_value = Some(json!(0));
        assert_eq!(field.value(), json!(0));
    }
}

#[cfg(feature = "uci287-bench")]
impl Projection {
    pub(super) fn bind_walk(&mut self, value: Value) -> AppResult<()> {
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
