use super::*;
use std::time::Duration;
use StatusCode as S;

async fn post(
    app: &Router,
    kb: Uuid,
    token: &str,
    body: Value,
    expected: S,
) -> anyhow::Result<Value> {
    let request = Request::post(format!("/api/v1/kbs/{kb}/virtual-profiles"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let (status, value) = send_json(app, request).await?;
    assert_eq!(status, expected, "{body} -> {value}");
    Ok(value)
}

struct Setup {
    ctx: Ctx,
    admin: Uuid,
    token: String,
    profile: Value,
}
impl Setup {
    async fn new() -> anyhow::Result<Option<Self>> {
        let Some(ctx) = Ctx::with_cfg(|c| c.virtual_profiles = true).await? else {
            return Ok(None);
        };
        let admin = Uuid::now_v7();
        sqlx::query("INSERT INTO users(id,org_id,email,display_name,password_hash,is_admin) VALUES($1,$2,$3,'issuer','unused',true)").bind(admin).bind(ctx.org).bind(format!("{admin}@di.test")).execute(&ctx.pool).await?;
        let token = crate::auth::issue_token(&ctx.state, admin)?;
        let create = json!({"command":"create","scenario":"walk"});
        post(&ctx.app, ctx.kb, &token, create.clone(), S::FORBIDDEN).await?;
        sqlx::query("INSERT INTO virtual_profile_issuers VALUES ($1,$2)")
            .bind(ctx.kb)
            .bind(admin)
            .execute(&ctx.pool)
            .await?;
        let profile = post(&ctx.app, ctx.kb, &token, create, S::OK).await?;
        Ok(Some(Self {
            ctx,
            admin,
            token,
            profile,
        }))
    }
    async fn admin(&self, cmd: Value, status: S) -> anyhow::Result<Value> {
        post(&self.ctx.app, self.ctx.kb, &self.token, cmd, status).await
    }
    async fn user(&self, cmd: Value, status: S) -> anyhow::Result<Value> {
        post(&self.ctx.app, self.ctx.kb, &self.ctx.session, cmd, status).await
    }
    async fn issue(&self, op: &str, ttl: i32) -> anyhow::Result<Value> {
        self.issue_for(&self.profile, "activity", op, ttl).await
    }

    async fn issue_for(
        &self,
        profile: &Value,
        purpose: &str,
        op: &str,
        ttl: i32,
    ) -> anyhow::Result<Value> {
        let mut issue = profile.clone();
        issue["command"] = json!("issue");
        issue["purpose"] = json!(purpose);
        issue["operation"] = json!(op);
        issue["ttl_seconds"] = json!(ttl);
        issue["recipient"] = json!(self.ctx.user);
        let grant = self.admin(issue, S::OK).await?;
        let mut req = profile.clone();
        req["grant_version"] = grant["grant_version"].clone();
        req["purpose"] = json!(purpose);
        req["command"] = json!(if op == "read" { "read" } else { "submit" });
        Ok(req)
    }
    async fn cleanup(self) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM users WHERE id=$1")
            .bind(self.admin)
            .execute(&self.ctx.pool)
            .await?;
        self.ctx.cleanup().await
    }
}

#[tokio::test]
async fn scope_identity_and_version() -> anyhow::Result<()> {
    let Some(s) = Setup::new().await? else {
        return Ok(());
    };
    let ctx = &s.ctx;
    let off = crate::api::router(ctx.state.clone(), &Default::default());
    let read = s.issue("read", 60).await?;
    post(&off, ctx.kb, &ctx.session, read.clone(), S::NOT_FOUND).await?;
    s.admin(read.clone(), S::FORBIDDEN).await?;
    assert_eq!(
        s.user(read.clone(), S::OK).await?,
        json!({"walk_minutes":30})
    );
    for (key, value) in [
        ("purpose", json!("diet")),
        ("command", json!("submit")),
        ("subject_id", json!(Uuid::now_v7())),
        ("profile_version", json!(Uuid::now_v7())),
    ] {
        let mut other = read.clone();
        other[key] = value;
        s.user(other, S::FORBIDDEN).await?;
    }
    let mut forged = read.clone();
    forged["actor_id"] = json!(ctx.user);
    s.admin(forged, S::UNPROCESSABLE_ENTITY).await?;
    s.admin(
        json!({"command":"create","scenario":"meal","name":"test"}),
        S::UNPROCESSABLE_ENTITY,
    )
    .await?;
    let other = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO knowledge_bases(id,workspace_id,name,kind) VALUES($1,$2,$3,'knowledge')",
    )
    .bind(other)
    .bind(ctx.ws)
    .bind(format!("other-{other}"))
    .execute(&ctx.pool)
    .await?;
    sqlx::query("INSERT INTO kb_members(kb_id,user_id,role) VALUES($1,$2,'viewer')")
        .bind(other)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    post(&ctx.app, other, &ctx.session, read.clone(), S::FORBIDDEN).await?;
    let mut revise = s.profile.clone();
    revise["command"] = json!("revise");
    revise["scenario"] = json!("meal");
    s.admin(revise.clone(), S::OK).await?;
    s.admin(revise, S::CONFLICT).await?;
    s.user(read, S::FORBIDDEN).await?;
    s.cleanup().await
}

