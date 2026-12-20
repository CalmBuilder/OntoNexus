//! Retrospective plan review in an isolated test DB. No patient-facing endpoint.
use super::*;
use ontonexus_store::virtual_profiles::rehab::{Observation, OBSERVATION};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
use tower::ServiceExt;

const SCENARIO: &str = "protected_mobility_v1";
const SOURCE: &str = "b6c2e966a897003b9115bc9458db82e8733abd073e6ec43aaf42ec42377d84f3";
const GOLD: &str = "c9e92f89fcee567e3f4671ea0bca30d3d55886729389804e852ae0e9844e5ddc";
const INPUT: &str = "3b61864199d3e0d97238fe90967b760c6ae24e26807d5bb6c6ac2af0ee951319";
const FIELDS: [&str; 6] = [
    "older_adult",
    "walking_aids_insufficient",
    "propulsion_strength",
    "propulsion_cognition",
    "right_unloaded_order",
    "home_clearance",
];

fn pinned(file: &Path, hash: &str) -> anyhow::Result<Vec<u8>> {
    let bytes = fs::read(file)?;
    anyhow::ensure!(
        Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
            == hash,
        "unrecognized evidence"
    );
    Ok(bytes)
}

async fn prepare(mut s: Setup) -> anyhow::Result<(Setup, Value, Value)> {
    let mut attributes =
        vec![json!({"key":"draft","label":"Review only","datatype":"text","domains":["sample"]})];
    let mut facts = vec![];
    let mut fields = vec![];
    for k in FIELDS {
        fields.push(json!({"source":k,"target":k,"kind":"boolean","unit":"bool","target_unit":"bool","sample":"missing"}));
        attributes
            .push(json!({"key":k,"label":k,"datatype":"bool","unit":"bool","domains":["sample"]}));
        facts.push(json!({"record_id":k,"subject":"mapping-example","subject_type":"sample","attribute":k,"value":false,"phrase":format!("Mapping for {k}")}));
    }
    s.admin(json!({"command":"define","scenario":SCENARIO,"domain":"care","purpose":"activity","fields":fields}),S::OK).await?;
    s.profile = s
        .admin(json!({"command":"create","scenario":SCENARIO}), S::OK)
        .await?;
    let mut rules = vec![];
    // Test the existing restriction separately from general candidate scope.
    for (name, conditions) in [
        ("manual_mobility_review", &FIELDS[..4]),
        ("right_loaded_gait", &FIELDS[4..5]),
        ("respect_unloaded_order", &FIELDS[4..5]),
        ("home_access_confirmed", &FIELDS[5..]),
    ] {
        let tests:Vec<_>=conditions.iter().map(|k|json!({"predicate":k,"op":"in","operand":[name!="right_loaded_gait"],"group":0})).collect();
        rules.push(
            json!({"rule_key":name,"name":name,"subject_type":"sample","conditions":tests,
 "conclusion":{"kind":"attribute","predicate":"draft","value":format!("review_only_{name}")}}),
        );
    }
    let bundle = json!({"classes":[{"key":"sample","label":"Sample"}],"attributes":attributes,"entities":[{"name":"mapping-example","type_key":"sample"}],"attribute_facts":facts,"business_rules":rules});
    let ctx = &s.ctx;
    let id = super::same_library::import(&s, &bundle).await?;
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let scope = format!("virtual:{SCENARIO}");
    let context = json!({"import_id":id,"purpose":"activity","scope":scope});
    let (status, list) = knowledge_call(
        ctx,
        &format!("reviews?import_id={id}&purpose=activity&scope={scope}"),
        None,
    )
    .await?;
    assert_eq!(status, S::OK);
    assert_eq!(list["total"], 10);
    let mut required = vec![];
    let (mut units, mut effects, mut links, mut hashes) =
        (json!({}), json!({}), json!({}), json!({}));
    let mut review = Value::Null;
    for i in list["items"].as_array().unwrap() {
        let h = i["target_sha256"].as_str().unwrap();
        let t = &i["target"];
        let (code,res)=knowledge_call(ctx,"reviews",Some(json!({"context":context,"decision":"approved","target_sha256":h,"reason":"SIM retrospective mapping only"}))).await?;
        assert_eq!(code, S::OK);
        if t["kind"] == "rule" {
            required.push(format!("rule:{}", t["rule"].as_str().unwrap()));
            let name = t["name"].as_str().unwrap();
            hashes[name] = json!(h);
            if name == "respect_unloaded_order" {
                effects[h] = json!("prohibit");
            } else {
                effects[h] = json!("support");
                links[h] = json!([]);
            }
            review = res["id"].clone();
        } else {
            required.push(format!("attribute_fact:{}", t["fact"].as_str().unwrap()));
            units[t["predicate"].as_str().unwrap()] = json!("bool");
        }
    }
    links[hashes["right_loaded_gait"].as_str().unwrap()] =
        json!([hashes["respect_unloaded_order"]]);
    let policy = json!({"purpose":"activity","scope":scope,"required":required,"signoff":"SIM protected mobility review only",
 "decision":{"schema":"candidates.v1","units":units,"effects":effects,"constraints":links}});
    let (code, _) = knowledge_call(ctx, "policies", Some(policy)).await?;
    assert_eq!(code, S::OK);
    let (_, draft) = knowledge_call(ctx, "snapshots", Some(json!({"context":context}))).await?;
    let (code, ready) = snapshot_action(ctx, &draft, "publish").await?;
    assert_eq!(code, S::OK, "{ready}");
    Ok((s, ready, review))
}

