//! Synthetic equipment fixture. Model output is untrusted until independently checked.
use super::*;
fn template() -> Value {
    let mut form: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/virtual-profiles/equipment.v1.json"
    )))
    .unwrap();
    form["command"] = json!("define");
    form
}

pub(super) async fn prepare(ctx: &Ctx, path: &str) -> anyhow::Result<()> {
    let input: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let d = &input["draft"];
    anyhow::ensure!(
        d == &json!({"inspect_min":120,"lubricate_min":150,"block_state":"locked","vibration_mm_s":4})
    );
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    sqlx::query("INSERT INTO virtual_profile_issuers VALUES ($1,$2)")
        .bind(ctx.kb)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    post(&ctx.app, ctx.kb, &ctx.session, template(), S::OK).await?;
    sqlx::query("DELETE FROM virtual_profile_issuers WHERE kb_id=$1 AND actor_id=$2")
        .bind(ctx.kb)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let mut attrs = vec![json!({"key":"plan","label":"Plan","datatype":"text","domains":["fan"]})];
    let mut facts = vec![];
    for (key, ty, unit, value) in [
        ("elapsed", "number", "min", json!(0)),
        ("operating_mode", "text", "enum_mode", json!("ready")),
        ("velocity", "number", "mm_s", json!(1)),
    ] {
        attrs.push(json!({"key":key,"label":key,"datatype":ty,"unit":unit,"domains":["fan"]}));
        facts.push(json!({"record_id":key,"subject":"mapping","subject_type":"fan","attribute":key,"value":value,"phrase":format!("map {key}")}));
    }
    let mut rules = vec![];
    for (name, key, op, operand) in [
        ("Inspect", "elapsed", "gte", d["inspect_min"].clone()),
        ("Lubricate", "elapsed", "gte", d["lubricate_min"].clone()),
        ("Measure", "velocity", "gte", d["vibration_mm_s"].clone()),
        ("Lock", "operating_mode", "in", json!([d["block_state"]])),
    ] {
        rules.push(json!({"rule_key":name,"name":name,"subject_type":"fan","conditions":[{"group":0,"predicate":key,"op":op,"operand":operand}],"conclusion":{"kind":"attribute","predicate":"plan","value":name}}));
    }
    let bundle = json!({"classes":[{"key":"fan","label":"Fan"}],"attributes":attrs,"entities":[{"name":"mapping","type_key":"fan"}],"attribute_facts":facts,"business_rules":rules});
    let id = ctx
        .upload(
            "equipment",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec(&bundle)?)],
        )
        .await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(preview["validation"]["valid"], true, "{preview}");
    ctx.commit(&id).await?;
    let context = json!({"import_id":id,"scope":"virtual:fan_v1","purpose":"maintenance"});
    let (_, list) = knowledge_call(
        ctx,
        &format!("reviews?import_id={id}&purpose=maintenance&scope=virtual:fan_v1"),
        None,
    )
    .await?;
    assert_eq!(list["total"], 7, "{list}");
    let mut required = vec![];
    let (mut effects, mut units, mut links, mut keys) =
        (json!({}), json!({}), json!({}), json!({}));
    for i in list["items"].as_array().unwrap() {
        let t = &i["target"];
        let h = i["target_sha256"].as_str().unwrap();
        let (code,res)=knowledge_call(ctx,"reviews",Some(json!({"context":context,"decision":"approved","target_sha256":h,"reason":"synthetic equipment verification"}))).await?;
        assert_eq!(code, S::OK, "{res}");
        if t["kind"] == "rule" {
            required.push(format!("rule:{}", t["rule"].as_str().unwrap()));
            keys[t["name"].as_str().unwrap()] = json!(h);
            if t["name"] == "Lock" {
                effects[h] = json!("prohibit");
            } else {
                effects[h] = json!("support");
                links[h] = json!([]);
            }
        } else {
            required.push(format!("attribute_fact:{}", t["fact"].as_str().unwrap()));
            units[t["predicate"].as_str().unwrap()] = t["unit"].clone();
        }
    }
    links[keys["Lubricate"].as_str().unwrap()] = json!([keys["Lock"]]);
    let policy = json!({"purpose":"maintenance","scope":"virtual:fan_v1","required":required,"signoff":"isolated fixture",
 "decision":{"schema":"candidates.v1","units":units,"effects":effects,"constraints":links}});
    let (code, res) = knowledge_call(ctx, "policies", Some(policy)).await?;
    assert_eq!(code, S::OK, "{res}");
    let (_, draft) = knowledge_call(ctx, "snapshots", Some(json!({"context":context}))).await?;
    let (code, ready) = snapshot_action(ctx, &draft, "publish").await?;
    assert_eq!(code, S::OK, "{draft} {ready}");
    eprintln!("equipment import={id} snapshot={}", ready["id"]);
    Ok(())
}

#[tokio::test]
async fn immutable_custom_vocabulary() -> anyhow::Result<()> {
    let Some(s) = Setup::new().await? else {
        return Ok(());
    };
    for (i, key, value) in [
        (0, "factor", json!(0)),
        (0, "factor", json!(1.5)),
        (0, "unit", json!("h")),
        (1, "choices", json!(["ready", "ready"])),
        (1, "sample", json!("fault")),
        (1, "choices", json!(["ready", "missing", "locked"])),
        (1, "label", json!(" ")),
    ] {
        let mut form = template();
        form["fields"][i as usize][key] = value;
        s.admin(form, S::UNPROCESSABLE_ENTITY).await?;
    }
    let mut form = template();
    for n in 3..64 {
        let k = format!("field_{n}");
        form["fields"]
            .as_array_mut()
            .unwrap()
            .push(json!({"source":k,"target":k,"sample":"zero","unit":"min"}));
    }
    let mut oversized = form.clone();
    oversized["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"source":"extra","target":"extra","sample":"zero","unit":"min"}));
    s.admin(oversized, S::UNPROCESSABLE_ENTITY).await?;
    s.admin(form, S::OK).await?;
    s.admin(template(), S::CONFLICT).await?;
    s.cleanup().await
}
