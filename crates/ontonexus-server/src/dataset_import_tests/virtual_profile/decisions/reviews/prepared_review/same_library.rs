use super::*;

pub(super) async fn import(s: &Setup, bundle: &Value) -> anyhow::Result<String> {
    let ctx = &s.ctx;
    let id = ctx
        .upload(
            "review",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec(bundle)?)],
        )
        .await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]["issue_summary"]
    );
    ctx.commit(&id).await?;
    Ok(id)
}

const SCOPE: &str = "virtual:combined_v1";

async fn list(s: &Setup, ids: &[String]) -> anyhow::Result<Value> {
    let query = format!(
        "reviews?import_id={}&purpose=activity&scope={SCOPE}",
        ids[0]
    );
    let extra = if ids.len() > 1 {
        format!("&additional_import_ids={}", ids[1..].join(","))
    } else {
        String::new()
    };
    let (code, res) = knowledge_call(&s.ctx, &(query + &extra), None).await?;
    assert_eq!(code, S::OK, "{res}");
    Ok(res["items"].clone())
}

#[tokio::test]
async fn combined_review() -> anyhow::Result<()> {
    let pack: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/kangyang/review/walking-v2.json"
    )))?;
    for (group, combined) in [
        (vec![4, 5], false),
        (vec![5, 4], false),
        (vec![1, 2, 3], false),
        (vec![4, 5], true),
        (vec![1, 2, 3], true),
    ] {
        let Some(mut s) = Setup::new().await? else {
            return Ok(());
        };
        sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
            .bind(s.ctx.user)
            .execute(&s.ctx.pool)
            .await?;
        let mut fields = std::collections::BTreeMap::new();
        let mut ids = vec![];
        let mut count = 0;
        let mut prepared = vec![];
        for r in pack["rules"].as_array().unwrap() {
            prepared.push(s.admin(json!({"command":"prepare_review","pack":pack,"rule_id":r["id"],"from":"2020-01-01T00:00:00Z","until":"2099-01-01T00:00:00Z"}),S::OK).await?);
        }
        if combined {
            let selected: Vec<_> = group
                .iter()
                .map(|&i| &prepared[i]["meta"]["rule"]["id"])
                .collect();
            let out=s.admin(json!({"command":"prepare_review","pack":pack,"rule_id":selected[0],"additional_rule_ids":selected[1..],"from":"2020-01-01T00:00:00Z","until":"2099-01-01T00:00:00Z"}),S::OK).await?;
            assert_eq!(
                out["additional_meta"].as_array().unwrap().len(),
                group.len() - 1
            );
            ids.push(import(&s, &out["bundle"]).await?);
        }
        for &i in &group {
            let out: &Value = &prepared[i];
            let id = import(&s, &out["bundle"]).await?;
            let single = list(&s, std::slice::from_ref(&id)).await?;
            let n = out["fields"].as_array().unwrap().len();
            assert_eq!(single.as_array().unwrap().len(), n + 1);
            if !combined {
                ids.push(id);
            }
            count += n;
            for f in out["fields"].as_array().unwrap() {
                fields.insert(f["source"].as_str().unwrap(), f.clone());
            }
        }
        let copy = import(&s, &prepared[group[0]]["bundle"]).await?;
        assert_eq!(
            list(&s, std::slice::from_ref(&copy))
                .await?
                .as_array()
                .unwrap()
                .len(),
            prepared[group[0]]["fields"].as_array().unwrap().len() + 1
        );
        assert_eq!(fields.len(), if group.len() == 2 { 11 } else { 9 });
        let items = list(&s, &ids).await?;
        assert_eq!(items.as_array().unwrap().len(), count + group.len());
        for (key, f) in &mut fields {
            f["sample"] = json!(if key.starts_with("except_")
                || matches!(*key, "window_postop_day_one" | "is_phase_postop_day_one")
            {
                "no"
            } else {
                "yes"
            });
        }
        s.admin(json!({"command":"define","scenario":"combined_v1","domain":"care","purpose":"activity","fields":fields.values().collect::<Vec<_>>()}),S::OK).await?;
        s.profile = s
            .admin(json!({"command":"create","scenario":"combined_v1"}), S::OK)
            .await?;
        let context = json!({"import_id":ids[0],"additional_import_ids":ids[1..],"purpose":"activity","scope":SCOPE});
        let mut required = std::collections::BTreeSet::new();
        let mut units = json!({});
        let mut effects = json!({});
        let mut constraints = json!({});
        let mut review = Value::Null;
        let ctx = &s.ctx;
        for item in items.as_array().unwrap() {
            let sha = item["target_sha256"].as_str().unwrap();
            let t = &item["target"];
            let (code,res)=knowledge_call(ctx,"reviews",Some(json!({"context":context,"decision":"approved","target_sha256":sha,"reason":"isolated mapping check"}))).await?;
            assert_eq!(code, S::OK, "{res}");
            if t["kind"] == "rule" {
                required.insert(format!("rule:{}", t["rule"].as_str().unwrap()));
                effects[sha] = json!("support");
                constraints[sha] = json!([]);
            } else {
                required.insert(format!("attribute_fact:{}", t["fact"].as_str().unwrap()));
                units[t["predicate"].as_str().unwrap()] = t["unit"].clone();
                if t["predicate_key"] == "age_at_least_65" {
                    review = res["id"].clone();
                }
            }
        }
        eprintln!(
            "group={group:?} combined={combined} sources={count} required={}",
            required.len()
        );
        assert_eq!(required.len(), fields.len() + group.len());
        let policy = json!({"purpose":"activity","scope":SCOPE,"required":required,"signoff":"isolated review only","decision":{"schema":"candidates.v1","units":units,"effects":effects,"constraints":constraints}});
        let (code, res) = knowledge_call(ctx, "policies", Some(policy.clone())).await?;
        assert_eq!(code, S::OK, "{res}");
        let (_, draft) = knowledge_call(ctx, "snapshots", Some(json!({"context":context}))).await?;
        let (code, ready) = snapshot_action(ctx, &draft, "publish").await?;
        assert_eq!(code, S::OK, "{draft} {ready}");
        // A subset cannot publish under the same purpose and mandatory policy.
        let partial = json!({"import_id":copy,"purpose":"activity","scope":SCOPE});
        let (code, subset) =
            knowledge_call(ctx, "snapshots", Some(json!({"context":partial}))).await?;
        assert_eq!(code, S::OK);
        assert!(subset["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["code"] == "critical_missing"));
        assert_eq!(
            snapshot_action(ctx, &subset, "publish").await?.0,
            S::CONFLICT
        );
        let mut shorter = policy;
        shorter["previous_id"] = res["id"].clone();
        shorter["revision_reason"] = json!("attempted silent removal");
        shorter["required"].as_array_mut().unwrap().pop();
        assert_eq!(
            knowledge_call(ctx, "policies", Some(shorter)).await?.0,
            S::UNPROCESSABLE_ENTITY
        );
        let c = Case::published(s, ready.clone(), review).await?;
        let seen = c.review(c.preview.clone(), S::OK).await?;
        assert_eq!(
            seen["report"]["decision"]["items"]
                .as_array()
                .unwrap()
                .len(),
            group.len()
        );
        for row in seen["report"]["decision"]["items"].as_array().unwrap() {
            let check = &row["checks"][0]["review_only"];
            let id = &check["meta"]["rule"]["id"];
            assert!(group.iter().any(|&i| pack["rules"][i]["id"] == *id));
            assert_eq!(
                check["reason"],
                match id.as_str().unwrap() {
                    "KY-CONTRA-000155" => "review",
                    "KY-CONTRA-000299" => "outside",
                    _ => "hold",
                }
            );
        }
        assert_eq!(seen["report"]["candidates"], json!([]));
        assert_eq!(seen["can_approve"], false);
        for (index, out) in prepared.iter().enumerate() {
            if !group.contains(&index) {
                import(&c.s, &out["bundle"]).await?;
            }
        }
        let ctx = &c.s.ctx;
        let replay = call(
            ctx,
            &ctx.session,
            json!({"command":"report","run_id":c.preview["run_id"]}),
            S::OK,
        )
        .await?;
        assert_eq!(replay["report"], seen["report"]);
        let submit = json!({"command":"submit","request_id":Uuid::now_v7(),"subject_id":c.s.profile["subject_id"],"profile_version":c.s.profile["profile_version"],"purpose":"activity","read_grant":replay["report"]["read_grant"],"execute_grant":replay["report"]["execute_grant"],"snapshot_id":ready["id"],"snapshot_sha256":ready["snapshot_sha256"]});
        let run = call(ctx, &ctx.session, submit, S::OK).await?;
        call(
            ctx,
            &ctx.session,
            json!({"command":"execute","run_id":run["run_id"]}),
            S::OK,
        )
        .await?;
        // Capture the two persisted runs before fixture cleanup.
        let stored: Vec<(Uuid, String, Value)> = sqlx::query_as(
            "SELECT q.run_id,d.report_sha256,d.report FROM virtual_decision_requests q
             JOIN virtual_decision_reports d USING(kb_id,run_id)
             WHERE q.kb_id=$1 AND q.snapshot_id=$2 AND q.snapshot_sha256=$3 ORDER BY q.run_id",
        )
        .bind(ctx.kb)
        .bind(serde_json::from_value::<Uuid>(ready["id"].clone())?)
        .bind(ready["snapshot_sha256"].as_str().unwrap())
        .fetch_all(&ctx.pool)
        .await?;
        assert_eq!(stored.len(), 2);
        for (id, hash, report) in stored {
            assert_eq!(report["candidates"], json!([]));
            assert_eq!(
                report["decision"]["items"].as_array().unwrap().len(),
                group.len()
            );
            eprintln!(
                "persisted snapshot={} sha={} run={id} report={hash} candidates=0",
                ready["id"], ready["snapshot_sha256"]
            );
        }
        let path = format!("reviews/{}/revoke", c.rule_review.as_str().unwrap());
        assert_eq!(
            knowledge_call(ctx, &path, Some(json!({"reason":"withdrawn"})))
                .await?
                .0,
            S::OK
        );
        c.review(c.preview.clone(), S::CONFLICT).await?;
        let (_, draft) = knowledge_call(ctx, "snapshots", Some(json!({"context":context}))).await?;
        assert_eq!(
            snapshot_action(ctx, &draft, "publish").await?.0,
            S::CONFLICT
        );
        c.cleanup().await?;
    }
    Ok(())
}

#[tokio::test]
async fn virtual_policy_revision_requires_complete_scope() -> anyhow::Result<()> {
    let Some(s) = Setup::new().await? else {
        return Ok(());
    };
    let ctx = &s.ctx;
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    let guard = "c".repeat(64);
    let mut policy = json!({"purpose":"activity","scope":SCOPE,"required":[format!("rule:{}",Uuid::now_v7()),format!("rule:{}",Uuid::now_v7())],
        "signoff":"isolated approval","decision":{"schema":"candidates.v1","units":{(Uuid::now_v7().to_string()):"bool"},
        "effects":{(&a):"support",(&b):"support",(&guard):"review"},"constraints":{(&a):[guard],(&b):[guard]},"global":[guard]}});
    let (status, first) = knowledge_call(ctx, "policies", Some(policy.clone())).await?;
    assert_eq!(status, S::OK, "{first}");
    policy["previous_id"] = first["id"].clone();
    for change in ["remove", "replace", "downgrade", "global", "role", "blank"] {
        let mut altered = policy.clone();
        match change {
            "remove" => {
                altered["required"].as_array_mut().unwrap().pop();
            }
            "replace" => altered["required"][0] = json!(format!("rule:{}", Uuid::now_v7())),
            "downgrade" => altered["decision"] = Value::Null,
            "global" => altered["decision"]["global"] = json!([]),
            "role" => altered["decision"]["effects"][&guard] = json!("prohibit"),
            _ => {
                altered["decision"]["global"] = json!([]);
                altered["revision_reason"] = json!(" ");
            }
        }
        let (status, res) = knowledge_call(ctx, "policies", Some(altered)).await?;
        assert_eq!(status, S::UNPROCESSABLE_ENTITY, "{change}: {res}");
    }
    policy["decision"]["global"] = json!([]);
    policy["decision"]["constraints"][&b] = json!([]);
    assert_eq!(
        knowledge_call(ctx, "policies", Some(policy.clone()))
            .await?
            .0,
        S::UNPROCESSABLE_ENTITY
    );
    policy["revision_reason"] = json!("approved local scope for A");
    policy["required"]
        .as_array_mut()
        .unwrap()
        .push(json!(format!("rule:{}", Uuid::now_v7())));
    let (left, right) = tokio::join!(
        knowledge_call(ctx, "policies", Some(policy.clone())),
        knowledge_call(ctx, "policies", Some(policy))
    );
    let mut codes = [left?.0.as_u16(), right?.0.as_u16()];
    codes.sort();
    assert_eq!(codes, [200, 409]);
    s.cleanup().await
}