#[tokio::test]
async fn revocation_wins_while_execution_waits() -> anyhow::Result<()> {
    let Some(s) = Setup::new().await? else {
        return Ok(());
    };
    let submit = s.issue("execute", 60).await?;
    let id = s.user(submit.clone(), S::OK).await?["run_id"].clone();
    let execute = json!({"command":"execute","run_id":id});
    let locked = lock_revocation(&s, submit["grant_version"].clone()).await?;
    let release = commit_revocation_after_wait(&s, locked);
    tokio::try_join!(s.user(execute.clone(), S::FORBIDDEN), release)?;
    let fresh = s.issue("execute", 60).await?;
    s.user(execute, S::FORBIDDEN).await?;
    s.user(submit, S::FORBIDDEN).await?;
    let run = s.user(fresh.clone(), S::OK).await?;
    let retry = json!({"command":"execute","run_id":run["run_id"]});
    s.admin(retry.clone(), S::FORBIDDEN).await?;
    s.user(retry.clone(), S::OK).await?;
    s.user(retry.clone(), S::OK).await?;
    s.admin(
        json!({"command":"revoke","grant_version":fresh["grant_version"]}),
        S::OK,
    )
    .await?;
    s.user(retry, S::FORBIDDEN).await?;
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT count(*),count(field_count) FROM virtual_profile_runs WHERE kb_id=$1",
    )
    .bind(s.ctx.kb)
    .fetch_one(&s.ctx.pool)
    .await?;
    assert_eq!(counts, (2, 1));
    s.cleanup().await
}

#[tokio::test]
async fn expired_queue_and_removed_membership() -> anyhow::Result<()> {
    let Some(s) = Setup::new().await? else {
        return Ok(());
    };
    let submit = s.issue("execute", 1).await?;
    let run = s.user(submit, S::OK).await?;
    let execute = json!({"command":"execute","run_id":run["run_id"]});
    tokio::time::sleep(Duration::from_millis(1100)).await;
    s.user(execute, S::FORBIDDEN).await?;
    let read = s.issue("read", 60).await?;
    sqlx::query("DELETE FROM kb_members WHERE kb_id=$1 AND user_id=$2")
        .bind(s.ctx.kb)
        .bind(s.ctx.user)
        .execute(&s.ctx.pool)
        .await?;
    s.user(read.clone(), S::NOT_FOUND).await?;
    sqlx::query("UPDATE users SET deactivated_at=clock_timestamp() WHERE id=$1")
        .bind(s.ctx.user)
        .execute(&s.ctx.pool)
        .await?;
    s.user(read, S::UNAUTHORIZED).await?;
    s.cleanup().await
}

