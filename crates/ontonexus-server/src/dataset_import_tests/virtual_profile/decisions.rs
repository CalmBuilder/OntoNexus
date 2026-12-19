use super::*;

async fn call(ctx: &Ctx, token: &str, body: Value, status: S) -> anyhow::Result<Value> {
    let req = Request::post(format!("/api/v1/kbs/{}/virtual-profiles/decisions", ctx.kb))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let (actual, out) = send_json(&ctx.app, req).await?;
    assert_eq!(actual, status, "{body} -> {out}");
    Ok(out)
}

// Publish through the real review, policy and release routes. The reference
// value is intentionally below the threshold. It must never fill a profile.
async fn release(
    ctx: &Ctx,
    scenario: &str,
    purpose: &str,
    field: &str,
    unit: &str,
    role: &str,
) -> anyhow::Result<(Value, Value)> {
    let bundle = json!({
        "classes":[{"key":"sample","label":"Sample"}],
        "attributes":[{"key":field,"label":"Measured","datatype":"number","unit":unit,"domains":["sample"]},
            {"key":"tag","label":"Tag","datatype":"text","domains":["sample"]}],
        "entities":[{"name":"mapping-example","type_key":"sample"}],
        "attribute_facts":[{"record_id":"EX","subject":"mapping-example","subject_type":"sample",
            "attribute":field,"value":5,"phrase":"mapping example"}],
        "business_rules":[{"rule_key":"T1","name":"Threshold","subject_type":"sample",
            "conditions":[{"group":0,"predicate":field,"op":"gte","operand":25}],
            "conclusion":{"kind":"attribute","predicate":"tag","value":"threshold"}}]
    });
    let id = ctx
        .upload(
            "virtual",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec(&bundle)?)],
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
    let context = json!({"import_id":id,"purpose":purpose,"scope":scope});
    let (_, list) = knowledge_call(
        ctx,
        &format!("reviews?import_id={id}&purpose={purpose}&scope={scope}"),
        None,
    )
    .await?;
    assert_eq!(list["total"], 2, "{list}");
    let mut required = vec![];
    let mut units = json!({});
    let mut effects = json!({});
    let mut review = Value::Null;
    for item in list["items"].as_array().unwrap() {
        let sha = item["target_sha256"].as_str().unwrap();
        let t = &item["target"];
        let (code, res) = knowledge_call(
            ctx,
            "reviews",
            Some(json!({"context":context,"decision":"approved",
            "target_sha256":sha,"reason":"isolated virtual fixture"})),
        )
        .await?;
        assert_eq!(code, S::OK, "{res}");
        if t["kind"] == "rule" {
            required.push(format!("rule:{}", t["rule"].as_str().unwrap()));
            effects[sha] = json!(role);
            review = res["id"].clone();
        } else {
            required.push(format!("attribute_fact:{}", t["fact"].as_str().unwrap()));
            units[t["predicate"].as_str().unwrap()] = json!(unit);
        }
    }
    let policy = json!({"purpose":purpose,"scope":scope,"required":required,"signoff":"isolated engineering fixture",
        "decision":{"schema":"numeric.v1","effects":effects,"units":units}});
    let (code, res) = knowledge_call(ctx, "policies", Some(policy)).await?;
    assert_eq!(code, S::OK, "{res}");
    let (_, draft) = knowledge_call(ctx, "snapshots", Some(json!({"context":context}))).await?;
    let (code, ready) = snapshot_action(ctx, &draft, "publish").await?;
    assert_eq!(code, S::OK, "{draft} {ready}");
    Ok((ready, review))
}

async fn request(
    s: &Setup,
    profile: &Value,
    purpose: &str,
    ready: &Value,
) -> anyhow::Result<Value> {
    let read = s.issue_for(profile, purpose, "read", 300).await?;
    let execute = s.issue_for(profile, purpose, "execute", 300).await?;
    Ok(
        json!({"command":"submit","request_id":Uuid::now_v7(),"subject_id":profile["subject_id"],
        "profile_version":profile["profile_version"],"purpose":purpose,"read_grant":read["grant_version"],
        "execute_grant":execute["grant_version"],"snapshot_id":ready["id"],"snapshot_sha256":ready["snapshot_sha256"]}),
    )
}

