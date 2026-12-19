//! Private virtual previews. Never write a profile result to knowledge_rule_traces.
pub mod reviews;
use super::{check, synthetic, Key};
use crate::{
    knowledge_reviews::{begin, conflict},
    knowledge_snapshots::{check_clocks, lock_ready, traces, write_error, Version},
};
use ontonexus_core::{
    profile_access::{Action, Binding, Scope},
    AppError, AppResult,
};
use ontonexus_ingest::structured::canonical_sha256;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Submit {
        request_id: Uuid,
        subject_id: Uuid,
        profile_version: Uuid,
        purpose: Key,
        read_grant: Uuid,
        execute_grant: Uuid,
        snapshot_id: Uuid,
        snapshot_sha256: String,
    },
    Execute {
        run_id: Uuid,
    },
    History {
        run_id: Uuid,
        history_grant: Uuid,
    },
    Report {
        run_id: Uuid,
    },
}

#[derive(sqlx::FromRow)]
struct Request {
    run_id: Uuid,
    request_id: Uuid,
    subject_id: Uuid,
    profile_version: Uuid,
    purpose: String,
    read_grant: Uuid,
    execute_grant: Uuid,
    snapshot_id: Uuid,
    snapshot_sha256: String,
}

impl Request {
    fn binding(&self, kb: Uuid, actor: Uuid, action: Action) -> Binding<'_> {
        Binding {
            scope: Scope {
                kb,
                actor,
                subject: self.subject_id,
                purpose: &self.purpose,
                action,
            },
            profile_version: self.profile_version,
            grant_version: if action == Action::Read {
                self.read_grant
            } else {
                self.execute_grant
            },
        }
    }

    async fn authorize(&self, c: &mut PgConnection, kb: Uuid, actor: Uuid) -> AppResult<()> {
        check(c, self.binding(kb, actor, Action::Read)).await?;
        check(c, self.binding(kb, actor, Action::Execute)).await
    }

    async fn enqueue(&self, c: &mut PgConnection, kb: Uuid, actor: Uuid) -> AppResult<Uuid> {
        sqlx::query(
            "INSERT INTO virtual_decision_requests
            (kb_id,run_id,actor_id,request_id,read_grant,execute_grant,snapshot_id,snapshot_sha256)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(kb_id,actor_id,request_id) DO NOTHING",
        )
        .bind(kb)
        .bind(self.run_id)
        .bind(actor)
        .bind(self.request_id)
        .bind(self.read_grant)
        .bind(self.execute_grant)
        .bind(self.snapshot_id)
        .bind(&self.snapshot_sha256)
        .execute(&mut *c)
        .await
        .map_err(write_error)?;
        // The two immutable grants also bind the subject, purpose and profile version.
        sqlx::query_scalar("SELECT run_id FROM virtual_decision_requests WHERE kb_id=$1 AND actor_id=$2
            AND request_id=$3 AND read_grant=$4 AND execute_grant=$5 AND snapshot_id=$6 AND snapshot_sha256=$7")
            .bind(kb).bind(actor).bind(self.request_id).bind(self.read_grant).bind(self.execute_grant)
            .bind(self.snapshot_id).bind(&self.snapshot_sha256).fetch_optional(c).await?.ok_or_else(conflict)
    }
}

async fn grant(
    c: &mut PgConnection,
    kb: Uuid,
    r: &Request,
    actor: Uuid,
    action: Action,
    grant_version: Uuid,
) -> AppResult<()> {
    let scope = Scope {
        kb,
        subject: r.subject_id,
        actor,
        purpose: &r.purpose,
        action,
    };
    check(
        c,
        Binding {
            scope,
            profile_version: r.profile_version,
            grant_version,
        },
    )
    .await
}

async fn load(c: &mut PgConnection, kb: Uuid, actor: Uuid, id: Uuid) -> AppResult<Request> {
    sqlx::query_as(
        "SELECT r.*,g.subject_id,g.profile_version,g.purpose
        FROM virtual_decision_requests r JOIN virtual_profile_grants g
        ON g.kb_id=r.kb_id AND g.grant_version=r.execute_grant
        WHERE r.kb_id=$1 AND r.actor_id=$2 AND r.run_id=$3 FOR UPDATE OF r",
    )
    .bind(kb)
    .bind(actor)
    .bind(id)
    .fetch_optional(c)
    .await
    .map_err(write_error)?
    .ok_or(AppError::Forbidden)
}

