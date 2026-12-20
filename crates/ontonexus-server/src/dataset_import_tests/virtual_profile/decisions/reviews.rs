use super::*;

struct Case {
    s: Setup,
    reviewer: Uuid,
    token: String,
    preview: Value,
    publish_grant: Value,
    rule_review: Value,
}

impl Case {
    async fn new(role: &str) -> anyhow::Result<Option<Self>> {
        let Some(s) = Setup::new().await? else {
            return Ok(None);
        };
        Self::run(s, "walk", role).await.map(Some)
    }
    async fn run(s: Setup, scenario: &str, role: &str) -> anyhow::Result<Self> {
        let c = &s.ctx;
        let (ready, rule_review) =
            release(c, scenario, "activity", "walk_minutes", "min", role).await?;
        Self::published(s, ready, rule_review).await
    }
    async fn published(s: Setup, ready: Value, rule_review: Value) -> anyhow::Result<Self> {
        let c = &s.ctx;
        let submit = request(&s, &s.profile, "activity", &ready).await?;
        let run = call(c, &c.session, submit, S::OK).await?;
        call(
            c,
            &c.session,
            json!({"command":"execute","run_id":run["run_id"]}),
            S::OK,
        )
        .await?;
        let reviewer = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO users(id,org_id,email,display_name,password_hash)
            VALUES($1,$2,$3,'reviewer','unused')",
        )
        .bind(reviewer)
        .bind(c.org)
        .bind(format!("{reviewer}@di.test"))
        .execute(&c.pool)
        .await?;
        sqlx::query("INSERT INTO kb_members(kb_id,user_id,role) VALUES($1,$2,'admin')")
            .bind(c.kb)
            .bind(reviewer)
            .execute(&c.pool)
            .await?;
        let token = crate::auth::issue_token(&c.state, reviewer)?;
        let mut preview = json!({"command":"preview","run_id":run["run_id"]});
        for action in ["read", "review"] {
            let grant = s
                .admin(
                    json!({"command":"issue","operation":action,"recipient":reviewer,
                "subject_id":s.profile["subject_id"],"profile_version":s.profile["profile_version"],
                "purpose":"activity","ttl_seconds":300}),
                    S::OK,
                )
                .await?;
            preview[format!("{action}_grant")] = grant["grant_version"].clone();
        }
        let publish_grant = s.issue("publish", 300).await?["grant_version"].clone();
        Ok(Self {
            s,
            reviewer,
            token,
            preview,
            publish_grant,
            rule_review,
        })
    }
    async fn send(&self, token: &str, body: Value, status: S) -> anyhow::Result<Value> {
        let c = &self.s.ctx;
        let req = Request::post(format!(
            "/api/v1/kbs/{}/virtual-profiles/decisions/reviews",
            c.kb
        ))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
        let (actual, out) = send_json(&c.app, req).await?;
        assert_eq!(actual, status, "{body} -> {out}");
        Ok(out)
    }
    async fn review(&self, body: Value, status: S) -> anyhow::Result<Value> {
        self.send(&self.token, body, status).await
    }
    async fn owner(&self, body: Value, status: S) -> anyhow::Result<Value> {
        self.send(&self.s.ctx.session, body, status).await
    }
    fn sign(&self, seen: &Value, decision: &str, opinion: &str) -> Value {
        let mut cmd = self.preview.clone();
        cmd["command"] = json!("sign");
        cmd["decision"] = json!(decision);
        cmd["opinion"] = json!(opinion);
        cmd["report_sha256"] = seen["report_sha256"].clone();
        cmd["body_sha256"] = seen["body_sha256"].clone();
        cmd
    }
    fn publish(&self, receipt: &Value) -> Value {
        json!({"command":"publish","run_id":self.preview["run_id"],"review_id":receipt["review_id"],
            "publish_grant":self.publish_grant})
    }
    fn delivery(&self, receipt: &Value) -> Value {
        json!({"command":"delivery","run_id":self.preview["run_id"],"review_id":receipt["review_id"]})
    }
    async fn cleanup(self) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM users WHERE id=$1")
            .bind(self.reviewer)
            .execute(&self.s.ctx.pool)
            .await?;
        self.s.cleanup().await
    }
}

