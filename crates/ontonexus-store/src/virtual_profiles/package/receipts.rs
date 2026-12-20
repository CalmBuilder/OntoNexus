//! Keep only digests of server output, never the user's source file or samples.
use super::*;
use ontonexus_ingest::structured::canonical_sha256;

pub(crate) async fn register(
    conn: &mut PgConnection,
    kb: Uuid,
    actor: Uuid,
    out: &Value,
) -> AppResult<()> {
    let bundle = &out["bundle"];
    let rules: Vec<_> = bundle["business_rules"]
        .as_array()
        .ok_or_else(conflict)?
        .iter()
        .map(canonical_sha256)
        .collect();
    sqlx::query(
        "INSERT INTO review_package_receipts(kb_id,bundle_sha256,rule_sha256,prepared_by)
        SELECT $1,$2,unnest($3::text[]),$4 ON CONFLICT DO NOTHING",
    )
    .bind(kb)
    .bind(canonical_sha256(bundle))
    .bind(rules)
    .bind(actor)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn prepared_bundle(pool: &PgPool, kb: Uuid, bytes: &[u8]) -> AppResult<bool> {
    let Ok(bundle) = serde_json::from_slice::<Value>(bytes) else {
        return Ok(false);
    };
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM review_package_receipts WHERE kb_id=$1 AND bundle_sha256=$2)",
    )
    .bind(kb)
    .bind(canonical_sha256(&bundle))
    .fetch_one(pool)
    .await?)
}

pub fn marked(value: &Value) -> bool {
    value.as_str().is_some_and(|v| v.starts_with(PREFIX))
}

// Invert the importer's UUID resolution for the exact version used by the
// evaluator. Do not rely on client metadata or the editable current rule alone.
pub(crate) async fn verify(
    conn: &mut PgConnection,
    kb: Uuid,
    rule: Uuid,
    d: &Value,
) -> AppResult<String> {
    let value = &d["conclude_value"];
    let raw = value
        .as_str()
        .and_then(|v| v.strip_prefix(PREFIX))
        .ok_or_else(conflict)?;
    let meta: Value = serde_json::from_str(raw).map_err(|_| conflict())?;
    if d["conclusion"] != "attribute"
        || !d["conclude_type_id"].is_null()
        || !d["conclude_expr"].is_null()
        || !d["join_predicate_id"].is_null()
    {
        return Err(conflict());
    }
    let id = |v: &Value| serde_json::from_value::<Uuid>(v.clone()).map_err(|_| conflict());
    let rows = d["conditions"].as_array().ok_or_else(conflict)?;
    let mut predicates = vec![id(&d["conclude_predicate_id"])?];
    for row in rows {
        predicates.push(id(&row["predicate_id"])?);
    }
    let keys: BTreeMap<Uuid, String> =
        sqlx::query_as("SELECT id,key FROM relation_types WHERE kb_id=$1 AND id=ANY($2)")
            .bind(kb)
            .bind(&predicates)
            .fetch_all(&mut *conn)
            .await?
            .into_iter()
            .collect();
    let (subject, name, description): (String, String, String) = sqlx::query_as(
        "SELECT st.key,r.name,r.description FROM attribute_rules r
         JOIN entity_types st ON st.kb_id=r.kb_id AND st.id=r.subject_type_id
         WHERE r.kb_id=$1 AND r.id=$2 AND st.id=$3",
    )
    .bind(kb)
    .bind(rule)
    .bind(id(&d["subject_type_id"])?)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(conflict)?;
    let mut conditions = vec![];
    for (n, row) in rows.iter().enumerate() {
        if row["side"] != "x" || row["seq"] != n {
            return Err(conflict());
        }
        conditions.push(json!({"group":row["group"],"predicate":keys.get(&predicates[n+1]),"op":row["op"],"operand":row["operand"]}));
    }
    let digest = canonical_sha256(&json!({"rule_key":meta["rule"]["id"],"name":name,
        "description":description,"subject_type":subject,"conditions":conditions,
        "conclusion":{"kind":d["conclusion"],"predicate":keys.get(&predicates[0]),"value":value}}));
    sqlx::query_scalar(
        "SELECT rule_sha256 FROM review_package_receipts WHERE kb_id=$1 AND rule_sha256=$2 LIMIT 1",
    )
    .bind(kb)
    .bind(digest)
    .fetch_optional(conn)
    .await?
    .ok_or_else(conflict)
}