#[tokio::test]
async fn uses_authorized_measurement_and_revocation_blocks_saved_report() -> anyhow::Result<()> {
    let Some(s) = Setup::new().await? else {
        return Ok(());
    };
    let c = &s.ctx;
    let (ready, _) = release(c, "walk", "activity", "walk_minutes", "min", "support").await?;
    let submit = request(&s, &s.profile, "activity", &ready).await?;
    let meal = s
        .admin(json!({"command":"create","scenario":"meal"}), S::OK)
        .await?;
    let other = request(&s, &meal, "diet", &ready).await?;
    call(c, &c.session, other, S::CONFLICT).await?;
    let mut wrong = submit.clone();
    wrong["read_grant"] = submit["execute_grant"].clone();
    call(c, &c.session, wrong, S::FORBIDDEN).await?;
    let mut bad = submit.clone();
    bad["snapshot_sha256"] = json!("0".repeat(64));
    call(c, &c.session, bad, S::CONFLICT).await?;
    let run = call(c, &c.session, submit.clone(), S::OK).await?;
    assert_eq!(run, call(c, &c.session, submit.clone(), S::OK).await?);
    let report = json!({"command":"report","run_id":run["run_id"]});
    let execute = json!({"command":"execute","run_id":run["run_id"]});
    call(c, &c.session, report.clone(), S::CONFLICT).await?;
    call(c, &s.token, execute.clone(), S::FORBIDDEN).await?;
    let receipt = call(c, &c.session, execute.clone(), S::OK).await?;
    assert_eq!(receipt, call(c, &c.session, execute.clone(), S::OK).await?);
    let saved = call(c, &c.session, report.clone(), S::OK).await?;
    assert_eq!(receipt["report_sha256"], saved["report_sha256"]);
    let r = &saved["report"];
    eprintln!(
        "virtual_fixture verdict={} digest={}",
        r["decision"]["verdict"], saved["report_sha256"]
    );
    assert_eq!(r["status"], "pending_review");
    assert_eq!(r["deliverable"], false);
    assert_eq!(r["candidates"][0]["name"], "Threshold");
    assert!(!r["candidates"][0]["conclusion"]["value"].is_null());
    assert_eq!(r["decision"]["candidate"], s.profile["subject_id"]);
    assert_eq!(r["decision"]["verdict"], "allow");
    let check = &r["decision"]["checks"][0];
    assert_eq!(check["readings"][0]["value"], 30);
    assert_eq!(
        check["proofs"][0]["premises"][0],
        check["readings"][0]["input_id"]
    );
    assert_eq!(
        check["readings"][0]["mapping_sources"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(r["snapshot_sha256"], ready["snapshot_sha256"]);
    assert!(!r.to_string().contains("mapping-example"));
    let public: i64 =
        sqlx::query_scalar("SELECT count(*) FROM knowledge_rule_traces WHERE kb_id=$1")
            .bind(c.kb)
            .fetch_one(&c.pool)
            .await?;
    assert_eq!(public, 0);
    let (code, trace) = snapshot_action(c, &ready, "rule-trace").await?;
    assert_eq!(code, S::OK);
    assert_eq!(
        trace["result"]["items"][0]["checks"][0]["value"].as_f64(),
        Some(5.0)
    );
    assert_eq!(
        trace["result"]["items"][0]["checks"][0]["status"],
        "not_triggered"
    );
    s.admin(
        json!({"command":"revoke","grant_version":submit["read_grant"]}),
        S::OK,
    )
    .await?;
    call(c, &c.session, report.clone(), S::FORBIDDEN).await?;
    call(c, &c.session, execute, S::FORBIDDEN).await?;
    let fresh = s.issue("read", 300).await?;
    let mut changed = submit;
    changed["read_grant"] = fresh["grant_version"].clone();
    call(c, &c.session, changed, S::CONFLICT).await?;
    call(c, &c.session, report, S::FORBIDDEN).await?;
    s.cleanup().await
}

#[tokio::test]
async fn missing_values_units_mapping_and_withdrawn_rules() -> anyhow::Result<()> {
    for (scenario, purpose, key, unit, issue) in [
        (
            "pump_v1",
            "maintenance",
            "last_service_hours",
            "h",
            "missing_value",
        ),
        ("walk", "activity", "walk_minutes", "h", "unit_mismatch"),
        ("meal", "diet", "sodium_mg", "mg", "unmapped"),
        ("pump_v1", "maintenance", "runtime_hours", "h", ""),
    ] {
        let Some(s) = Setup::new().await? else {
            return Ok(());
        };
        let c = &s.ctx;
        let (ready, review) = release(c, scenario, purpose, key, unit, "prohibit").await?;
        let profile = s
            .admin(json!({"command":"create","scenario":scenario}), S::OK)
            .await?;
        let submit = request(&s, &profile, purpose, &ready).await?;
        let run = call(c, &c.session, submit, S::OK).await?;
        let execute = json!({"command":"execute","run_id":run["run_id"]});
        call(c, &c.session, execute.clone(), S::OK).await?;
        let report = json!({"command":"report","run_id":run["run_id"]});
        let saved = call(c, &c.session, report.clone(), S::OK).await?;
        let r = &saved["report"];
        eprintln!(
            "virtual_fixture verdict={} digest={}",
            r["decision"]["verdict"], saved["report_sha256"]
        );
        assert_eq!(r["candidates"], json!([]));
        if issue.is_empty() {
            assert_eq!(r["decision"]["verdict"], "exclude");
            assert_eq!(r["limits"][0]["role"], "prohibit");
        } else {
            assert_eq!(r["decision"]["verdict"], "needs_data");
            assert_eq!(r["missing"][0]["issue"], issue);
            assert_eq!(r["missing"][0]["field"], key);
        }
        let path = format!("reviews/{}/revoke", review.as_str().unwrap());
        assert_eq!(
            knowledge_call(c, &path, Some(json!({"reason":"fixture withdrawn"})))
                .await?
                .0,
            S::OK
        );
        call(c, &c.session, report, S::CONFLICT).await?;
        call(c, &c.session, execute, S::CONFLICT).await?;
        s.cleanup().await?;
    }
    Ok(())
}

#[tokio::test]
async fn disabled_preview_and_concurrent_revocation_leave_no_report() -> anyhow::Result<()> {
    let Some(mut s) = Setup::new().await? else {
        return Ok(());
    };
    let (ready, _) = release(&s.ctx, "walk", "activity", "walk_minutes", "min", "support").await?;
    let submit = request(&s, &s.profile, "activity", &ready).await?;
    let run = call(&s.ctx, &s.ctx.session, submit.clone(), S::OK).await?;
    let execute = json!({"command":"execute","run_id":run["run_id"]});
    let mut state = s.ctx.state.clone();
    state.decision_preview = false;
    let cfg = ontonexus_core::config::AppConfig {
        virtual_profiles: true,
        ..Default::default()
    };
    let old = std::mem::replace(&mut s.ctx.app, crate::api::router(state, &cfg));
    call(&s.ctx, &s.ctx.session, execute.clone(), S::NOT_FOUND).await?;
    s.ctx.app = old;
    sqlx::query("UPDATE users SET is_admin=false WHERE id=$1")
        .bind(s.ctx.user)
        .execute(&s.ctx.pool)
        .await?;
    call(&s.ctx, &s.ctx.session, execute.clone(), S::FORBIDDEN).await?;
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(s.ctx.user)
        .execute(&s.ctx.pool)
        .await?;
    // Under repeatable read, a grant updated while waiting raises a serialization conflict.
    let locked = lock_revocation(&s, submit["execute_grant"].clone()).await?;
    tokio::try_join!(
        call(&s.ctx, &s.ctx.session, execute.clone(), S::CONFLICT),
        commit_revocation_after_wait(&s, locked)
    )?;
    call(&s.ctx, &s.ctx.session, execute, S::FORBIDDEN).await?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM virtual_decision_reports WHERE kb_id=$1")
            .bind(s.ctx.kb)
            .fetch_one(&s.ctx.pool)
            .await?;
    assert_eq!(count, 0);
    s.cleanup().await
}

mod reviews;

// Purpose-built data for scripts/virtual_profiles_browser.cjs. The whole
// disposable database is removed after the browser test.
#[tokio::test]
#[ignore = "explicit local virtual browser fixture only"]
async fn seed_virtual_browser() -> anyhow::Result<()> {
    let url = std::env::var("ONTONEXUS_DATABASE_URL")?;
    let target = url.rsplit('@').next().unwrap_or_default();
    anyhow::ensure!(target.starts_with("127.0.0.1:") && target.ends_with("/virtual_browser_test"));
    let password = std::env::var("VIRTUAL_TEST_PASSWORD")?;
    anyhow::ensure!(password.len() >= 24);
    let c = Ctx::with_cfg(|cfg| cfg.virtual_profiles = true)
        .await?
        .unwrap();
    release(&c, "walk", "activity", "walk_minutes", "min", "support").await?;
    let hash = crate::auth::hash_password(&password)?;
    let other = Uuid::now_v7();
    sqlx::query("INSERT INTO knowledge_bases(id,workspace_id,name,kind) VALUES($1,$2,'切库对照','knowledge')")
        .bind(other).bind(c.ws).execute(&c.pool).await?;
    sqlx::query("UPDATE knowledge_bases SET name='虚拟档案联调' WHERE id=$1")
        .bind(c.kb)
        .execute(&c.pool)
        .await?;
    let issuer = Uuid::now_v7();
    for (id, email, name) in [
        (issuer, "issuer@example.test", "授权员"),
        (c.user, "owner@example.test", "提交人"),
        (Uuid::now_v7(), "review@example.test", "复核人"),
    ] {
        sqlx::query("INSERT INTO users(id,org_id,email,display_name,password_hash)
            VALUES($1,$2,$3,$4,$5) ON CONFLICT(id) DO UPDATE SET email=$3,display_name=$4,password_hash=$5,is_admin=false")
            .bind(id).bind(c.org).bind(email).bind(name).bind(&hash).execute(&c.pool).await?;
        sqlx::query("INSERT INTO memberships(user_id,workspace_id,role) VALUES($1,$2,'admin')")
            .bind(id)
            .bind(c.ws)
            .execute(&c.pool)
            .await?;
        sqlx::query(
            "INSERT INTO kb_members(kb_id,user_id,role) VALUES($1,$2,'admin'),($3,$2,'admin')
            ON CONFLICT(kb_id,user_id) DO UPDATE SET role='admin'",
        )
        .bind(c.kb)
        .bind(id)
        .bind(other)
        .execute(&c.pool)
        .await?;
    }
    sqlx::query("INSERT INTO virtual_profile_issuers VALUES ($1,$2)")
        .bind(c.kb)
        .bind(issuer)
        .execute(&c.pool)
        .await?;
    eprintln!("BROWSER_KB={} OTHER_KB={}", c.kb, other);
    Ok(())
}
