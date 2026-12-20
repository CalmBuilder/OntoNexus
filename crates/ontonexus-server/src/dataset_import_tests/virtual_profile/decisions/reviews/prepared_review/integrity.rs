use super::*;
use ontonexus_store::business_rules::{self, ConclusionInput, ConditionInput};

fn command(index: usize) -> Value {
    let pack: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/kangyang/review/walking-v2.json"
    )))
    .unwrap();
    json!({"command":"prepare_review","pack":pack,"rule_id":pack["rules"][index]["id"],"from":"2020-01-01T00:00:00Z","until":"2099-01-01T00:00:00Z"})
}

async fn upload(s: &Setup, bundle: &Value, valid: bool) -> anyhow::Result<String> {
    let id = s
        .ctx
        .upload(
            "review",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec_pretty(bundle)?)],
        )
        .await?;
    let preview = s.ctx.preview(&id).await?;
    assert_eq!(
        preview["validation"]["valid"], valid,
        "{}",
        preview["validation"]["issue_summary"]
    );
    if valid {
        s.ctx.commit(&id).await?;
    } else {
        assert_eq!(
            preview["validation"]["issue_summary"]["by_code"]["review_package_mismatch"],
            1
        );
    }
    Ok(id)
}

#[tokio::test]
async fn altered_and_foreign_bundles_fail_preview() -> anyhow::Result<()> {
    let Some(s) = Setup::new().await? else {
        return Ok(());
    };
    let out = s.admin(command(5), S::OK).await?;
    let bundle = &out["bundle"];
    let other = Setup::new().await?.unwrap();
    upload(&other, bundle, false).await?;
    other.cleanup().await?;
    for change in [
        "condition",
        "exception",
        "action",
        "until",
        "marker",
        "locator",
        "removed",
        "digest",
    ] {
        let mut copy = bundle.clone();
        let r = &mut copy["business_rules"][0];
        match change {
            "condition" => r["conditions"][0]["operand"] = json!([false]),
            "exception" => {
                r["conditions"].as_array_mut().unwrap().pop();
            }
            "marker" => r["conclusion"]["value"] = json!("ordinary"),
            "removed" => {
                copy.as_object_mut().unwrap().remove("business_rules");
            }
            "locator" => copy["attribute_facts"][0]["evidence"]["locator"] = json!("modified"),
            _ => {
                let mut meta = out["meta"].clone();
                match change {
                    "action" => meta["rule"]["action"] = json!("hold"),
                    "until" => meta["until"] = json!("2098-01-01T00:00:00Z"),
                    _ => meta["pack_sha256"] = json!("0".repeat(64)),
                }
                r["conclusion"]["value"] = json!(format!("review-only.v1:{meta}"));
            }
        }
        upload(&s, &copy, false).await?;
        eprintln!("rejected {change}");
    }
    let id = upload(&s, bundle, true).await?;
    let ctx = &s.ctx;
    // Simulate an existing import from before receipt registration.
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    sqlx::query("DELETE FROM review_package_receipts WHERE kb_id=$1")
        .bind(ctx.kb)
        .execute(&ctx.pool)
        .await?;
    let path = format!("reviews?import_id={id}&purpose=activity&scope=virtual:legacy_v1");
    let (_, legacy) = knowledge_call(ctx, &path, None).await?;
    let old = legacy["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["target"]["kind"] == "rule")
        .unwrap();
    assert_eq!(old["state"], "inactive");
    let (code,_)=knowledge_call(ctx,"reviews",Some(json!({"context":{"import_id":id,"purpose":"activity","scope":"virtual:legacy_v1"},"decision":"approved","target_sha256":old["target_sha256"],"reason":"must be refused"}))).await?;
    assert_eq!(code, S::CONFLICT);
    s.admin(command(5), S::OK).await?;
    let (_, restored) = knowledge_call(ctx, &path, None).await?;
    let new = restored["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["target"]["kind"] == "rule")
        .unwrap();
    assert_eq!(new["state"], "pending");
    assert_ne!(old["target_sha256"], new["target_sha256"]);
    s.cleanup().await
}

#[tokio::test]
async fn mixed_policy_and_reapproval() -> anyhow::Result<()> {
    for mode in [
        "hold",
        "review",
        "prohibit",
        "exception",
        "missing",
        "future",
        "expired",
        "outside",
    ] {
        mixed(mode, None).await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable mixed review browser fixture"]
async fn seed_mixed_browser() -> anyhow::Result<()> {
    let url = std::env::var("ONTONEXUS_DATABASE_URL")?;
    let target = url.rsplit('@').next().unwrap_or_default();
    anyhow::ensure!(target.starts_with("127.0.0.1:") && target.ends_with("/virtual_browser_test"));
    let password = std::env::var("VIRTUAL_TEST_PASSWORD")?;
    anyhow::ensure!(password.len() >= 24);
    mixed("expired", Some(&password)).await
}

async fn mixed(mode: &str, browser_password: Option<&str>) -> anyhow::Result<()> {
    let Some(mut s) = Setup::new().await? else {
        return Ok(());
    };
    let mut cmd = command(if mode == "hold" { 1 } else { 5 });
    match mode {
        "future" => cmd["from"] = json!("2098-01-01T00:00:00Z"),
        "expired" => cmd["until"] = json!("2021-01-01T00:00:00Z"),
        _ => (),
    }
    let mut out = s.admin(cmd.clone(), S::OK).await?;
    for f in out["fields"].as_array_mut().unwrap() {
        let key = f["source"].as_str().unwrap();
        f["sample"] = json!(if key.starts_with("except_") {
            match mode {
                "missing" => "missing",
                "exception" => "yes",
                _ => "no",
            }
        } else if mode == "outside" && key.starts_with("window_") {
            "no"
        } else {
            "yes"
        });
    }
    s.admin(json!({"command":"define","scenario":"mixed_v1","domain":"care","purpose":"activity","fields":out["fields"]}),S::OK).await?;
    s.profile = s
        .admin(json!({"command":"create","scenario":"mixed_v1"}), S::OK)
        .await?;
    let id = upload(&s, &out["bundle"], true).await?;
    let ctx = &s.ctx;
    let (rule, subject, result): (Uuid, Uuid, Uuid) = sqlx::query_as(
        "SELECT id,subject_type_id,conclude_predicate_id FROM attribute_rules WHERE kb_id=$1",
    )
    .bind(ctx.kb)
    .fetch_one(&ctx.pool)
    .await?;
    let age = sqlx::query_scalar(
        "SELECT id FROM relation_types WHERE kb_id=$1 AND key='age_at_least_65'",
    )
    .bind(ctx.kb)
    .fetch_one(&ctx.pool)
    .await?;
    let tag = Uuid::now_v7();
    sqlx::query("INSERT INTO relation_types(id,kb_id,key,label,kind,datatype) VALUES($1,$2,'demo_tag','Demo','attribute','text')").bind(tag).bind(ctx.kb).execute(&ctx.pool).await?;
    for name in ["A", "B"] {
        business_rules::create(
            &ctx.pool,
            ctx.kb,
            name,
            "",
            subject,
            "attribute",
            None,
            Some(tag),
            Some(json!(name)),
            None,
            None,
            &[ConditionInput {
                group: 0,
                predicate_id: age,
                op: "in".into(),
                operand: Some(json!([true])),
                side: "x".into(),
            }],
        )
        .await?;
    }
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let scope = "virtual:mixed_v1";
    let context = json!({"import_id":id,"purpose":"activity","scope":scope});
    let path = format!("reviews?import_id={id}&purpose=activity&scope={scope}");
    let (_, list) = knowledge_call(ctx, &path, None).await?;
    let mut required = vec![];
    let mut units = json!({});
    let mut effects = json!({});
    let mut names = json!({});
    let mut review = Value::Null;
    for item in list["items"].as_array().unwrap() {
        let sha = item["target_sha256"].as_str().unwrap();
        let t = &item["target"];
        let (code,res)=knowledge_call(ctx,"reviews",Some(json!({"context":context,"decision":"approved","target_sha256":sha,"reason":"synthetic guard check"}))).await?;
        assert_eq!(code, S::OK, "{res}");
        if t["kind"] == "rule" {
            required.push(format!("rule:{}", t["rule"].as_str().unwrap()));
            if t["rule"] == json!(rule) {
                assert!(t["prepared_rule_sha256"].is_string());
                effects[sha] = json!(if mode == "prohibit" {
                    "prohibit"
                } else {
                    "review"
                });
                names["guard"] = json!(sha);
                review = res["id"].clone();
            } else {
                effects[sha] = json!("support");
                names[t["name"].as_str().unwrap()] = json!(sha);
            }
        } else {
            required.push(format!("attribute_fact:{}", t["fact"].as_str().unwrap()));
            units[t["predicate"].as_str().unwrap()] = t["unit"].clone();
        }
    }
    let policy = json!({"purpose":"activity","scope":scope,"required":required,"signoff":"isolated review only","decision":{"schema":"candidates.v1","units":units,"effects":effects,"constraints":{(names["A"].as_str().unwrap()):[names["guard"]],(names["B"].as_str().unwrap()):[]}}});
    let (code, res) = knowledge_call(ctx, "policies", Some(policy)).await?;
    assert_eq!(code, S::OK, "{res}");
    let (_, draft) = knowledge_call(ctx, "snapshots", Some(json!({"context":context}))).await?;
    let (code, ready) = snapshot_action(ctx, &draft, "publish").await?;
    assert_eq!(code, S::OK, "{draft} {ready}");
    let c = Case::published(s, ready, review).await?;
    let seen = c.review(c.preview.clone(), S::OK).await?;
    let report = &seen["report"];
    let rows = &report["decision"]["items"];
    let effect = match mode {
        "hold" | "prohibit" => "exclude",
        "missing" => "needs_data",
        _ => "needs_review",
    };
    assert_eq!(rows[0]["name"], "A");
    assert_eq!(rows[0]["verdict"], effect);
    let check = &rows[0]["checks"][1];
    assert_eq!(check["review_only"]["effect"], effect);
    assert_eq!(
        check["review_only"]["reason"],
        if mode == "prohibit" { "review" } else { mode }
    );
    assert_ne!(check["status"], "not_triggered");
    assert_eq!(report["limits"].as_array().unwrap().len(), 1);
    assert_eq!(report["limits"][0]["rule"], json!(rule));
    assert_eq!(rows[1]["verdict"], "allow");
    assert_eq!(report["candidates"].as_array().unwrap().len(), 1);
    assert_eq!(report["candidates"][0]["name"], "B");
    eprintln!(
        "mixed {mode}: A={effect} B=allow run={} sha={}",
        report["run_id"], seen["report_sha256"]
    );
    if mode == "review" {
        let ctx = &c.s.ctx;
        let conclusion = |value: Value| ConclusionInput {
            kind: "attribute".into(),
            type_id: None,
            predicate_id: Some(result),
            value: Some(value),
            expr: None,
            join_predicate_id: None,
        };
        for value in [json!("ordinary"), json!("review-only.v1:{}")] {
            let error = business_rules::update(
                &ctx.pool,
                ctx.kb,
                rule,
                None,
                None,
                None,
                None,
                Some(&conclusion(value)),
            )
            .await
            .unwrap_err();
            assert!(matches!(error, ontonexus_core::AppError::Conflict(_)));
        }
        let altered = [ConditionInput {
            group: 0,
            predicate_id: age,
            op: "in".into(),
            operand: Some(json!([false])),
            side: "x".into(),
        }];
        let error = business_rules::update(
            &ctx.pool,
            ctx.kb,
            rule,
            None,
            None,
            None,
            Some(&altered),
            None,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, ontonexus_core::AppError::Conflict(_)));
        c.review(c.preview.clone(), S::OK).await?;
        cmd["until"] = json!("2097-01-01T00:00:00Z");
        let revised = c.s.admin(cmd, S::OK).await?;
        let value = revised["bundle"]["business_rules"][0]["conclusion"]["value"].clone();
        business_rules::update(
            &ctx.pool,
            ctx.kb,
            rule,
            None,
            None,
            None,
            None,
            Some(&conclusion(value)),
        )
        .await?;
        c.review(c.preview.clone(), S::CONFLICT).await?;
        let (_, new) = knowledge_call(ctx, &path, None).await?;
        let changed = new["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["target"]["rule"] == json!(rule))
            .unwrap();
        assert_eq!(changed["state"], "pending");
        assert_ne!(changed["target_sha256"], names["guard"]);
    }
    if let Some(password) = browser_password {
        let ctx = &c.s.ctx;
        sqlx::query("UPDATE users SET email='owner@example.test',password_hash=$1,is_admin=false WHERE id=$2")
              .bind(crate::auth::hash_password(password)?).bind(ctx.user).execute(&ctx.pool).await?;
        sqlx::query("INSERT INTO memberships(user_id,workspace_id,role) VALUES($1,$2,'admin')")
            .bind(ctx.user)
            .bind(ctx.ws)
            .execute(&ctx.pool)
            .await?;
        sqlx::query("UPDATE kb_members SET role='admin' WHERE kb_id=$1 AND user_id=$2")
            .bind(ctx.kb)
            .bind(ctx.user)
            .execute(&ctx.pool)
            .await?;
        eprintln!("BROWSER_KB={}", ctx.kb);
        return Ok(());
    }
    if mode == "expired" {
        let signed = c
            .review(c.sign(&seen, "approved", "verified"), S::OK)
            .await?;
        c.owner(c.publish(&signed), S::OK).await?;
        let delivered = c.owner(c.delivery(&signed), S::OK).await?;
        assert_eq!(delivered["body"]["items"], report["candidates"]);
        assert!(!delivered["body"].to_string().contains("review-only.v1:"));
    }
    c.cleanup().await
}