#[tokio::test]
async fn independent_review_binds_report_and_body() -> anyhow::Result<()> {
    let Some(c) = Case::new("support").await? else {
        return Ok(());
    };
    c.owner(c.preview.clone(), S::FORBIDDEN).await?;
    c.send(&c.s.token, c.preview.clone(), S::FORBIDDEN).await?;
    let mut fake = c.preview.clone();
    fake["review_grant"] = fake["read_grant"].clone();
    c.review(fake, S::FORBIDDEN).await?;
    let seen = c.review(c.preview.clone(), S::OK).await?;
    assert!(!seen["body"]
        .to_string()
        .contains(c.s.profile["subject_id"].as_str().unwrap()));
    assert_eq!(seen["can_approve"], true);
    let sign = c.sign(&seen, "approved", "verified");
    for key in ["body_sha256", "report_sha256"] {
        let mut changed = sign.clone();
        changed[key] = json!("0".repeat(64));
        c.review(changed, S::CONFLICT).await?;
    }
    let receipt = c.review(sign.clone(), S::OK).await?;
    assert_eq!(receipt, c.review(sign, S::OK).await?);
    assert_eq!(receipt["reviewer_id"], json!(c.reviewer));
    assert_eq!(receipt["simulation"], true);
    assert!(receipt["signed_at"].is_string());
    c.review(c.sign(&seen, "rejected", "unsupported"), S::CONFLICT)
        .await?;
    let status = call(
        &c.s.ctx,
        &c.s.ctx.session,
        json!({"command":"report","run_id":c.preview["run_id"]}),
        S::OK,
    )
    .await?;
    assert_eq!(status["review_status"], receipt);
    let again = c.review(c.preview.clone(), S::OK).await?;
    assert_eq!(again["can_approve"], false);
    let retried = call(
        &c.s.ctx,
        &c.s.ctx.session,
        json!({"command":"execute","run_id":c.preview["run_id"]}),
        S::OK,
    )
    .await?;
    assert_eq!(retried["status"], "approved");
    let publish = c.publish(&receipt);
    let delivery = c.delivery(&receipt);
    c.owner(delivery.clone(), S::FORBIDDEN).await?;
    c.review(publish.clone(), S::FORBIDDEN).await?;
    let mut wrong = publish.clone();
    wrong["publish_grant"] = c.preview["review_grant"].clone();
    c.owner(wrong, S::FORBIDDEN).await?;
    let registered = c.owner(publish.clone(), S::OK).await?;
    assert_eq!(registered, c.owner(publish, S::OK).await?);
    let result = c.owner(delivery.clone(), S::OK).await?;
    assert_eq!(result["body"], seen["body"]);
    assert_eq!(result["body_sha256"], receipt["body_sha256"]);
    c.s.admin(
        json!({"command":"revoke","grant_version":c.preview["review_grant"]}),
        S::OK,
    )
    .await?;
    c.owner(delivery, S::FORBIDDEN).await?;
    c.cleanup().await
}

#[tokio::test]
async fn rejected_returned_and_excluded_are_not_deliverable() -> anyhow::Result<()> {
    for (role, decision, opinion) in [
        ("support", "rejected", "out_of_scope"),
        ("prohibit", "returned", "check_evidence"),
    ] {
        let Some(c) = Case::new(role).await? else {
            return Ok(());
        };
        let seen = c.review(c.preview.clone(), S::OK).await?;
        if role == "prohibit" {
            assert_eq!(seen["can_approve"], false);
            c.review(c.sign(&seen, "approved", "verified"), S::CONFLICT)
                .await?;
        }
        let receipt = c.review(c.sign(&seen, decision, opinion), S::OK).await?;
        c.review(c.sign(&seen, "approved", "verified"), S::CONFLICT)
            .await?;
        c.owner(c.publish(&receipt), S::FORBIDDEN).await?;
        c.owner(c.delivery(&receipt), S::FORBIDDEN).await?;
        c.cleanup().await?;
    }
    Ok(())
}

