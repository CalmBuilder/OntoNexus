use super::*;
use ontonexus_store::virtual_profiles::rehab::{Observation, OBSERVATION};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[tokio::test]
#[ignore = "isolated public case retrospective only"]
async fn public_cases_through_release() -> anyhow::Result<()> {
    let url = std::env::var("ONTONEXUS_DATABASE_URL")?;
    let target = url.rsplit('@').next().unwrap_or_default();
    anyhow::ensure!(target.starts_with("127.0.0.1:") && target.ends_with("/rehab_test"));
    let pack: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/kangyang/review/walking-v2.json"
    )))?;
    let raw = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ontonexus-reason/tests/rehab/new_cases.json"
    ));
    let gold = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ontonexus-reason/tests/rehab/new_reference.json"
    ));
    assert_eq!(
        Sha256::digest(raw)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        "ccd649b0374297a9d9a9f7692544ebdabe7bb1cec30858fa782b89b4810fabcb"
    );
    assert_eq!(
        Sha256::digest(gold)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        "8c9b6bad82c7d83e8f80c4ff41766f59152847dc510a43c12988dc726e30c2a9"
    );
    let rows: Vec<Value> = serde_json::from_slice(raw)?;
    let refs: Vec<Value> = serde_json::from_slice(gold)?;
    assert_eq!(rows.len(), refs.len());
    for (n, x) in rows.iter().enumerate() {
        let s = Setup::new().await?.unwrap();
        let r = pack["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == x["target"])
            .unwrap();
        let out=s.admin(json!({"command":"prepare_review","pack":pack,"rule_id":r["id"],"from":"2020-01-01T00:00:00Z","until":"2099-01-01T00:00:00Z"}),S::OK).await?;
        let (s, ready, review) = release_prepared(s, r, &out, "public_rehab_v1").await?;
        let obs = &x["evidence"];
        let age = pack["minimum_age"].as_u64().unwrap();
        let mut fields = BTreeMap::from([
            (
                format!("age_at_least_{age}"),
                obs["age"].as_u64().map(|a| a >= age),
            ),
            (
                format!("window_{}", r["window"].as_str().unwrap()),
                obs["window"].as_str().map(|w| r["window"] == w),
            ),
        ]);
        for (k, v) in r["when"].as_object().unwrap() {
            fields.insert(
                format!("is_{k}_{}", v.as_str().unwrap()),
                obs[k].as_str().map(|s| v == s),
            );
        }
        for k in r["unless"].as_object().unwrap().keys() {
            fields.insert(
                format!("except_{k}"),
                match obs[k].as_str() {
                    Some("yes") => Some(true),
                    Some("no") => Some(false),
                    _ => None,
                },
            );
        }
        let source = ontonexus_ingest::structured::canonical_sha256(x);
        let input = Observation {
            kb: s.ctx.kb,
            actor: s.ctx.user,
            subject: serde_json::from_value(s.profile["subject_id"].clone())?,
            version: serde_json::from_value(s.profile["profile_version"].clone())?,
            snapshot: serde_json::from_value(ready["id"].clone())?,
            fields,
            source: source.clone(),
        };
        let c = OBSERVATION
            .scope(input, Case::published(s, ready.clone(), review))
            .await?;
        let seen = c.review(c.preview.clone(), S::OK).await?;
        let report = &seen["report"];
        assert_eq!(report["decision"]["benchmark"]["source_sha256"], source);
        let row = &report["decision"]["items"][0];
        assert_eq!(row["verdict"], "needs_data");
        let check = &row["checks"][0];
        assert_eq!(check["review_only"]["meta"], out["meta"]);
        assert_eq!(check["review_only"]["reason"], "missing");
        let missing: Vec<_> = check["readings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|reading| reading["valid"] == false)
            .map(|reading| {
                reading["field"]
                    .as_str()
                    .unwrap()
                    .strip_prefix("except_")
                    .unwrap()
            })
            .collect();
        let reference = &refs[n];
        assert_eq!(x["case"], reference["case"]);
        assert_eq!(x["target"], reference["target"]);
        assert_eq!(json!(missing), reference["not_supplied"]);
        assert_eq!(report["candidates"], json!([]));
        c.review(c.sign(&seen, "approved", "verified"), S::CONFLICT)
            .await?;
        let receipt = c
            .review(c.sign(&seen, "returned", "missing_input"), S::OK)
            .await?;
        c.owner(c.publish(&receipt), S::FORBIDDEN).await?;
        let ctx = &c.s.ctx;
        let stored:Value=sqlx::query_scalar("SELECT report FROM virtual_decision_reports WHERE kb_id=$1 AND run_id=$2 AND report_sha256=$3")
            .bind(ctx.kb).bind(serde_json::from_value::<Uuid>(report["run_id"].clone())?).bind(seen["report_sha256"].as_str().unwrap()).fetch_one(&ctx.pool).await?;
        assert_eq!(stored, *report);
        let get = json!({"command":"report","run_id":report["run_id"]});
        assert_eq!(
            call(ctx, &ctx.session, get.clone(), S::OK).await?["report"],
            *report
        );
        c.s.admin(
            json!({"command":"revoke","grant_version":report["read_grant"]}),
            S::OK,
        )
        .await?;
        call(ctx, &ctx.session, get, S::FORBIDDEN).await?;
        eprintln!("verified public row={} target={} missing={:?} snapshot={} run={} report={} returned=1 delivery=0 revoked=403",n+1,r["id"],missing,ready["snapshot_sha256"],report["run_id"],seen["report_sha256"]);
        c.cleanup().await?;
    }
    Ok(())
}
