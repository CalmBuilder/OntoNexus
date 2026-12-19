//! Isolated sample rows only. Called after the transaction has checked access.
use super::catalog::{Feature, Projection};
use ontonexus_core::{profile_access::Binding, AppError, AppResult};
use sqlx::PgConnection;

pub(super) async fn load(c: &mut PgConnection, b: Binding<'_>) -> AppResult<Projection> {
    let rows = sqlx::query_as::<_, Feature>(
        "SELECT field_key,predicate_key,unit,kind,target_unit,raw_value,
         CASE WHEN unit=target_unit THEN raw_value
              ELSE to_jsonb((raw_value::text)::numeric * virtual_unit_factor(unit,target_unit)) END AS converted
         FROM virtual_profile_versions
         JOIN virtual_scoped_features USING(kb_id,scenario)
         WHERE kb_id=$1 AND subject_id=$2 AND profile_version=$3 AND purpose=$4
         ORDER BY field_key",
    )
    .bind(b.scope.kb)
    .bind(b.scope.subject)
    .bind(b.profile_version)
    .bind(b.scope.purpose)
    .fetch_all(c)
    .await?;
    if rows.is_empty() {
        return Err(AppError::Forbidden);
    }
    Ok(Projection(rows))
}
