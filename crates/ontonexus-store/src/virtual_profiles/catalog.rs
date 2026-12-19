//! The catalog describes allowed fields. Only the synthetic source supplies
//! values. A future real source needs a separate, explicitly authorized path.
use ontonexus_core::{AppError, AppResult};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgConnection;
use uuid::Uuid;

#[derive(Deserialize)]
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

pub(super) async fn domain(c: &mut PgConnection, scenario: &Key) -> AppResult<String> {
    sqlx::query_scalar("SELECT domain FROM virtual_profile_scenarios WHERE scenario=$1")
        .bind(scenario.name())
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
        "SELECT 1 FROM virtual_profile_versions JOIN virtual_profile_scenarios USING(scenario)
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
    unit: Option<String>,
    quantity: Option<i64>,
}

impl Feature {
    // Preserve the original read response. A quantity without a unit cannot
    // be used as a measurement and must never be silently converted to zero.
    fn value(&self) -> Value {
        match self.unit.as_deref() {
            Some(_) => json!(self.quantity),
            None => Value::Null,
        }
    }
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
    pub(super) fn measurements(
        &self,
    ) -> std::collections::BTreeMap<&str, (Option<&str>, Option<i64>)> {
        self.0
            .iter()
            .map(|f| (f.field_key.as_str(), (f.unit.as_deref(), f.quantity)))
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
            unit: None,
            quantity: Some(12),
        };
        assert_eq!(field.value(), Value::Null);
        field.unit = Some("min".into());
        field.quantity = None;
        assert_eq!(field.value(), Value::Null);
        field.quantity = Some(0);
        assert_eq!(field.value(), json!(0));
    }
}
