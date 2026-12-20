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
    let (datatype, reference, op, operand, schema) = match unit {
        "bool" => ("bool", json!(true), "in", json!([false]), "typed.v1"),
        "state_v1" => ("text", json!("idle"), "in", json!(["running"]), "typed.v1"),
        _ => ("number", json!(5), "gte", json!(25), "numeric.v1"),
    };
    let mut bundle = json!({
        "classes":[{"key":"sample","label":"Sample"}],
        "attributes":[{"key":field,"label":"Measured","datatype":datatype,"unit":unit,"domains":["sample"]},
            {"key":"tag","label":"Tag","datatype":"text","domains":["sample"]}],
        "entities":[{"name":"mapping-example","type_key":"sample"}],
        "attribute_facts":[{"record_id":"EX","subject":"mapping-example","subject_type":"sample",
            "attribute":field,"value":reference,"phrase":"mapping example"}],
        "business_rules":[{"rule_key":"T1","name":"Threshold","subject_type":"sample",
            "conditions":[{"group":0,"predicate":field,"op":op,"operand":operand}],
            "conclusion":{"kind":"attribute","predicate":"tag","value":"threshold"}}]
    });
    let public = role == "uci287";
    let four = public
        || matches!(
            role,
            "c35" | "global_missing" | "global_review" | "global_prohibit"
        );
    let multiple = four || matches!(role, "mixed" | "all_allowed");
    if multiple {
        let mixed = public || matches!(role, "mixed" | "c35" | "global_missing");
        if mixed {
            bundle["attributes"].as_array_mut().unwrap().push(json!({"key":"extra","label":"Extra","datatype":"number","unit":"min","domains":["sample"]}));
            bundle["attribute_facts"].as_array_mut().unwrap().push(json!({"record_id":"EX2","subject":"mapping-example","subject_type":"sample","attribute":"extra","value":45,"phrase":"extra mapping"}));
        }
        let mut rules = vec![];
        let definitions = if public {
            bundle["attributes"][2]["key"] = json!("activity_hour");
            bundle["attributes"][2]["unit"] = json!("h");
            bundle["attribute_facts"][1]["attribute"] = json!("activity_hour");
            bundle["attribute_facts"][1]["value"] = json!(9);
            vec![
                ("A", field, 0),
                ("B", field, 0),
                ("C", field, 0),
                ("D", field, 0),
                ("A2", field, 1),
                ("B2", field, 2),
                ("C2", "activity_hour", 0),
                ("D2", field, 1440),
            ]
        } else if four {
            vec![
                ("A", field, 20),
                ("B", field, 25),
                ("C", field, 28),
                ("D", field, 29),
                (
                    "A2",
                    if role == "global_missing" {
                        "extra"
                    } else {
                        field
                    },
                    if matches!(role, "global_review" | "global_prohibit") {
                        30
                    } else {
                        50
                    },
                ),
                ("B2", field, if role == "c35" { 30 } else { 50 }),
                ("C2", if role == "c35" { "extra" } else { field }, 50),
                ("D2", field, 50),
            ]
        } else {
            vec![
                ("A", field, 20),
                ("B", field, 25),
                ("C", if mixed { "extra" } else { field }, 28),
                ("Guard", field, if mixed { 30 } else { 50 }),
                ("Shared", field, 60),
            ]
        };
        for (name, key, value) in definitions {
            rules.push(json!({"rule_key":name,"name":name,"subject_type":"sample",
               "conditions":[{"group":0,"predicate":key,"op":"gte","operand":value}],
               "conclusion":{"kind":"attribute","predicate":"tag","value":name}}));
        }
        bundle["business_rules"] = json!(rules);
    }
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
    assert_eq!(
        list["total"],
        if four {
            if public || matches!(role, "global_missing" | "c35") {
                10
            } else {
                9
            }
        } else if role == "mixed" {
            7
        } else if multiple {
            6
        } else {
            2
        },
        "{list}"
    );
    let mut hashes = json!({});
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
            let name = t["name"].as_str().unwrap();
            hashes[name] = json!(sha);
            effects[sha] = if multiple {
                json!(match name {
                    "A2" if role == "global_review" => "review",
                    "Guard" | "A2" | "B2" | "C2" | "D2" => "prohibit",
                    "Shared" => "review",
                    _ => "support",
                })
            } else {
                json!(role)
            };
            review = res["id"].clone();
        } else {
            required.push(format!("attribute_fact:{}", t["fact"].as_str().unwrap()));
            units[t["predicate"].as_str().unwrap()] = t["unit"].clone();
        }
    }
    let mut policy = json!({"purpose":purpose,"scope":scope,"required":required,"signoff":"isolated engineering fixture",
        "decision":{"schema":schema,"effects":effects,"units":units}});
    if multiple {
        let mut groups = json!({});
        if four {
            for key in ["A", "B", "C", "D"] {
                let support = hashes[key].as_str().unwrap();
                groups[support] = json!([hashes[format!("{key}2")]]);
                if !public && role != "c35" && key != "A" {
                    groups[support]
                        .as_array_mut()
                        .unwrap()
                        .push(hashes["A2"].clone());
                }
            }
        } else {
            for key in ["A", "B", "C"] {
                let support = hashes[key].as_str().unwrap();
                groups[support] = json!([hashes["Shared"]]);
                if key == "A" {
                    groups[support]
                        .as_array_mut()
                        .unwrap()
                        .push(hashes["Guard"].clone());
                }
            }
        }
        policy["decision"]["schema"] = json!("candidates.v1");
        policy["decision"]["constraints"] = groups;
        if role.starts_with("global_") {
            policy["decision"]["global"] = json!([hashes["A2"]]);
            let mut incomplete = policy.clone();
            incomplete["decision"]["constraints"][hashes["D"].as_str().unwrap()] =
                json!([hashes["D2"]]);
            let (code, _) = knowledge_call(ctx, "policies", Some(incomplete)).await?;
            assert!(code.is_client_error());
        }
        if !four {
            for invalid in [
                json!([]),
                json!([hashes["Guard"], hashes["Guard"]]),
                json!([hashes["B"]]),
                json!(["0".repeat(64)]),
            ] {
                let mut bad = policy.clone();
                bad["decision"]["constraints"][hashes["A"].as_str().unwrap()] = invalid;
                let (code, _) = knowledge_call(ctx, "policies", Some(bad)).await?;
                assert!(code.is_client_error(), "{code}");
            }
        }
    }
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
    let scenario = if std::env::var("VIRTUAL_TEMPLATE_TEST").as_deref() == Ok("1") {
        "movement_v1"
    } else {
        "walk"
    };
    let mode = std::env::var("VIRTUAL_CANDIDATE_TEST").unwrap_or_else(|_| "support".into());
    if let Ok(path) = std::env::var("EQUIPMENT_DRAFT") {
        equipment::prepare(&c, &path).await?;
    } else {
        release(&c, scenario, "activity", "walk_minutes", "min", &mode).await?;
    }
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

