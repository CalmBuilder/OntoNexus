use super::*;

#[tokio::test]
async fn prepared_review_import_to_report() -> anyhow::Result<()> {
    let pack: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/kangyang/review/walking-v2.json"
    )))?;
    let rules = pack["rules"].as_array().unwrap();
    let normal = rules.iter().map(|r| {
        (
            r,
            if r["action"] == "hold" {
                "hold"
            } else {
                "review"
            },
        )
    });
    for (r, mode) in normal
        .chain(["missing", "exception", "expired", "future", "outside"].map(|m| (&rules[5], m)))
    {
        let Some(s) = Setup::new().await? else {
            return Ok(());
        };
        let mut cmd = json!({"command":"prepare_review","pack":pack,"rule_id":r["id"],"from":"2020-01-01T00:00:00Z","until":"2099-01-01T00:00:00Z"});
        match mode {
            "expired" => cmd["until"] = json!("2021-01-01T00:00:00Z"),
            "future" => cmd["from"] = json!("2098-01-01T00:00:00Z"),
            _ => (),
        }
        s.user(cmd.clone(), S::FORBIDDEN).await?;
        let mut out = s.admin(cmd, S::OK).await?;
        let scenario = "review_demo_v1";
        for f in out["fields"].as_array_mut().unwrap() {
            let k = f["source"].as_str().unwrap();
            f["sample"] = json!(if k.starts_with("except_") {
                match mode {
                    "missing" => "missing",
                    "exception" => "yes",
                    _ => "no",
                }
            } else if mode == "outside" && k.starts_with("window_") {
                "no"
            } else {
                "yes"
            });
        }
        let (s, ready, review) = release_prepared(s, r, &out, scenario).await?;
        let c = Case::published(s, ready, review).await?;
        let seen = c.review(c.preview.clone(), S::OK).await?;
        let row = &seen["report"]["decision"]["items"][0];
        let info = &row["checks"][0]["review_only"];
        assert_eq!(info["meta"], out["meta"], "{row}");
        assert_eq!(info["reason"], mode);
        assert_eq!(
            row["verdict"],
            match mode {
                "hold" => "exclude",
                "missing" => "needs_data",
                _ => "needs_review",
            }
        );
        assert_eq!(seen["report"]["candidates"], json!([]));
        assert_eq!(seen["can_approve"], false);
        c.review(c.sign(&seen, "approved", "verified"), S::CONFLICT)
            .await?;
        let receipt = c
            .review(c.sign(&seen, "returned", "check_evidence"), S::OK)
            .await?;
        c.owner(c.publish(&receipt), S::FORBIDDEN).await?;
        let hg = c.s.issue("history", 300).await?;
        let ctx = &c.s.ctx;
        let history = json!({"command":"history","run_id":c.preview["run_id"],"history_grant":hg["grant_version"]});
        call(ctx, &ctx.session, history, S::FORBIDDEN).await?;
        let replay = call(
            ctx,
            &ctx.session,
            json!({"command":"report","run_id":c.preview["run_id"]}),
            S::OK,
        )
        .await?;
        assert_eq!(replay["review_status"], receipt);
        assert_eq!(replay["report"], seen["report"]);
        eprintln!("verified {} {}", r["id"], info["reason"]);
        c.cleanup().await?;
    }
    Ok(())
}

mod integrity;
mod same_library;

async fn release_prepared(
    mut s: Setup,
    r: &Value,
    out: &Value,
    scenario: &str,
) -> anyhow::Result<(Setup, Value, Value)> {
    s.admin(json!({"command":"define","scenario":scenario,"domain":"care","purpose":"activity","fields":out["fields"]}),S::OK).await?;
    s.profile = s
        .admin(json!({"command":"create","scenario":scenario}), S::OK)
        .await?;
    let ctx = &s.ctx;
    let id = ctx
        .upload(
            "review",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec(&out["bundle"])?)],
        )
        .await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(preview["validation"]["valid"], true, "{preview}");
    ctx.commit(&id).await?;
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let scope = format!("virtual:{scenario}");
    let context = json!({"import_id":id,"purpose":"activity","scope":scope});
    let (_, list) = knowledge_call(
        ctx,
        &format!("reviews?import_id={id}&purpose=activity&scope={scope}"),
        None,
    )
    .await?;
    assert_eq!(
        list["total"],
        out["fields"].as_array().unwrap().len() + 1,
        "{list}"
    );
    let mut required = vec![];
    let mut units = json!({});
    let mut review = Value::Null;
    let mut rule = String::new();
    for item in list["items"].as_array().unwrap() {
        let sha = item["target_sha256"].as_str().unwrap();
        let t = &item["target"];
        let (code,res)=knowledge_call(ctx,"reviews",Some(json!({"context":context,"decision":"approved","target_sha256":sha,"reason":"isolated mapping check"}))).await?;
        assert_eq!(code, S::OK, "{res}");
        if t["kind"] == "rule" {
            rule = sha.into();
            required.push(format!("rule:{}", t["rule"].as_str().unwrap()));
            review = res["id"].clone();
        } else {
            required.push(format!("attribute_fact:{}", t["fact"].as_str().unwrap()));
            units[t["predicate"].as_str().unwrap()] = t["unit"].clone();
            assert_eq!(t["source_evidence"][0]["knowledge_id"], r["id"]);
        }
    }
    let policy = json!({"purpose":"activity","scope":scope,"required":required,"signoff":"isolated review only",
            "decision":{"schema":"candidates.v1","units":units,"effects":{(rule.clone()):"support"},"constraints":{(rule):[]}}});
    let (code, res) = knowledge_call(ctx, "policies", Some(policy)).await?;
    assert_eq!(code, S::OK, "{res}");
    let (_, draft) = knowledge_call(ctx, "snapshots", Some(json!({"context":context}))).await?;
    let (code, ready) = snapshot_action(ctx, &draft, "publish").await?;
    assert_eq!(code, S::OK, "{draft} {ready}");
    Ok((s, ready, review))
}

#[cfg(feature = "rehab-bench")]
mod public_cases;

#[cfg(feature = "rehab-bench")]
mod protected_mobility;
