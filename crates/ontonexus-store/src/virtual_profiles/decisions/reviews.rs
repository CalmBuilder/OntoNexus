//! Separate, append-only simulation receipts. A signed report never changes
//! its original pending template, and publication never dispatches a message.
use super::{
    begin, canonical_sha256, check_clocks, conflict, grant, load, lock_context, read_report,
    write_error, Action, AppError, AppResult, Request,
};
use crate::knowledge_reviews::check_admin;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Preview {
        run_id: Uuid,
        read_grant: Uuid,
        review_grant: Uuid,
    },
    Sign {
        run_id: Uuid,
        read_grant: Uuid,
        review_grant: Uuid,
        report_sha256: String,
        body_sha256: String,
        decision: String,
        opinion: String,
    },
    Publish {
        run_id: Uuid,
        review_id: Uuid,
        publish_grant: Uuid,
    },
    Delivery {
        run_id: Uuid,
        review_id: Uuid,
    },
}

struct Reviewer {
    id: Uuid,
    read: Uuid,
    review: Uuid,
}

impl Reviewer {
    async fn authorize(&self, c: &mut PgConnection, kb: Uuid, r: &Request) -> AppResult<()> {
        check_admin(c, kb, self.id).await?;
        grant(c, kb, r, self.id, Action::Read, self.read).await?;
        grant(c, kb, r, self.id, Action::Review, self.review).await
    }
}

// Replay depends on the original reviewers and publisher even when the
// requesting user has a separate, still-active history grant.
pub(super) async fn check_history(
    c: &mut PgConnection,
    kb: Uuid,
    r: &Request,
    owner: Uuid,
) -> AppResult<()> {
    let (id,read,review,publish):(Uuid,Uuid,Uuid,Uuid)=sqlx::query_as(
        "SELECT v.reviewer_id,v.read_grant,v.review_grant,p.publish_grant
         FROM virtual_decision_reviews v JOIN virtual_decision_publications p USING(kb_id,run_id,review_id)
         WHERE v.kb_id=$1 AND v.run_id=$2 AND v.submitted_by=$3 AND p.publisher_id=$3
         AND v.decision='approved' AND v.reviewer_id<>$3")
        .bind(kb).bind(r.run_id).bind(owner).fetch_optional(&mut *c).await?.ok_or(AppError::Forbidden)?;
    Reviewer { id, read, review }.authorize(c, kb, r).await?;
    grant(c, kb, r, owner, Action::Publish, publish).await
}

pub(super) async fn status(c: &mut PgConnection, kb: Uuid, run: Uuid) -> AppResult<Value> {
    let row: Option<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object(
        'simulation',true,'review_id',review_id,'decision',decision,'opinion',opinion,'signed_at',signed_at,
        'reviewer_id',reviewer_id,'report_sha256',report_sha256,'body_sha256',body_sha256)
        FROM virtual_decision_reviews WHERE kb_id=$1 AND run_id=$2",
    )
    .bind(kb)
    .bind(run)
    .fetch_optional(c)
    .await?;
    Ok(row.unwrap_or(Value::Null))
}

pub(super) fn body(report: &Value) -> Value {
    if report["template"] == "virtual-review.v3" {
        return json!({"template":"virtual-delivery.v3","simulation":true,"run_id":report["run_id"],"items":report["candidates"]});
    }
    if report["template"] == "virtual-review.v2" {
        return json!({"template":"virtual-delivery.v2","simulation":true,"run_id":report["run_id"],
            "items":report["candidates"],"groups":report["decision"]["items"]});
    }
    json!({"template":"virtual-delivery.v1","simulation":true,"run_id":report["run_id"],
        "items":report["candidates"],"evidence":report["decision"]["checks"]})
}