fn configured(scenario: &str, domain: &str, purpose: &str, target: &str, unit: &str) -> Value {
    json!({"command":"define","scenario":scenario,"domain":domain,"purpose":purpose,
        "fields":[{"source":"observed","target":target,"unit":unit,"sample":"high"},
                  {"source":"unavailable","target":"optional","unit":unit,"sample":"missing"},
                  {"source":"empty_counter","target":"counter","unit":unit,"sample":"zero"}]})
}

#[tokio::test]
async fn configured_template_respects_scope_and_is_immutable() -> anyhow::Result<()> {
    let Some(s) = Setup::new().await? else {
        return Ok(());
    };
    let form = configured("shift_v1", "equipment", "service", "runtime_hours", "h");
    s.user(form.clone(), S::FORBIDDEN).await?;
    for (key, value) in [
        ("scenario", json!("pump_v1")),
        ("scenario", json!("walk")),
        ("fields", json!([])),
    ] {
        let mut bad = form.clone();
        bad[key] = value;
        s.admin(bad, S::UNPROCESSABLE_ENTITY).await?;
    }
    for name in ["source", "target"] {
        let mut bad = form.clone();
        bad["fields"][1][name] = form["fields"][0][name].clone();
        s.admin(bad, S::UNPROCESSABLE_ENTITY).await?;
    }
    let mut bad = form.clone();
    bad["fields"][0]["sample"] = json!(123);
    s.admin(bad, S::UNPROCESSABLE_ENTITY).await?;
    s.admin(form.clone(), S::OK).await?;
    s.admin(form.clone(), S::CONFLICT).await?;
    let describe = json!({"command":"describe","scenario":"shift_v1"});
    s.user(describe.clone(), S::FORBIDDEN).await?;
    let mappings = s.admin(describe.clone(), S::OK).await?;
    assert_eq!(mappings.as_array().unwrap().len(), 3);
    assert!(!mappings.to_string().contains("sample"));
    assert_eq!(mappings[1]["target"], "runtime_hours");
    let other = Setup::new().await?.unwrap();
    assert_eq!(other.admin(describe, S::OK).await?, json!([]));
    let create = json!({"command":"create","scenario":"shift_v1"});
    other.admin(create.clone(), S::UNPROCESSABLE_ENTITY).await?;
    let cross=sqlx::query("INSERT INTO virtual_profile_versions(kb_id,subject_id,profile_version,scenario,created_by) VALUES ($1,$2,$3,'shift_v1',$4)")
        .bind(other.ctx.kb).bind(Uuid::now_v7()).bind(Uuid::now_v7()).bind(other.admin).execute(&other.ctx.pool).await.unwrap_err();
    assert_eq!(
        cross.as_database_error().unwrap().code().as_deref(),
        Some("23503")
    );
    other
        .admin(
            configured("shift_v1", "care", "activity", "time_minutes", "min"),
            S::OK,
        )
        .await?;
    other.cleanup().await?;
    let mut revise = s.profile.clone();
    revise["command"] = json!("revise");
    revise["scenario"] = json!("shift_v1");
    s.admin(revise, S::CONFLICT).await?;
    let profile = s.admin(create, S::OK).await?;
    let read = s.issue_for(&profile, "service", "read", 300).await?;
    assert_eq!(
        s.user(read.clone(), S::OK).await?,
        json!({"observed":30,"unavailable":null,"empty_counter":0})
    );
    let mut wrong = read.clone();
    wrong["purpose"] = json!("activity");
    s.user(wrong, S::FORBIDDEN).await?;
    sqlx::query("UPDATE virtual_field_templates SET purpose='other' WHERE kb_id=$1")
        .bind(s.ctx.kb)
        .execute(&s.ctx.pool)
        .await
        .unwrap_err();
    let mut next = form;
    next["scenario"] = json!("shift_v2");
    next["fields"][0]["sample"] = json!("low");
    s.admin(next, S::OK).await?;
    assert_eq!(s.user(read.clone(), S::OK).await?["observed"], 30);
    let mut revise = profile;
    revise["command"] = json!("revise");
    revise["scenario"] = json!("shift_v2");
    let new = s.admin(revise, S::OK).await?;
    s.user(read, S::FORBIDDEN).await?;
    let fresh = s.issue_for(&new, "service", "read", 300).await?;
    assert_eq!(s.user(fresh, S::OK).await?["observed"], 5);
    s.cleanup().await
}