async fn restricted(
    ctx: &Ctx,
    kb: Uuid,
    route: &str,
    cmd: Value,
    ok: bool,
) -> anyhow::Result<Value> {
    let req = Request::post(format!(
        "/api/v1/kbs/{kb}/virtual-profiles/decisions{route}"
    ))
    .header(header::AUTHORIZATION, format!("Bearer {}", ctx.session))
    .header(header::CONTENT_TYPE, "application/json")
    .body(Body::from(cmd.to_string()))?;
    let response = ctx.app.clone().oneshot(req).await?;
    if ok {
        assert_eq!(response.status(), S::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    } else {
        assert!(matches!(
            response.status(),
            S::FORBIDDEN | S::NOT_FOUND | S::CONFLICT
        ));
    }
    let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024).await?;
    let out: Value = serde_json::from_slice(&bytes)?;
    if !ok {
        assert!(
            out.get("report").is_none()
                && out.get("body").is_none()
                && !out.to_string().contains("manual_mobility_review")
        );
    }
    Ok(out)
}

#[tokio::test]
#[ignore = "requires pinned public source, pre-run review and disposable local DB"]
async fn protected_mobility_acceptance() -> anyhow::Result<()> {
    let url = std::env::var("ONTONEXUS_DATABASE_URL")?;
    let target = url.rsplit('@').next().unwrap_or_default();
    anyhow::ensure!(target.starts_with("127.0.0.1:") && target.ends_with("/rehab_test"));
    let root = std::path::PathBuf::from(std::env::var("ONTONEXUS_REHAB_EVIDENCE")?);
    pinned(&root.join("PMC12426970.xml"), SOURCE)?;
    pinned(
        &root.join("review.json"),
        "669b2021c4dabe411f6ff46c5f827abe224f123b6fff8d05ab7b5b3c72617346",
    )?;
    let labels = pinned(&root.join("expected.json"), GOLD)?;
    let fields = serde_json::from_slice(&pinned(&root.join("observations.json"), INPUT)?)?;
    let (s, ready, review) = prepare(Setup::new().await?.unwrap()).await?;
    let snapshot: Value = sqlx::query_scalar(
        "SELECT to_jsonb(s) FROM knowledge_snapshots s WHERE kb_id=$1 AND id=$2",
    )
    .bind(s.ctx.kb)
    .bind(serde_json::from_value::<Uuid>(ready["id"].clone())?)
    .fetch_one(&s.ctx.pool)
    .await?;
    let dir = root.join(s.ctx.kb.to_string());
    fs::create_dir(&dir)?;
    eprintln!("evidence directory {}", s.ctx.kb);
    let save = |file: &str, value: &Value| -> anyhow::Result<()> {
        fs::write(dir.join(file), serde_json::to_vec(value)?)?;
        Ok(())
    };
    save("snapshot.json", &snapshot)?;
    save("subject.json", &s.profile)?;
    // Bind the pre-run review to the new identifiers before issuing any execution request.
    let checker =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/bench/protected_mobility.py");
    let run_check = |mode: &str, pin: &str| -> anyhow::Result<String> {
        let output = std::process::Command::new("python3")
            .arg("-B")
            .arg(&checker)
            .arg(mode)
            .arg(&dir)
            .arg(pin)
            .env_remove("ONTONEXUS_DATABASE_URL")
            .output()?;
        anyhow::ensure!(
            output.status.success(),
            "offline {mode} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    };
    let pin = run_check("freeze", "")?;
    anyhow::ensure!(pin.len() == 64);
    eprintln!("pre-execution workbook {pin}");
    let obs = Observation {
        kb: s.ctx.kb,
        actor: s.ctx.user,
        subject: serde_json::from_value(s.profile["subject_id"].clone())?,
        version: serde_json::from_value(s.profile["profile_version"].clone())?,
        snapshot: serde_json::from_value(ready["id"].clone())?,
        fields,
        source: INPUT.into(),
    };
    let c = OBSERVATION
        .scope(obs, Case::published(s, ready, review))
        .await?;
    let ctx = &c.s.ctx;
    let seen = c.review(c.preview.clone(), S::OK).await?;
    let report = &seen["report"];
    save("preview.json", &seen)?;
    run_check("compare", &pin)?;
    assert_eq!(report["decision"]["benchmark"]["source_sha256"], INPUT);
    let gold: Value = serde_json::from_slice(&labels)?;
    assert_eq!(gold["source_sha256"], SOURCE);
    let items = report["decision"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    for (name, expected) in gold["items"].as_object().unwrap() {
        let item = items.iter().find(|i| i["name"] == *name).unwrap();
        assert_eq!(item["verdict"], expected["verdict"]);
        assert_eq!(item["capped"], 0);
    }
    assert_eq!(report["candidates"].as_array().unwrap().len(), 1);
    assert_eq!(report["candidates"][0]["name"], "manual_mobility_review");
    assert_eq!(report["limits"].as_array().unwrap().len(), 1);
    assert_eq!(report["missing"].as_array().unwrap().len(), 1);
    assert_eq!(report["limits"][0]["name"], "respect_unloaded_order");
    assert_eq!(report["missing"][0]["field"], "home_clearance");
    assert_eq!(report["missing"][0]["issue"], "missing_value");
    let candidate = |key: &str| items.iter().find(|i| i["name"] == key).unwrap()["subject"].clone();
    assert_eq!(
        report["limits"][0]["candidate"],
        candidate("right_loaded_gait")
    );
    assert_eq!(
        report["missing"][0]["candidate"],
        candidate("home_access_confirmed")
    );
    assert_eq!(
        report["candidates"][0]["conclusion"]["value"],
        "review_only_manual_mobility_review"
    );
    assert_eq!(seen["body"]["items"], report["candidates"]);
    assert_eq!(seen["can_approve"], true);
    let stored: Value = sqlx::query_scalar(
        "SELECT report FROM virtual_decision_reports WHERE kb_id=$1 AND run_id=$2 AND report_sha256=$3",
    )
    .bind(ctx.kb)
    .bind(serde_json::from_value::<Uuid>(report["run_id"].clone())?)
    .bind(seen["report_sha256"].as_str().unwrap())
    .fetch_one(&ctx.pool).await?;
    assert_eq!(&stored, report);
    save("readback.json", &stored)?;
    let get = json!({"command":"report","run_id":report["run_id"]});
    assert_eq!(
        restricted(ctx, ctx.kb, "", get.clone(), true).await?["report"],
        stored
    );
    let other = Uuid::now_v7();
    sqlx::query("INSERT INTO knowledge_bases(id,workspace_id,name,kind) VALUES($1,$2,'isolated control','knowledge')").bind(other).bind(ctx.ws).execute(&ctx.pool).await?;
    restricted(ctx, other, "", get.clone(), false).await?;
    let receipt = c
        .review(c.sign(&seen, "approved", "verified"), S::OK)
        .await?;
    save("simulation.json", &receipt)?;
    c.owner(c.publish(&receipt), S::OK).await?;
    let delivery = restricted(ctx, ctx.kb, "/reviews", c.delivery(&receipt), true).await?;
    assert_eq!(delivery["body"], seen["body"]);
    assert_eq!(delivery["body"]["simulation"], true);
    assert_eq!(
        ontonexus_ingest::structured::canonical_sha256(&delivery["body"]),
        seen["body_sha256"]
    );
    save("delivery.json", &delivery)?;
    restricted(ctx, other, "/reviews", c.delivery(&receipt), false).await?;
    let hg = c.s.issue("history", 300).await?["grant_version"].clone();
    let history = json!({"command":"history","run_id":report["run_id"],"history_grant":hg});
    save(
        "grants.json",
        &json!({"read":report["read_grant"],"execute":report["execute_grant"],
      "review_read":c.preview["read_grant"],"review":c.preview["review_grant"],
      "publish":c.publish_grant,"history":hg}),
    )?;
    let replay = restricted(ctx, ctx.kb, "", history.clone(), true).await?;
    assert_eq!(replay["report"], stored);
    save("history.json", &replay)?;
    restricted(ctx, other, "", history.clone(), false).await?;
    check_public_channels(&c, &seen, &receipt, &hg, "manual_mobility_review").await?;
    let locked = lock_revocation(&c.s, c.publish_grant.clone()).await?;
    tokio::try_join!(
        c.owner(c.delivery(&receipt), S::CONFLICT),
        commit_revocation_after_wait(&c.s, locked)
    )?;
    let denied = c.owner(c.delivery(&receipt), S::FORBIDDEN).await?;
    assert!(denied.get("body").is_none());
    c.s.admin(
        json!({"command":"revoke","grant_version":report["read_grant"]}),
        S::OK,
    )
    .await?;
    call(ctx, &ctx.session, history, S::FORBIDDEN).await?;
    call(ctx, &ctx.session, get, S::FORBIDDEN).await?;
    call(
        ctx,
        &ctx.session,
        json!({"command":"execute","run_id":report["run_id"]}),
        S::FORBIDDEN,
    )
    .await?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM virtual_decision_reports WHERE kb_id=$1")
            .bind(ctx.kb)
            .fetch_one(&ctx.pool)
            .await?;
    assert_eq!(count, 1);
    eprintln!("R9 run={} report={} body={} three matched, delivery and replay verified, cross-library, no-store, exports, MCP, concurrent revocation and retry checked",report["run_id"],seen["report_sha256"],seen["body_sha256"]);
    c.cleanup().await
}
