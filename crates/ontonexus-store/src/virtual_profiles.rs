//! Synthetic fixtures only. No generic document, job, or graph payload.
use chrono::{DateTime, Utc};
use ontonexus_core::{
    models::Role,
    profile_access::{permits, Action, Binding, Current, Grant, Scope},
    AppError, AppResult,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

mod catalog;
#[cfg(feature = "rehab-bench")]
pub use catalog::rehab;
pub mod decisions;
pub(crate) mod package;
pub use package::receipts::{marked as review_marked, prepared_bundle};
mod synthetic;
#[cfg(feature = "uci287-bench")]
pub mod uci287;
pub mod workspace;
pub use catalog::Key;
pub(crate) use catalog::Measurement;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Read,
    Execute,
    Review,
    Publish,
    History,
}

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    PrepareReview {
        pack: Value,
        rule_id: String,
        #[serde(default)]
        additional_rule_ids: Vec<String>,
        from: DateTime<Utc>,
        until: DateTime<Utc>,
    },
    Describe {
        scenario: Key,
    },
    Define {
        scenario: Key,
        domain: Key,
        purpose: Key,
        fields: Vec<catalog::Mapping>,
        #[serde(default)]
        display: std::collections::BTreeMap<String, String>,
    },
    Create {
        scenario: Key,
    },
    Revise {
        subject_id: Uuid,
        profile_version: Uuid,
        scenario: Key,
    },
    Issue {
        subject_id: Uuid,
        profile_version: Uuid,
        recipient: Uuid,
        purpose: Key,
        operation: Operation,
        ttl_seconds: i32,
    },
    Revoke {
        grant_version: Uuid,
    },
    Read {
        subject_id: Uuid,
        profile_version: Uuid,
        grant_version: Uuid,
        purpose: Key,
    },
    Submit {
        subject_id: Uuid,
        profile_version: Uuid,
        grant_version: Uuid,
        purpose: Key,
    },
    Execute {
        run_id: Uuid,
    },
}

// Repeat access::kb_role(Viewer) under locks that last through commit.
async fn lock_viewer(c: &mut PgConnection, kb: Uuid, actor: Uuid) -> AppResult<()> {
    let (ws, visibility): (Uuid, String) =
        sqlx::query_as("SELECT workspace_id,visibility FROM knowledge_bases WHERE id=$1 FOR SHARE")
            .bind(kb)
            .fetch_optional(&mut *c)
            .await?
            .ok_or(AppError::Forbidden)?;
    let admin: bool = sqlx::query_scalar(
        "SELECT is_admin FROM users WHERE id=$1 AND deactivated_at IS NULL FOR SHARE",
    )
    .bind(actor)
    .fetch_optional(&mut *c)
    .await?
    .ok_or(AppError::Forbidden)?;
    if admin {
        return Ok(());
    }
    let role: Option<String> =
        sqlx::query_scalar("SELECT role FROM kb_members WHERE kb_id=$1 AND user_id=$2 FOR SHARE")
            .bind(kb)
            .bind(actor)
            .fetch_optional(&mut *c)
            .await?;
    if let Some(role) = role {
        if Role::parse(&role) >= Some(Role::Viewer) {
            return Ok(());
        }
    } else if visibility == "open"
        && sqlx::query("SELECT 1 FROM memberships WHERE workspace_id=$1 AND user_id=$2 FOR SHARE")
            .bind(ws)
            .bind(actor)
            .fetch_optional(c)
            .await?
            .is_some()
    {
        return Ok(());
    }
    Err(AppError::Forbidden)
}

async fn head(c: &mut PgConnection, kb: Uuid, subject: Uuid) -> AppResult<Uuid> {
    sqlx::query_scalar(
        "SELECT profile_version FROM virtual_profile_heads
         WHERE kb_id=$1 AND subject_id=$2 FOR SHARE",
    )
    .bind(kb)
    .bind(subject)
    .fetch_optional(c)
    .await
    .map_err(crate::knowledge_snapshots::write_error)?
    .ok_or(AppError::Forbidden)
}