#[tokio::test]
async fn configured_template_maps_only_to_approved_predicate() -> anyhow::Result<()> {
    for (scenario, domain, purpose, key, unit, field, role, expected) in [
        (
            "movement_v1",
            "care",
            "activity",
            "walk_minutes",
            "min",
            "walk_minutes",
            "support",
            "allow",
        ),
        (
            "shift_v1",
            "equipment",
            "service",
            "runtime_hours",
            "h",
            "runtime_hours",
            "prohibit",
            "exclude",
        ),
        (
            "shift_v1",
            "equipment",
            "service",
            "runtime_hours",
            "min",
            "runtime_hours",
            "support",
            "unit_mismatch",
        ),
        (
            "shift_v1",
            "equipment",
            "service",
            "observed",
            "h",
            "runtime_hours",
            "support",
            "unmapped",
        ),
        (
            "shift_v1",
            "equipment",
            "service",
            "optional",
            "h",
            "runtime_hours",
            "support",
            "missing_value",
        ),
    ] {
        let Some(s) = Setup::new().await? else {
            return Ok(());
        };
        let c = &s.ctx;
        s.admin(configured(scenario, domain, purpose, field, unit), S::OK)
            .await?;
        let (ready, _) = release(
            c,
            scenario,
            purpose,
            key,
            if domain == "care" { "min" } else { "h" },
            role,
        )
        .await?;
        let profile = s
            .admin(json!({"command":"create","scenario":scenario}), S::OK)
            .await?;
        let run = call(
            c,
            &c.session,
            request(&s, &profile, purpose, &ready).await?,
            S::OK,
        )
        .await?;
        call(
            c,
            &c.session,
            json!({"command":"execute","run_id":run["run_id"]}),
            S::OK,
        )
        .await?;
        let saved = call(
            c,
            &c.session,
            json!({"command":"report","run_id":run["run_id"]}),
            S::OK,
        )
        .await?;
        let decision = &saved["report"]["decision"];
        let reading = &decision["checks"][0]["readings"][0];
        assert_eq!(reading["field"], key);
        if matches!(expected, "allow" | "exclude") {
            assert_eq!(decision["verdict"], expected);
            assert_eq!(reading["source_field"], "observed");
            assert_eq!(reading["value"], 30);
        } else {
            assert_eq!(decision["verdict"], "needs_data");
            assert_eq!(reading["issue"], expected);
            assert_eq!(saved["report"]["candidates"], json!([]));
        }
        eprintln!(
            "configured {scenario} {expected} run={} digest={}",
            run["run_id"], saved["report_sha256"]
        );
        s.cleanup().await?;
    }
    Ok(())
}