fn eligible(report: &Value) -> bool {
    if report["template"] == "virtual-review.v3" {
        return report["decision"]["items"].as_array().is_some_and(|rows| {
            super::allowed_items(rows)
                .is_ok_and(|items| !items.is_empty() && json!(items) == report["candidates"])
        }) && report["input_sha256"]
            .as_str()
            .is_some_and(|s| s.len() == 64)
            && report["result_sha256"] == canonical_sha256(&report["decision"]);
    }
    let complete = match report["template"].as_str() {
        Some("virtual-review.v1") => {
            report["decision"]["verdict"] == "allow" && report["decision"]["capped"] == 0
        }
        Some("virtual-review.v2") => report["decision"]["items"].as_array().is_some_and(|rows| {
            report["candidates"].as_array().is_some_and(|items| {
                rows.len() == items.len()
                    && rows.iter().zip(items).all(|(row, item)| {
                        row["verdict"] == "allow"
                            && row["capped"] == 0
                            && row["subject"] == item["candidate"]
                            && item["rule"] == row["subject"]
                    })
            })
        }),
        _ => false,
    };
    complete
        && report["candidates"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
        && report["limits"] == json!([])
        && report["missing"] == json!([])
}

async fn sign(
    c: &mut PgConnection,
    kb: Uuid,
    r: &Request,
    owner: Uuid,
    reviewer: &Reviewer,
    cmd: &Command,
    saved: &Value,
) -> AppResult<Value> {
    let Command::Sign {
        report_sha256,
        body_sha256,
        decision,
        opinion,
        ..
    } = cmd
    else {
        return Err(conflict());
    };
    if !matches!(
        (decision.as_str(), opinion.as_str()),
        ("approved", "verified")
            | ("returned", "missing_input" | "check_evidence")
            | ("rejected", "out_of_scope" | "unsupported")
    ) {
        return Err(AppError::Validation(
            "Invalid review decision or opinion".into(),
        ));
    }
    if saved["report_sha256"] != *report_sha256
        || &canonical_sha256(&body(&saved["report"])) != body_sha256
        || (decision == "approved" && !eligible(&saved["report"]))
    {
        return Err(conflict());
    }
    sqlx::query(
        "INSERT INTO virtual_decision_reviews
        (kb_id,run_id,review_id,submitted_by,reviewer_id,read_grant,review_grant,
         report_sha256,body_sha256,decision,opinion)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) ON CONFLICT(kb_id,run_id) DO NOTHING",
    )
    .bind(kb)
    .bind(r.run_id)
    .bind(Uuid::now_v7())
    .bind(owner)
    .bind(reviewer.id)
    .bind(reviewer.read)
    .bind(reviewer.review)
    .bind(report_sha256)
    .bind(body_sha256)
    .bind(decision)
    .bind(opinion)
    .execute(&mut *c)
    .await
    .map_err(write_error)?;
    // Only the identical request may reuse the existing receipt.
    sqlx::query(
        "SELECT 1 FROM virtual_decision_reviews WHERE kb_id=$1 AND run_id=$2
        AND reviewer_id=$3 AND read_grant=$4 AND review_grant=$5 AND report_sha256=$6
        AND body_sha256=$7 AND decision=$8 AND opinion=$9",
    )
    .bind(kb)
    .bind(r.run_id)
    .bind(reviewer.id)
    .bind(reviewer.read)
    .bind(reviewer.review)
    .bind(report_sha256)
    .bind(body_sha256)
    .bind(decision)
    .bind(opinion)
    .fetch_optional(&mut *c)
    .await?
    .ok_or_else(conflict)?;
    status(c, kb, r.run_id).await
}

async fn publish(
    c: &mut PgConnection,
    kb: Uuid,
    r: &Request,
    owner: Uuid,
    review_id: Uuid,
    publish_grant: Uuid,
) -> AppResult<Value> {
    sqlx::query("INSERT INTO virtual_decision_publications(kb_id,run_id,review_id,publisher_id,publish_grant)
        VALUES($1,$2,$3,$4,$5) ON CONFLICT(kb_id,run_id) DO NOTHING")
        .bind(kb).bind(r.run_id).bind(review_id).bind(owner).bind(publish_grant)
        .execute(&mut *c).await.map_err(write_error)?;
    sqlx::query_scalar(
        "SELECT jsonb_build_object('run_id',run_id,'review_id',review_id,
        'published_at',published_at,'simulation',true) FROM virtual_decision_publications
        WHERE kb_id=$1 AND run_id=$2 AND review_id=$3 AND publisher_id=$4 AND publish_grant=$5",
    )
    .bind(kb)
    .bind(r.run_id)
    .bind(review_id)
    .bind(owner)
    .bind(publish_grant)
    .fetch_optional(c)
    .await?
    .ok_or_else(conflict)
}