#[tokio::test]
async fn changed_inputs_or_publication_grant_block_delivery() -> anyhow::Result<()> {
    for cause in ["profile", "rule", "publish", "account", "owner_read"] {
        let Some(c) = Case::new("support").await? else {
            return Ok(());
        };
        let seen = c.review(c.preview.clone(), S::OK).await?;
        let receipt = c
            .review(c.sign(&seen, "approved", "verified"), S::OK)
            .await?;
        c.owner(c.publish(&receipt), S::OK).await?;
        let status = match cause {
            "profile" => {
                let mut revise = c.s.profile.clone();
                revise["command"] = json!("revise");
                revise["scenario"] = json!("walk");
                c.s.admin(revise, S::OK).await?;
                S::FORBIDDEN
            }
            "rule" => {
                let path = format!("reviews/{}/revoke", c.rule_review.as_str().unwrap());
                assert_eq!(
                    knowledge_call(&c.s.ctx, &path, Some(json!({"reason":"withdrawn"})))
                        .await?
                        .0,
                    S::OK
                );
                S::CONFLICT
            }
            "owner_read" => {
                c.s.admin(
                    json!({"command":"revoke","grant_version":seen["report"]["read_grant"]}),
                    S::OK,
                )
                .await?;
                S::FORBIDDEN
            }
            "publish" => {
                c.s.admin(
                    json!({"command":"revoke","grant_version":c.publish_grant}),
                    S::OK,
                )
                .await?;
                c.s.issue("publish", 300).await?;
                S::FORBIDDEN
            }
            _ => {
                sqlx::query("UPDATE users SET deactivated_at=clock_timestamp() WHERE id=$1")
                    .bind(c.reviewer)
                    .execute(&c.s.ctx.pool)
                    .await?;
                S::FORBIDDEN
            }
        };
        c.owner(c.delivery(&receipt), status).await?;
        c.cleanup().await?;
    }
    Ok(())
}

#[tokio::test]
async fn concurrent_revocation_prevents_signature() -> anyhow::Result<()> {
    let Some(c) = Case::new("support").await? else {
        return Ok(());
    };
    let seen = c.review(c.preview.clone(), S::OK).await?;
    let locked = lock_revocation(&c.s, c.preview["review_grant"].clone()).await?;
    tokio::try_join!(
        c.review(c.sign(&seen, "approved", "verified"), S::CONFLICT),
        commit_revocation_after_wait(&c.s, locked)
    )?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM virtual_decision_reviews WHERE kb_id=$1")
            .bind(c.s.ctx.kb)
            .fetch_one(&c.s.ctx.pool)
            .await?;
    assert_eq!(count, 0);
    c.cleanup().await
}

#[tokio::test]
async fn publication_revoked_during_delivery_does_not_return_body() -> anyhow::Result<()> {
    let Some(c) = Case::new("support").await? else {
        return Ok(());
    };
    let seen = c.review(c.preview.clone(), S::OK).await?;
    let receipt = c
        .review(c.sign(&seen, "approved", "verified"), S::OK)
        .await?;
    c.owner(c.publish(&receipt), S::OK).await?;
    let locked = lock_revocation(&c.s, c.publish_grant.clone()).await?;
    tokio::try_join!(
        c.owner(c.delivery(&receipt), S::CONFLICT),
        commit_revocation_after_wait(&c.s, locked)
    )?;
    let denied = c.owner(c.delivery(&receipt), S::FORBIDDEN).await?;
    assert!(denied.get("body").is_none());
    c.cleanup().await
}

async fn directory(c: &Case, token: &str) -> anyhow::Result<Value> {
    let ctx = &c.s.ctx;
    let response = ctx
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/kbs/{}/virtual-profiles", ctx.kb))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(response.status(), S::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let json: Value =
        serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 100000).await?)?;
    for key in [
        "report_sha256",
        "walk_minutes",
        "body_sha256",
        "candidate",
        "sample_value",
    ] {
        assert!(!json.to_string().contains(key));
    }
    Ok(json)
}

#[tokio::test]
async fn workspace_filters_profiles_grants_and_runs_by_session() -> anyhow::Result<()> {
    let Some(c) = Case::new("support").await? else {
        return Ok(());
    };
    let issuer = directory(&c, &c.s.token).await?;
    assert_eq!(issuer["issuer"], true);
    assert_eq!(issuer["runs"], json!([]));
    assert_eq!(issuer["profiles"][0]["grants"].as_array().unwrap().len(), 5);
    for (token, mine, count) in [(&c.s.ctx.session, true, 3), (&c.token, false, 2)] {
        let result = directory(&c, token).await?;
        assert_eq!(result["members"], json!([]));
        assert_eq!(result["issuer"], false);
        assert_eq!(result["runs"][0]["id"], c.preview["run_id"]);
        assert_eq!(result["runs"][0]["mine"], mine);
        assert_eq!(
            result["profiles"][0]["grants"].as_array().unwrap().len(),
            count
        );
        assert_eq!(result["snapshots"][0]["purpose"], "activity");
    }
    c.s.admin(
        json!({"command":"revoke","grant_version":c.preview["review_grant"]}),
        S::OK,
    )
    .await?;
    assert_eq!(directory(&c, &c.token).await?["runs"], json!([]));
    c.s.admin(
        json!({"command":"revoke","grant_version":c.preview["read_grant"]}),
        S::OK,
    )
    .await?;
    assert_eq!(directory(&c, &c.token).await?["profiles"], json!([]));
    c.cleanup().await
}