#[tokio::test]
async fn typed_virtual_measurements_follow_published_rules() -> anyhow::Result<()> {
    for (kind, unit, target, sample, raw, value, issue) in [
        ("decimal", "h", "min", "half", json!(0.5), json!(30.0), ""),
        ("decimal", "kg", "g", "tenth", json!(0.1), json!(100.0), ""),
        (
            "boolean",
            "bool",
            "bool",
            "no",
            json!(false),
            json!(false),
            "",
        ),
        (
            "enum",
            "state_v1",
            "state_v1",
            "running",
            json!("running"),
            json!("running"),
            "",
        ),
        (
            "enum",
            "state_v1",
            "state_v1",
            "missing",
            Value::Null,
            Value::Null,
            "missing_value",
        ),
        (
            "integer",
            "bool",
            "bool",
            "zero",
            json!(0),
            json!(0),
            "type_mismatch",
        ),
    ] {
        let Some(s) = Setup::new().await? else {
            return Ok(());
        };
        let c = &s.ctx;
        let field = json!({"source":"sensor","target":"measured","kind":kind,"unit":unit,"target_unit":target,"sample":sample});
        let command = json!({"command":"define","scenario":"demo_v1","domain":"equipment","purpose":"service","fields":[field]});
        s.admin(command, S::OK).await?;
        let (ready, _) = release(c, "demo_v1", "service", "measured", target, "support").await?;
        if matches!(target, "bool" | "state_v1") {
            let (code, trace) = snapshot_action(c, &ready, "rule-trace").await?;
            assert_eq!(code, S::OK, "{trace}");
            assert_eq!(trace["result"]["engine"], "typed-check.v1");
            assert_eq!(trace["result"]["allowed"], json!([]));
            let path = format!("snapshots/{}/rule-trace", ready["id"].as_str().unwrap());
            assert_eq!(knowledge_call(c, &path, None).await?.1, trace);
        }
        let profile = s
            .admin(json!({"command":"create","scenario":"demo_v1"}), S::OK)
            .await?;
        let submit = request(&s, &profile, "service", &ready).await?;
        let mut read = profile.clone();
        read["command"] = json!("read");
        read["purpose"] = json!("service");
        read["grant_version"] = submit["read_grant"].clone();
        assert_eq!(s.user(read, S::OK).await?, json!({"sensor":raw}));
        let run = call(c, &c.session, submit, S::OK).await?;
        call(
            c,
            &c.session,
            json!({"command":"execute","run_id":run["run_id"]}),
            S::OK,
        )
        .await?;
        let saved = call(
            c,
            &c.session,
            json!({"command":"report","run_id":run["run_id"]}),
            S::OK,
        )
        .await?;
        let result = &saved["report"]["decision"];
        let r = &result["checks"][0]["readings"][0];
        assert_eq!(r["value"], value, "{r}");
        if issue.is_empty() {
            assert_eq!(r["source_value"], raw);
            assert_eq!(r["source_unit"], unit);
            assert_eq!(r["unit"], target);
            assert_eq!(result["verdict"], "allow", "{result}");
        } else {
            assert_eq!(r["issue"], issue);
            assert_eq!(result["verdict"], "needs_data");
        }
        eprintln!(
            "typed {kind} {sample} {unit} -> {target} {} {}",
            result["verdict"], run["run_id"]
        );
        s.cleanup().await?;
    }
    Ok(())
}