pub async fn apply(pool: &PgPool, kb: Uuid, actor: Uuid, cmd: Command) -> AppResult<Value> {
    let mut tx = begin(pool, kb, actor).await?;
    let (run, reviewer, publication) = match &cmd {
        Command::Preview {
            run_id,
            read_grant,
            review_grant,
        }
        | Command::Sign {
            run_id,
            read_grant,
            review_grant,
            ..
        } => (
            *run_id,
            Reviewer {
                id: actor,
                read: *read_grant,
                review: *review_grant,
            },
            None,
        ),
        Command::Publish {
            run_id, review_id, ..
        }
        | Command::Delivery { run_id, review_id } => {
            let (id, read, review): (Uuid, Uuid, Uuid) = sqlx::query_as(
                "SELECT reviewer_id,read_grant,review_grant
                FROM virtual_decision_reviews WHERE kb_id=$1 AND run_id=$2 AND review_id=$3
                AND submitted_by=$4 AND decision='approved'",
            )
            .bind(kb)
            .bind(run_id)
            .bind(review_id)
            .bind(actor)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(AppError::Forbidden)?;
            let publish_grant = match &cmd {
                Command::Publish { publish_grant, .. } => *publish_grant,
                _ => sqlx::query_scalar(
                    "SELECT publish_grant FROM virtual_decision_publications
                    WHERE kb_id=$1 AND run_id=$2 AND review_id=$3 AND publisher_id=$4",
                )
                .bind(kb)
                .bind(run_id)
                .bind(review_id)
                .bind(actor)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(AppError::Forbidden)?,
            };
            (
                *run_id,
                Reviewer { id, read, review },
                Some((*review_id, publish_grant)),
            )
        }
    };
    let owner: Uuid = sqlx::query_scalar(
        "SELECT actor_id FROM virtual_decision_requests WHERE kb_id=$1 AND run_id=$2",
    )
    .bind(kb)
    .bind(run)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::Forbidden)?;
    if owner == reviewer.id {
        return Err(AppError::Forbidden);
    }
    let r = load(&mut tx, kb, owner, run).await?;
    reviewer.authorize(&mut tx, kb, &r).await?;
    check_admin(&mut tx, kb, owner).await?;
    if let Some((_, g)) = publication {
        grant(&mut tx, kb, &r, owner, Action::Publish, g).await?
    }
    // Preview is a work queue operation. Once signed, only the original
    // reviewer and original grant versions may reopen it until publication.
    // An identical sign retry returns just its receipt, never a preview.
    if matches!(cmd, Command::Preview { .. }) {
        let closed: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT FROM virtual_decision_reviews v
                LEFT JOIN virtual_decision_publications p USING(kb_id,run_id)
                WHERE v.kb_id=$1 AND v.run_id=$2
                  AND (p.run_id IS NOT NULL OR v.reviewer_id<>$3
                       OR v.read_grant<>$4 OR v.review_grant<>$5))",
        )
        .bind(kb)
        .bind(run)
        .bind(reviewer.id)
        .bind(reviewer.read)
        .bind(reviewer.review)
        .fetch_one(&mut *tx)
        .await?;
        if closed {
            return Err(AppError::Forbidden);
        }
    }
    lock_context(&mut tx, kb, owner, &r).await?;
    let saved = read_report(&mut tx, kb, run).await?;
    let report = &saved["report"];
    let result = if let Some((review_id, g)) = publication {
        let receipt = status(&mut tx, kb, run).await?;
        let content = body(report);
        if !eligible(report)
            || receipt["report_sha256"] != saved["report_sha256"]
            || receipt["body_sha256"] != canonical_sha256(&content)
        {
            return Err(conflict());
        }
        if matches!(cmd, Command::Publish { .. }) {
            publish(&mut tx, kb, &r, owner, review_id, g).await?
        } else {
            json!({"body":content,"review_id":review_id,"body_sha256":receipt["body_sha256"]})
        }
    } else if matches!(cmd, Command::Sign { .. }) {
        sign(&mut tx, kb, &r, owner, &reviewer, &cmd, &saved).await?
    } else {
        let content = body(report);
        let review = status(&mut tx, kb, run).await?;
        json!({"report":report,"report_sha256":saved["report_sha256"],"body":content,
            "body_sha256":canonical_sha256(&content),"review_status":review,
            "can_approve":review.is_null() && eligible(report),"simulation":true})
    };
    check_clocks(&mut tx, kb, r.snapshot_id).await?;
    r.authorize(&mut tx, kb, owner).await?;
    reviewer.authorize(&mut tx, kb, &r).await?;
    if let Some((_, g)) = publication {
        grant(&mut tx, kb, &r, owner, Action::Publish, g).await?
    }
    tx.commit().await.map_err(write_error)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_delivery_shapes_are_frozen() {
        let mut report = json!({"template":"virtual-review.v1","run_id":"old","candidates":[1],
            "decision":{"checks":[2],"items":[3]}});
        assert_eq!(
            body(&report),
            json!({"template":"virtual-delivery.v1","simulation":true,
            "run_id":"old","items":[1],"evidence":[2]})
        );
        report["template"] = json!("virtual-review.v2");
        assert_eq!(
            body(&report),
            json!({"template":"virtual-delivery.v2","simulation":true,
            "run_id":"old","items":[1],"groups":[3]})
        );
    }

    #[test]
    fn support_uses_only_the_matched_group() {
        let rows = json!([{"subject":"private","verdict":"allow","capped":0,
            "checks":[{"role":"support","status":"hit","rule":"action","premises":["p"],
              "readings":[{"input_id":"p","valid":true,"mapping_sources":["proof"]},
                          {"input_id":"q","valid":false,"mapping_sources":["unused"]}]}]}]);
        let items = super::super::allowed_items(rows.as_array().unwrap()).unwrap();
        assert_eq!(items[0]["candidate"], "action");
        assert_eq!(items[0]["evidence"]["sources"], json!(["proof"]));
    }
}