#[tokio::test]
async fn published_history_and_public_channels_are_separate() -> anyhow::Result<()> {
    let Some(c) = Case::new("support").await? else {
        return Ok(());
    };
    let ctx = &c.s.ctx;
    let seen = c.review(c.preview.clone(), S::OK).await?;
    let hg = c.s.issue("history", 300).await?["grant_version"].clone();
    let history = json!({"command":"history","run_id":c.preview["run_id"],"history_grant":hg});
    call(ctx, &ctx.session, history.clone(), S::FORBIDDEN).await?;
    let receipt = c
        .review(c.sign(&seen, "approved", "verified"), S::OK)
        .await?;
    c.owner(c.publish(&receipt), S::OK).await?;
    call(
        ctx,
        &ctx.session,
        json!({"command":"report","run_id":c.preview["run_id"]}),
        S::FORBIDDEN,
    )
    .await?;
    call(ctx, &c.token, history.clone(), S::FORBIDDEN).await?;
    let mut wrong = history.clone();
    wrong["history_grant"] = c.publish_grant.clone();
    call(ctx, &ctx.session, wrong, S::FORBIDDEN).await?;
    let replay = call(ctx, &ctx.session, history.clone(), S::OK).await?;
    assert_eq!(replay["report"], seen["report"]);
    assert_eq!(replay["review_status"], receipt);
    assert!(replay["history"]["published"].is_string());
    assert!(replay.get("body").is_none());
    check_public_channels(&c, &seen, &receipt, &hg, "Threshold").await?;
    let locked = lock_revocation(&c.s, hg).await?;
    let (denied, ()) = tokio::try_join!(
        call(ctx, &ctx.session, history.clone(), S::CONFLICT),
        commit_revocation_after_wait(&c.s, locked)
    )?;
    assert!(denied.get("report").is_none());
    call(ctx, &ctx.session, history.clone(), S::FORBIDDEN).await?;
    c.owner(c.delivery(&receipt), S::OK).await?;
    let mut renewed = history;
    renewed["history_grant"] = c.s.issue("history", 300).await?["grant_version"].clone();
    call(ctx, &ctx.session, renewed.clone(), S::OK).await?;
    c.s.admin(
        json!({"command":"revoke","grant_version":c.preview["read_grant"]}),
        S::OK,
    )
    .await?;
    call(ctx, &ctx.session, renewed, S::FORBIDDEN).await?;
    c.cleanup().await
}

#[tokio::test]
async fn reviewer_preview_ends_at_publication() -> anyhow::Result<()> {
    let Some(c) = Case::new("support").await? else {
        return Ok(());
    };
    let seen = c.review(c.preview.clone(), S::OK).await?;
    let sign = c.sign(&seen, "approved", "verified");
    let receipt = c.review(sign.clone(), S::OK).await?;
    c.review(c.preview.clone(), S::OK).await?;
    c.owner(c.publish(&receipt), S::OK).await?;
    let denied = c.review(c.preview.clone(), S::FORBIDDEN).await?;
    assert!(denied.get("body").is_none() && denied.get("report").is_none());
    assert_eq!(directory(&c, &c.token).await?["runs"], json!([]));
    assert_eq!(c.review(sign, S::OK).await?, receipt);
    assert_eq!(
        c.owner(c.delivery(&receipt), S::OK).await?["body"],
        seen["body"]
    );
    c.cleanup().await
}

#[tokio::test]
async fn reviewer_preview_cannot_reopen_signed_run_with_new_grant() -> anyhow::Result<()> {
    let Some(c) = Case::new("support").await? else {
        return Ok(());
    };
    let seen = c.review(c.preview.clone(), S::OK).await?;
    c.review(c.sign(&seen, "returned", "check_evidence"), S::OK)
        .await?;
    c.s.admin(
        json!({"command":"revoke","grant_version":c.preview["review_grant"]}),
        S::OK,
    )
    .await?;
    let grant =
        c.s.admin(
            json!({"command":"issue","operation":"review","recipient":c.reviewer,
         "subject_id":c.s.profile["subject_id"],"profile_version":c.s.profile["profile_version"],
         "purpose":"activity","ttl_seconds":300}),
            S::OK,
        )
        .await?;
    let mut cmd = c.preview.clone();
    cmd["review_grant"] = grant["grant_version"].clone();
    assert_eq!(directory(&c, &c.token).await?["runs"], json!([]));
    c.review(cmd, S::FORBIDDEN).await?;
    c.cleanup().await
}