async fn execute(
    c: &mut PgConnection,
    kb: Uuid,
    actor: Uuid,
    r: &Request,
    live: &Value,
) -> AppResult<Value> {
    let data = synthetic::load(c, r.binding(kb, actor, Action::Execute)).await?;
    let result = traces::compute_profile(
        live,
        &traces::ProfileInputs {
            subject: r.subject_id,
            fields: data.measurements(),
        },
    )?;
    let grouped = result.get("items").is_some();
    let rows = if grouped {
        result["items"].as_array().ok_or_else(conflict)?.as_slice()
    } else {
        std::slice::from_ref(&result)
    };
    let mut missing = Vec::new();
    let mut limits = Vec::new();
    let mut candidates = Vec::new();
    for row in rows {
        let tag = |mut item: Value| {
            if grouped {
                item["candidate"] = row["subject"].clone();
            }
            item
        };
        for check in row["checks"].as_array().ok_or_else(conflict)? {
            if check["status"] == "hit" {
                let item = json!({"rule":check["rule"],"name":check["name"],"role":check["role"],
                "conclusion":check["conclusion"]});
                if check["role"] != "support" {
                    limits.push(tag(item));
                } else if row["verdict"] == "allow" {
                    candidates.push(tag(item));
                }
            }
            for input in check["readings"].as_array().ok_or_else(conflict)? {
                if input["valid"] != true {
                    missing.push(tag(
                        json!({"predicate":input["input_id"],"field":input["field"],
                    "issue":input["issue"],"expected_unit":input["expected_unit"]}),
                    ));
                }
            }
        }
    }
    let template = if grouped {
        "virtual-review.v2"
    } else {
        "virtual-review.v1"
    };
    let report = json!({"template":template,"status":"pending_review","deliverable":false,
        "run_id":r.run_id,"request_id":r.request_id,"actor":actor,"kb":kb,"purpose":r.purpose,
        "profile_version":r.profile_version,"read_grant":r.read_grant,"execute_grant":r.execute_grant,
        "snapshot_id":r.snapshot_id,"snapshot_sha256":r.snapshot_sha256,
        "candidates":candidates,"limits":limits,"missing":missing,"decision":result});
    let digest = canonical_sha256(&report);
    sqlx::query(
        "INSERT INTO virtual_decision_reports(kb_id,run_id,report,report_sha256)
        VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING",
    )
    .bind(kb)
    .bind(r.run_id)
    .bind(&report)
    .bind(&digest)
    .execute(&mut *c)
    .await
    .map_err(write_error)?;
    let saved = read_report(c, kb, r.run_id).await?;
    if saved["report_sha256"] != digest {
        return Err(conflict());
    }
    let review = reviews::status(c, kb, r.run_id).await?;
    let status = review["decision"].as_str().unwrap_or("pending_review");
    Ok(json!({"run_id":r.run_id,"status":status,"report_sha256":digest}))
}

async fn read_report(c: &mut PgConnection, kb: Uuid, id: Uuid) -> AppResult<Value> {
    let (report, digest): (Value, String) = sqlx::query_as(
        "SELECT report,report_sha256 FROM virtual_decision_reports WHERE kb_id=$1 AND run_id=$2",
    )
    .bind(kb)
    .bind(id)
    .fetch_optional(c)
    .await?
    .ok_or_else(conflict)?;
    if canonical_sha256(&report) != digest || report["run_id"] != json!(id) {
        return Err(conflict());
    }
    Ok(json!({"report":report,"report_sha256":digest}))
}