#[tokio::test]
async fn typed_virtual_fields_reject_invalid_pairs_and_samples() -> anyhow::Result<()> {
    let Some(s) = Setup::new().await? else {
        return Ok(());
    };
    for (kind, unit, target, sample) in [
        ("decimal", "h", "kg", "half"),
        ("integer", "min", "h", "low"),
        ("boolean", "min", "min", "yes"),
        ("boolean", "bool", "bool", "zero"),
        ("enum", "state_v1", "state_v1", "yes"),
        ("enum", "state_v1", "bool", "idle"),
        ("integer", "min", "min", "half"),
        ("unknown", "min", "min", "missing"),
    ] {
        let value = json!({"command":"define","scenario":"invalid_v1","domain":"care","purpose":"activity",
            "fields":[{"source":"duration","target":"walk_minutes","kind":kind,"sample":sample,"unit":unit,"target_unit":target}]});
        s.admin(value, S::UNPROCESSABLE_ENTITY).await?;
    }
    let invalid = json!({"command":"define","scenario":"invalid_v1","domain":"care","purpose":"activity",
        "fields":[{"source":"duration","target":"walk_minutes","kind":"decimal","sample":0.5,"unit":"h","target_unit":"min"}]});
    s.admin(invalid, S::UNPROCESSABLE_ENTITY).await?;
    s.admin(
        json!({"command":"create","scenario":"invalid_v1"}),
        S::UNPROCESSABLE_ENTITY,
    )
    .await?;
    for (from, to, factor) in [
        ("h", "min", 60),
        ("min", "s", 60),
        ("kg", "g", 1000),
        ("g", "mg", 1000),
        ("l", "ml", 1000),
        ("m", "cm", 100),
    ] {
        let actual: i32 = sqlx::query_scalar("SELECT virtual_unit_factor($1,$2)")
            .bind(from)
            .bind(to)
            .fetch_one(&s.ctx.pool)
            .await?;
        assert_eq!(actual, factor);
    }
    s.cleanup().await
}