#[tokio::test]
async fn candidates_isolate_guards_inputs_and_signed_delivery() -> anyhow::Result<()> {
    for mode in ["mixed", "all_allowed"] {
        let Some(c) = Case::new(mode).await? else {
            return Ok(());
        };
        let seen = c.review(c.preview.clone(), S::OK).await?;
        let report = &seen["report"];
        let rows = report["decision"]["items"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        let get = |name: &str| rows.iter().find(|row| row["name"] == name).unwrap();
        let mixed = mode == "mixed";
        for (name, expected) in [
            ("A", if mixed { "exclude" } else { "allow" }),
            ("B", "allow"),
            ("C", if mixed { "needs_data" } else { "allow" }),
        ] {
            let row = get(name);
            assert_eq!(row["verdict"], expected);
            let checks = row["checks"].as_array().unwrap();
            assert_eq!(row["subject"], checks[0]["rule"]);
            assert_eq!(checks.len(), if name == "A" { 3 } else { 2 });
            assert!(checks.iter().any(|check| check["name"] == "Shared"));
            assert_eq!(
                checks.iter().any(|check| check["name"] == "Guard"),
                name == "A"
            );
            for check in checks {
                assert_eq!(check["sha256"].as_str().unwrap().len(), 64);
                assert_eq!(
                    check["readings"][0]["mapping_sources"]
                        .as_array()
                        .unwrap()
                        .len(),
                    1
                );
            }
            eprintln!(
                "candidate {name} {} {expected} checks={}",
                row["subject"],
                checks.len()
            );
        }
        assert!(!seen["body"]
            .to_string()
            .contains(c.s.profile["subject_id"].as_str().unwrap()));
        assert_eq!(seen["can_approve"], true);
        assert_eq!(seen["body"]["items"], report["candidates"]);
        let sign = c.sign(&seen, "approved", "verified");
        if mixed {
            assert_eq!(report["limits"][0]["candidate"], get("A")["subject"]);
            assert_eq!(report["missing"][0]["candidate"], get("C")["subject"]);
            assert_eq!(report["candidates"].as_array().unwrap().len(), 1);
            assert_eq!(report["candidates"][0]["name"], "B");
            let r = c
                .review(c.sign(&seen, "returned", "missing_input"), S::OK)
                .await?;
            c.owner(c.publish(&r), S::FORBIDDEN).await?;
        } else {
            let r = c.review(sign, S::OK).await?;
            c.owner(c.publish(&r), S::OK).await?;
            let delivery = c.owner(c.delivery(&r), S::OK).await?;
            assert_eq!(delivery["body"], seen["body"]);
            let history = c.s.issue("history", 300).await?;
            let replay=call(&c.s.ctx,&c.s.ctx.session,json!({"command":"history","run_id":c.preview["run_id"],"history_grant":history["grant_version"]}),S::OK).await?;
            assert_eq!(replay["report"], *report);
        }
        c.cleanup().await?;
    }
    Ok(())
}

#[tokio::test]
async fn candidates_c35_and_global_guards() -> anyhow::Result<()> {
    for mode in ["c35", "global_missing", "global_review", "global_prohibit"] {
        let Some(c) = Case::new(mode).await? else {
            return Ok(());
        };
        let seen = c.review(c.preview.clone(), S::OK).await?;
        let report = &seen["report"];
        let rows = report["decision"]["items"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        let body = &seen["body"];
        let sign = c.sign(&seen, "approved", "verified");
        if mode == "c35" {
            for (name, verdict) in [
                ("A", "allow"),
                ("B", "exclude"),
                ("C", "needs_data"),
                ("D", "allow"),
            ] {
                let row = rows.iter().find(|r| r["name"] == name).unwrap();
                assert_eq!(row["verdict"], verdict);
                assert_eq!(row["checks"][1]["name"], format!("{name}2"));
            }
            assert!(!seen["body"]
                .to_string()
                .contains(c.s.profile["subject_id"].as_str().unwrap()));
            assert_eq!(seen["can_approve"], true);
            let items = body["items"].as_array().unwrap();
            assert_eq!(items.len(), 2);
            assert_eq!(items[0]["name"], "A");
            assert_eq!(items[1]["name"], "D");
            for name in ["A", "D"] {
                let item = items.iter().find(|i| i["name"] == name).unwrap();
                let hit = &rows.iter().find(|r| r["name"] == name).unwrap()["checks"][0];
                assert_eq!(item["rule"], hit["rule"]);
                assert_eq!(item["evidence"]["rule_sha256"], hit["sha256"]);
                assert_eq!(
                    item["evidence"]["sources"],
                    hit["readings"][0]["mapping_sources"]
                );
            }
            assert!(body.get("groups").is_none());
            assert!(!body.to_string().contains("readings"));
            assert_eq!(report["input_sha256"].as_str().unwrap().len(), 64);
            let mut tampered = sign.clone();
            let mut reversed = body.clone();
            reversed["items"].as_array_mut().unwrap().reverse();
            tampered["body_sha256"] =
                json!(ontonexus_ingest::structured::canonical_sha256(&reversed));
            c.review(tampered, S::CONFLICT).await?;
            let receipt = c.review(sign, S::OK).await?;
            c.owner(c.publish(&receipt), S::OK).await?;
            assert_eq!(c.owner(c.delivery(&receipt), S::OK).await?["body"], *body);
            let history = c.s.issue("history", 300).await?;
            let replay=call(&c.s.ctx,&c.s.ctx.session,json!({"command":"history","run_id":c.preview["run_id"],"history_grant":history["grant_version"]}),S::OK).await?;
            assert_eq!(replay["report"], *report);
            c.s.admin(
                json!({"command":"revoke","grant_version":c.preview["review_grant"]}),
                S::OK,
            )
            .await?;
            c.owner(c.delivery(&receipt), S::FORBIDDEN).await?;
        } else {
            let expected = match mode {
                "global_missing" => "needs_data",
                "global_review" => "needs_review",
                _ => "exclude",
            };
            assert!(rows.iter().all(|row| row["verdict"] == expected));
            assert_eq!(body["items"], json!([]));
            assert_eq!(seen["can_approve"], false);
            c.review(sign, S::CONFLICT).await?;
        }
        eprintln!(
            "{mode}: 4 reviewed, {} deliverable",
            body["items"].as_array().unwrap().len()
        );
        c.cleanup().await?;
    }
    Ok(())
}

#[tokio::test]
async fn publication_wins_over_waiting_preview() -> anyhow::Result<()> {
    let Some(c) = Case::new("support").await? else {
        return Ok(());
    };
    let seen = c.review(c.preview.clone(), S::OK).await?;
    let receipt = c
        .review(c.sign(&seen, "approved", "verified"), S::OK)
        .await?;
    let ctx = &c.s.ctx;
    let run: Uuid = serde_json::from_value(c.preview["run_id"].clone())?;
    let mut tx = ctx.pool.begin().await?;
    let pid:i32=sqlx::query_scalar("SELECT pg_backend_pid() FROM virtual_decision_requests WHERE kb_id=$1 AND run_id=$2 FOR UPDATE")
        .bind(ctx.kb).bind(run).fetch_one(&mut *tx).await?;
    sqlx::query("INSERT INTO virtual_decision_publications(kb_id,run_id,review_id,publisher_id,publish_grant) VALUES($1,$2,$3,$4,$5)")
        .bind(ctx.kb).bind(run).bind(serde_json::from_value::<Uuid>(receipt["review_id"].clone())?).bind(ctx.user)
        .bind(serde_json::from_value::<Uuid>(c.publish_grant.clone())?).execute(&mut *tx).await?;
    let (denied, ()) = tokio::try_join!(
        c.review(c.preview.clone(), S::CONFLICT),
        commit_revocation_after_wait(&c.s, (tx, pid))
    )?;
    assert!(denied.get("report").is_none());
    c.review(c.preview.clone(), S::FORBIDDEN).await?;
    c.cleanup().await
}

#[tokio::test]
async fn reactivation_cannot_reopen_previous_review_grants() -> anyhow::Result<()> {
    let Some(c) = Case::new("support").await? else {
        return Ok(());
    };
    let ctx = &c.s.ctx;
    c.review(c.preview.clone(), S::OK).await?;
    ontonexus_store::accounts::deactivate_user(&ctx.pool, c.reviewer, ctx.user).await?;
    ontonexus_store::accounts::reactivate_user(&ctx.pool, c.reviewer, ctx.user).await?;
    let fresh = crate::auth::issue_token(&ctx.state, c.reviewer)?;
    c.send(&fresh, c.preview.clone(), S::FORBIDDEN).await?;
    c.cleanup().await
}

#[cfg(feature = "uci287-bench")]
#[tokio::test]
#[ignore = "requires the pinned UCI 287 manifest and a disposable local database"]
async fn uci287_public_walk() -> anyhow::Result<()> {
    use ontonexus_store::virtual_profiles::uci287::{Observation, OBSERVATION};
    use sha2::{Digest, Sha256};
    let url = std::env::var("ONTONEXUS_DATABASE_URL")?;
    let target = url.rsplit('@').next().unwrap_or_default();
    anyhow::ensure!(target.starts_with("127.0.0.1:") && target.ends_with("/uci287_test"));
    let bytes = std::fs::read(std::env::var("ONTONEXUS_UCI287_MANIFEST")?)?;
    anyhow::ensure!(
        Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
            == "c7c26987617b934b650c3fbf7d11c1f33a60a73d9b9aa6985bc5ccf192e3dc5f",
        "unexpected benchmark manifest"
    );
    let input: Value = serde_json::from_slice(&bytes)?;
    let cases = input["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 15);
    let mut totals = std::collections::BTreeMap::new();
    // Fixed prefix controls from one walk, never counted as additional participants.
    let mut short = cases[0].clone();
    let mut medium = short.clone();
    assert!(short["samples"].as_u64().unwrap() > 4680);
    short["samples"] = json!(1560);
    short["expected"] = json!(["allow", "allow", "needs_data", "allow"]);
    medium["samples"] = json!(4680);
    medium["expected"] = json!(["exclude", "allow", "needs_data", "allow"]);
    for (index, case) in cases.iter().chain([&short, &medium]).enumerate() {
        let mut s = Setup::new().await?.expect("local database");
        let scenario = "uci287_v1";
        s.admin(json!({"command":"define","scenario":scenario,"domain":"care","purpose":"activity",
             "fields":[{"source":"uci287_duration","target":"walk_minutes","kind":"decimal","unit":"min","sample":"missing"}]}),S::OK).await?;
        s.profile = s
            .admin(json!({"command":"create","scenario":scenario}), S::OK)
            .await?;
        let samples = case["samples"].as_u64().unwrap();
        let observation = Observation {
            kb: s.ctx.kb,
            subject: serde_json::from_value(s.profile["subject_id"].clone())?,
            version: serde_json::from_value(s.profile["profile_version"].clone())?,
            actor: s.ctx.user,
            samples,
            prefix: index >= cases.len(),
            source_sha256: case["source_sha256"].as_str().unwrap().into(),
        };
        let c = OBSERVATION
            .scope(observation, Case::run(s, scenario, "uci287"))
            .await?;
        let seen = c.review(c.preview.clone(), S::OK).await?;
        let decision = &seen["report"]["decision"];
        assert_eq!(
            decision["benchmark"]["source_sha256"],
            case["source_sha256"]
        );
        let rows = decision["items"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        let mut allowed = vec![];
        for (idx, name) in ["A", "B", "C", "D"].into_iter().enumerate() {
            let row = &rows[idx];
            assert_eq!(row["name"], name);
            assert_eq!(row["verdict"], case["expected"][idx]);
            if index < cases.len() {
                *totals
                    .entry(row["verdict"].as_str().unwrap().to_owned())
                    .or_insert(0) += 1;
            }
            let checks = row["checks"].as_array().unwrap();
            assert_eq!(checks.len(), 2);
            assert_eq!(checks[1]["name"], format!("{name}2"));
            let reading = &checks[0]["readings"][0];
            assert_eq!(reading["source_field"], "uci287_duration");
            assert_eq!(reading["unit"], "min");
            assert!((reading["value"].as_f64().unwrap() * 3120.0 - samples as f64).abs() < 2e-6);
            if name == "C" {
                let missing = &checks[1]["readings"][0];
                assert_eq!(missing["field"], "activity_hour");
                assert_eq!(missing["issue"], "unmapped");
                assert!(missing["value"].is_null());
            }
            if case["expected"][idx] == "allow" {
                let item = &seen["body"]["items"][allowed.len()];
                assert_eq!(item["evidence"]["rule_sha256"], checks[0]["sha256"]);
                assert_eq!(item["evidence"]["sources"], reading["mapping_sources"]);
                allowed.push(name);
            }
        }
        assert_eq!(seen["can_approve"], true);
        let receipt = c
            .review(c.sign(&seen, "approved", "verified"), S::OK)
            .await?;
        assert_eq!(receipt["simulation"], true);
        c.owner(c.publish(&receipt), S::OK).await?;
        let delivery = c.owner(c.delivery(&receipt), S::OK).await?;
        assert_eq!(delivery["body"], seen["body"]);
        assert_eq!(delivery["body_sha256"], receipt["body_sha256"]);
        let items = delivery["body"]["items"].as_array().unwrap();
        assert!(items
            .iter()
            .map(|i| i["name"].as_str().unwrap())
            .eq(allowed));
        assert!(!delivery.to_string().contains("samples"));
        assert!(!delivery.to_string().contains("readings"));
        let hg = c.s.issue("history", 300).await?;
        let history = json!({"command":"history","run_id":c.preview["run_id"],"history_grant":hg["grant_version"]});
        let ctx = &c.s.ctx;
        let replay = call(ctx, &ctx.session, history.clone(), S::OK).await?;
        assert_eq!(replay["report"], seen["report"]);
        c.s.admin(
            json!({"command":"revoke","grant_version":c.preview["review_grant"]}),
            S::OK,
        )
        .await?;
        c.owner(c.delivery(&receipt), S::FORBIDDEN).await?;
        call(ctx, &ctx.session, history, S::FORBIDDEN).await?;
        eprintln!(
            "verified run={} review={}",
            c.preview["run_id"], receipt["review_id"]
        );
        if index >= cases.len() {
            eprintln!("prefix control {}s passed", samples / 52);
        }
        // Retain the private rows only until the local post-run audit destroys the database.
    }
    eprintln!("UCI287 results {totals:?}");
    Ok(())
}

mod prepared_review;

async fn check_public_channels(
    c: &Case,
    seen: &Value,
    receipt: &Value,
    hg: &Value,
    expected_rule: &str,
) -> anyhow::Result<()> {
    use tower::ServiceExt;
    let ctx = &c.s.ctx;
    let history = json!({"command":"history","run_id":c.preview["run_id"],"history_grant":hg});
    let (_, pat) =
        ontonexus_store::tokens::issue(&ctx.pool, ctx.user, "audit", "read", Some(&[ctx.kb]), None)
            .await?;
    call(ctx, &pat, history.clone(), S::UNAUTHORIZED).await?;
    let public_only = |text: &str| {
        for key in [
            hg,
            &c.preview["run_id"],
            &seen["report_sha256"],
            &receipt["review_id"],
            &c.s.profile["subject_id"],
            &seen["body_sha256"],
        ] {
            assert!(!text.contains(key.as_str().unwrap()));
        }
    };
    for format in ["turtle", "jsonld"] {
        let response = ctx
            .app
            .clone()
            .oneshot(
                Request::get(format!("/api/v1/kbs/{}/export?format={format}", ctx.kb))
                    .header(header::AUTHORIZATION, format!("Bearer {}", ctx.session))
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(response.status(), S::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024).await?;
        let text = std::str::from_utf8(&bytes)?;
        assert!(text.contains("mapping-example"));
        public_only(text);
    }
    let req = Request::post(format!("/api/v1/kbs/{}/mcp", ctx.kb))
        .header(header::AUTHORIZATION, format!("Bearer {pat}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string(),
        ))?;
    let (status, res) = send_json(&ctx.app, req).await?;
    assert_eq!(status, S::OK);
    let tools = res["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    assert!(tools
        .iter()
        .all(|t| !t["name"].as_str().unwrap().contains("virtual")));
    public_only(&res.to_string());
    let req=Request::post(format!("/api/v1/kbs/{}/mcp",ctx.kb))
        .header(header::AUTHORIZATION,format!("Bearer {pat}")).header(header::CONTENT_TYPE,"application/json")
        .body(Body::from(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_rules","arguments":{}}}).to_string()))?;
    let (status, rules) = send_json(&ctx.app, req).await?;
    assert_eq!(status, S::OK);
    assert!(
        rules["result"]["content"]
            .to_string()
            .contains(expected_rule),
        "{rules}"
    );
    public_only(&rules.to_string());
    Ok(())
}