pub async fn apply(pool: &PgPool, kb: Uuid, actor: Uuid, cmd: Command) -> AppResult<Value> {
    // Same repeatable-read transaction and administrator boundary as phase 2.
    let mut tx = begin(pool, kb, actor).await?;
    let submit = matches!(cmd, Command::Submit { .. });
    let run = matches!(cmd, Command::Execute { .. });
    let history = match &cmd {
        Command::History { history_grant, .. } => Some(*history_grant),
        _ => None,
    };
    let r = match cmd {
        Command::Submit {
            request_id,
            subject_id,
            profile_version,
            purpose,
            read_grant,
            execute_grant,
            snapshot_id,
            snapshot_sha256,
        } => {
            if request_id.is_nil() {
                return Err(AppError::Validation("Missing request id".into()));
            }
            Request {
                run_id: Uuid::now_v7(),
                request_id,
                subject_id,
                profile_version,
                purpose: purpose.name().into(),
                read_grant,
                execute_grant,
                snapshot_id,
                snapshot_sha256,
            }
        }
        Command::Execute { run_id }
        | Command::Report { run_id }
        | Command::History { run_id, .. } => load(&mut tx, kb, actor, run_id).await?,
    };
    if let Some(g) = history {
        grant(&mut tx, kb, &r, actor, Action::History, g).await?;
        reviews::check_history(&mut tx, kb, &r, actor).await?;
    }
    let live = lock_context(&mut tx, kb, actor, &r).await?;
    let output = if submit {
        json!({"run_id":r.enqueue(&mut tx,kb,actor).await?})
    } else if run {
        execute(&mut tx, kb, actor, &r, &live).await?
    } else {
        let mut saved = read_report(&mut tx, kb, r.run_id).await?;
        saved["review_status"] = reviews::status(&mut tx, kb, r.run_id).await?;
        let publication: Option<Value> = sqlx::query_scalar(
            "SELECT jsonb_build_object('submitted',q.submitted_at,'created',d.created_at,
             'published',p.published_at,'review_id',p.review_id)
             FROM virtual_decision_requests q JOIN virtual_decision_reports d USING(kb_id,run_id)
             JOIN virtual_decision_publications p USING(kb_id,run_id)
             WHERE q.kb_id=$1 AND q.run_id=$2",
        )
        .bind(kb)
        .bind(r.run_id)
        .fetch_optional(&mut *tx)
        .await?;
        match (history, publication) {
            (Some(_), Some(record)) => {
                if saved["review_status"]["report_sha256"] != saved["report_sha256"]
                    || saved["review_status"]["review_id"] != record["review_id"]
                    || saved["review_status"]["body_sha256"]
                        != canonical_sha256(&reviews::body(&saved["report"]))
                {
                    return Err(conflict());
                }
                saved["history"] = record;
            }
            (None, None) => {}
            _ => return Err(AppError::Forbidden),
        }
        saved
    };
    check_clocks(&mut tx, kb, r.snapshot_id).await?;
    r.authorize(&mut tx, kb, actor).await?;
    if let Some(g) = history {
        grant(&mut tx, kb, &r, actor, Action::History, g).await?;
        reviews::check_history(&mut tx, kb, &r, actor).await?;
    }
    tx.commit().await.map_err(write_error)?;
    Ok(output)
}

async fn lock_context(
    c: &mut PgConnection,
    kb: Uuid,
    actor: Uuid,
    r: &Request,
) -> AppResult<Value> {
    r.authorize(&mut *c, kb, actor).await?;
    let live = lock_ready(
        &mut *c,
        kb,
        r.snapshot_id,
        Version {
            snapshot_sha256: r.snapshot_sha256.clone(),
        },
    )
    .await?;
    let scenario: String = sqlx::query_scalar(
        "SELECT scenario FROM virtual_profile_versions
        WHERE kb_id=$1 AND subject_id=$2 AND profile_version=$3",
    )
    .bind(kb)
    .bind(r.subject_id)
    .bind(r.profile_version)
    .fetch_one(&mut *c)
    .await?;
    if live["policy"]["purpose"] != r.purpose
        || live["policy"]["scope"] != format!("virtual:{scenario}")
        || !matches!(
            live["policy"]["decision"]["schema"].as_str(),
            Some("numeric.v1" | "typed.v1" | "candidates.v1")
        )
        || !live["rule_subject_types"]
            .as_object()
            .is_some_and(|types| types.len() == 1)
    {
        return Err(conflict());
    }
    Ok(live)
}