#[derive(sqlx::FromRow)]
struct Stored {
    subject_id: Uuid,
    profile_version: Uuid,
    actor_id: Uuid,
    purpose: String,
    operation: String,
    valid_from: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
}
async fn check(c: &mut PgConnection, request: Binding<'_>) -> AppResult<()> {
    let scope = request.scope;
    let version = head(c, scope.kb, scope.subject).await?;
    let g: Stored = sqlx::query_as(
        "SELECT * FROM virtual_profile_grants WHERE kb_id=$1 AND grant_version=$2 FOR SHARE",
    )
    .bind(scope.kb)
    .bind(request.grant_version)
    .fetch_optional(&mut *c)
    .await
    .map_err(crate::knowledge_snapshots::write_error)?
    .ok_or(AppError::Forbidden)?;
    let action = match g.operation.as_str() {
        "read" => Action::Read,
        "execute" => Action::Execute,
        "review" => Action::Review,
        "publish" => Action::Publish,
        "history" => Action::History,
        _ => return Err(AppError::Forbidden),
    };
    let grant = Grant {
        binding: Binding {
            scope: Scope {
                kb: scope.kb,
                actor: g.actor_id,
                subject: g.subject_id,
                purpose: &g.purpose,
                action,
            },
            profile_version: g.profile_version,
            grant_version: request.grant_version,
        },
        valid_from: g.valid_from,
        expires_at: g.expires_at,
        revoked: g.revoked_at.is_some(),
    };
    // lock_viewer succeeded in this same transaction. Use wall time AFTER any lock wait.
    let current = Current {
        kb: scope.kb,
        subject: scope.subject,
        actor: scope.actor,
        profile_version: version,
        kb_access: true,
        account_active: true,
        grant: Some(grant),
    };
    let now = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(c)
        .await?;
    if !permits(&current, request, scope.action, now) {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

pub async fn apply(pool: &PgPool, kb: Uuid, actor: Uuid, cmd: Command) -> AppResult<Value> {
    use Command::*;
    let mut tx = pool.begin().await?;
    lock_viewer(&mut tx, kb, actor).await?;
    if matches!(
        cmd,
        PrepareReview { .. }
            | Describe { .. }
            | Define { .. }
            | Create { .. }
            | Revise { .. }
            | Issue { .. }
            | Revoke { .. }
    ) {
        sqlx::query(
            "SELECT 1 FROM virtual_profile_issuers WHERE kb_id=$1 AND actor_id=$2 FOR SHARE",
        )
        .bind(kb)
        .bind(actor)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AppError::Forbidden)?;
    }
    let result = match cmd {
        PrepareReview {
            pack,
            rule_id,
            additional_rule_ids,
            from,
            until,
        } => {
            crate::knowledge_reviews::check_admin(&mut tx, kb, actor).await?;
            let out = package::prepare_group(pack, &rule_id, additional_rule_ids, from, until)?;
            package::receipts::register(&mut tx, kb, actor, &out).await?;
            out
        }
        Describe { scenario } => {
            crate::knowledge_reviews::check_admin(&mut tx, kb, actor).await?;
            let rows: Vec<Value> = sqlx::query_scalar(
                "SELECT jsonb_build_object('purpose',purpose,'source',field_key,
               'target',predicate_key,'unit',unit,'kind',kind,'target_unit',target_unit,'factor',factor,'label',label) FROM virtual_scoped_features
               WHERE kb_id=$1 AND scenario=$2 ORDER BY purpose,field_key",
            )
            .bind(kb)
            .bind(scenario.name())
            .fetch_all(&mut *tx)
            .await?;
            json!(rows)
        }
        Define {
            scenario,
            domain,
            purpose,
            fields,
            display,
        } => {
            catalog::define(
                &mut tx, kb, actor, scenario, domain, purpose, fields, display,
            )
            .await?
        }
        Create { ref scenario } | Revise { ref scenario, .. } => {
            let domain = catalog::domain(&mut tx, kb, scenario).await?;
            let version = Uuid::now_v7();
            let subject = match cmd {
                Revise {
                    subject_id,
                    profile_version,
                    ..
                } => {
                    catalog::same_domain(&mut tx, kb, subject_id, profile_version, &domain).await?;
                    subject_id
                }
                _ => Uuid::now_v7(),
            };
            sqlx::query(
                "INSERT INTO virtual_profile_versions
                 (kb_id,subject_id,profile_version,scenario,created_by) VALUES ($1,$2,$3,$4,$5)",
            )
            .bind(kb)
            .bind(subject)
            .bind(version)
            .bind(scenario.name())
            .bind(actor)
            .execute(&mut *tx)
            .await?;
            if let Revise {
                profile_version, ..
            } = cmd
            {
                let updated = sqlx::query(
                    "UPDATE virtual_profile_heads SET profile_version=$3
                     WHERE kb_id=$1 AND subject_id=$2 AND profile_version=$4",
                )
                .bind(kb)
                .bind(subject)
                .bind(version)
                .bind(profile_version)
                .execute(&mut *tx)
                .await?;
                if updated.rows_affected() != 1 {
                    return Err(AppError::Conflict("Stale profile".into()));
                }
            } else {
                sqlx::query("INSERT INTO virtual_profile_heads VALUES ($1,$2,$3)")
                    .bind(kb)
                    .bind(subject)
                    .bind(version)
                    .execute(&mut *tx)
                    .await?;
            }
            json!({"subject_id":subject,"profile_version":version})
        }
        Issue {
            subject_id,
            profile_version,
            recipient,
            purpose,
            operation,
            ttl_seconds,
        } => {
            if !(1..=86400).contains(&ttl_seconds) {
                return Err(AppError::Validation("ttl_seconds must be 1..86400".into()));
            }
            if actor == recipient || head(&mut tx, kb, subject_id).await? != profile_version {
                return Err(AppError::Forbidden);
            }
            lock_viewer(&mut tx, kb, recipient).await?;
            let grant = Uuid::now_v7();
            let action = match operation {
                Operation::Read => "read",
                Operation::Execute => "execute",
                Operation::Review => "review",
                Operation::Publish => "publish",
                Operation::History => "history",
            };
            let expires: DateTime<Utc> = sqlx::query_scalar(
                "INSERT INTO virtual_profile_grants
                 (kb_id,grant_version,subject_id,profile_version,actor_id,purpose,operation,issued_by,expires_at)
                 SELECT $1,$2,$3,$4,$5,$6,$7,$8,clock_timestamp()+make_interval(secs=>$9::int)
                 FROM virtual_profile_purposes WHERE kb_id=$1 AND subject_id=$3 AND profile_version=$4
                   AND purpose=$6
                 ON CONFLICT DO NOTHING RETURNING expires_at",
            )
            .bind(kb)
            .bind(grant)
            .bind(subject_id)
            .bind(profile_version)
            .bind(recipient)
            .bind(purpose.name())
            .bind(action)
            .bind(actor)
            .bind(ttl_seconds)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| {
                AppError::Conflict("Check purpose or revoke previous grant first".into())
            })?;
            json!({"grant_version":grant,"expires_at":expires})
        }
        Revoke { grant_version } => {
            sqlx::query(
                "UPDATE virtual_profile_grants SET revoked_at=clock_timestamp(), revoked_by=$3
                 WHERE kb_id=$1 AND grant_version=$2 AND revoked_at IS NULL RETURNING grant_version",
            )
            .bind(kb).bind(grant_version).bind(actor).fetch_optional(&mut *tx).await?.ok_or(AppError::Forbidden)?;
            json!({"revoked":true})
        }
        Read {
            subject_id,
            profile_version,
            grant_version,
            ref purpose,
        }
        | Submit {
            subject_id,
            profile_version,
            grant_version,
            ref purpose,
        } => {
            let action = if matches!(cmd, Read { .. }) {
                Action::Read
            } else {
                Action::Execute
            };
            let b = Binding {
                scope: Scope {
                    kb,
                    subject: subject_id,
                    actor,
                    purpose: purpose.name(),
                    action,
                },
                profile_version,
                grant_version,
            };
            check(&mut tx, b).await?;
            let out = if action == Action::Read {
                synthetic::load(&mut tx, b).await?.read()
            } else {
                let id = Uuid::now_v7();
                sqlx::query("INSERT INTO virtual_profile_runs(kb_id,run_id,grant_version) VALUES ($1,$2,$3)")
                    .bind(kb).bind(id).bind(grant_version).execute(&mut *tx).await?;
                json!({"run_id":id})
            };
            check(&mut tx, b).await?;
            out
        }
        Execute { run_id } => {
            let row: (Uuid, Uuid, Uuid, String, bool) = sqlx::query_as(
                "SELECT r.grant_version,g.subject_id,g.profile_version,g.purpose,r.finished_at IS NOT NULL
                 FROM virtual_profile_runs r JOIN virtual_profile_grants g USING(kb_id,grant_version)
                 WHERE r.kb_id=$1 AND r.run_id=$2 AND g.actor_id=$3 FOR UPDATE OF r",
            )
            .bind(kb)
            .bind(run_id).bind(actor).fetch_optional(&mut *tx).await?.ok_or(AppError::Forbidden)?;
            let (grant_version, subject, profile_version, purpose, done) = row;
            let b = Binding {
                scope: Scope {
                    kb,
                    subject,
                    actor,
                    purpose: &purpose,
                    action: Action::Execute,
                },
                profile_version,
                grant_version,
            };
            check(&mut tx, b).await?;
            if !done {
                let count = synthetic::load(&mut tx, b).await?.field_count();
                sqlx::query(
                    "UPDATE virtual_profile_runs SET finished_at=clock_timestamp(), field_count=$3
                     WHERE kb_id=$1 AND run_id=$2",
                )
                .bind(kb)
                .bind(run_id)
                .bind(count)
                .execute(&mut *tx)
                .await?;
                check(&mut tx, b).await?;
            }
            json!({"run_id":run_id,"finished":true})
        }
    };
    tx.commit().await?;
    Ok(result)
}