// A second source is pending, so it is not itself a rule input. It still
// contradicts the approved single-valued mapping in this selected context.
#[tokio::test]
async fn typed_pending_alternative_blocks_release_but_preserves_replay() -> anyhow::Result<()> {
    for (kind, unit, alternate) in [
        ("bool", "bool", json!(false)),
        ("text", "state_v1", json!("fault")),
    ] {
        let Some(s) = Setup::new().await? else {
            return Ok(());
        };
        let c = &s.ctx;
        let (ready, _) = release(c, "sensor_v1", "service", "reading", unit, "support").await?;
        let original: Value = sqlx::query_scalar(
            "SELECT manifest->'context' FROM knowledge_snapshots WHERE kb_id=$1 AND id=$2",
        )
        .bind(c.kb)
        .bind(serde_json::from_value::<Uuid>(ready["id"].clone())?)
        .fetch_one(&c.pool)
        .await?;
        let bundle = json!({
            "classes":[{"key":"sample","label":"Sample"}],
            "attributes":[{"key":"reading","label":"Measured","datatype":kind,"unit":unit,"domains":["sample"]}],
            "entities":[{"name":"mapping-example","type_key":"sample"}],
            "attribute_facts":[{"record_id":"ALT","subject":"mapping-example","subject_type":"sample",
                "attribute":"reading","value":alternate,"phrase":"alternate example"}]
        });
        let id = c
            .upload(
                "alternate",
                Some("mapped"),
                vec![("bundle.json".into(), serde_json::to_vec(&bundle)?)],
            )
            .await?;
        let preview = c.preview(&id).await?;
        assert_eq!(preview["validation"]["valid"], true, "{preview}");
        c.commit(&id).await?;
        let mut context = original;
        context["additional_import_ids"] = json!([id]);
        let draft = || knowledge_call(c, "snapshots", Some(json!({"context":context})));
        let (code, blocked) = draft().await?;
        assert_eq!(code, S::OK, "{blocked}");
        let (code, frozen) = snapshot_action(c, &blocked, "replay").await?;
        assert_eq!(code, S::OK);
        let clash = frozen["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["code"] == "knowledge_conflict")
            .expect("pending category must block");
        assert_eq!(clash["sources"].as_array().unwrap().len(), 2);
        assert_eq!(blocked["excluded_sources"], 2);
        assert_eq!(
            snapshot_action(c, &blocked, "publish").await?.0,
            S::CONFLICT
        );
        let path = format!("reviews?import_id={id}&purpose=service&scope=virtual:sensor_v1");
        let (_, list) = knowledge_call(c, &path, None).await?;
        // The list also contains active rules and is sorted by digest, not by source.
        let alternate_fact = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| {
                let t = &i["target"];
                t["kind"] == "attribute_fact"
                    && t["source_import"] == id
                    && t["predicate_key"] == "reading"
                    && t["value"]["value"] == alternate
            })
            .expect("second import contains the alternate fact");
        let sha = &alternate_fact["target_sha256"];
        assert!(clash["sources"].as_array().unwrap().contains(sha));
        let (code,res)=knowledge_call(c,"reviews",Some(json!({"context":context,"decision":"rejected","target_sha256":sha,"reason":"isolated alternate rejected"}))).await?;
        assert_eq!(code, S::OK, "{res}");
        let (_, fresh) = draft().await?;
        assert_eq!(fresh["warnings"], json!([]));
        assert_eq!(snapshot_action(c, &fresh, "publish").await?.0, S::OK);
        assert_eq!(snapshot_action(c, &blocked, "replay").await?.1, frozen);
        eprintln!(
            "typed conflict {unit} blocked={} corrected={} frozen replay unchanged",
            blocked["id"], fresh["id"]
        );
        s.cleanup().await?;
    }
    Ok(())
}

#[tokio::test]
async fn bilingual_care_examples_keep_unknowns_and_separate_goals() -> anyhow::Result<()> {
    let Some(s) = Setup::new().await? else {
        return Ok(());
    };
    let pack: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/virtual-profiles/care.v1.json"
    )))?;
    let examples = pack["scenarios"].as_array().unwrap();
    assert_eq!(examples.len(), 4);
    for example in examples {
        for key in ["label", "note"] {
            for lang in ["zh", "en"] {
                assert!(!example[key][lang].as_str().unwrap().is_empty());
            }
        }
        let form = &example["define"];
        s.admin(form.clone(), S::OK).await?;
        let profile = s
            .admin(
                json!({"command":"create","scenario":form["scenario"]}),
                S::OK,
            )
            .await?;
        let purpose = form["purpose"].as_str().unwrap();
        let read = s.issue_for(&profile, purpose, "read", 300).await?;
        let expected = match purpose {
            "activity" => json!({"duration":30,"local_hour":null}),
            "diet" => json!({"servings":null}),
            "observation" => json!({"weight":null}),
            "goal" => json!({"goal_duration":null}),
            _ => panic!("unexpected purpose"),
        };
        assert_eq!(s.user(read.clone(), S::OK).await?, expected);
        let mut wrong = read;
        wrong["purpose"] = json!(if purpose == "goal" {
            "activity"
        } else {
            "goal"
        });
        s.user(wrong, S::FORBIDDEN).await?;
    }
    s.cleanup().await
}
mod equipment;