#[tokio::test]
async fn shared_platform_separates_domains_and_purposes() -> anyhow::Result<()> {
    let Some(s) = Setup::new().await? else {
        return Ok(());
    };
    for scenario in ["unregistered", "pump v1", ""] {
        s.admin(
            json!({"command":"create","scenario":scenario}),
            S::UNPROCESSABLE_ENTITY,
        )
        .await?;
    }
    let walk = s.issue("read", 60).await?;
    let mut revise = s.profile.clone();
    revise["command"] = json!("revise");
    revise["scenario"] = json!("pump_v1");
    s.admin(revise, S::CONFLICT).await?;
    assert_eq!(s.user(walk, S::OK).await?, json!({"walk_minutes":30}));
    let meal = s
        .admin(json!({"command":"create","scenario":"meal"}), S::OK)
        .await?;
    let diet = s.issue_for(&meal, "diet", "read", 60).await?;
    assert_eq!(s.user(diet, S::OK).await?, json!({"meal_servings":1}));

    let pump = s
        .admin(json!({"command":"create","scenario":"pump_v1"}), S::OK)
        .await?;
    let mut invalid = pump.clone();
    invalid["command"] = json!("issue");
    invalid["recipient"] = json!(s.ctx.user);
    invalid["operation"] = json!("read");
    invalid["ttl_seconds"] = json!(60);
    for purpose in ["activity", "unknown"] {
        invalid["purpose"] = json!(purpose);
        s.admin(invalid.clone(), S::CONFLICT).await?;
    }
    let maintenance = s.issue_for(&pump, "maintenance", "read", 60).await?;
    let energy = s.issue_for(&pump, "energy", "read", 60).await?;
    assert_eq!(
        s.user(maintenance.clone(), S::OK).await?,
        json!({"runtime_hours":120,"last_service_hours":null})
    );
    assert_eq!(s.user(energy, S::OK).await?, json!({"consumption_kwh":18}));
    let mut forged = maintenance;
    forged["purpose"] = json!("energy");
    s.user(forged, S::FORBIDDEN).await?;

    let submit = s.issue_for(&pump, "maintenance", "execute", 60).await?;
    let run = s.user(submit, S::OK).await?;
    s.user(json!({"command":"execute","run_id":run["run_id"]}), S::OK)
        .await?;
    let count: i32 = sqlx::query_scalar(
        "SELECT field_count FROM virtual_profile_runs WHERE kb_id=$1 AND run_id=$2",
    )
    .bind(s.ctx.kb)
    .bind(serde_json::from_value::<Uuid>(run["run_id"].clone())?)
    .fetch_one(&s.ctx.pool)
    .await?;
    assert_eq!(count, 2);
    s.cleanup().await
}

#[tokio::test]
async fn frozen_catalog_and_direct_grant_constraints() -> anyhow::Result<()> {
    let Some(s) = Setup::new().await? else {
        return Ok(());
    };
    let result=sqlx::query(
        "INSERT INTO virtual_profile_grants
         (kb_id,grant_version,subject_id,profile_version,actor_id,purpose,operation,issued_by,expires_at)
         SELECT kb_id,$2,subject_id,profile_version,$3,'energy','read',$4,clock_timestamp()+interval '1 hour'
         FROM virtual_profile_heads WHERE kb_id=$1",
    ).bind(s.ctx.kb).bind(Uuid::now_v7()).bind(s.ctx.user).bind(s.admin)
    .execute(&s.ctx.pool).await.unwrap_err();
    assert_eq!(
        result.as_database_error().unwrap().code().as_deref(),
        Some("23514")
    );
    for query in [
        "UPDATE virtual_profile_features SET sample_value=0 WHERE scenario='walk'",
        "INSERT INTO virtual_profile_features VALUES ('walk','activity','extra','min',1)",
        "DELETE FROM virtual_profile_scenarios WHERE scenario='meal'",
    ] {
        let mut tx = s.ctx.pool.begin().await?;
        let error = sqlx::query(query).execute(&mut *tx).await.unwrap_err();
        assert_eq!(
            error.as_database_error().unwrap().message(),
            "virtual profile catalog is read-only"
        );
        tx.rollback().await?;
    }
    s.cleanup().await
}

type LockedRevocation = (sqlx::Transaction<'static, sqlx::Postgres>, i32);

// Acquire the write lock BEFORE polling the competing request.
async fn lock_revocation(s: &Setup, grant: Value) -> anyhow::Result<LockedRevocation> {
    let mut tx = s.ctx.pool.begin().await?;
    let pid: i32 = sqlx::query_scalar(
        "UPDATE virtual_profile_grants SET revoked_at=clock_timestamp(),revoked_by=$1
         WHERE grant_version=$2 AND kb_id=$3 RETURNING pg_backend_pid()",
    )
    .bind(s.admin)
    .bind(serde_json::from_value::<Uuid>(grant)?)
    .bind(s.ctx.kb)
    .fetch_one(&mut *tx)
    .await?;

    Ok((tx, pid))
}

async fn commit_revocation_after_wait(
    s: &Setup,
    (tx, pid): LockedRevocation,
) -> anyhow::Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT FROM pg_stat_activity WHERE $1=ANY(pg_blocking_pids(pid)))",
            )
            .bind(pid)
            .fetch_one(&s.ctx.pool)
            .await?;
            if waiting {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, sqlx::Error>(())
    })
    .await??;
    tx.commit().await?;
    Ok(())
}

mod decisions;
