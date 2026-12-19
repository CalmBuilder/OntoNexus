//! Structured dataset import API/service integration tests (contract §8.2/§8.3).
use crate::state::AppState;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::any;
use axum::{Json, Router};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

/// `jobs::run_worker` performs process-wide orphan recovery of running jobs, so
/// tests that start a worker must not overlap with each other in the same binary.
static WORKER_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn fixtures() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/ontonexus-ingest/tests/fixtures/structured")
}

struct Ctx {
    pool: sqlx::PgPool,
    state: AppState,
    app: Router,
    org: Uuid,
    ws: Uuid,
    kb: Uuid,
    user: Uuid,
    session: String,
    _dir: tempfile::TempDir,
}

impl Ctx {
    async fn new() -> anyhow::Result<Option<Self>> {
        Self::with_cfg(|_| {}).await
    }

    async fn with_cfg(
        tweak: impl FnOnce(&mut ontonexus_core::config::AppConfig),
    ) -> anyhow::Result<Option<Self>> {
        let Some(url) = ontonexus_store::test_db::url() else {
            return Ok(None);
        };
        let pool = sqlx::PgPool::connect(&url).await?;
        ontonexus_store::db::migrate(&pool).await?;
        let (org, ws, user, kb) = (
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
        );
        sqlx::raw_sql(&format!(
            "INSERT INTO organizations(id,name) VALUES ('{org}','di-test-org-{org}');
             INSERT INTO workspaces(id,org_id,name) VALUES ('{ws}','{org}','di-test-ws-{ws}');
             INSERT INTO users(id,org_id,email,display_name,password_hash)
                 VALUES ('{user}','{org}','{user}@di.test','di-tester','unused');
             INSERT INTO knowledge_bases(id,workspace_id,name,kind)
                 VALUES ('{kb}','{ws}','validation-structured-import-{kb}','knowledge');
             INSERT INTO kb_members(kb_id,user_id,role) VALUES ('{kb}','{user}','editor');"
        ))
        .execute(&pool)
        .await?;
        let dir = tempfile::tempdir()?;
        let mut cfg = ontonexus_core::config::AppConfig {
            data_dir: dir.path().to_string_lossy().into_owned(),
            ..Default::default()
        };
        tweak(&mut cfg);
        let search = Arc::new(ontonexus_search::SearchIndex::open(
            &dir.path().join("search"),
        )?);
        let state = AppState::new(pool.clone(), &cfg, search, "test-only".into());
        let session = crate::auth::issue_token(&state, user)?;
        let app = crate::api::router(state.clone(), &cfg);
        Ok(Some(Self {
            pool,
            state,
            app,
            org,
            ws,
            kb,
            user,
            session,
            _dir: dir,
        }))
    }

    async fn cleanup(self) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM workspaces WHERE id = $1")
            .bind(self.ws)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(self.user)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM organizations WHERE id = $1")
            .bind(self.org)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn upload(
        &self,
        name: &str,
        mode: Option<&str>,
        files: Vec<(String, Vec<u8>)>,
    ) -> anyhow::Result<String> {
        let uploads = files
            .into_iter()
            .map(|(filename, bytes)| crate::dataset_import::RawUpload { filename, bytes })
            .collect();
        let (id, _) = crate::dataset_import::create_import(
            &self.state,
            self.user,
            self.kb,
            Some(name.to_string()),
            mode.map(str::to_string),
            uploads,
        )
        .await?;
        Ok(id.to_string())
    }

    async fn upload_fixture(
        &self,
        rel: &str,
        name: &str,
        mode: Option<&str>,
    ) -> anyhow::Result<String> {
        let filename = rel.rsplit('/').next().unwrap_or(rel).to_string();
        let bytes = std::fs::read(fixtures().join(rel))?;
        self.upload(name, mode, vec![(filename, bytes)]).await
    }

    async fn preview(&self, id: &str) -> anyhow::Result<Value> {
        let id = id.parse::<Uuid>()?;
        crate::dataset_import::preview_import(&self.state, self.kb, id)
            .await
            .map_err(anyhow::Error::from)
    }

    async fn commit(&self, id: &str) -> anyhow::Result<()> {
        let import_id = id.parse::<Uuid>()?;
        let import =
            ontonexus_store::dataset_imports::get_import(&self.pool, self.kb, import_id).await?;
        let files = ontonexus_store::dataset_imports::list_files(&self.pool, import_id).await?;
        let resources =
            ontonexus_store::dataset_imports::list_resources(&self.pool, import_id).await?;
        let computed = crate::dataset_import::mapping_sha(&import.options, &files, &resources);
        let (_import, job_id) = ontonexus_store::dataset_imports::begin_commit(
            &self.pool, self.kb, import_id, &computed,
        )
        .await?;
        let job = ontonexus_store::jobs::Job {
            id: job_id,
            kind: "dataset_import_run".into(),
            payload: json!({"kb_id": self.kb, "import_id": import_id}),
            attempts: 1,
            max_attempts: 3,
            locked_at: chrono::Utc::now(),
        };
        crate::dataset_import::run_commit_job(&self.state, &job, self.kb, import_id).await
    }

    async fn issue_codes(&self, id: &str) -> anyhow::Result<(bool, Vec<String>)> {
        let preview = self.preview(id).await?;
        let validation = &preview["validation"];
        let codes = validation["issue_summary"]["by_code"]
            .as_object()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        Ok((validation["valid"].as_bool().unwrap_or(false), codes))
    }

    async fn count(&self, sql: &str) -> anyhow::Result<i64> {
        Ok(sqlx::query_scalar(sql)
            .bind(self.kb)
            .fetch_one(&self.pool)
            .await?)
    }
}

fn fixture_root_relative(path: &str) -> Vec<u8> {
    std::fs::read(fixtures().join(path)).unwrap()
}

async fn check_fact_inputs(ctx: &Ctx, batch: Uuid, origin: Uuid, count: i64) -> anyhow::Result<()> {
    let counts: (i64,i64,i64) = sqlx::query_as(
        "SELECT count(*),count(*) FILTER (WHERE origin_import_id=$3),
                count(*) FILTER (WHERE fact_id IS NOT NULL AND statement_id IS NOT NULL AND document_id IS NOT NULL)
           FROM dataset_import_fact_inputs WHERE kb_id=$1 AND import_id=$2")
        .bind(ctx.kb).bind(batch).bind(origin).fetch_one(&ctx.pool).await?;
    eprintln!(
        "provenance kb={} batch={batch} origin={origin} rows/original/linked={counts:?}",
        ctx.kb
    );
    assert_eq!(counts, (count, count, count));
    let verified =
        ontonexus_store::dataset_imports::verified_fact_batch(&ctx.pool, ctx.kb, batch).await?;
    let manifest =
        ontonexus_reason::knowledge::manifest(ctx.kb, "test", &[verified], |_, _| None).unwrap();
    assert!(manifest.support.is_empty());
    assert_eq!(manifest.excluded.len(), count as usize);
    Ok(())
}

async fn snapshot(ctx: &Ctx) -> anyhow::Result<Vec<(String, i64)>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT 'entity_types', count(*) FROM entity_types WHERE kb_id=$1
         UNION ALL SELECT 'relation_types', count(*) FROM relation_types WHERE kb_id=$1
         UNION ALL SELECT 'relation_type_domains', count(*) FROM relation_type_domains d
             JOIN relation_types r ON r.id=d.relation_type_id WHERE r.kb_id=$1
         UNION ALL SELECT 'relation_type_ranges', count(*) FROM relation_type_ranges d
             JOIN relation_types r ON r.id=d.relation_type_id WHERE r.kb_id=$1
         UNION ALL SELECT 'relation_type_qualifiers', count(*) FROM relation_type_qualifiers d
             JOIN relation_types r ON r.id=d.relation_type_id WHERE r.kb_id=$1
         UNION ALL SELECT 'entities', count(*) FROM entities WHERE kb_id=$1
         UNION ALL SELECT 'facts', count(*) FROM facts WHERE kb_id=$1
         UNION ALL SELECT 'fact_evidence', count(*) FROM fact_evidence fe JOIN facts f ON f.id=fe.fact_id WHERE f.kb_id=$1
         UNION ALL SELECT 'fact_qualifiers', count(*) FROM fact_qualifiers fq JOIN facts f ON f.id=fq.fact_id WHERE f.kb_id=$1
         UNION ALL SELECT 'statement_qualifiers', count(*) FROM statement_qualifiers sq JOIN facts f ON f.id=sq.fact_id WHERE f.kb_id=$1
         UNION ALL SELECT 'time_mentions', count(*) FROM time_mentions WHERE kb_id=$1
         UNION ALL SELECT 'attribute_rules', count(*) FROM attribute_rules WHERE kb_id=$1
         UNION ALL SELECT 'derived_facts', count(*) FROM derived_facts WHERE kb_id=$1
         UNION ALL SELECT 'sources', count(*) FROM sources WHERE kb_id=$1
         UNION ALL SELECT 'documents', count(*) FROM documents WHERE kb_id=$1
         UNION ALL SELECT 'document_versions', count(*) FROM document_versions dv JOIN documents d ON d.id=dv.document_id WHERE d.kb_id=$1
         UNION ALL SELECT 'chunks', count(*) FROM chunks WHERE kb_id=$1
         UNION ALL SELECT 'jobs', count(*) FROM jobs WHERE payload->>'kb_id'=$1::text
         UNION ALL SELECT 'audit_events', count(*) FROM audit_events WHERE kb_id=$1
         UNION ALL SELECT 'phrase_bindings', count(*) FROM phrase_bindings WHERE kb_id=$1
         UNION ALL SELECT 'type_bindings', count(*) FROM type_bindings WHERE kb_id=$1
         UNION ALL SELECT 'dataset_import_templates', count(*) FROM dataset_import_templates WHERE kb_id=$1
         UNION ALL SELECT 'record_map', count(*) FROM dataset_import_record_map WHERE kb_id=$1",
    )
    .bind(ctx.kb)
    .fetch_all(&ctx.pool)
    .await?;
    let mut rows = rows;
    rows.sort();
    Ok(rows)
}

#[tokio::test]
async fn multi_sheet_preview_commit_no_write_and_duplicate_rerun() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let id = ctx
        .upload_fixture("multi_sheet.xlsx", "multi-sheet", Some("bundle"))
        .await?;
    let before_preview = snapshot(&ctx).await?;
    let preview = ctx.preview(&id).await?;
    let after_preview = snapshot(&ctx).await?;
    assert_eq!(
        before_preview, after_preview,
        "preview must be read-only for graph tables"
    );
    assert_eq!(preview["status"], "validated");
    assert_eq!(preview["validation"]["valid"], true);
    assert_eq!(
        preview["validation"]["summary"]["ontology"]["classes"]["create"],
        2
    );
    assert_eq!(preview["validation"]["summary"]["entities"]["new"], 3);
    assert_eq!(
        preview["validation"]["summary"]["expected"]["typed_statements"],
        4
    );
    assert_eq!(preview["validation"]["rules"][0]["expected_matches"], 1);
    let codes = preview["validation"]["issue_summary"]["by_code"]
        .as_object()
        .unwrap();
    for code in [
        "formula_cached_value",
        "formula_without_cached_value",
        "merged_cells_present",
        "sheet_hidden_ignored",
    ] {
        assert!(codes.contains_key(code), "missing {code}");
    }
    ctx.commit(&id).await?;
    let import_id = id.parse::<Uuid>()?;
    let done = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    assert_eq!(done.status, "completed");
    let source_id = done.source_id.expect("source created");
    assert_eq!(
        ctx.count("SELECT count(*) FROM entity_types WHERE kb_id=$1")
            .await?,
        2
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM entities WHERE kb_id=$1")
            .await?,
        3
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM facts f JOIN relation_types r ON r.id=f.predicate_id WHERE f.kb_id=$1 AND f.layer='typed' AND r.kind='relation' AND f.invalidated_at IS NULL").await?,
        2
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM facts f JOIN relation_types r ON r.id=f.predicate_id WHERE f.kb_id=$1 AND f.layer='typed' AND r.kind='attribute' AND r.key='potassium_mg' AND f.invalidated_at IS NULL").await?,
        2
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM derived_facts WHERE kb_id=$1 AND invalidated_at IS NULL")
            .await?,
        1
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM dataset_import_record_map WHERE kb_id=$1")
            .await?,
        14
    );
    let docs: i64 = sqlx::query_scalar("SELECT count(*) FROM documents WHERE source_id=$1")
        .bind(source_id)
        .fetch_one(&ctx.pool)
        .await?;
    assert_eq!(docs, 2, "facts resource + attribute_facts resource");
    let doc_keys: Vec<(String, String)> = sqlx::query_as(
        "SELECT filename, external_key FROM documents WHERE source_id=$1 ORDER BY created_at",
    )
    .bind(source_id)
    .fetch_all(&ctx.pool)
    .await?;
    let prefix = format!("dataset:{import_id}:");
    assert_eq!(doc_keys.len(), 2);
    for (filename, key) in &doc_keys {
        assert!(filename.starts_with(&prefix), "filename={filename}");
        assert!(filename.ends_with(".json"));
        assert!(key.starts_with("statements:"), "external_key={key}");
    }
    // Duplicate rerun: all duplicates, no source, no graph writes.
    let id2 = ctx
        .upload_fixture("multi_sheet.xlsx", "multi-sheet dup", Some("bundle"))
        .await?;
    let p2 = ctx.preview(&id2).await?;
    assert_eq!(p2["validation"]["valid"], true);
    assert_eq!(p2["summary"]["records_duplicate_skipped"], 4);
    let dup_codes = &p2["validation"]["issue_summary"]["by_code"];
    assert!(
        dup_codes["record_already_imported"].as_i64().unwrap_or(0) >= 1,
        "{dup_codes}"
    );
    assert!(
        dup_codes["rule_duplicate_definition"].as_i64().unwrap_or(0) >= 1,
        "{dup_codes}"
    );
    let before2 = snapshot(&ctx).await?;
    ctx.commit(&id2).await?;
    let done2 =
        ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, id2.parse()?).await?;
    assert_eq!(done2.status, "completed");
    assert!(done2.source_id.is_none());
    check_fact_inputs(&ctx, import_id, import_id, 4).await?;
    check_fact_inputs(&ctx, id2.parse()?, import_id, 4).await?;
    let after2 = snapshot(&ctx).await?;
    // audit_events are expected to grow (created/committed); everything else must not.
    let strip = |v: &Vec<(String, i64)>| {
        v.iter()
            .filter(|(k, _)| k != "audit_events" && k != "jobs")
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        strip(&before2),
        strip(&after2),
        "all-duplicate run writes nothing"
    );
    use ontonexus_store::dataset_imports::verified_fact_batch;
    assert!(verified_fact_batch(&ctx.pool, Uuid::now_v7(), import_id)
        .await
        .is_err());
    sqlx::query(
        "UPDATE dataset_import_fact_inputs SET evidence_sha256=repeat('0',64) WHERE import_id=$1",
    )
    .bind(import_id)
    .execute(&ctx.pool)
    .await?;
    assert!(verified_fact_batch(&ctx.pool, ctx.kb, import_id)
        .await
        .is_err());
    ctx.cleanup().await
}

#[tokio::test]
async fn multi_file_fk_and_negative_fixtures() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let mf = fixtures().join("multi_file");
    let id = ctx
        .upload(
            "multi file",
            Some("mapped"),
            vec![
                (
                    "ontology.json".into(),
                    std::fs::read(mf.join("ontology.json"))?,
                ),
                (
                    "entities.csv".into(),
                    std::fs::read(mf.join("entities.csv"))?,
                ),
                ("facts.csv".into(), std::fs::read(mf.join("facts.csv"))?),
            ],
        )
        .await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]
    );
    assert_eq!(
        preview["validation"]["summary"]["ontology"]["classes"]["create"],
        2
    );
    assert_eq!(
        preview["validation"]["summary"]["ontology"]["relations"]["create"],
        1
    );
    assert_eq!(preview["validation"]["summary"]["entities"]["new"], 2);
    assert_eq!(
        preview["validation"]["summary"]["relation_facts"]["create"],
        1
    );
    ctx.commit(&id).await?;
    let done = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, id.parse()?).await?;
    assert_eq!(done.status, "completed");
    assert_eq!(
        ctx.count("SELECT count(*) FROM facts f JOIN relation_types r ON r.id=f.predicate_id WHERE f.kb_id=$1 AND f.layer='typed' AND r.kind='relation' AND f.invalidated_at IS NULL").await?,
        1
    );
    // bad FK
    let bad = ctx
        .upload(
            "bad fk",
            Some("mapped"),
            vec![
                (
                    "ontology.json".into(),
                    std::fs::read(mf.join("ontology.json"))?,
                ),
                (
                    "entities.csv".into(),
                    std::fs::read(mf.join("entities.csv"))?,
                ),
                (
                    "facts.csv".into(),
                    fixture_root_relative("multi_file_bad_fk/facts.csv"),
                ),
            ],
        )
        .await?;
    let (valid, codes) = ctx.issue_codes(&bad).await?;
    assert!(!valid);
    assert!(codes.contains(&"foreign_key_missing".into()), "{codes:?}");
    assert!(
        ontonexus_store::dataset_imports::begin_commit(&ctx.pool, ctx.kb, bad.parse()?, "x")
            .await
            .is_err()
    );

    // Negative fixtures: expected issue codes.
    for (rel, expected) in [
        ("negative/binary_as.xlsx", "file_magic_mismatch"),
        ("negative/truncated.xlsx", "workbook_corrupt"),
        ("negative/macro_inside.xlsx", "macro_not_allowed"),
        ("negative/duplicate_headers.csv", "header_duplicate"),
        ("negative/blank_header.csv", "header_blank"),
        ("negative/bad_rule.csv", "bad_op"),
        (
            "negative/state_missing_marks.json",
            "state_relation_marks_required",
        ),
        ("negative/parent_cycle.json", "parent_cycle"),
        ("negative/unknown_keys.json", "unknown_relation_key"),
        ("negative/unknown_keys.json", "unknown_attribute_key"),
        (
            "multi_sheet_same_role_bad.xlsx",
            "multi_sheet_schema_incompatible",
        ),
    ] {
        let iid = ctx
            .upload_fixture(rel, &format!("neg {rel}"), Some("mapped"))
            .await?;
        let snap_preview_before = snapshot(&ctx).await?;
        let (valid, codes) = ctx.issue_codes(&iid).await?;
        assert_eq!(
            snap_preview_before,
            snapshot(&ctx).await?,
            "{rel}: preview wrote forbidden state"
        );
        assert!(!valid, "{rel} should be invalid");
        assert!(
            codes.contains(&expected.to_string()),
            "{rel}: expected {expected}, got {codes:?}"
        );
        let import_id = iid.parse::<Uuid>()?;
        let snap_before = snapshot(&ctx).await?;
        let files = ontonexus_store::dataset_imports::list_files(&ctx.pool, import_id).await?;
        let resources =
            ontonexus_store::dataset_imports::list_resources(&ctx.pool, import_id).await?;
        let sha = crate::dataset_import::mapping_sha(&json!({}), &files, &resources);
        let err =
            ontonexus_store::dataset_imports::begin_commit(&ctx.pool, ctx.kb, import_id, &sha)
                .await;
        assert!(err.is_err(), "{rel} commit should be blocked");
        let snap_after = snapshot(&ctx).await?;
        assert_eq!(
            snap_before, snap_after,
            "{rel}: blocked preview/commit raced a write"
        );
    }
    // same record_id conflict across two files
    let conflict = ctx
        .upload(
            "record conflict",
            Some("mapped"),
            vec![
                (
                    "record_conflict_a.csv".into(),
                    fixture_root_relative("negative/record_conflict_a.csv"),
                ),
                (
                    "record_conflict_b.csv".into(),
                    fixture_root_relative("negative/record_conflict_b.csv"),
                ),
            ],
        )
        .await?;
    let (valid, codes) = ctx.issue_codes(&conflict).await?;
    assert!(!valid);
    assert!(codes.contains(&"record_key_conflict".into()), "{codes:?}");
    // GB18030 valid with warning
    let gb = ctx
        .upload_fixture("negative/gb18030.csv", "gb18030", None)
        .await?;
    let pgb = ctx.preview(&gb).await?;
    assert_eq!(pgb["validation"]["valid"], true, "{}", pgb["validation"]);
    assert!(
        pgb["validation"]["issue_summary"]["by_code"]["encoding_assumed"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );
    // Preview over limit 422 leaves state unchanged
    let limited = Ctx::with_cfg(|c| c.dataset_import_preview_max_rows = 5)
        .await?
        .unwrap();
    let over = limited
        .upload_fixture("negative/preview_over_limit.csv", "over", None)
        .await?;
    let limit_before = snapshot(&limited).await?;
    let blocked = limited.preview(&over).await;
    match blocked {
        Err(e) => match e.downcast_ref::<ontonexus_core::AppError>() {
            Some(ontonexus_core::AppError::Invalid { code, .. }) => {
                assert_eq!(*code, "preview_limit_exceeded")
            }
            _ => panic!("expected preview_limit_exceeded, got {e:?}"),
        },
        Ok(v) => panic!("expected preview_limit_exceeded, got {v}"),
    }
    assert_eq!(limit_before, snapshot(&limited).await?);
    let import_id = over.parse::<Uuid>()?;
    let unchanged =
        ontonexus_store::dataset_imports::get_import(&limited.pool, limited.kb, import_id).await?;
    assert_eq!(unchanged.status, "draft");
    assert!(unchanged.validated_sha.is_none());
    limited.cleanup().await?;
    ctx.cleanup().await
}

#[tokio::test]
async fn time_typing_rules_and_no_model_commit() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let app = Router::new().fallback(any(move || {
        let c = c2.clone();
        async move {
            c.fetch_add(1, Ordering::SeqCst);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":"should not call model"})),
            )
                .into_response()
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let endpoint = format!("http://{addr}");
    ontonexus_store::settings::upsert(
        &ctx.pool,
        ctx.ws,
        Some(&endpoint),
        Some("k"),
        Some("test-chat"),
        Some(&endpoint),
        Some("k"),
        Some("test-embed"),
        Some(8),
    )
    .await?;
    let payload = json!({
        "classes": [
            {"key":"food","label":"食物"},
            {"key":"symptom","label":"症状"},
            {"key":"risky","label":"高风险"}
        ],
        "relations": [
            {"key":"treats","label":"治疗","kind":"relation","temporal":"state","domains":["food"],"ranges":["symptom"]}
        ],
        "attributes": [
            {"key":"pressure","label":"压力值","datatype":"number","domains":["food"]}
        ],
        "relation_facts": [
            {"record_id":"F1","subject":"苹果","subject_type":"food","predicate":"treats","phrase":"治疗","object":"头痛","object_type":"symptom","when":"2026-01-01","marks":"none"},
            {"record_id":"F2","subject":"米饭","subject_type":"food","predicate":"treats","phrase":"治疗","object":"头痛","object_type":"symptom","when":"2026","marks":"none"}
        ],
        "attribute_facts": [
            {"record_id":"A1","subject":"苹果","subject_type":"food","attribute":"pressure","phrase":"压力值","value":"20"},
            {"record_id":"A2","subject":"米饭","subject_type":"food","attribute":"pressure","phrase":"压力值","value":"5"}
        ],
        "business_rules": [
            {"rule_key":"R1","name":"高风险食物","subject_type":"food",
             "conditions":[{"group":0,"predicate":"pressure","op":"gte","operand":10}],
             "conclusion":{"kind":"typing","class":"risky"}}
        ]
    });
    let id = ctx
        .upload(
            "time typing",
            Some("mapped"),
            vec![("time.json".into(), serde_json::to_vec(&payload)?)],
        )
        .await?;
    let before = snapshot(&ctx).await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]
    );
    let after = snapshot(&ctx).await?;
    assert_eq!(
        before, after,
        "preview must not create is_a/known_as/ontology/entities"
    );
    assert_eq!(
        preview["validation"]["summary"]["expected"]["open_statements"],
        1
    );
    assert_eq!(
        preview["validation"]["summary"]["expected"]["typed_statements"],
        3
    );
    assert_eq!(preview["validation"]["rules"][0]["expected_matches"], 1);
    let by_code = &preview["validation"]["issue_summary"]["by_code"];
    assert!(by_code["time_mention_unresolved"].as_i64().unwrap_or(0) >= 1);
    assert!(by_code["open_statement_only"].as_i64().unwrap_or(0) >= 1);
    ctx.commit(&id).await?;
    let done = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, id.parse()?).await?;
    assert_eq!(done.status, "completed", "error={:?}", done.error);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "import commit must make zero model calls"
    );
    // typing rule created builtin is_a; entity assurance created known_as; relation treats planned.
    assert_eq!(ctx.count("SELECT count(*) FROM relation_types WHERE kb_id=$1 AND key IN ('treats','is_a','known_as')").await?, 3);
    assert_eq!(
        ctx.count("SELECT count(*) FROM entity_types WHERE kb_id=$1")
            .await?,
        3
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM entities WHERE kb_id=$1")
            .await?,
        3
    );
    // F1 open-only single moment stays open without typed link; F2 unresolved-time typed with NULL bounds.
    let open_only_typed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM facts s JOIN entities e ON e.id=s.subject_id
          WHERE s.kb_id=$1 AND s.layer='open' AND s.phrase='治疗' AND e.canonical_name='苹果' AND s.invalidated_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM typed_fact_sources t WHERE t.statement_id=s.id)",
    )
    .bind(ctx.kb)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(open_only_typed, 1);
    let unresolved_typed: (i64, Option<chrono::DateTime<chrono::Utc>>, Option<chrono::DateTime<chrono::Utc>>) = sqlx::query_as(
        "SELECT count(*), min(f.valid_from), min(f.valid_to) FROM facts f JOIN entities e ON e.id=f.subject_id
          WHERE f.kb_id=$1 AND f.layer='typed' AND e.canonical_name='米饭' AND f.predicate_id=(SELECT id FROM relation_types WHERE kb_id=$1 AND key='treats')
            AND f.invalidated_at IS NULL",
    )
    .bind(ctx.kb)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(unresolved_typed.0, 1);
    assert!(unresolved_typed.1.is_none() && unresolved_typed.2.is_none());
    assert_eq!(
        ctx.count("SELECT count(*) FROM derived_facts WHERE kb_id=$1 AND invalidated_at IS NULL")
            .await?,
        1
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM phrase_bindings WHERE kb_id=$1 AND decided_by='import'")
            .await?,
        2
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM type_bindings WHERE kb_id=$1 AND decided_by='import'")
            .await?,
        3
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM phrase_bindings WHERE kb_id=$1 AND decided_by <> 'import'")
            .await?,
        0
    );
    // Import commit enqueues no background align/resolve/materialize/embedding jobs.
    assert_eq!(
        ctx.count(
            "SELECT count(*) FROM jobs WHERE payload->>'kb_id'=$1::text AND kind <> 'dataset_import_run'"
        )
        .await?,
        0
    );
    server.abort();
    ctx.cleanup().await
}

#[tokio::test]
async fn api_upload_preview_commit_and_permissions() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let bytes = std::fs::read(fixtures().join("multi_sheet.xlsx"))?;
    let boundary = "----ontonexus-test-boundary";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\napi-run\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"multi_sheet.xlsx\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    body.extend_from_slice(&bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/kbs/{}/dataset-imports", ctx.kb))
        .header(header::AUTHORIZATION, format!("Bearer {}", ctx.session))
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(res.into_body(), 2_000_000).await?;
    let created: Value = serde_json::from_slice(&bytes)?;
    let id = created["import"]["id"].as_str().unwrap().to_string();
    // unauthenticated -> 401
    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/v1/kbs/{}/dataset-imports/{id}", ctx.kb))
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    // preview over HTTP
    let req = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/v1/kbs/{}/dataset-imports/{id}/preview",
            ctx.kb
        ))
        .header(header::AUTHORIZATION, format!("Bearer {}", ctx.session))
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), 2_000_000).await?;
    let preview: Value = serde_json::from_slice(&body)?;
    assert_eq!(preview["import"]["status"], "validated");
    // issue download 200 now
    let req = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/v1/kbs/{}/dataset-imports/{id}/issues/download?format=csv",
            ctx.kb
        ))
        .header(header::AUTHORIZATION, format!("Bearer {}", ctx.session))
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::OK);
    // commit -> 202 then run job directly
    let req = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/v1/kbs/{}/dataset-imports/{id}/commit",
            ctx.kb
        ))
        .header(header::AUTHORIZATION, format!("Bearer {}", ctx.session))
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    let body = axum::body::to_bytes(res.into_body(), 1_000_000).await?;
    let committed: Value = serde_json::from_slice(&body)?;
    assert_eq!(committed["status"], "queued");
    let import_id = id.parse::<Uuid>()?;
    let job_id = committed["job_id"].as_i64().unwrap();
    let job = ontonexus_store::jobs::Job {
        id: job_id,
        kind: "dataset_import_run".into(),
        payload: json!({"kb_id": ctx.kb, "import_id": import_id}),
        attempts: 1,
        max_attempts: 3,
        locked_at: chrono::Utc::now(),
    };
    crate::dataset_import::run_commit_job(&ctx.state, &job, ctx.kb, import_id).await?;
    let done = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    assert_eq!(done.status, "completed");
    // cross-KB / viewer permissions: add viewer member
    let viewer = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,org_id,email,display_name,password_hash) VALUES($1,$2,$3,'viewer','unused')")
        .bind(viewer)
        .bind(ctx.org)
        .bind(format!("{viewer}@di.test"))
        .execute(&ctx.pool)
        .await?;
    sqlx::query("INSERT INTO kb_members(kb_id,user_id,role) VALUES($1,$2,'viewer')")
        .bind(ctx.kb)
        .bind(viewer)
        .execute(&ctx.pool)
        .await?;
    let viewer_session = crate::auth::issue_token(&ctx.state, viewer)?;
    let req = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/v1/kbs/{}/dataset-imports/{id}/preview",
            ctx.kb
        ))
        .header(header::AUTHORIZATION, format!("Bearer {viewer_session}"))
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/v1/kbs/{}/dataset-imports/{id}", ctx.kb))
        .header(header::AUTHORIZATION, format!("Bearer {viewer_session}"))
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::OK);
    // cross-KB import detail -> 404
    let other_kb = Uuid::now_v7();
    sqlx::query("INSERT INTO knowledge_bases(id,workspace_id,name) VALUES($1,$2,'other')")
        .bind(other_kb)
        .bind(ctx.ws)
        .execute(&ctx.pool)
        .await?;
    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/v1/kbs/{other_kb}/dataset-imports/{id}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", ctx.session))
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    ctx.cleanup().await
}

#[tokio::test]
async fn mapping_templates_drift_and_patch_validation() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let id = ctx
        .upload(
            "classes template",
            Some("mapped"),
            vec![(
                "classes.csv".into(),
                b"key,label,extra\nfood,\xe9\xa3\x9f\xe7\x89\xa9,x\n".to_vec(),
            )],
        )
        .await?;
    let import_id = id.parse::<Uuid>()?;
    let resources = ontonexus_store::dataset_imports::list_resources(&ctx.pool, import_id).await?;
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0].role.as_deref(), Some("ontology.classes"));
    let rid = resources[0].id;
    let tid = crate::dataset_import::create_template(
        &ctx.state,
        ctx.kb,
        ctx.user,
        json!({
            "name": "classes-v1",
            "mapping": {
                "version": 1,
                "selector": {"role": "ontology.classes"},
                "header_rows": 1,
                "dialect": {},
                "schema": {
                    "fields": [
                        {"source_name": "key", "target": "key", "type": "string", "required": true},
                        {"source_name": "label", "target": "label", "type": "string", "required": true}
                    ]
                },
                "mapping": {"version": 1, "constants": {}, "qualifiers": {}, "evidence": {}, "options": {}}
            }
        }),
    )
    .await?;
    let templates = ontonexus_store::dataset_imports::list_templates(&ctx.pool, ctx.kb).await?;
    assert_eq!(templates.len(), 1);
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        import_id,
        json!({"resources": [{"resource_id": rid, "template_id": tid}]}),
    )
    .await?;
    let p1 = ctx.preview(&id).await?;
    assert_eq!(p1["validation"]["valid"], false);
    let codes = &p1["validation"]["issue_summary"]["by_code"];
    assert!(
        codes["schema_drift_unconfirmed"].as_i64().unwrap_or(0) >= 1,
        "{codes}"
    );
    assert!(
        codes["schema_drift_new_column"].as_i64().unwrap_or(0) >= 1,
        "{codes}"
    );
    // Confirm drift for these headers -> valid; then changing header start row
    // invalidates the confirmation hash.
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        import_id,
        json!({"resources": [{"resource_id": rid, "template_id": tid, "confirm_schema_drift": true}]}),
    )
    .await?;
    let p2 = ctx.preview(&id).await?;
    assert_eq!(p2["validation"]["valid"], true, "{}", p2["validation"]);
    assert!(p2["validation"]["issue_summary"]["by_code"]["schema_drift_unconfirmed"].is_null());
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        import_id,
        json!({"resources": [{"resource_id": rid, "dialect": {"header_start_row": 2}}]}),
    )
    .await?;
    let p3 = ctx.preview(&id).await?;
    assert_eq!(p3["validation"]["valid"], false);
    assert!(
        p3["validation"]["issue_summary"]["by_code"]["schema_drift_unconfirmed"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );
    // Unknown transform kind is a bad_transform 422.
    let err = crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        import_id,
        json!({"resources": [{"resource_id": rid, "schema": {"fields": [
            {"source_index": 0, "source_name": "key", "target": "key", "type": "string",
             "transform": {"kind": "bogus"}}
        ]}}]}),
    )
    .await
    .unwrap_err();
    match err {
        ontonexus_core::AppError::Invalid { code, .. } => assert_eq!(code, "bad_transform"),
        other => panic!("expected bad_transform, got {other:?}"),
    }
    ontonexus_store::dataset_imports::delete_template(&ctx.pool, ctx.kb, tid).await?;
    assert!(
        ontonexus_store::dataset_imports::list_templates(&ctx.pool, ctx.kb)
            .await?
            .is_empty()
    );
    // attribute_facts mapping constants marks is a marks_not_applicable blocker.
    let attr = json!({
        "classes": [{"key": "food", "label": "食物"}],
        "attributes": [{"key": "taste", "label": "味道", "datatype": "text", "domains": ["food"]}],
        "attribute_facts": [
            {"record_id": "A1", "subject": "苹果", "subject_type": "food", "attribute": "taste", "value": "甜"}
        ]
    });
    let aid = ctx
        .upload(
            "attr marks",
            Some("mapped"),
            vec![("attr.json".into(), serde_json::to_vec(&attr)?)],
        )
        .await?;
    let aid_uuid = aid.parse::<Uuid>()?;
    let ares = ontonexus_store::dataset_imports::list_resources(&ctx.pool, aid_uuid).await?;
    let attr_rid = ares
        .iter()
        .find(|r| r.role.as_deref() == Some("attribute_facts"))
        .unwrap()
        .id;
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        aid_uuid,
        json!({"resources": [{"resource_id": attr_rid, "mapping": {
            "version": 1, "constants": {"marks": "start"}, "qualifiers": {}, "evidence": {}, "options": {}
        }}]}),
    )
    .await?;
    let ap = ctx.preview(&aid).await?;
    assert_eq!(ap["validation"]["valid"], false);
    assert!(
        ap["validation"]["issue_summary"]["by_code"]["marks_not_applicable"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );
    ctx.cleanup().await
}

#[tokio::test]
async fn kangyang_derived_workbook_and_sheet_variants() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let manifest: Value =
        serde_json::from_slice(&fixture_root_relative("kangyang_derived/manifest.json"))?;
    let exp = &manifest["expected"];
    let id = ctx
        .upload_fixture(
            "kangyang_derived/kangyang_bundle.xlsx",
            "derived workbook",
            None,
        )
        .await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]
    );
    let summary = &preview["validation"]["summary"];
    assert_eq!(summary["ontology"]["classes"]["create"], exp["classes"]);
    assert_eq!(summary["ontology"]["relations"]["create"], exp["relations"]);
    assert_eq!(
        summary["ontology"]["attributes"]["create"],
        exp["attributes"]
    );
    assert_eq!(summary["entities"]["new"], exp["entities"]);
    assert_eq!(summary["relation_facts"]["create"], exp["relation_facts"]);
    assert_eq!(summary["attribute_facts"]["create"], exp["attribute_facts"]);
    assert_eq!(summary["rules"]["create"], exp["rules"]);
    assert_eq!(
        preview["validation"]["summary"]["expected"]["rule_matches"],
        exp["expected_rule_matches_total"]
    );
    assert!(
        preview["validation"]["issue_summary"]["by_code"]["sheet_hidden_ignored"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );
    ctx.commit(&id).await?;
    let done = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, id.parse()?).await?;
    assert_eq!(done.status, "completed", "error={:?}", done.error);
    assert_eq!(
        ctx.count("SELECT count(*) FROM facts f JOIN relation_types r ON r.id=f.predicate_id WHERE f.kb_id=$1 AND f.layer='typed' AND r.kind='relation' AND f.invalidated_at IS NULL").await?,
        exp["relation_facts"].as_i64().unwrap()
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM facts f JOIN relation_types r ON r.id=f.predicate_id WHERE f.kb_id=$1 AND f.layer='typed' AND r.kind='attribute' AND r.key NOT IN ('known_as') AND f.invalidated_at IS NULL").await?,
        exp["attribute_facts"].as_i64().unwrap()
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM derived_facts WHERE kb_id=$1 AND invalidated_at IS NULL")
            .await?,
        exp["expected_rule_matches_total"].as_i64().unwrap()
    );

    ctx.cleanup().await?;
    // Same-role compatible sheets concatenate when a separate ontology file supplies classes.
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let mf = fixtures().join("multi_file");
    let same = ctx
        .upload(
            "same role",
            Some("mapped"),
            vec![
                (
                    "ontology.json".into(),
                    std::fs::read(mf.join("ontology.json"))?,
                ),
                (
                    "multi_sheet_same_role.xlsx".into(),
                    fixture_root_relative("multi_sheet_same_role.xlsx"),
                ),
            ],
        )
        .await?;
    let sp = ctx.preview(&same).await?;
    assert_eq!(sp["validation"]["valid"], true, "{}", sp["validation"]);
    assert_eq!(sp["validation"]["summary"]["entities"]["new"], 3);
    assert!(
        sp["validation"]["issue_summary"]["by_code"]["multi_sheet_schema_incompatible"].is_null()
    );
    ctx.commit(&same).await?;
    let same_id = same.parse::<Uuid>()?;
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT r.resource_key
           FROM dataset_import_record_map m
           JOIN dataset_import_resources r ON r.id = m.resource_id
          WHERE m.import_id = $1 AND m.record_type = 'entity'
          ORDER BY 1",
    )
    .bind(same_id)
    .fetch_all(&ctx.pool)
    .await?;
    assert_eq!(
        keys,
        vec![
            "sheet:0:entities_a".to_string(),
            "sheet:1:entities_b".to_string()
        ]
    );

    ctx.cleanup().await?;
    // Hidden sheet selected + fill_merged down on the facts sheet.
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let ms = ctx
        .upload_fixture("multi_sheet.xlsx", "variants", Some("bundle"))
        .await?;
    let ms_id = ms.parse::<Uuid>()?;
    let resources = ontonexus_store::dataset_imports::list_resources(&ctx.pool, ms_id).await?;
    let hidden = resources
        .iter()
        .find(|r| r.sheet_name.as_deref() == Some("hidden_extra"))
        .unwrap()
        .clone();
    let facts_res = resources
        .iter()
        .find(|r| r.sheet_name.as_deref() == Some("facts"))
        .unwrap()
        .clone();
    let mut schema: Value = facts_res.schema.clone();
    for f in schema["fields"].as_array_mut().unwrap() {
        if f.get("target").and_then(Value::as_str) == Some("qualifiers.note") {
            f["transform"] = json!({"kind": "fill_merged", "direction": "down"});
        }
    }
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        ms_id,
        json!({"resources": [
            {"resource_id": hidden.id, "ignored": false, "role": "ontology.classes"},
            {"resource_id": facts_res.id, "schema": schema}
        ]}),
    )
    .await?;
    let vp = ctx.preview(&ms).await?;
    assert_eq!(vp["validation"]["valid"], true, "{}", vp["validation"]);
    assert_eq!(
        vp["validation"]["summary"]["ontology"]["classes"]["create"],
        3
    );
    let by_code = &vp["validation"]["issue_summary"]["by_code"];
    assert!(
        by_code["hidden_sheet_selected"].as_i64().unwrap_or(0) >= 1,
        "{by_code}"
    );
    assert!(by_code["sheet_hidden_ignored"].is_null(), "{by_code}");
    assert!(
        by_code["merged_cells_filled"].as_i64().unwrap_or(0) >= 1,
        "{by_code}"
    );
    ctx.cleanup().await
}

#[tokio::test]
async fn ontology_and_rule_update_options_are_explicit_and_idempotent() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    // Seed an existing class with a different definition; default blocks, update option updates in place.
    let existing_type = ontonexus_store::ontology::create_entity_type(
        &ctx.pool,
        ctx.kb,
        "food",
        "Old Food",
        "#123456",
        "circle",
        &[],
        "old description",
    )
    .await?;
    let conflict_id = ctx
        .upload_fixture(
            "negative/conflict_ontology.json",
            "conflict ont",
            Some("bundle"),
        )
        .await?;
    let p1 = ctx.preview(&conflict_id).await?;
    assert_eq!(p1["validation"]["valid"], false);
    assert!(
        p1["validation"]["issue_summary"]["by_code"]["ontology_conflict"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        conflict_id.parse()?,
        json!({"options": {"update_ontology": true}}),
    )
    .await?;
    let p2 = ctx.preview(&conflict_id).await?;
    assert_eq!(p2["validation"]["valid"], true, "{}", p2["validation"]);
    assert_eq!(
        p2["validation"]["diff"]["ontology"]["classes"][0]["action"],
        "update"
    );
    ctx.commit(&conflict_id).await?;
    let done =
        ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, conflict_id.parse()?)
            .await?;
    assert_eq!(done.status, "completed", "error={:?}", done.error);
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id, label, description FROM entity_types WHERE kb_id=$1 AND key='food'",
    )
    .bind(ctx.kb)
    .fetch_all(&ctx.pool)
    .await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, existing_type);
    assert_eq!(rows[0].1, "食物");
    assert_eq!(rows[0].2, "old description");
    ctx.cleanup().await?;

    // Rule update option: same name, changed threshold -> explicit update creates version 2.
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let base = ctx
        .upload_fixture("multi_sheet.xlsx", "rule base", Some("bundle"))
        .await?;
    ctx.preview(&base).await?;
    ctx.commit(&base).await?;
    let rule_id: Uuid = sqlx::query_scalar("SELECT id FROM attribute_rules WHERE kb_id=$1")
        .bind(ctx.kb)
        .fetch_one(&ctx.pool)
        .await?;
    let csv = "rule_key,name,description,subject_type_key,conditions,conclusion\n\
R1,高钾食物提示,updated,food,\"[{\"\"group\"\":0,\"\"predicate\"\":\"\"potassium_mg\"\",\"\"op\"\":\"\"gte\"\",\"\"operand\"\":50}]\",\"{\"\"kind\"\":\"\"attribute\"\",\"\"predicate\"\":\"\"dietary_caution\"\",\"\"value\"\":\"\"高钾食物：限制摄入\"\"}\"\n";
    let ru = ctx
        .upload(
            "rule update",
            Some("mapped"),
            vec![("business_rules.csv".into(), csv.as_bytes().to_vec())],
        )
        .await?;
    let ru_id = ru.parse::<Uuid>()?;
    let p = ctx.preview(&ru).await?;
    assert_eq!(p["validation"]["valid"], false);
    assert!(
        p["validation"]["issue_summary"]["by_code"]["rule_name_conflict"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        ru_id,
        json!({"options": {"update_rules": true}}),
    )
    .await?;
    let p2 = ctx.preview(&ru).await?;
    assert_eq!(p2["validation"]["valid"], true, "{}", p2["validation"]);
    assert_eq!(p2["validation"]["rules"][0]["action"], "update");
    assert_eq!(p2["validation"]["rules"][0]["expected_matches"], 2);
    ctx.commit(&ru).await?;
    let done = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, ru_id).await?;
    assert_eq!(done.status, "completed", "error={:?}", done.error);
    let rules: Vec<(Uuid, i64, i64)> = sqlx::query_as(
        "SELECT r.id,
                (SELECT max(seq)::bigint FROM attribute_rule_versions v WHERE v.rule_id=r.id),
                (SELECT count(*) FROM derived_facts d WHERE d.attribute_rule_id=r.id AND d.invalidated_at IS NULL)
           FROM attribute_rules r WHERE r.kb_id=$1 AND r.name='高钾食物提示'",
    )
    .bind(ctx.kb)
    .fetch_all(&ctx.pool)
    .await?;
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].0, rule_id);
    assert_eq!(rules[0].1, 2);
    assert_eq!(rules[0].2, 2);
    ctx.cleanup().await
}

#[tokio::test]
async fn same_table_key_in_separate_files_keeps_both_evidence_documents() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let dataset =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/kangyang/dataset");
    let mut files = vec![
        (
            "ontology.json".into(),
            std::fs::read(dataset.join("ontology.json"))?,
        ),
        (
            "entities.json".into(),
            serde_json::to_vec(&json!([
                {"name":"高血压","type_key":"disease"},
                {"name":"头痛","type_key":"symptom"},
                {"name":"亚麻籽粉","type_key":"food"}
            ]))?,
        ),
    ];
    for name in ["knowledge_atoms.jsonl", "entity_attributes.jsonl"] {
        use std::io::BufRead;
        let mut line = Vec::new();
        std::io::BufReader::new(std::fs::File::open(dataset.join(name))?)
            .read_until(b'\n', &mut line)?;
        files.push((name.into(), line));
    }
    let id = ctx
        .upload("two table:0 files", Some("bundle"), files)
        .await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]
    );
    ctx.commit(&id).await?;
    let batch = id.parse()?;
    check_fact_inputs(&ctx, batch, batch, 2).await?;
    let counts:(i64,i64,i64)=sqlx::query_as(
        "SELECT count(DISTINCT r.resource_key),count(DISTINCT i.resource_id),count(DISTINCT i.document_id)
           FROM dataset_import_fact_inputs i JOIN dataset_import_resources r ON r.id=i.resource_id
          WHERE i.import_id=$1")
        .bind(batch).fetch_one(&ctx.pool).await?;
    assert_eq!(counts, (1, 2, 2));
    sqlx::query("UPDATE kb_members SET role='admin' WHERE kb_id=$1 AND user_id=$2")
        .bind(ctx.kb)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let query = format!("reviews?import_id={id}&purpose=qa&scope=source-check");
    let (code, list) = knowledge_call(&ctx, &query, None).await?;
    assert_eq!(code, StatusCode::OK, "{list}");
    assert_eq!(list["total"], 2);
    for (name, locator) in [
        ("高血压", "HP:0002315 Headache"),
        ("亚麻籽粉", "FDC 2262075 Flaxseed, ground"),
    ] {
        let item = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["target"]["subject_name"] == name)
            .unwrap();
        assert_eq!(item["state"], "pending");
        let sources = &item["target"]["source_evidence"];
        assert_eq!(sources.as_array().unwrap().len(), 1);
        assert_eq!(sources[0]["locator"], locator);
        eprintln!("source check kb={} import={id} pending {sources}", ctx.kb);
    }
    let (_, draft) = knowledge_call(
        &ctx,
        "snapshots",
        Some(json!({"context":{"import_id":id,"purpose":"qa","scope":"source-check"}})),
    )
    .await?;
    assert_eq!(draft["supported_objects"], 0);
    assert_eq!(
        snapshot_action(&ctx, &draft, "publish").await?.0,
        StatusCode::CONFLICT
    );
    ctx.cleanup().await
}

#[tokio::test]
#[ignore = "slow full Kangyang real-file regression (~7-8 min); run explicitly before merge"]
async fn kangyang_full_bundle_regression() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let dataset =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/kangyang/dataset");
    let mut files = Vec::new();
    for name in [
        "ontology.json",
        "entities.json",
        "knowledge_atoms.jsonl",
        "entity_attributes.jsonl",
        "business_rules.json",
    ] {
        files.push((name.to_string(), std::fs::read(dataset.join(name))?));
    }
    let import_id_s = ctx
        .upload("康养轻量级知识图谱", Some("bundle"), files.clone())
        .await?;
    let import_id = import_id_s.parse::<Uuid>()?;
    let preview = ctx.preview(&import_id_s).await?;
    let validation = &preview["validation"];
    assert_eq!(validation["valid"], true, "{}", validation);
    let summary = &validation["summary"];
    assert_eq!(summary["rows_read"], 16499);
    assert_eq!(summary["ontology"]["classes"]["create"], 14);
    assert_eq!(summary["ontology"]["relations"]["create"], 24);
    assert_eq!(summary["ontology"]["attributes"]["create"], 9);
    assert_eq!(summary["ontology"]["attributes"]["duplicate"], 7);
    assert_eq!(summary["entities"]["new"], 1378);
    assert_eq!(summary["relation_facts"]["create"], 14079);
    assert_eq!(summary["attribute_facts"]["create"], 983);
    assert_eq!(summary["rules"]["create"], 5);
    assert_eq!(summary["expected"]["typed_relation_facts"], 14079);
    assert_eq!(summary["expected"]["typed_attribute_facts"], 983);
    assert_eq!(summary["expected"]["typed_statements"], 15062);
    let by_code = &validation["issue_summary"]["by_code"];
    assert_eq!(by_code["ontology_duplicate_definition"], 7);
    assert!(by_code["field_not_persisted"].as_i64().unwrap_or(0) > 0);
    assert!(by_code["expected_matches_mismatch"].is_null());
    assert_eq!(validation["issue_summary"]["by_severity"]["error"], 0);
    let mut matches_by_name = std::collections::BTreeMap::new();
    for r in validation["rules"].as_array().unwrap() {
        matches_by_name.insert(
            r["name"].as_str().unwrap().to_string(),
            r["expected_matches"].as_i64().unwrap(),
        );
    }
    for (name, n) in [
        ("高钾食物提示", 86),
        ("高钠食物提示", 16),
        ("高蛋白食物标识", 89),
        ("高膳食纤维食物标识", 60),
        ("高钙食物标识", 29),
    ] {
        assert_eq!(matches_by_name.get(name), Some(&n), "{name}");
    }
    ctx.commit(&import_id_s).await?;
    let done = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    assert_eq!(done.status, "completed", "error={:?}", done.error);
    let source_id = done.source_id.expect("source_id");
    let (s_kind, s_name, s_config): (String, String, Value) =
        sqlx::query_as("SELECT kind, name, config FROM sources WHERE id=$1 AND kb_id=$2")
            .bind(source_id)
            .bind(ctx.kb)
            .fetch_one(&ctx.pool)
            .await?;
    assert_eq!(s_kind, "statements");
    assert_eq!(s_name, "结构化导入 · 康养轻量级知识图谱");
    assert_eq!(s_config["structured_import_id"], import_id.to_string());
    assert_eq!(
        ctx.count("SELECT count(*) FROM entity_types WHERE kb_id=$1")
            .await?,
        14
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM relation_types WHERE kb_id=$1 AND NOT builtin")
            .await?,
        33
    );
    assert_eq!(
        ctx.count(
            "SELECT count(*) FROM relation_types WHERE kb_id=$1 AND key='known_as' AND builtin"
        )
        .await?,
        1
    );
    // Kangyang's ontology declares IS_A -> stored as the non-builtin relation is_a;
    // no builtin typing-rule is_a is created because all five rules conclude attributes.
    assert_eq!(
        ctx.count(
            "SELECT count(*) FROM relation_types WHERE kb_id=$1 AND key='is_a' AND NOT builtin"
        )
        .await?,
        1
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM relation_types WHERE kb_id=$1 AND key='is_a' AND builtin")
            .await?,
        0
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM entities WHERE kb_id=$1 AND merged_into IS NULL AND type_id IS NOT NULL").await?,
        1378
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM type_bindings WHERE kb_id=$1 AND decided_by='import' AND status='bound'").await?,
        12
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM phrase_bindings WHERE kb_id=$1 AND decided_by='import'")
            .await?,
        78
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM phrase_bindings WHERE kb_id=$1 AND decided_by<>'import'")
            .await?,
        0
    );
    let map_rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT record_type, count(*)::bigint FROM dataset_import_record_map
          WHERE kb_id=$1 GROUP BY record_type ORDER BY record_type",
    )
    .bind(ctx.kb)
    .fetch_all(&ctx.pool)
    .await?;
    let map: std::collections::BTreeMap<String, i64> = map_rows.into_iter().collect();
    assert_eq!(map.get("attribute_fact"), Some(&983));
    assert_eq!(map.get("attribute_type"), Some(&9));
    assert_eq!(map.get("entity"), Some(&1378));
    assert_eq!(map.get("entity_type"), Some(&14));
    assert_eq!(map.get("relation_fact"), Some(&14079));
    assert_eq!(map.get("relation_type"), Some(&24));
    assert_eq!(map.get("rule"), Some(&5));
    assert_eq!(map.values().sum::<i64>(), 16492);
    assert_eq!(
        ctx.count("SELECT count(*) FROM facts f JOIN relation_types r ON r.id=f.predicate_id WHERE f.kb_id=$1 AND f.layer='typed' AND r.kind='relation' AND f.invalidated_at IS NULL").await?,
        14079
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM facts f JOIN relation_types r ON r.id=f.predicate_id WHERE f.kb_id=$1 AND f.layer='typed' AND r.kind='attribute' AND r.key<>'known_as' AND f.invalidated_at IS NULL").await?,
        983
    );
    let stat_id = source_id;
    let typed_sources: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT tfs.statement_id)
           FROM typed_fact_sources tfs
           JOIN facts s ON s.id=tfs.statement_id
           JOIN fact_evidence fe ON fe.fact_id=s.id
           JOIN chunks c ON c.id=fe.chunk_id
           JOIN documents d ON d.id=c.document_id
          WHERE d.source_id=$1",
    )
    .bind(stat_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(typed_sources, 15062);
    let docs: Vec<(String, String, String, i32, String)> = sqlx::query_as(
        "SELECT filename, status, graph_status, chunk_count, external_key
           FROM documents WHERE source_id=$1 ORDER BY id",
    )
    .bind(source_id)
    .fetch_all(&ctx.pool)
    .await?;
    assert!(docs.len() >= 76, "batches={}", docs.len());
    let prefix = format!("dataset:{import_id}:");
    for (filename, status, graph_status, chunk_count, key) in &docs {
        assert_eq!(status, "ready");
        assert_eq!(graph_status, "done");
        assert_eq!(*chunk_count, 1);
        assert!(key.starts_with("statements:"));
        assert!(
            filename.starts_with(&prefix) && filename.ends_with(".json"),
            "{filename}"
        );
    }
    let open_with_evidence: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT f.id)
           FROM facts f
           JOIN fact_evidence fe ON fe.fact_id=f.id
           JOIN chunks c ON c.id=fe.chunk_id
           JOIN documents d ON d.id=c.document_id
          WHERE f.kb_id=$1 AND f.layer='open' AND f.invalidated_at IS NULL AND d.source_id=$2",
    )
    .bind(ctx.kb)
    .bind(source_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(open_with_evidence, 15062);
    let rule_counts: Vec<(String, i64, i64, i64)> = sqlx::query_as(
        "SELECT r.name,
                count(DISTINCT v.id)::bigint,
                (SELECT max(seq)::bigint FROM attribute_rule_versions x WHERE x.rule_id=r.id),
                (SELECT count(*) FROM derived_facts d WHERE d.attribute_rule_id=r.id AND d.invalidated_at IS NULL)
           FROM attribute_rules r
           LEFT JOIN attribute_rule_versions v ON v.rule_id=r.id
          WHERE r.kb_id=$1 GROUP BY r.id, r.name ORDER BY r.name",
    )
    .bind(ctx.kb)
    .fetch_all(&ctx.pool)
    .await?;
    let rmap: std::collections::BTreeMap<String, (i64, i64, i64)> = rule_counts
        .into_iter()
        .map(|(n, v, seq, d)| (n, (v, seq, d)))
        .collect();
    assert_eq!(rmap.len(), 5);
    let mut total_rule_derived = 0;
    for (name, expected) in [
        ("高钾食物提示", 86),
        ("高钠食物提示", 16),
        ("高蛋白食物标识", 89),
        ("高膳食纤维食物标识", 60),
        ("高钙食物标识", 29),
    ] {
        let (versions, seq, derived) = rmap.get(name).unwrap();
        assert_eq!(*versions, 1);
        assert_eq!(*seq, 1);
        assert_eq!(*derived, expected, "{name}");
        total_rule_derived += derived;
    }
    assert_eq!(total_rule_derived, 280);
    let parm_derived: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM derived_facts d
           JOIN entities e ON e.id=d.subject_id
          WHERE d.kb_id=$1 AND d.invalidated_at IS NULL AND e.canonical_name='帕玛森干酪'",
    )
    .bind(ctx.kb)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(parm_derived, 3, "M-QA-17 conclusions for 帕玛森干酪");
    let parm_values: Vec<String> = sqlx::query_scalar(
        "SELECT d.object_value->>'value'
           FROM derived_facts d JOIN entities e ON e.id=d.subject_id
          WHERE d.kb_id=$1 AND d.invalidated_at IS NULL AND e.canonical_name='帕玛森干酪'",
    )
    .bind(ctx.kb)
    .fetch_all(&ctx.pool)
    .await?;
    for needle in ["高钠食物", "高蛋白食物", "高钙食物"] {
        assert!(
            parm_values.iter().any(|v| v.contains(needle)),
            "M-QA-17 missing {needle}: {parm_values:?}"
        );
    }
    // M-QA-16: rule names/conditions/conclusions match business_rules.json.
    let dataset_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/kangyang/dataset");
    let rules_json: Value =
        serde_json::from_slice(&std::fs::read(dataset_dir.join("business_rules.json"))?)?;
    let defs = rules_json["rule_defs"].as_array().unwrap();
    let mut expected_rule_conclusions = std::collections::BTreeMap::new();
    let mut expected_conditions: std::collections::BTreeMap<String, Vec<(String, String, f64)>> =
        std::collections::BTreeMap::new();
    for d in defs {
        let name = d["name"].as_str().unwrap().to_string();
        let value = d["conclusion"]["value"].clone();
        expected_rule_conclusions.insert(name.clone(), value);
        let conds = d["conditions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["attribute_key"].as_str().unwrap().to_string(),
                    c["op"].as_str().unwrap().to_string(),
                    c["operand"].as_f64().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        expected_conditions.insert(name, conds);
    }
    let actual_rule_conclusions: Vec<(String, Value)> = sqlx::query_as(
        "SELECT name, conclude_value FROM attribute_rules WHERE kb_id=$1 ORDER BY name",
    )
    .bind(ctx.kb)
    .fetch_all(&ctx.pool)
    .await?;
    let actual_map: std::collections::BTreeMap<String, Value> =
        actual_rule_conclusions.into_iter().collect();
    assert_eq!(actual_map.len(), 5);
    for (name, expected) in &expected_rule_conclusions {
        assert_eq!(
            actual_map.get(name),
            Some(expected),
            "rule conclusion {name}"
        );
    }
    for (name, expected) in &expected_conditions {
        let rows: Vec<(String, String, Value)> = sqlx::query_as(
            "SELECT rt.key, c.op, c.operand
               FROM attribute_rule_conditions c
               JOIN attribute_rules r ON r.id=c.rule_id
               JOIN relation_types rt ON rt.id=c.predicate_id
              WHERE r.kb_id=$1 AND r.name=$2
              ORDER BY c.group_seq, c.seq",
        )
        .bind(ctx.kb)
        .bind(name)
        .fetch_all(&ctx.pool)
        .await?;
        let actual: Vec<(String, String, f64)> = rows
            .into_iter()
            .map(|(k, op, operand)| (k, op, operand.as_f64().unwrap_or_default()))
            .collect();
        assert_eq!(&actual, expected, "rule conditions {name}");
    }
    // Optional read-only semantic oracle: derived conclusions equal dataset file fields.
    let expected_conclusions: std::collections::BTreeSet<(String, String, String)> =
        std::fs::read_to_string(dataset_dir.join("business_rule_conclusions.jsonl"))?
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|line| {
                let v: Value = serde_json::from_str(line).unwrap();
                (
                    v["rule_name"].as_str().unwrap().to_string(),
                    v["entity"].as_str().unwrap().to_string(),
                    v["concluded_value"].as_str().unwrap().to_string(),
                )
            })
            .collect();
    let actual_conclusions: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT r.name, e.canonical_name, d.object_value->>'value'
           FROM derived_facts d
           JOIN attribute_rules r ON r.id=d.attribute_rule_id
           JOIN entities e ON e.id=d.subject_id
          WHERE d.kb_id=$1 AND d.invalidated_at IS NULL",
    )
    .bind(ctx.kb)
    .fetch_all(&ctx.pool)
    .await?;
    let actual_conclusion_set: std::collections::BTreeSet<(String, String, String)> =
        actual_conclusions.into_iter().collect();
    assert_eq!(actual_conclusion_set.len(), 280);
    assert_eq!(actual_conclusion_set, expected_conclusions);
    // Duplicate second run: all data duplicates, source_id NULL, zero graph writes.
    let before2 = snapshot(&ctx).await?;
    let import2_s = ctx
        .upload("康养轻量级知识图谱 duplicate", Some("bundle"), files)
        .await?;
    let preview2 = ctx.preview(&import2_s).await?;
    assert_eq!(
        preview2["validation"]["valid"], true,
        "{}",
        preview2["validation"]
    );
    assert_eq!(preview2["summary"]["records_duplicate_skipped"], 15062);
    assert_eq!(
        preview2["validation"]["summary"]["entities"]["existing"],
        1378
    );
    assert_eq!(
        preview2["validation"]["summary"]["ontology"]["classes"]["duplicate"],
        14
    );
    assert_eq!(preview2["validation"]["summary"]["rules"]["duplicate"], 5);
    assert_eq!(
        preview2["validation"]["issue_summary"]["by_severity"]["error"],
        0
    );
    ctx.commit(&import2_s).await?;
    let done2 =
        ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import2_s.parse()?).await?;
    assert_eq!(done2.status, "completed");
    assert!(done2.source_id.is_none());
    check_fact_inputs(&ctx, import_id, import_id, 15062).await?;
    check_fact_inputs(&ctx, import2_s.parse()?, import_id, 15062).await?;
    let after2 = snapshot(&ctx).await?;
    let strip = |v: &Vec<(String, i64)>| {
        v.iter()
            .filter(|(k, _)| k != "audit_events" && k != "jobs")
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        strip(&before2),
        strip(&after2),
        "duplicate rerun must write nothing"
    );
    // The source files and the normal rule engine prove no human approval.
    sqlx::query("UPDATE kb_members SET role='admin' WHERE kb_id=$1 AND user_id=$2")
        .bind(ctx.kb)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let context = json!({"import_id":import_id,"purpose":"regression","scope":"test"});
    let (status, draft) =
        knowledge_call(&ctx, "snapshots", Some(json!({"context":context}))).await?;
    eprintln!("knowledge draft kb={} batch={import_id} {draft}", ctx.kb);
    assert_eq!(status, StatusCode::OK, "{draft}");
    assert_eq!(draft["status"], "draft");
    assert_eq!(draft["supported_objects"], 0);
    assert_eq!(draft["excluded_sources"], 15067);
    assert_eq!(
        draft["warnings"][0]["code"],
        "critical_constraints_not_verified"
    );
    let (code, _) = knowledge_call(
        &ctx,
        &format!("snapshots/{}/publish", draft["id"].as_str().unwrap()),
        Some(json!({"snapshot_sha256":draft["snapshot_sha256"]})),
    )
    .await?;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        ctx.count("SELECT count(*) FROM knowledge_snapshots WHERE kb_id=$1 AND status='ready'")
            .await?,
        0
    );
    eprintln!("unreviewed full import publish={code} ready=0");
    let frozen = ontonexus_store::knowledge_snapshots::get(
        &ctx.pool,
        ctx.kb,
        ctx.user,
        draft["id"].as_str().unwrap().parse()?,
    )
    .await?;
    let rows = frozen["manifest"]["items"].as_array().unwrap();
    assert_eq!(rows.len(), 15067);
    assert_eq!(
        rows.iter()
            .filter(|r| r["target"]["kind"] == "rule")
            .count(),
        5
    );
    assert!(rows
        .iter()
        .all(|r| r["review"].is_null() && r["state"] != "approved"));
    ctx.cleanup().await
}

#[tokio::test]
async fn templates_cancel_deleted_evidence_and_stale_preview_guards() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let auth = format!("Bearer {}", ctx.session);
    let templates_uri = format!("/api/v1/kbs/{}/dataset-import-templates", ctx.kb);
    let template_body = json!({
        "name": "facts-v1",
        "mapping": {
            "version": 1,
            "selector": {"role": "ontology.classes"},
            "header_rows": 1,
            "dialect": {},
            "schema": {
                "fields": [
                    {"source_name": "key", "target": "key", "type": "string", "required": true},
                    {"source_name": "label", "target": "label", "type": "string", "required": true}
                ]
            },
            "mapping": {"version": 1, "constants": {}, "qualifiers": {}, "evidence": {}, "options": {}}
        }
    });
    let req = Request::builder()
        .method("POST")
        .uri(&templates_uri)
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(template_body.to_string()))?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), 1_000_000).await?;
    let created: Value = serde_json::from_slice(&body)?;
    let template_id = created["id"].as_str().unwrap().to_string();
    // Duplicate name -> 409 template_name_conflict.
    let req = Request::builder()
        .method("POST")
        .uri(&templates_uri)
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(template_body.to_string()))?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    // Invalid template mapping -> 422 invalid_template.
    let req = Request::builder()
        .method("POST")
        .uri(&templates_uri)
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"name": "bad", "mapping": {"version": 1, "selector": {"role": "not-a-role"}}})
                .to_string(),
        ))?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    // List templates includes created_by_name.
    let req = Request::builder()
        .method("GET")
        .uri(&templates_uri)
        .header(header::AUTHORIZATION, &auth)
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), 1_000_000).await?;
    let listed: Value = serde_json::from_slice(&body)?;
    assert_eq!(listed["templates"].as_array().unwrap().len(), 1);
    assert_eq!(listed["templates"][0]["name"], "facts-v1");
    assert_eq!(listed["templates"][0]["created_by_name"], "di-tester");
    // Delete then delete again -> 404.
    let delete_uri = format!("{templates_uri}/{template_id}");
    for (expected, _) in [(StatusCode::OK, 0), (StatusCode::NOT_FOUND, 1)] {
        let req = Request::builder()
            .method("DELETE")
            .uri(&delete_uri)
            .header(header::AUTHORIZATION, &auth)
            .body(Body::empty())?;
        let res = ctx.app.clone().oneshot(req).await?;
        assert_eq!(res.status(), expected);
    }

    // Cancel from validated, then PATCH/commit are rejected.
    let id = ctx
        .upload_fixture("multi_sheet.xlsx", "cancel me", Some("bundle"))
        .await?;
    ctx.preview(&id).await?;
    let import_uri = format!("/api/v1/kbs/{}/dataset-imports/{id}", ctx.kb);
    let req = Request::builder()
        .method("POST")
        .uri(format!("{import_uri}/cancel"))
        .header(header::AUTHORIZATION, &auth)
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), 1_000_000).await?;
    let canceled: Value = serde_json::from_slice(&body)?;
    assert_eq!(canceled["status"], "canceled");
    let req = Request::builder()
        .method("PATCH")
        .uri(format!("{import_uri}/mapping"))
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"options": {"update_ontology": true}}).to_string(),
        ))?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    let req = Request::builder()
        .method("POST")
        .uri(format!("{import_uri}/commit"))
        .header(header::AUTHORIZATION, &auth)
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::CONFLICT);

    // Stale preview guard: store_preview with old mapping_sha must not overwrite.
    let stale_id = ctx
        .upload(
            "stale guard",
            Some("mapped"),
            vec![(
                "classes.csv".into(),
                b"key,label\nfood,\xe9\xa3\x9f\xe7\x89\xa9\n".to_vec(),
            )],
        )
        .await?;
    let stale_uuid = stale_id.parse::<Uuid>()?;
    let p = ctx.preview(&stale_id).await?;
    assert_eq!(p["status"], "validated");
    let import_before =
        ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, stale_uuid).await?;
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        stale_uuid,
        json!({"options": {"update_ontology": true}}),
    )
    .await?;
    let stale_write = ontonexus_store::dataset_imports::store_preview(
        &ctx.pool,
        ctx.kb,
        stale_uuid,
        &import_before.mapping_sha,
        json!({"stale": true}),
        json!({"version": 1, "valid": true}),
        Vec::new(),
        Vec::new(),
    )
    .await;
    match stale_write {
        Err(ontonexus_core::AppError::CodedConflict { code, .. }) => {
            assert_eq!(code, "import_mapping_changed")
        }
        Err(other) => panic!("expected import_mapping_changed, got {other:?}"),
        Ok(_) => panic!("stale preview must be rejected"),
    }
    let after = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, stale_uuid).await?;
    assert!(after.validated_sha.is_none());
    assert_eq!(after.status, "draft");

    // Soft-deleted batch document: import ingest must not resurrect it.
    let ev_id = ctx
        .upload_fixture("multi_sheet.xlsx", "evidence guard", Some("bundle"))
        .await?;
    let ev_uuid = ev_id.parse::<Uuid>()?;
    let source_id = ontonexus_store::dataset_imports::ensure_source(
        &ctx.pool,
        ctx.kb,
        ev_uuid,
        "evidence-guard-source",
    )
    .await?;
    let raw_payload = serde_json::to_vec(&json!({
        "external_id": "dataset:test:batch:0",
        "e": [["苹果", "food", 1], ["头痛", "symptom", 1]],
        "s": [[null, "苹果", "has", "头痛", null, null, null, null]],
        "n": []
    }))?;
    let (_, content) =
        crate::statements_push::validate_payload(&raw_payload).map_err(|e| anyhow::anyhow!(e))?;
    let content = content.expect("non-empty statements content");
    let first = crate::statements_push::ingest_for_import(
        &ctx.state,
        ctx.kb,
        source_id,
        "dataset:test:batch:0",
        "dataset:test:batch:0.json",
        "application/json",
        content.as_bytes(),
        None,
    )
    .await?;
    sqlx::query("UPDATE documents SET deleted_at = now() WHERE id = $1")
        .bind(first.document_id)
        .execute(&ctx.pool)
        .await?;
    let retry = crate::statements_push::ingest_for_import(
        &ctx.state,
        ctx.kb,
        source_id,
        "dataset:test:batch:0",
        "dataset:test:batch:0.json",
        "application/json",
        content.as_bytes(),
        None,
    )
    .await;
    let err = match retry {
        Ok(_) => panic!("deleted import evidence must not be resurrected"),
        Err(e) => e,
    };
    match err.downcast_ref::<ontonexus_core::AppError>() {
        Some(ontonexus_core::AppError::Invalid { code, .. }) => {
            assert_eq!(*code, "import_evidence_deleted")
        }
        other => panic!("expected import_evidence_deleted AppError, got {other:?}"),
    }
    let docs: Vec<(Option<chrono::DateTime<chrono::Utc>>,)> = sqlx::query_as(
        "SELECT deleted_at FROM documents WHERE source_id = $1 AND external_key = 'dataset:test:batch:0'",
    )
    .bind(source_id)
    .fetch_all(&ctx.pool)
    .await?;
    assert_eq!(docs.len(), 1);
    assert!(docs[0].0.is_some());
    // Cleanup: import route cleanup cascades workspace; remove extra source row via ws delete.
    ctx.cleanup().await
}

#[tokio::test]
async fn person_bindings_block_import_conflicts() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let mf = fixtures().join("multi_file");
    let id = ctx
        .upload(
            "bind base",
            Some("mapped"),
            vec![
                (
                    "ontology.json".into(),
                    std::fs::read(mf.join("ontology.json"))?,
                ),
                (
                    "entities.csv".into(),
                    std::fs::read(mf.join("entities.csv"))?,
                ),
                ("facts.csv".into(), std::fs::read(mf.join("facts.csv"))?),
            ],
        )
        .await?;
    ctx.preview(&id).await?;
    ctx.commit(&id).await?;
    let done = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, id.parse()?).await?;
    assert_eq!(done.status, "completed", "error={:?}", done.error);
    assert_eq!(
        ctx.count("SELECT count(*) FROM phrase_bindings WHERE kb_id=$1 AND decided_by='import'")
            .await?,
        1
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM type_bindings WHERE kb_id=$1 AND decided_by='import'")
            .await?,
        2
    );
    let class_views = ontonexus_store::ontology::entity_type_views(&ctx.pool, ctx.kb).await?;
    let food_id = class_views.iter().find(|v| v.key == "food").unwrap().id;
    let symptom_id = class_views.iter().find(|v| v.key == "symptom").unwrap().id;
    let other_class = ontonexus_store::ontology::create_entity_type(
        &ctx.pool,
        ctx.kb,
        "other",
        "其他",
        "#112233",
        "circle",
        &[],
        "",
    )
    .await?;
    let other_rel = ontonexus_store::ontology::create_relation_type(
        &ctx.pool,
        ctx.kb,
        "other_rel",
        "其他关系",
        "state",
        ontonexus_core::models::RelationAxioms {
            functional: false,
            inverse_functional: false,
            transitive: false,
            symmetric: false,
            asymmetric: false,
            irreflexive: false,
            inverse_of: None,
            sub_property_of: None,
        },
        "",
        "relation",
        &[food_id],
        &[symptom_id],
        None,
        None,
    )
    .await?;
    // Human override of the existing import bindings to a different target.
    sqlx::query(
        "UPDATE phrase_bindings
            SET decided_by = 'person', relation_type_id = $2, votes = '{\"person\":{}}'::jsonb
          WHERE kb_id = $1 AND phrase = '常见表现'",
    )
    .bind(ctx.kb)
    .bind(other_rel)
    .execute(&ctx.pool)
    .await?;
    sqlx::query(
        "UPDATE type_bindings
            SET decided_by = 'person', type_id = $2, votes = '{\"person\":{}}'::jsonb
          WHERE kb_id = $1 AND kind_word = 'food'",
    )
    .bind(ctx.kb)
    .bind(other_class)
    .execute(&ctx.pool)
    .await?;
    let ontology = std::fs::read(mf.join("ontology.json"))?;
    let entities = b"record_key,name,type_key\nE3,\xe9\xa6\x99\xe8\x95\x89,food\nE4,\xe5\xa4\xb4\xe6\x99\x95,symptom\n".to_vec();
    let facts = b"record_id,subject_ref,subject,subject_type,predicate,phrase,object,object_type\nF3,E3,\xe9\xa6\x99\xe8\x95\x89,food,has_symptom,\xe5\xb8\xb8\xe8\xa7\x81\xe8\xa1\xa8\xe7\x8e\xb0,\xe5\xa4\xb4\xe6\x99\x95,symptom\n".to_vec();
    let conflict = ctx
        .upload(
            "bind conflict",
            Some("mapped"),
            vec![
                ("ontology.json".into(), ontology),
                ("entities.csv".into(), entities),
                ("facts.csv".into(), facts),
            ],
        )
        .await?;
    let (valid, codes) = ctx.issue_codes(&conflict).await?;
    assert!(!valid);
    assert!(
        codes.contains(&"binding_conflict_person".into()),
        "{codes:?}"
    );
    assert!(
        codes.contains(&"type_binding_conflict_person".into()),
        "{codes:?}"
    );
    let conflict_uuid = conflict.parse::<Uuid>()?;
    let files = ontonexus_store::dataset_imports::list_files(&ctx.pool, conflict_uuid).await?;
    let resources =
        ontonexus_store::dataset_imports::list_resources(&ctx.pool, conflict_uuid).await?;
    let sha = crate::dataset_import::mapping_sha(&json!({}), &files, &resources);
    assert!(
        ontonexus_store::dataset_imports::begin_commit(&ctx.pool, ctx.kb, conflict_uuid, &sha)
            .await
            .is_err()
    );
    // Human decisions stayed intact.
    let phrases: Vec<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT decided_by, relation_type_id FROM phrase_bindings WHERE kb_id=$1 AND phrase='常见表现'",
    )
    .bind(ctx.kb)
    .fetch_all(&ctx.pool)
    .await?;
    assert_eq!(phrases, vec![("person".to_string(), Some(other_rel))]);
    let types: Vec<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT decided_by, type_id FROM type_bindings WHERE kb_id=$1 AND kind_word='food'",
    )
    .bind(ctx.kb)
    .fetch_all(&ctx.pool)
    .await?;
    assert_eq!(types, vec![("person".to_string(), Some(other_class))]);
    ctx.cleanup().await
}

#[tokio::test]
async fn transient_rule_failure_retries_without_duplicates() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let id = ctx
        .upload_fixture("multi_sheet.xlsx", "retry transient", Some("bundle"))
        .await?;
    ctx.preview(&id).await?;
    let import_id = id.parse::<Uuid>()?;
    let import = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    let files = ontonexus_store::dataset_imports::list_files(&ctx.pool, import_id).await?;
    let resources = ontonexus_store::dataset_imports::list_resources(&ctx.pool, import_id).await?;
    let computed = crate::dataset_import::mapping_sha(&import.options, &files, &resources);
    let (_import, job_id) =
        ontonexus_store::dataset_imports::begin_commit(&ctx.pool, ctx.kb, import_id, &computed)
            .await?;
    let suffix = Uuid::now_v7().simple().to_string();
    let fn_name = format!("di_fail_rules_{suffix}");
    sqlx::raw_sql(&format!(
        "CREATE OR REPLACE FUNCTION {fn_name}() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           IF NEW.kb_id = '{kb}' THEN
             RAISE EXCEPTION 'injected transient rule failure';
           END IF;
           RETURN NEW;
         END $$;
         CREATE TRIGGER {fn_name} BEFORE INSERT ON attribute_rules
             FOR EACH ROW EXECUTE FUNCTION {fn_name}();",
        kb = ctx.kb
    ))
    .execute(&ctx.pool)
    .await?;
    let job = ontonexus_store::jobs::Job {
        id: job_id,
        kind: "dataset_import_run".into(),
        payload: json!({"kb_id": ctx.kb, "import_id": import_id}),
        attempts: 1,
        max_attempts: 3,
        locked_at: chrono::Utc::now(),
    };
    let first = crate::dataset_import::run_commit_job(&ctx.state, &job, ctx.kb, import_id).await;
    assert!(first.is_err(), "injected rule failure must surface");
    sqlx::raw_sql(&format!(
        "DROP TRIGGER {fn_name} ON attribute_rules; DROP FUNCTION {fn_name}();"
    ))
    .execute(&ctx.pool)
    .await?;
    let failed = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    assert_eq!(
        failed.status, "running",
        "transient failure leaves import resumable"
    );
    assert_eq!(failed.job_id, Some(job_id));
    assert_eq!(
        ctx.count("SELECT count(*) FROM documents WHERE kb_id=$1")
            .await?,
        2
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM facts f JOIN relation_types r ON r.id=f.predicate_id WHERE f.kb_id=$1 AND f.layer='typed' AND r.key <> 'known_as' AND f.invalidated_at IS NULL").await?,
        4
    );
    // Resume with the same job: no duplicate docs/facts/rules, final derived count matches preview.
    let retry = ontonexus_store::jobs::Job { attempts: 2, ..job };
    crate::dataset_import::run_commit_job(&ctx.state, &retry, ctx.kb, import_id).await?;
    let done = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    assert_eq!(done.status, "completed", "error={:?}", done.error);
    assert_eq!(done.stage.as_deref(), Some("done"));
    assert_eq!(
        ctx.count("SELECT count(*) FROM documents WHERE kb_id=$1")
            .await?,
        2
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM facts f JOIN relation_types r ON r.id=f.predicate_id WHERE f.kb_id=$1 AND f.layer='typed' AND r.key <> 'known_as' AND f.invalidated_at IS NULL").await?,
        4
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM attribute_rules WHERE kb_id=$1")
            .await?,
        1
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM attribute_rule_versions v JOIN attribute_rules r ON r.id=v.rule_id WHERE r.kb_id=$1").await?,
        1
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM derived_facts WHERE kb_id=$1 AND invalidated_at IS NULL")
            .await?,
        1
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM dataset_import_record_map WHERE kb_id=$1")
            .await?,
        14
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM dataset_import_record_map m WHERE m.kb_id=$1 AND m.target_id IS NOT NULL").await?,
        14
    );
    ctx.cleanup().await
}

fn batch_boundary_bundle() -> anyhow::Result<Vec<u8>> {
    let mut facts = Vec::new();
    for i in 1..=201 {
        facts.push(json!({
            "record_id": format!("A{i:03}"),
            "subject": "苹果",
            "subject_type": "food",
            "attribute": "nutrient",
            "value": i.to_string()
        }));
    }
    let bundle = json!({
        "classes": [{"key":"food","label":"食物"}],
        "attributes": [{"key":"nutrient","label":"营养值","datatype":"number","domains":["food"]}],
        "entities": [{"record_id":"E1","name":"苹果","type_key":"food"}],
        "attribute_facts": facts
    });
    Ok(serde_json::to_vec(&bundle)?)
}

#[tokio::test]
async fn partial_batch_cancel_is_immutable_and_new_run_skips_committed_facts() -> anyhow::Result<()>
{
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let id = ctx
        .upload(
            "batch cancel",
            Some("mapped"),
            vec![("bundle.json".into(), batch_boundary_bundle()?)],
        )
        .await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]
    );
    assert_eq!(
        preview["validation"]["summary"]["expected"]["typed_statements"],
        201
    );
    let import_id = id.parse::<Uuid>()?;
    let import = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    let files = ontonexus_store::dataset_imports::list_files(&ctx.pool, import_id).await?;
    let resources = ontonexus_store::dataset_imports::list_resources(&ctx.pool, import_id).await?;
    let computed = crate::dataset_import::mapping_sha(&import.options, &files, &resources);
    let (_import, job_id) =
        ontonexus_store::dataset_imports::begin_commit(&ctx.pool, ctx.kb, import_id, &computed)
            .await?;
    let fn_name = format!("di_cancel_after_doc_{}", Uuid::now_v7().simple());
    sqlx::raw_sql(&format!(
        "CREATE OR REPLACE FUNCTION {fn_name}() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           IF NEW.kb_id = '{kb}' THEN
             UPDATE dataset_imports
                SET status='canceled', finished_at=now(), updated_at=now()
              WHERE id='{import_id}';
           END IF;
           RETURN NEW;
         END $$;
         CREATE TRIGGER {fn_name} AFTER INSERT ON documents
             FOR EACH ROW EXECUTE FUNCTION {fn_name}();",
        kb = ctx.kb
    ))
    .execute(&ctx.pool)
    .await?;
    let job = ontonexus_store::jobs::Job {
        id: job_id,
        kind: "dataset_import_run".into(),
        payload: json!({"kb_id": ctx.kb, "import_id": import_id}),
        attempts: 1,
        max_attempts: 3,
        locked_at: chrono::Utc::now(),
    };
    crate::dataset_import::run_commit_job(&ctx.state, &job, ctx.kb, import_id).await?;
    sqlx::raw_sql(&format!(
        "DROP TRIGGER {fn_name} ON documents; DROP FUNCTION {fn_name}();"
    ))
    .execute(&ctx.pool)
    .await?;
    let canceled =
        ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    assert_eq!(canceled.status, "canceled");
    let source_id = canceled.source_id.expect("partial source");
    let docs: i64 = sqlx::query_scalar("SELECT count(*) FROM documents WHERE source_id=$1")
        .bind(source_id)
        .fetch_one(&ctx.pool)
        .await?;
    assert_eq!(docs, 1, "cancel stops at batch boundary");
    let mapped: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM dataset_import_record_map WHERE import_id=$1 AND record_type='attribute_fact'",
    )
    .bind(import_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(mapped, 200);
    assert!(crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        import_id,
        json!({"options": {"update_ontology": true}}),
    )
    .await
    .is_err());
    let pre_err = ctx.preview(&id).await.unwrap_err();
    match pre_err.downcast_ref::<ontonexus_core::AppError>() {
        Some(ontonexus_core::AppError::CodedConflict { code, .. }) => {
            assert_eq!(*code, "import_not_editable")
        }
        other => panic!("expected import_not_editable, got {other:?}"),
    }

    // New run sees the canceled partial run's record_map rows as already committed.
    let id2 = ctx
        .upload(
            "batch cancel rerun",
            Some("mapped"),
            vec![("bundle.json".into(), batch_boundary_bundle()?)],
        )
        .await?;
    let p2 = ctx.preview(&id2).await?;
    assert_eq!(p2["validation"]["valid"], true, "{}", p2["validation"]);
    assert_eq!(
        p2["validation"]["summary"]["attribute_facts"]["duplicate_skipped"],
        200
    );
    assert_eq!(p2["validation"]["summary"]["attribute_facts"]["create"], 1);
    ctx.commit(&id2).await?;
    let done2 =
        ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, id2.parse()?).await?;
    assert_eq!(done2.status, "completed", "error={:?}", done2.error);
    assert!(done2.source_id.is_some());
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE origin_import_id=$2), count(statement_id)
           FROM dataset_import_fact_inputs WHERE import_id=$1",
    )
    .bind(done2.id)
    .bind(import_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(counts, (201, 200, 201));
    assert!(
        ontonexus_store::dataset_imports::verified_fact_batch(&ctx.pool, ctx.kb, import_id)
            .await
            .is_err()
    );
    ctx.cleanup().await
}

#[tokio::test]
async fn transient_between_batches_resumes_from_checkpoint_without_duplicates() -> anyhow::Result<()>
{
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let id = ctx
        .upload(
            "batch retry",
            Some("mapped"),
            vec![("bundle.json".into(), batch_boundary_bundle()?)],
        )
        .await?;
    ctx.preview(&id).await?;
    let import_id = id.parse::<Uuid>()?;
    let import = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    let files = ontonexus_store::dataset_imports::list_files(&ctx.pool, import_id).await?;
    let resources = ontonexus_store::dataset_imports::list_resources(&ctx.pool, import_id).await?;
    let computed = crate::dataset_import::mapping_sha(&import.options, &files, &resources);
    let (_import, job_id) =
        ontonexus_store::dataset_imports::begin_commit(&ctx.pool, ctx.kb, import_id, &computed)
            .await?;
    let fn_name = format!("di_fail_second_batch_{}", Uuid::now_v7().simple());
    sqlx::raw_sql(&format!(
        "CREATE OR REPLACE FUNCTION {fn_name}() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           IF NEW.kb_id = '{kb}' AND NEW.filename LIKE '%:batch:1.json' THEN
             RAISE EXCEPTION 'injected transient failure between batches';
           END IF;
           RETURN NEW;
         END $$;
         CREATE TRIGGER {fn_name} BEFORE INSERT ON documents
             FOR EACH ROW EXECUTE FUNCTION {fn_name}();",
        kb = ctx.kb
    ))
    .execute(&ctx.pool)
    .await?;
    let job = ontonexus_store::jobs::Job {
        id: job_id,
        kind: "dataset_import_run".into(),
        payload: json!({"kb_id": ctx.kb, "import_id": import_id}),
        attempts: 1,
        max_attempts: 3,
        locked_at: chrono::Utc::now(),
    };
    let first = crate::dataset_import::run_commit_job(&ctx.state, &job, ctx.kb, import_id).await;
    assert!(first.is_err(), "injected second-batch failure must surface");
    sqlx::raw_sql(&format!(
        "DROP TRIGGER {fn_name} ON documents; DROP FUNCTION {fn_name}();"
    ))
    .execute(&ctx.pool)
    .await?;
    let partial =
        ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    assert_eq!(partial.status, "running");
    assert!(
        partial
            .stage
            .as_deref()
            .is_some_and(|s| ["statements", "plan_check", "type_bindings"].contains(&s)),
        "stage={:?}",
        partial.stage
    );
    let docs_before: i64 = sqlx::query_scalar("SELECT count(*) FROM documents WHERE source_id=$1")
        .bind(partial.source_id.expect("source"))
        .fetch_one(&ctx.pool)
        .await?;
    assert_eq!(docs_before, 1);
    let retry = ontonexus_store::jobs::Job { attempts: 2, ..job };
    crate::dataset_import::run_commit_job(&ctx.state, &retry, ctx.kb, import_id).await?;
    let done = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    assert_eq!(done.status, "completed", "error={:?}", done.error);
    let source_id = done.source_id.expect("source");
    let docs: i64 = sqlx::query_scalar("SELECT count(*) FROM documents WHERE source_id=$1")
        .bind(source_id)
        .fetch_one(&ctx.pool)
        .await?;
    assert_eq!(docs, 2, "two deterministic batch documents");
    let mapped: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM dataset_import_record_map WHERE import_id=$1 AND record_type='attribute_fact'",
    )
    .bind(import_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(mapped, 201);
    let open_facts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM facts
          WHERE kb_id=$1 AND layer='open' AND invalidated_at IS NULL AND phrase='nutrient'",
    )
    .bind(ctx.kb)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(open_facts, 201, "no duplicate open facts after resume");
    assert_eq!(
        ontonexus_store::dataset_imports::count_run_typed_statements(&ctx.pool, source_id).await?,
        201
    );
    ctx.cleanup().await
}

#[tokio::test]
async fn failed_retry_after_deleted_document_terminates_import_evidence_deleted(
) -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let id = ctx
        .upload_fixture("multi_sheet.xlsx", "deleted retry", Some("bundle"))
        .await?;
    ctx.preview(&id).await?;
    let import_id = id.parse::<Uuid>()?;
    let import = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    let files = ontonexus_store::dataset_imports::list_files(&ctx.pool, import_id).await?;
    let resources = ontonexus_store::dataset_imports::list_resources(&ctx.pool, import_id).await?;
    let computed = crate::dataset_import::mapping_sha(&import.options, &files, &resources);
    let (_import, job_id) =
        ontonexus_store::dataset_imports::begin_commit(&ctx.pool, ctx.kb, import_id, &computed)
            .await?;
    let fn_name = format!("di_fail_rules_retry_{}", Uuid::now_v7().simple());
    sqlx::raw_sql(&format!(
        "CREATE OR REPLACE FUNCTION {fn_name}() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           IF NEW.kb_id = '{kb}' THEN
             RAISE EXCEPTION 'injected rule failure before retry';
           END IF;
           RETURN NEW;
         END $$;
         CREATE TRIGGER {fn_name} BEFORE INSERT ON attribute_rules
             FOR EACH ROW EXECUTE FUNCTION {fn_name}();",
        kb = ctx.kb
    ))
    .execute(&ctx.pool)
    .await?;
    let job = ontonexus_store::jobs::Job {
        id: job_id,
        kind: "dataset_import_run".into(),
        payload: json!({"kb_id": ctx.kb, "import_id": import_id}),
        attempts: 3,
        max_attempts: 3,
        locked_at: chrono::Utc::now(),
    };
    let _ = crate::dataset_import::run_commit_job(&ctx.state, &job, ctx.kb, import_id).await;
    sqlx::raw_sql(&format!(
        "DROP TRIGGER {fn_name} ON attribute_rules; DROP FUNCTION {fn_name}();"
    ))
    .execute(&ctx.pool)
    .await?;
    let failed = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    assert_eq!(failed.status, "failed");
    let source_id = failed.source_id.expect("partial source");
    let doc_id: Uuid =
        sqlx::query_scalar("SELECT id FROM documents WHERE source_id=$1 ORDER BY id LIMIT 1")
            .bind(source_id)
            .fetch_one(&ctx.pool)
            .await?;
    sqlx::query("UPDATE documents SET deleted_at = now() WHERE id = $1")
        .bind(doc_id)
        .execute(&ctx.pool)
        .await?;
    let files = ontonexus_store::dataset_imports::list_files(&ctx.pool, import_id).await?;
    let resources = ontonexus_store::dataset_imports::list_resources(&ctx.pool, import_id).await?;
    let computed2 = crate::dataset_import::mapping_sha(&failed.options, &files, &resources);
    let (_import, retry_job_id) =
        ontonexus_store::dataset_imports::begin_commit(&ctx.pool, ctx.kb, import_id, &computed2)
            .await?;
    let retry_job = ontonexus_store::jobs::Job {
        id: retry_job_id,
        kind: "dataset_import_run".into(),
        payload: json!({"kb_id": ctx.kb, "import_id": import_id}),
        attempts: 1,
        max_attempts: 3,
        locked_at: chrono::Utc::now(),
    };
    let err = crate::dataset_import::run_commit_job(&ctx.state, &retry_job, ctx.kb, import_id)
        .await
        .expect_err("deleted evidence retry must fail");
    assert!(
        format!("{err:#}").contains("import_evidence_deleted"),
        "{err:#}"
    );
    let after = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    assert_eq!(after.status, "failed");
    assert!(
        after
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("import_evidence_deleted"),
        "error={:?}",
        after.error
    );
    let still_deleted: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT deleted_at FROM documents WHERE id=$1")
            .bind(doc_id)
            .fetch_one(&ctx.pool)
            .await?;
    assert!(still_deleted.is_some());
    let failed_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE kb_id=$1 AND target_id=$2 AND action='dataset.import.failed'",
    )
    .bind(ctx.kb)
    .bind(import_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(
        failed_audits, 2,
        "exhausted failure + terminal retry failure"
    );
    ctx.cleanup().await
}

fn rule_bundle_json(
    entity_key: &str,
    name: &str,
    fact_id: &str,
    value: &str,
    with_rule: bool,
) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("classes".into(), json!([{"key":"food","label":"食物"}]));
    obj.insert(
        "attributes".into(),
        json!([
            {"key":"nutrient","label":"营养值","datatype":"number","domains":["food"]},
            {"key":"tag","label":"标签","datatype":"text","domains":["food"]}
        ]),
    );
    obj.insert(
        "entities".into(),
        json!([{"record_key": entity_key, "name": name, "type_key": "food"}]),
    );
    obj.insert(
        "attribute_facts".into(),
        json!([{
            "record_id": fact_id,
            "subject": name,
            "subject_type": "food",
            "attribute": "nutrient",
            "value": value
        }]),
    );
    if with_rule {
        obj.insert(
            "business_rules".into(),
            json!([{
                "rule_key": "R1",
                "name": "高营养标签",
                "subject_type_key": "food",
                "conditions": [{"group":0,"predicate":"nutrient","op":"gte","operand":300}],
                "conclusion": {"kind":"attribute","predicate":"tag","value":"高营养"}
            }]),
        );
    }
    Value::Object(obj)
}

#[tokio::test]
async fn rule_preview_mismatch_is_terminal_and_failed_run_records_are_skipped_by_new_run(
) -> anyhow::Result<()> {
    let _worker_guard = WORKER_TEST_LOCK.lock().await;
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let a = ctx
        .upload(
            "rule mismatch A",
            Some("mapped"),
            vec![(
                "bundle.json".into(),
                serde_json::to_vec(&rule_bundle_json("E1", "苹果", "A1", "350", true))?,
            )],
        )
        .await?;
    let pa = ctx.preview(&a).await?;
    assert_eq!(pa["validation"]["valid"], true, "{}", pa["validation"]);
    assert_eq!(pa["validation"]["rules"][0]["expected_matches"], 1);
    ctx.commit(&a).await?;
    assert_eq!(
        ctx.count("SELECT count(*) FROM derived_facts WHERE kb_id=$1 AND invalidated_at IS NULL")
            .await?,
        1
    );

    let b = ctx
        .upload(
            "rule mismatch B",
            Some("mapped"),
            vec![(
                "bundle.json".into(),
                serde_json::to_vec(&rule_bundle_json("E2", "香蕉", "A2", "500", true))?,
            )],
        )
        .await?;
    let pb = ctx.preview(&b).await?;
    assert_eq!(pb["validation"]["valid"], true, "{}", pb["validation"]);
    assert_eq!(pb["validation"]["rules"][0]["action"], "duplicate");
    assert_eq!(pb["validation"]["rules"][0]["expected_matches"], 2);

    // Commit another run with an extra matching fact after B was validated.
    let c = ctx
        .upload(
            "rule mismatch C",
            Some("mapped"),
            vec![(
                "bundle.json".into(),
                serde_json::to_vec(&rule_bundle_json("E3", "梨", "A3", "600", false))?,
            )],
        )
        .await?;
    let pc = ctx.preview(&c).await?;
    assert_eq!(pc["validation"]["valid"], true, "{}", pc["validation"]);
    ctx.commit(&c).await?;
    assert_eq!(
        ctx.count("SELECT count(*) FROM derived_facts WHERE kb_id=$1 AND invalidated_at IS NULL")
            .await?,
        2
    );

    let b_id = b.parse::<Uuid>()?;
    let import_b = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, b_id).await?;
    let files_b = ontonexus_store::dataset_imports::list_files(&ctx.pool, b_id).await?;
    let resources_b = ontonexus_store::dataset_imports::list_resources(&ctx.pool, b_id).await?;
    let sha_b = crate::dataset_import::mapping_sha(&import_b.options, &files_b, &resources_b);
    let (_queued, job_id) =
        ontonexus_store::dataset_imports::begin_commit(&ctx.pool, ctx.kb, b_id, &sha_b).await?;
    let st = ctx.state.clone();
    let pool = ctx.pool.clone();
    let handle = tokio::spawn(async move {
        ontonexus_store::jobs::run_worker(
            pool,
            Arc::new(AtomicUsize::new(1)),
            move |job: ontonexus_store::jobs::Job| {
                let st = st.clone();
                async move {
                    if job.kind == "dataset_import_run" {
                        let kb: Uuid = job.payload["kb_id"].as_str().unwrap().parse()?;
                        let imp: Uuid = job.payload["import_id"].as_str().unwrap().parse()?;
                        crate::dataset_import::run_commit_job(&st, &job, kb, imp).await
                    } else {
                        Ok(())
                    }
                }
            },
        )
        .await;
    });
    let failed = loop {
        let cur = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, b_id).await?;
        let job_status: Option<String> = sqlx::query_scalar("SELECT status FROM jobs WHERE id=$1")
            .bind(job_id)
            .fetch_optional(&ctx.pool)
            .await?;
        if cur.status == "failed" && job_status.as_deref() == Some("failed") {
            break cur;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    handle.abort();
    let (job_status, job_attempts, job_max, last_error): (String, i32, i32, Option<String>) =
        sqlx::query_as("SELECT status, attempts, max_attempts, last_error FROM jobs WHERE id=$1")
            .bind(job_id)
            .fetch_one(&ctx.pool)
            .await?;
    assert_eq!(job_status, "failed");
    assert_eq!(job_attempts, 1, "Terminal failures are not retried");
    assert_eq!(job_max, 3);
    assert!(last_error
        .unwrap_or_default()
        .contains("rule_preview_mismatch"));
    assert_eq!(failed.status, "failed");
    assert!(
        failed
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("rule_preview_mismatch"),
        "error={:?}",
        failed.error
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM derived_facts WHERE kb_id=$1 AND invalidated_at IS NULL")
            .await?,
        3
    );
    let failed_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE kb_id=$1 AND target_id=$2 AND action='dataset.import.failed'",
    )
    .bind(ctx.kb)
    .bind(b_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(failed_audits, 1);
    // Failed runs are immutable.
    let patch_err = crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        b_id,
        json!({"options": {"update_rules": true}}),
    )
    .await
    .unwrap_err();
    match patch_err {
        ontonexus_core::AppError::CodedConflict { code, .. } => {
            assert_eq!(code, "import_not_editable")
        }
        other => panic!("expected import_not_editable, got {other:?}"),
    }
    let preview_err = ctx.preview(&b).await.unwrap_err();
    match preview_err.downcast_ref::<ontonexus_core::AppError>() {
        Some(ontonexus_core::AppError::CodedConflict { code, .. }) => {
            assert_eq!(*code, "import_not_editable")
        }
        other => panic!("expected import_not_editable, got {other:?}"),
    }

    // A new run over the same records skips the failed run's committed record_map rows.
    let d = ctx
        .upload(
            "rule mismatch D",
            Some("mapped"),
            vec![(
                "bundle.json".into(),
                serde_json::to_vec(&rule_bundle_json("E2", "香蕉", "A2", "500", true))?,
            )],
        )
        .await?;
    let pd = ctx.preview(&d).await?;
    assert_eq!(pd["validation"]["valid"], true, "{}", pd["validation"]);
    assert_eq!(
        pd["validation"]["summary"]["attribute_facts"]["duplicate_skipped"],
        1
    );
    let before = snapshot(&ctx).await?;
    ctx.commit(&d).await?;
    let done = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, d.parse()?).await?;
    assert_eq!(done.status, "completed", "error={:?}", done.error);
    assert!(done.source_id.is_none());
    let after = snapshot(&ctx).await?;
    let strip = |v: &Vec<(String, i64)>| {
        v.iter()
            .filter(|(k, _)| k != "audit_events" && k != "jobs")
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        strip(&before),
        strip(&after),
        "duplicate rerun writes nothing"
    );
    ctx.cleanup().await
}

#[tokio::test]
async fn open_statement_and_record_key_conflicts_block_preview() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let entities_apple: Vec<u8> =
        b"record_id,name,type_key\nE1,\xe8\x8b\xb9\xe6\x9e\x9c,food\n".to_vec();
    let dup_facts = json!({
        "classes": [{"key":"food","label":"食物"}],
        "attributes": [{"key":"taste","label":"味道","datatype":"text","domains":["food"]}],
        "attribute_facts": [
            {"record_id":"A1","subject":"苹果","subject_type":"food","attribute":"taste","value":"甜"},
            {"record_id":"A2","subject":"苹果","subject_type":"food","attribute":"taste","value":"甜"}
        ]
    });
    let id = ctx
        .upload(
            "open conflict in run",
            Some("mapped"),
            vec![
                ("bundle.json".into(), serde_json::to_vec(&dup_facts)?),
                ("entities.csv".into(), entities_apple.clone()),
            ],
        )
        .await?;
    let (valid, codes) = ctx.issue_codes(&id).await?;
    assert!(!valid);
    assert!(
        codes.contains(&"open_statement_conflict".into()),
        "{codes:?}"
    );
    let before = snapshot(&ctx).await?;
    ctx.commit(&id)
        .await
        .expect_err("blocker must block commit");
    assert_eq!(before, snapshot(&ctx).await?);

    // Commit one fact, then re-import same open identity under a different record key.
    let one = json!({
        "classes": [{"key":"food","label":"食物"}],
        "attributes": [{"key":"taste","label":"味道","datatype":"text","domains":["food"]}],
        "attribute_facts": [
            {"record_id":"A1","subject":"苹果","subject_type":"food","attribute":"taste","value":"甜"}
        ]
    });
    let first = ctx
        .upload(
            "open conflict base",
            Some("mapped"),
            vec![
                ("bundle.json".into(), serde_json::to_vec(&one)?),
                ("entities.csv".into(), entities_apple.clone()),
            ],
        )
        .await?;
    ctx.preview(&first).await?;
    ctx.commit(&first).await?;
    let first_id = first.parse::<Uuid>()?;
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE kb_id=$1 AND target_id=$2 AND action='dataset.import.created'",
    )
    .bind(ctx.kb)
    .bind(first_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(audit_count, 1);
    let committed_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE kb_id=$1 AND target_id=$2 AND action='dataset.import.committed'",
    )
    .bind(ctx.kb)
    .bind(first_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(committed_audits, 1);
    let created_detail: Value = sqlx::query_scalar(
        "SELECT detail FROM audit_events WHERE kb_id=$1 AND target_id=$2 AND action='dataset.import.created'",
    )
    .bind(ctx.kb)
    .bind(first_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert!(
        created_detail.get("name").is_some()
            && created_detail.get("mode").is_some()
            && created_detail["files"].is_array()
    );
    let committed_detail: Value = sqlx::query_scalar(
        "SELECT detail FROM audit_events WHERE kb_id=$1 AND target_id=$2 AND action='dataset.import.committed'",
    )
    .bind(ctx.kb)
    .bind(first_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert!(
        committed_detail.get("mapping_sha").is_some()
            && committed_detail.get("source_id").is_some()
            && committed_detail["summary"].is_object()
    );

    let second_json = json!({
        "classes": [{"key":"food","label":"食物"}],
        "attributes": [{"key":"taste","label":"味道","datatype":"text","domains":["food"]}],
        "attribute_facts": [
            {"record_id":"A9","subject":"苹果","subject_type":"food","attribute":"taste","value":"甜"}
        ]
    });
    let second = ctx
        .upload(
            "open conflict existing",
            Some("mapped"),
            vec![
                ("bundle2.json".into(), serde_json::to_vec(&second_json)?),
                ("entities.csv".into(), entities_apple),
            ],
        )
        .await?;
    let (valid2, codes2) = ctx.issue_codes(&second).await?;
    assert!(!valid2);
    assert!(
        codes2.contains(&"open_statement_conflict".into()),
        "{codes2:?}"
    );

    // Same record_key with different content conflicts against prior record_map content.
    let conflict_key = json!({
        "classes": [{"key":"food","label":"食物"}]
    });
    let entities_banana: Vec<u8> =
        b"record_id,name,type_key\nE1,\xe9\xa6\x99\xe8\x95\x89,food\n".to_vec();
    let third = ctx
        .upload(
            "record key conflict",
            Some("mapped"),
            vec![
                ("bundle3.json".into(), serde_json::to_vec(&conflict_key)?),
                ("entities.csv".into(), entities_banana),
            ],
        )
        .await?;
    let (valid3, codes3) = ctx.issue_codes(&third).await?;
    assert!(!valid3);
    assert!(codes3.contains(&"record_key_conflict".into()), "{codes3:?}");
    ctx.cleanup().await
}

#[tokio::test]
async fn startup_orphan_recovery_resumes_import_job() -> anyhow::Result<()> {
    let _worker_guard = WORKER_TEST_LOCK.lock().await;
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let id = ctx
        .upload_fixture("multi_sheet.xlsx", "orphan recovery", Some("bundle"))
        .await?;
    ctx.preview(&id).await?;
    let import_id = id.parse::<Uuid>()?;
    let import = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    let files = ontonexus_store::dataset_imports::list_files(&ctx.pool, import_id).await?;
    let resources = ontonexus_store::dataset_imports::list_resources(&ctx.pool, import_id).await?;
    let computed = crate::dataset_import::mapping_sha(&import.options, &files, &resources);
    let (_import, job_id) =
        ontonexus_store::dataset_imports::begin_commit(&ctx.pool, ctx.kb, import_id, &computed)
            .await?;
    // Simulate a process crash while the job was running.
    sqlx::query("UPDATE jobs SET status='running', attempts=1, locked_at=now() WHERE id=$1")
        .bind(job_id)
        .execute(&ctx.pool)
        .await?;
    sqlx::query(
        "UPDATE dataset_imports SET status='running', stage='plan_check', started_at=now() WHERE id=$1",
    )
    .bind(import_id)
    .execute(&ctx.pool)
    .await?;
    let st = ctx.state.clone();
    let pool = ctx.pool.clone();
    let handle = tokio::spawn(async move {
        ontonexus_store::jobs::run_worker(
            pool,
            Arc::new(AtomicUsize::new(1)),
            move |job: ontonexus_store::jobs::Job| {
                let st = st.clone();
                async move {
                    if job.kind == "dataset_import_run" {
                        let kb: Uuid = job.payload["kb_id"].as_str().unwrap().parse()?;
                        let imp: Uuid = job.payload["import_id"].as_str().unwrap().parse()?;
                        crate::dataset_import::run_commit_job(&st, &job, kb, imp).await
                    } else {
                        Ok(())
                    }
                }
            },
        )
        .await;
    });
    let done = loop {
        let cur =
            ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
        if cur.status == "completed" || cur.status == "failed" {
            break cur;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    handle.abort();
    assert_eq!(done.status, "completed", "error={:?}", done.error);
    assert_eq!(done.stage.as_deref(), Some("done"));
    assert_eq!(
        ctx.count("SELECT count(*) FROM documents WHERE kb_id=$1")
            .await?,
        2
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM attribute_rules WHERE kb_id=$1")
            .await?,
        1
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM derived_facts WHERE kb_id=$1 AND invalidated_at IS NULL")
            .await?,
        1
    );
    ctx.cleanup().await
}

#[tokio::test]
async fn generic_job_retry_and_failed_count_exclude_dataset_import_jobs() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let import_job = ontonexus_store::jobs::enqueue_with_max_attempts(
        &ctx.pool,
        "dataset_import_run",
        json!({"kb_id": ctx.kb, "import_id": Uuid::now_v7()}),
        3,
    )
    .await?;
    let other_job = ontonexus_store::jobs::enqueue_with_max_attempts(
        &ctx.pool,
        "test_other_job",
        json!({"kb_id": ctx.kb}),
        3,
    )
    .await?;
    sqlx::query("UPDATE jobs SET status='failed' WHERE id = ANY($1)")
        .bind(vec![import_job, other_job])
        .execute(&ctx.pool)
        .await?;
    assert_eq!(
        ontonexus_store::jobs::failed_count(&ctx.pool, Some(ctx.kb)).await?,
        1
    );
    let requeued = ontonexus_store::jobs::requeue_failed(
        &ctx.pool,
        ontonexus_store::jobs::RequeueScope {
            kb_id: Some(ctx.kb),
            kind: None,
            failed_since: None,
        },
    )
    .await?;
    assert_eq!(requeued, 1);
    let import_status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id=$1")
        .bind(import_job)
        .fetch_one(&ctx.pool)
        .await?;
    let other_status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id=$1")
        .bind(other_job)
        .fetch_one(&ctx.pool)
        .await?;
    assert_eq!(import_status, "failed");
    assert_eq!(other_status, "queued");
    assert_eq!(
        ontonexus_store::jobs::failed_count(&ctx.pool, Some(ctx.kb)).await?,
        0
    );
    sqlx::query("DELETE FROM jobs WHERE id = ANY($1)")
        .bind(vec![import_job, other_job])
        .execute(&ctx.pool)
        .await?;
    ctx.cleanup().await
}

fn multipart_body(boundary: &str, filename: &str, bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

fn multipart_parts(
    boundary: &str,
    name: Option<&str>,
    mode: Option<&str>,
    files: &[(&str, &[u8])],
) -> Vec<u8> {
    let mut body = Vec::new();
    if let Some(name) = name {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\n{name}\r\n"
            )
            .as_bytes(),
        );
    }
    if let Some(mode) = mode {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"mode\"\r\n\r\n{mode}\r\n"
            )
            .as_bytes(),
        );
    }
    for (filename, bytes) in files {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

async fn send_json(app: &Router, req: Request<Body>) -> anyhow::Result<(StatusCode, Value)> {
    let res = app.clone().oneshot(req).await?;
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 10_000_000).await?;
    let body = serde_json::from_slice::<Value>(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    Ok((status, body))
}

#[tokio::test]
async fn xls_ods_tsv_formula_cache_sheet_visibility_and_negative_snapshots() -> anyhow::Result<()> {
    // TSV upload + commit.
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let mf = fixtures().join("multi_file");
    let tsv = b"record_id\tname\ttype_key\nE1\t\xe8\x8b\xb9\xe6\x9e\x9c\tfood\nE2\t\xe6\xb1\x89\xe8\x8e\xb9\tsymptom\n".to_vec();
    let tsv_id = ctx
        .upload(
            "tsv run",
            Some("mapped"),
            vec![
                (
                    "ontology.json".into(),
                    std::fs::read(mf.join("ontology.json"))?,
                ),
                ("entities.tsv".into(), tsv),
            ],
        )
        .await?;
    let p = ctx.preview(&tsv_id).await?;
    assert_eq!(p["validation"]["valid"], true, "{}", p["validation"]);
    assert_eq!(p["validation"]["summary"]["entities"]["new"], 2);
    ctx.commit(&tsv_id).await?;
    assert_eq!(
        ctx.count("SELECT count(*) FROM entities WHERE kb_id=$1")
            .await?,
        2
    );
    ctx.cleanup().await?;

    // XLS workbook mapped through the UI-style PATCH and committed.
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let xls_id = ctx
        .upload_fixture("merged.xls", "xls classes", Some("mapped"))
        .await?;
    let xls_uuid = xls_id.parse::<Uuid>()?;
    let res = ontonexus_store::dataset_imports::list_resources(&ctx.pool, xls_uuid)
        .await?
        .into_iter()
        .next()
        .unwrap();
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        xls_uuid,
        json!({"resources": [{
            "resource_id": res.id,
            "role": "ontology.classes",
            "schema": {"fields": [
                {"source_index":0,"source_name":"label","target":"label","type":"string","required":true,"transform":{"kind":"fill_merged","direction":"down"}},
                {"source_index":1,"source_name":"value","target":"key","type":"string","required":true}
            ]}
        }]}),
    )
    .await?;
    let px = ctx.preview(&xls_id).await?;
    assert_eq!(px["validation"]["valid"], true, "{}", px["validation"]);
    assert_eq!(
        px["validation"]["summary"]["ontology"]["classes"]["create"],
        2
    );
    assert!(
        px["validation"]["issue_summary"]["by_code"]["merged_cells_present"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );
    ctx.commit(&xls_id).await?;
    assert_eq!(
        ctx.count("SELECT count(*) FROM entity_types WHERE kb_id=$1")
            .await?,
        2
    );
    ctx.cleanup().await?;

    // ODS workbook (xlsx-like mapped schema) with formula cached + merge warnings.
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let ods_id = ctx
        .upload_fixture("merged.ods", "ods classes", Some("mapped"))
        .await?;
    let ods_uuid = ods_id.parse::<Uuid>()?;
    let res = ontonexus_store::dataset_imports::list_resources(&ctx.pool, ods_uuid)
        .await?
        .into_iter()
        .next()
        .unwrap();
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        ods_uuid,
        json!({"resources": [{
            "resource_id": res.id,
            "role": "ontology.classes",
            "schema": {"fields": [
                {"source_index":0,"source_name":"label","target":"label","type":"string","required":true,"transform":{"kind":"fill_merged","direction":"down"}},
                {"source_index":1,"source_name":"value","target":"key","type":"string","required":true}
            ]}
        }]}),
    )
    .await?;
    let po = ctx.preview(&ods_id).await?;
    assert_eq!(po["validation"]["valid"], true, "{}", po["validation"]);
    assert_eq!(
        po["validation"]["summary"]["ontology"]["classes"]["create"],
        2
    );
    let ods_codes = &po["validation"]["issue_summary"]["by_code"];
    assert!(
        ods_codes["merged_cells_present"].as_i64().unwrap_or(0) >= 1,
        "{ods_codes}"
    );
    assert!(
        ods_codes["formula_cached_value"].as_i64().unwrap_or(0) >= 1,
        "{ods_codes}"
    );
    ctx.commit(&ods_id).await?;
    ctx.cleanup().await?;

    // ODS merge scan unverified warning is surfaced at file level even without resources.
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let unv_id = ctx
        .upload_fixture("merged_unverified.ods", "ods unverified", Some("mapped"))
        .await?;
    let pu = ctx.preview(&unv_id).await?;
    assert_eq!(pu["validation"]["valid"], true, "{}", pu["validation"]);
    assert!(
        pu["validation"]["issue_summary"]["by_code"]["merged_cells_unverified"]
            .as_i64()
            .unwrap_or(0)
            >= 1,
        "{}",
        pu["validation"]["issue_summary"]
    );
    ctx.cleanup().await?;

    // formula_cache.xlsx warnings plus a valid mapped entity commit.
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let classes = json!({"classes": [{"key":"food","label":"食物"}]});
    let fc_id = ctx
        .upload(
            "formula cache run",
            Some("mapped"),
            vec![
                ("classes.json".into(), serde_json::to_vec(&classes)?),
                (
                    "formula_cache.xlsx".into(),
                    std::fs::read(fixtures().join("formula_cache.xlsx"))?,
                ),
            ],
        )
        .await?;
    let fc_uuid = fc_id.parse::<Uuid>()?;
    let fc_res = ontonexus_store::dataset_imports::list_resources(&ctx.pool, fc_uuid)
        .await?
        .into_iter()
        .find(|r| r.sheet_name.as_deref() == Some("Data"))
        .unwrap();
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        fc_uuid,
        json!({"resources": [{
            "resource_id": fc_res.id,
            "role": "entities",
            "schema": {"fields": [
                {"source_index":0,"source_name":"amount","target":"name","type":"string","required":true}
            ]},
            "mapping": {"version":1,"constants":{"type_key":"food"},"qualifiers":{},"evidence":{},"options":{}}
        }]}),
    )
    .await?;
    let pf = ctx.preview(&fc_id).await?;
    assert_eq!(pf["validation"]["valid"], true, "{}", pf["validation"]);
    assert_eq!(pf["validation"]["summary"]["entities"]["new"], 1);
    let fcodes = &pf["validation"]["issue_summary"]["by_code"];
    assert!(
        fcodes["formula_cached_value"].as_i64().unwrap_or(0) >= 1,
        "{fcodes}"
    );
    assert!(
        fcodes["formula_without_cached_value"].as_i64().unwrap_or(0) >= 1,
        "{fcodes}"
    );
    ctx.cleanup().await?;

    // sheet_visibility.xlsx hidden/very_hidden ignored and visible sheet imports.
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let sv_id = ctx
        .upload_fixture("sheet_visibility.xlsx", "visibility run", Some("mapped"))
        .await?;
    let sv_uuid = sv_id.parse::<Uuid>()?;
    let resources = ontonexus_store::dataset_imports::list_resources(&ctx.pool, sv_uuid).await?;
    assert_eq!(resources.len(), 3);
    let hidden_count = resources.iter().filter(|r| r.ignored).count();
    assert_eq!(hidden_count, 2);
    let first = resources
        .iter()
        .find(|r| r.sheet_name.as_deref() == Some("First"))
        .unwrap();
    if first.role.is_none() {
        crate::dataset_import::patch_mapping(
            &ctx.state,
            ctx.kb,
            sv_uuid,
            json!({"resources":[{"resource_id": first.id, "role":"ontology.classes"}]}),
        )
        .await?;
    }
    let pv = ctx.preview(&sv_id).await?;
    assert_eq!(pv["validation"]["valid"], true, "{}", pv["validation"]);
    assert_eq!(
        pv["validation"]["issue_summary"]["by_code"]["sheet_hidden_ignored"]
            .as_i64()
            .unwrap_or(0),
        2
    );
    ctx.cleanup().await?;

    // Negative fixtures: preview no-write snapshots, bad_types, duplicate_pk, marks constant.
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let bt_id = ctx
        .upload_fixture("negative/bad_types.csv", "bad types", Some("mapped"))
        .await?;
    let bt_uuid = bt_id.parse::<Uuid>()?;
    let bt_res = ontonexus_store::dataset_imports::list_resources(&ctx.pool, bt_uuid)
        .await?
        .remove(0);
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        bt_uuid,
        json!({"resources":[{"resource_id": bt_res.id, "role":"entities", "schema":{"fields":[
            {"source_index":0,"source_name":"name","target":"type_key","type":"string","required":true},
            {"source_index":1,"source_name":"amount","target":"name","type":"integer","required":true}
        ]}}]}),
    )
    .await?;
    let before_bt = snapshot(&ctx).await?;
    let (valid_bt, codes_bt) = ctx.issue_codes(&bt_id).await?;
    assert!(!valid_bt);
    assert!(
        codes_bt.contains(&"type_coercion_failed".into()),
        "{codes_bt:?}"
    );
    assert_eq!(before_bt, snapshot(&ctx).await?);

    let dp_id = ctx
        .upload_fixture("negative/duplicate_pk.csv", "dup pk", Some("mapped"))
        .await?;
    let before_dp = snapshot(&ctx).await?;
    let (valid_dp, codes_dp) = ctx.issue_codes(&dp_id).await?;
    assert!(!valid_dp);
    assert!(
        codes_dp.contains(&"duplicate_primary_key".into()),
        "{codes_dp:?}"
    );
    assert_eq!(before_dp, snapshot(&ctx).await?);

    let sm_id = ctx
        .upload_fixture(
            "negative/state_missing_marks.json",
            "marks const",
            Some("mapped"),
        )
        .await?;
    let sm_uuid = sm_id.parse::<Uuid>()?;
    let sm_facts = ontonexus_store::dataset_imports::list_resources(&ctx.pool, sm_uuid)
        .await?
        .into_iter()
        .find(|r| r.role.as_deref() == Some("relation_facts"))
        .unwrap();
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        sm_uuid,
        json!({"resources":[{"resource_id": sm_facts.id, "mapping":{
            "version":1,"constants":{"marks":"start"},"qualifiers":{},"evidence":{},"options":{}
        }}]}),
    )
    .await?;
    let ps = ctx.preview(&sm_id).await?;
    assert_eq!(ps["validation"]["valid"], true, "{}", ps["validation"]);
    assert!(
        ps["validation"]["issue_summary"]["by_code"]["state_relation_marks_required"].is_null()
    );

    // Upload validation errors.
    let empty = ctx
        .upload("empty", Some("mapped"), vec![("empty.csv".into(), vec![])])
        .await
        .unwrap_err();
    assert!(matches!(
        empty.downcast_ref::<ontonexus_core::AppError>(),
        Some(ontonexus_core::AppError::Invalid {
            code: "empty_file",
            ..
        })
    ));
    let many: Vec<(String, Vec<u8>)> = (0..21)
        .map(|i| (format!("f{i}.csv"), b"name\nx\n".to_vec()))
        .collect();
    let too_many = ctx.upload("many", Some("mapped"), many).await.unwrap_err();
    assert!(matches!(
        too_many.downcast_ref::<ontonexus_core::AppError>(),
        Some(ontonexus_core::AppError::Invalid {
            code: "too_many_files",
            ..
        })
    ));
    let bad_name = ctx
        .upload_compat_err(
            "../x.csv",
            Some("mapped"),
            vec![("../x.csv".into(), b"name\nx\n".to_vec())],
        )
        .await;
    assert!(matches!(
        bad_name,
        Some(ontonexus_core::AppError::Invalid {
            code: "bad_filename",
            ..
        })
    ));
    let bad_ext = ctx
        .upload_compat_err(
            "x.exe",
            Some("mapped"),
            vec![("x.exe".into(), b"hi".to_vec())],
        )
        .await;
    assert!(matches!(
        bad_ext,
        Some(ontonexus_core::AppError::Invalid {
            code: "unsupported_file_format",
            ..
        })
    ));
    let bad_mode = ctx
        .upload_compat_err(
            "mode",
            Some("weird"),
            vec![("classes.csv".into(), b"key,label\nfood,Food\n".to_vec())],
        )
        .await;
    assert!(matches!(
        bad_mode,
        Some(ontonexus_core::AppError::Invalid {
            code: "bad_mode",
            ..
        })
    ));
    ctx.cleanup().await
}

impl Ctx {
    async fn upload_compat_err(
        &self,
        name: &str,
        mode: Option<&str>,
        files: Vec<(String, Vec<u8>)>,
    ) -> Option<ontonexus_core::AppError> {
        let uploads = files
            .into_iter()
            .map(|(filename, bytes)| crate::dataset_import::RawUpload { filename, bytes })
            .collect();
        match crate::dataset_import::create_import(
            &self.state,
            self.user,
            self.kb,
            Some(name.to_string()),
            mode.map(str::to_string),
            uploads,
        )
        .await
        {
            Ok(_) => None,
            Err(e) => Some(e),
        }
    }
}

#[tokio::test]
async fn api_permission_matrix_kb_scope_http_errors_and_preview_limit() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let id = ctx
        .upload_fixture("multi_sheet.xlsx", "permission matrix", Some("bundle"))
        .await?;
    ctx.preview(&id).await?;
    let tid = crate::dataset_import::create_template(
        &ctx.state,
        ctx.kb,
        ctx.user,
        json!({"name": "perm-template", "mapping": {
            "version": 1, "selector": {"role": "ontology.classes"}, "header_rows": 1, "dialect": {},
            "schema": {"fields": [{"source_name":"key","target":"key","type":"string","required":true}]},
            "mapping": {"version":1,"constants":{},"qualifiers":{},"evidence":{},"options":{}}
        }}),
    )
    .await?;
    let viewer = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,org_id,email,display_name,password_hash) VALUES($1,$2,$3,'viewer','unused')")
        .bind(viewer)
        .bind(ctx.org)
        .bind(format!("{viewer}@di.test"))
        .execute(&ctx.pool)
        .await?;
    sqlx::query("INSERT INTO kb_members(kb_id,user_id,role) VALUES($1,$2,'viewer')")
        .bind(ctx.kb)
        .bind(viewer)
        .execute(&ctx.pool)
        .await?;
    let viewer_auth = format!("Bearer {}", crate::auth::issue_token(&ctx.state, viewer)?);
    let editor_auth = format!("Bearer {}", ctx.session);
    let multipart = multipart_body(
        "----perm-boundary",
        "multi_sheet.xlsx",
        &std::fs::read(fixtures().join("multi_sheet.xlsx"))?,
    );

    // Viewer writes are all 403.
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/kbs/{}/dataset-imports", ctx.kb))
        .header(header::AUTHORIZATION, &viewer_auth)
        .header(
            header::CONTENT_TYPE,
            "multipart/form-data; boundary=----perm-boundary",
        )
        .body(Body::from(multipart))?;
    assert_eq!(
        ctx.app.clone().oneshot(req).await?.status(),
        StatusCode::FORBIDDEN
    );
    for (method, uri, body) in [
        ("PATCH", format!("/api/v1/kbs/{}/dataset-imports/{id}/mapping", ctx.kb), Some(json!({"resources":[]}).to_string())),
        ("POST", format!("/api/v1/kbs/{}/dataset-imports/{id}/preview", ctx.kb), None),
        ("POST", format!("/api/v1/kbs/{}/dataset-imports/{id}/commit", ctx.kb), None),
        ("POST", format!("/api/v1/kbs/{}/dataset-imports/{id}/cancel", ctx.kb), None),
        ("POST", format!("/api/v1/kbs/{}/dataset-import-templates", ctx.kb), Some(json!({"name":"x","mapping":{"version":1,"selector":{"role":"entities"},"schema":{"fields":[]},"mapping":{}}}).to_string())),
        ("DELETE", format!("/api/v1/kbs/{}/dataset-import-templates/{tid}", ctx.kb), None),
    ] {
        let mut b = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, &viewer_auth);
        if body.is_some() {
            b = b.header(header::CONTENT_TYPE, "application/json");
        }
        let req = b.body(body.map(Body::from).unwrap_or_else(Body::empty))?;
        assert_eq!(ctx.app.clone().oneshot(req).await?.status(), StatusCode::FORBIDDEN, "{method}");
    }
    // Viewer reads succeed.
    let req = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/v1/kbs/{}/dataset-imports/{id}/issues",
            ctx.kb
        ))
        .header(header::AUTHORIZATION, &viewer_auth)
        .body(Body::empty())?;
    assert_eq!(ctx.app.clone().oneshot(req).await?.status(), StatusCode::OK);
    let req = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/v1/kbs/{}/dataset-imports/{id}/issues/download?format=csv",
            ctx.kb
        ))
        .header(header::AUTHORIZATION, &viewer_auth)
        .body(Body::empty())?;
    assert_eq!(ctx.app.clone().oneshot(req).await?.status(), StatusCode::OK);
    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/v1/kbs/{}/dataset-import-templates", ctx.kb))
        .header(header::AUTHORIZATION, &viewer_auth)
        .body(Body::empty())?;
    assert_eq!(ctx.app.clone().oneshot(req).await?.status(), StatusCode::OK);

    // Session-only: bogus bearer token -> 401.
    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/v1/kbs/{}/dataset-imports/{id}", ctx.kb))
        .header(header::AUTHORIZATION, "Bearer bogus")
        .body(Body::empty())?;
    assert_eq!(
        ctx.app.clone().oneshot(req).await?.status(),
        StatusCode::UNAUTHORIZED
    );

    // Cross-KB scoping on every import/template object -> 404.
    let other_kb = Uuid::now_v7();
    sqlx::query("INSERT INTO knowledge_bases(id,workspace_id,name,kind) VALUES($1,$2,'other-kb','knowledge')")
        .bind(other_kb)
        .bind(ctx.ws)
        .execute(&ctx.pool)
        .await?;
    for (method, uri, body) in [
        ("GET", format!("/api/v1/kbs/{other_kb}/dataset-imports/{id}"), None),
        ("GET", format!("/api/v1/kbs/{other_kb}/dataset-imports/{id}/issues"), None),
        ("GET", format!("/api/v1/kbs/{other_kb}/dataset-imports/{id}/issues/download?format=jsonl"), None),
        ("PATCH", format!("/api/v1/kbs/{other_kb}/dataset-imports/{id}/mapping"), Some(json!({"resources":[]}).to_string())),
        ("POST", format!("/api/v1/kbs/{other_kb}/dataset-imports/{id}/preview"), None),
        ("POST", format!("/api/v1/kbs/{other_kb}/dataset-imports/{id}/commit"), None),
        ("POST", format!("/api/v1/kbs/{other_kb}/dataset-imports/{id}/cancel"), None),
        ("GET", format!("/api/v1/kbs/{other_kb}/dataset-import-templates"), None),
        ("POST", format!("/api/v1/kbs/{other_kb}/dataset-import-templates"), Some(json!({"name":"x","mapping":{"version":1,"selector":{"role":"entities"},"schema":{"fields":[]},"mapping":{}}}).to_string())),
        ("DELETE", format!("/api/v1/kbs/{other_kb}/dataset-import-templates/{tid}"), None),
    ] {
        let mut b = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, &editor_auth);
        if body.is_some() {
            b = b.header(header::CONTENT_TYPE, "application/json");
        }
        let req = b.body(body.map(Body::from).unwrap_or_else(Body::empty))?;
        assert_eq!(ctx.app.clone().oneshot(req).await?.status(), StatusCode::NOT_FOUND, "{method}");
    }

    // Invalid filters and formats -> 422 with stable codes.
    let req = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/v1/kbs/{}/dataset-imports/{id}/issues?severity=weird",
            ctx.kb
        ))
        .header(header::AUTHORIZATION, &editor_auth)
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body: Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 100000).await?)?;
    assert_eq!(body["code"], "bad_issue_filter");
    let req = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/v1/kbs/{}/dataset-imports/{id}/issues/download?format=xml",
            ctx.kb
        ))
        .header(header::AUTHORIZATION, &editor_auth)
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body: Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 100000).await?)?;
    assert_eq!(body["code"], "bad_format");

    // Invalid preview -> commit 409 import_has_blockers.
    let invalid = ctx
        .upload_fixture("negative/parent_cycle.json", "blocker", Some("mapped"))
        .await?;
    ctx.preview(&invalid).await?;
    let req = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/v1/kbs/{}/dataset-imports/{invalid}/commit",
            ctx.kb
        ))
        .header(header::AUTHORIZATION, &editor_auth)
        .body(Body::empty())?;
    let res = ctx.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    let body: Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 100000).await?)?;
    assert_eq!(body["code"], "import_has_blockers");
    ctx.cleanup().await?;

    // HTTP 422 preview_limit_exceeded with no state change.
    let Some(limited) = Ctx::with_cfg(|c| c.dataset_import_preview_max_rows = 5).await? else {
        return Ok(());
    };
    let bytes = std::fs::read(fixtures().join("negative/preview_over_limit.csv"))?;
    let boundary = "----limit-boundary";
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/kbs/{}/dataset-imports", limited.kb))
        .header(header::AUTHORIZATION, format!("Bearer {}", limited.session))
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(multipart_body(
            boundary,
            "preview_over_limit.csv",
            &bytes,
        )))?;
    let res = limited.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::OK);
    let created: Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 1_000_000).await?)?;
    let over_id = created["import"]["id"].as_str().unwrap().to_string();
    let before = snapshot(&limited).await?;
    let req = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/v1/kbs/{}/dataset-imports/{over_id}/preview",
            limited.kb
        ))
        .header(header::AUTHORIZATION, format!("Bearer {}", limited.session))
        .body(Body::empty())?;
    let res = limited.app.clone().oneshot(req).await?;
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body: Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 100_000).await?)?;
    assert_eq!(body["code"], "preview_limit_exceeded");
    assert_eq!(before, snapshot(&limited).await?);
    let unchanged =
        ontonexus_store::dataset_imports::get_import(&limited.pool, limited.kb, over_id.parse()?)
            .await?;
    assert_eq!(unchanged.status, "draft");
    assert!(unchanged.validated_sha.is_none());
    limited.cleanup().await
}

#[tokio::test]
async fn migration_0127_provenance_guards_and_job_priority() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let id_a = ctx
        .upload(
            "guard A",
            Some("mapped"),
            vec![("a.csv".into(), b"key,label\nfood,Food\n".to_vec())],
        )
        .await?;
    let id_b = ctx
        .upload(
            "guard B",
            Some("mapped"),
            vec![("b.csv".into(), b"key,label\nsymptom,Symptom\n".to_vec())],
        )
        .await?;
    let (ia, ib) = (id_a.parse::<Uuid>()?, id_b.parse::<Uuid>()?);
    let fb = ontonexus_store::dataset_imports::list_files(&ctx.pool, ib)
        .await?
        .remove(0)
        .id;
    let ra = ontonexus_store::dataset_imports::list_resources(&ctx.pool, ia)
        .await?
        .remove(0)
        .id;
    let rb = ontonexus_store::dataset_imports::list_resources(&ctx.pool, ib)
        .await?
        .remove(0)
        .id;

    // Cross-import issue/resource references rejected by composite FKs.
    let cross_issue = sqlx::query(
        "INSERT INTO dataset_import_issues (id, import_id, file_id, severity, code, message)
         VALUES ($1,$2,$3,'error','x','x')",
    )
    .bind(Uuid::now_v7())
    .bind(ia)
    .bind(fb)
    .execute(&ctx.pool)
    .await;
    assert!(cross_issue.is_err());
    // Contract §3: issue row_number is NULL or >= 1 (aggregated issues omit it).
    let zero_row_issue = sqlx::query(
        "INSERT INTO dataset_import_issues (id, import_id, row_number, severity, code, message)
         VALUES ($1,$2,0,'warning','x','x')",
    )
    .bind(Uuid::now_v7())
    .bind(ia)
    .execute(&ctx.pool)
    .await;
    assert!(zero_row_issue.is_err(), "row_number 0 must be rejected");
    let one_row_issue = sqlx::query(
        "INSERT INTO dataset_import_issues (id, import_id, row_number, severity, code, message)
         VALUES ($1,$2,1,'warning','x','x')",
    )
    .bind(Uuid::now_v7())
    .bind(ia)
    .execute(&ctx.pool)
    .await;
    assert!(one_row_issue.is_ok());
    sqlx::query("DELETE FROM dataset_import_issues WHERE import_id=$1")
        .bind(ia)
        .execute(&ctx.pool)
        .await?;
    let cross_resource = sqlx::query(
        "INSERT INTO dataset_import_resources (id, import_id, file_id, position, resource_key)
         VALUES ($1,$2,$3,9,'table:9')",
    )
    .bind(Uuid::now_v7())
    .bind(ia)
    .bind(fb)
    .execute(&ctx.pool)
    .await;
    assert!(cross_resource.is_err());
    // Record map resource must belong to the same import; data key unique per KB.
    let cross_map = sqlx::query(
        "INSERT INTO dataset_import_record_map
            (id, kb_id, import_id, resource_id, row_number, record_key, record_type, content_sha256, target_id)
         VALUES ($1,$2,$3,$4,1,'X','entity','sha', $5)",
    )
    .bind(Uuid::now_v7())
    .bind(ctx.kb)
    .bind(ia)
    .bind(rb)
    .bind(Uuid::now_v7())
    .execute(&ctx.pool)
    .await;
    assert!(cross_map.is_err());
    let map_one = sqlx::query(
        "INSERT INTO dataset_import_record_map
            (id, kb_id, import_id, resource_id, row_number, record_key, record_type, content_sha256, target_id)
         VALUES ($1,$2,$3,$4,1,'K1','entity','sha1',$5)",
    )
    .bind(Uuid::now_v7())
    .bind(ctx.kb)
    .bind(ia)
    .bind(ra)
    .bind(Uuid::now_v7())
    .execute(&ctx.pool)
    .await;
    assert!(map_one.is_ok());
    let map_dup_key = sqlx::query(
        "INSERT INTO dataset_import_record_map
            (id, kb_id, import_id, resource_id, row_number, record_key, record_type, content_sha256, target_id)
         VALUES ($1,$2,$3,$4,1,'K1','entity','sha2',$5)",
    )
    .bind(Uuid::now_v7())
    .bind(ctx.kb)
    .bind(ib)
    .bind(rb)
    .bind(Uuid::now_v7())
    .execute(&ctx.pool)
    .await;
    assert!(map_dup_key.is_err());

    // KB ownership reassignment triggers.
    let other_kb = Uuid::now_v7();
    sqlx::query("INSERT INTO knowledge_bases(id,workspace_id,name,kind) VALUES($1,$2,'other-guard','knowledge')")
        .bind(other_kb)
        .bind(ctx.ws)
        .execute(&ctx.pool)
        .await?;
    let move_import = sqlx::query("UPDATE dataset_imports SET kb_id=$2 WHERE id=$1")
        .bind(ia)
        .bind(other_kb)
        .execute(&ctx.pool)
        .await;
    assert!(move_import.is_err());
    let tid = crate::dataset_import::create_template(
        &ctx.state,
        ctx.kb,
        ctx.user,
        json!({"name": "guard-template", "mapping": {"version":1,"selector":{"role":"ontology.classes"},"header_rows":1,"dialect":{},"schema":{"fields":[]},"mapping":{"version":1,"constants":{},"qualifiers":{},"evidence":{},"options":{}}}}),
    )
    .await?;
    let move_template = sqlx::query("UPDATE dataset_import_templates SET kb_id=$2 WHERE id=$1")
        .bind(tid)
        .bind(other_kb)
        .execute(&ctx.pool)
        .await;
    assert!(move_template.is_err());
    // Source must stay in the same KB.
    let source_other = Uuid::now_v7();
    sqlx::query("INSERT INTO sources (id, kb_id, kind, name, config) VALUES ($1,$2,'statements','other-source','{}'::jsonb)")
        .bind(source_other)
        .bind(other_kb)
        .execute(&ctx.pool)
        .await?;
    let bad_source = sqlx::query("UPDATE dataset_imports SET source_id=$2 WHERE id=$1")
        .bind(ia)
        .bind(source_other)
        .execute(&ctx.pool)
        .await;
    assert!(bad_source.is_err());
    let priority: i16 = sqlx::query_scalar("SELECT job_priority('dataset_import_run')")
        .fetch_one(&ctx.pool)
        .await?;
    assert_eq!(priority, 0);
    sqlx::query("DELETE FROM dataset_import_record_map WHERE import_id=$1")
        .bind(ia)
        .execute(&ctx.pool)
        .await?;
    sqlx::query("DELETE FROM dataset_import_templates WHERE id=$1")
        .bind(tid)
        .execute(&ctx.pool)
        .await?;
    ctx.cleanup().await
}

#[tokio::test]
async fn stale_job_guard_and_running_cancel_noop() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let id = ctx
        .upload_fixture("multi_sheet.xlsx", "stale job guard", Some("bundle"))
        .await?;
    ctx.preview(&id).await?;
    let import_id = id.parse::<Uuid>()?;
    let import = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    let files = ontonexus_store::dataset_imports::list_files(&ctx.pool, import_id).await?;
    let resources = ontonexus_store::dataset_imports::list_resources(&ctx.pool, import_id).await?;
    let computed = crate::dataset_import::mapping_sha(&import.options, &files, &resources);
    let (_import, job_id) =
        ontonexus_store::dataset_imports::begin_commit(&ctx.pool, ctx.kb, import_id, &computed)
            .await?;
    let before = snapshot(&ctx).await?;
    // A stale/mismatched job id must not claim or write.
    let stale = ontonexus_store::jobs::Job {
        id: job_id + 999_999,
        kind: "dataset_import_run".into(),
        payload: json!({"kb_id": ctx.kb, "import_id": import_id}),
        attempts: 1,
        max_attempts: 3,
        locked_at: chrono::Utc::now(),
    };
    crate::dataset_import::run_commit_job(&ctx.state, &stale, ctx.kb, import_id).await?;
    assert_eq!(before, snapshot(&ctx).await?);
    // Cancel while running causes any later job claim to no-op.
    sqlx::query("UPDATE jobs SET status='running', attempts=1, locked_at=now() WHERE id=$1")
        .bind(job_id)
        .execute(&ctx.pool)
        .await?;
    sqlx::query("UPDATE dataset_imports SET status='running', stage='plan_check', started_at=now() WHERE id=$1")
        .bind(import_id)
        .execute(&ctx.pool)
        .await?;
    let canceled =
        ontonexus_store::dataset_imports::cancel_import(&ctx.pool, ctx.kb, import_id).await?;
    assert_eq!(canceled.status, "canceled");
    let job = ontonexus_store::jobs::Job {
        id: job_id,
        kind: "dataset_import_run".into(),
        payload: json!({"kb_id": ctx.kb, "import_id": import_id}),
        attempts: 2,
        max_attempts: 3,
        locked_at: chrono::Utc::now(),
    };
    crate::dataset_import::run_commit_job(&ctx.state, &job, ctx.kb, import_id).await?;
    assert_eq!(before, snapshot(&ctx).await?);
    let after = ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, import_id).await?;
    assert_eq!(after.status, "canceled");
    assert!(after.source_id.is_none());
    ctx.cleanup().await
}

#[tokio::test]
async fn batch_payload_limit_and_long_filename_guards() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let bundle = json!({
        "classes": [{"key":"food","label":"食物"}],
        "attributes": [{"key":"note","label":"备注","datatype":"text","domains":["food"]}],
        "entities": [{"name":"苹果","type_key":"food"}],
        "attribute_facts": [{
            "subject":"苹果","subject_type":"food","attribute":"note",
            "value":"极".repeat(32768)
        }]
    });
    let id = ctx
        .upload(
            "oversized record",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec(&bundle)?)],
        )
        .await?;
    let before = snapshot(&ctx).await?;
    let (valid, codes) = ctx.issue_codes(&id).await?;
    assert!(!valid);
    assert!(
        codes.contains(&"record_exceeds_batch_limit".into()),
        "{codes:?}"
    );
    assert_eq!(before, snapshot(&ctx).await?);
    let long_name = format!("{}.csv", "a".repeat(260));
    let err = ctx
        .upload_compat_err(
            "long filename",
            Some("mapped"),
            vec![(long_name, "key,label\nfood,食物\n".as_bytes().to_vec())],
        )
        .await;
    assert!(matches!(
        err,
        Some(ontonexus_core::AppError::Invalid {
            code: "bad_filename",
            ..
        })
    ));
    ctx.cleanup().await
}

#[tokio::test]
async fn audit_manifest_templates_reverse_rules_qualifiers_and_limits() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let invalid_code = |e: &ontonexus_core::AppError| -> Option<&'static str> {
        match e {
            ontonexus_core::AppError::Invalid { code, .. } => Some(*code),
            _ => None,
        }
    };

    // Optional dataset-manifest.json is accepted when mapped to nothing (ignored).
    let manifest = std::fs::read(fixtures().join("schemas/dataset-manifest.example.json"))?;
    let ontology = std::fs::read(fixtures().join("multi_file/ontology.json"))?;
    let mid = ctx
        .upload(
            "manifest with bundle",
            Some("mapped"),
            vec![
                ("dataset-manifest.json".into(), manifest),
                ("ontology.json".into(), ontology),
            ],
        )
        .await?;
    let mid_uuid = mid.parse::<Uuid>()?;
    let mfiles = ontonexus_store::dataset_imports::list_files(&ctx.pool, mid_uuid).await?;
    let manifest_file = mfiles
        .iter()
        .find(|f| f.filename == "dataset-manifest.json")
        .expect("manifest file");
    let mres = ontonexus_store::dataset_imports::list_resources(&ctx.pool, mid_uuid).await?;
    let manifest_res = mres
        .iter()
        .find(|r| r.file_id == manifest_file.id)
        .cloned()
        .expect("manifest resource");
    assert!(manifest_res.role.is_none());
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        mid_uuid,
        json!({"resources": [{"resource_id": manifest_res.id, "ignored": true, "role": null}]}),
    )
    .await?;
    let mp = ctx.preview(&mid).await?;
    assert_eq!(mp["validation"]["valid"], true, "{}", mp["validation"]);
    assert_eq!(mp["summary"]["ignored_resources"], 1);
    ctx.commit(&mid).await?;

    // Template + dialect header_start_row + drift confirmation in one PATCH uses the
    // effective header row for the fingerprint (not the stale pre-PATCH headers).
    let cid = ctx
        .upload(
            "template combined DIALECT",
            Some("mapped"),
            vec![(
                "classes.csv".into(),
                "title\nkey,label\nfood,食物\n".as_bytes().to_vec(),
            )],
        )
        .await?;
    let cid_uuid = cid.parse::<Uuid>()?;
    let c_res = ontonexus_store::dataset_imports::list_resources(&ctx.pool, cid_uuid).await?;
    let c_rid = c_res[0].id;
    let tid = crate::dataset_import::create_template(
        &ctx.state,
        ctx.kb,
        ctx.user,
        json!({
            "name": "classes-with-description",
            "mapping": {
                "version": 1,
                "selector": {"role": "ontology.classes", "sheet_name_pattern": "classes*"},
                "header_rows": 1,
                "dialect": {},
                "schema": {"fields": [
                    {"source_name": "key", "target": "key", "type": "string", "required": true},
                    {"source_name": "label", "target": "label", "type": "string", "required": true},
                    {"source_name": "extra", "target": "description", "type": "string"}
                ]},
                "mapping": {"version": 1, "constants": {}, "qualifiers": {}, "evidence": {}, "options": {}}
            }
        }),
    )
    .await?;
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        cid_uuid,
        json!({"resources": [{"resource_id": c_rid, "template_id": tid}]}),
    )
    .await?;
    let p1 = ctx.preview(&cid).await?;
    assert_eq!(p1["validation"]["valid"], false);
    assert!(
        p1["validation"]["issue_summary"]["by_code"]["schema_drift_unconfirmed"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        cid_uuid,
        json!({"resources": [{
            "resource_id": c_rid,
            "template_id": tid,
            "dialect": {"header_start_row": 2},
            "confirm_schema_drift": true
        }]}),
    )
    .await?;
    let p2 = ctx.preview(&cid).await?;
    assert_eq!(p2["validation"]["valid"], true, "{}", p2["validation"]);
    assert!(
        p2["validation"]["issue_summary"]["by_code"]["schema_drift_missing_column"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );
    assert!(p2["validation"]["issue_summary"]["by_code"]["schema_drift_unconfirmed"].is_null());

    // PATCH validation rejects malformed schema/mapping/dialect with 422 codes.
    for (body, expected) in [
        (
            json!({"resources": [{"resource_id": c_rid, "schema": {"fields": [
                {"source_index": 0, "source_name": "a", "target": "key", "type": "string"},
                {"source_index": 0, "source_name": "b", "target": "label", "type": "string"}
            ]}}]}),
            "invalid_mapping",
        ),
        (
            json!({"resources": [{"resource_id": c_rid, "schema": {"fields": [
                {"source_index": 0, "source_name": "key", "target": "key", "type": "string"}
            ], "foreign_keys": [{
                "fields": ["key"],
                "reference": {"filename": "classes.csv", "resource_key": "table:0", "fields": ["key"], "scope": "weird"}
            }]}}]}),
            "invalid_mapping",
        ),
        (
            json!({"resources": [{"resource_id": c_rid, "mapping": {
                "version": 2, "constants": {}, "qualifiers": {}, "evidence": {}, "options": {}
            }}]}),
            "invalid_mapping",
        ),
        (
            json!({"resources": [{"resource_id": c_rid, "dialect": {"unknown_field": 1}}]}),
            "invalid_mapping",
        ),
    ] {
        let err = crate::dataset_import::patch_mapping(&ctx.state, ctx.kb, cid_uuid, body)
            .await
            .unwrap_err();
        assert_eq!(invalid_code(&err), Some(expected), "{err:?}");
    }
    // Template validation rejects malformed selector/field/target/transform.
    for mapping in [
        json!({"version": 1, "selector": {"role": "ontology.classes", "sheet_name_pattern": 3}}),
        json!({"version": 1, "selector": {"role": "ontology.classes"}, "schema": {"fields": [
            {"source_name": "key", "target": "not_a_target", "type": "string"}
        ]}}),
        json!({"version": 1, "selector": {"role": "ontology.classes"}, "schema": {"fields": [
            {"source_name": "key", "target": "key", "type": "string",
             "transform": {"kind": "nope"}}
        ]}}),
        json!({"version": 1, "selector": {"role": "ontology.classes"}, "schema": {"fields": [
            {"source_name": "key", "target": "key", "type": "string", "bogus": true}
        ]}}),
    ] {
        let err = crate::dataset_import::create_template(
            &ctx.state,
            ctx.kb,
            ctx.user,
            json!({"name": format!("bad-{}", Uuid::now_v7()), "mapping": mapping}),
        )
        .await
        .unwrap_err();
        assert_eq!(invalid_code(&err), Some("invalid_template"), "{err:?}");
    }

    // Direction=reverse swaps typed subject/object; field value on a relation fact
    // emits field_not_applicable (warning) and does not block.
    let reverse_bundle = json!({
        "classes": [
            {"key": "food", "label": "食物"},
            {"key": "symptom", "label": "症状"}
        ],
        "relations": [{
            "key": "treats", "label": "治疗", "kind": "relation", "temporal": "eternal",
            "domains": ["food"], "ranges": ["symptom"]
        }],
        "entities": [
            {"name": "苹果", "type_key": "food"},
            {"name": "头痛", "type_key": "symptom"}
        ],
        "relation_facts": [{
            "record_id": "F1", "subject": "头痛", "subject_type": "symptom",
            "predicate": "treats", "phrase": "治疗",
            "object": "苹果", "object_type": "food",
            "direction": "reverse", "value": "ignored-on-relation"
        }]
    });
    let rid = ctx
        .upload(
            "reverse relation",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec(&reverse_bundle)?)],
        )
        .await?;
    let rp = ctx.preview(&rid).await?;
    assert_eq!(rp["validation"]["valid"], true, "{}", rp["validation"]);
    assert!(
        rp["validation"]["issue_summary"]["by_code"]["field_not_applicable"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );
    ctx.commit(&rid).await?;
    let typed: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT se.canonical_name, rt.key, oe.canonical_name
           FROM facts f
           JOIN entities se ON se.id = f.subject_id
           JOIN entities oe ON oe.id = f.object_id
           JOIN relation_types rt ON rt.id = f.predicate_id
          WHERE f.kb_id = $1 AND f.layer = 'typed' AND f.invalidated_at IS NULL
            AND rt.key = 'treats'",
    )
    .bind(ctx.kb)
    .fetch_all(&ctx.pool)
    .await?;
    assert_eq!(
        typed,
        vec![("苹果".to_string(), "treats".to_string(), "头痛".to_string())]
    );
    let mut forward_bundle = reverse_bundle.clone();
    forward_bundle["relation_facts"][0]["direction"] = json!("forward");
    let fid = ctx
        .upload(
            "forward mismatch",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec(&forward_bundle)?)],
        )
        .await?;
    let (valid, codes) = ctx.issue_codes(&fid).await?;
    assert!(!valid);
    assert!(codes.contains(&"domain_range_mismatch".into()), "{codes:?}");

    // In-run duplicate rule is skipped once: records_committed must not double-subtract.
    let rule_bundle = json!({
        "classes": [{"key": "rule_food", "label": "规则食物"}],
        "attributes": [
            {"key": "rule_score", "label": "规则分数", "datatype": "number", "domains": ["rule_food"]},
            {"key": "rule_tag", "label": "规则标签", "datatype": "text", "domains": ["rule_food"]}
        ],
        "entities": [{"name": "规则苹果", "type_key": "rule_food"}],
        "attribute_facts": [{
            "subject": "规则苹果", "subject_type": "rule_food", "attribute": "rule_score", "value": "350"
        }],
        "business_rules": [
            {
                "rule_key": "R1", "name": "规则高分数", "description": "",
                "subject_type": "rule_food",
                "conditions": [{"predicate": "rule_score", "op": "gte", "operand": 300}],
                "conclusion": {"kind": "attribute", "predicate": "rule_tag", "value": "高"}
            },
            {
                "rule_key": "R1b", "name": "规则高分数", "description": "dup",
                "subject_type": "rule_food",
                "conditions": [{"predicate": "rule_score", "op": "gte", "operand": 300}],
                "conclusion": {"kind": "attribute", "predicate": "rule_tag", "value": "高"}
            }
        ]
    });
    let rule_id = ctx
        .upload(
            "rule duplicate count",
            Some("mapped"),
            vec![("rules.json".into(), serde_json::to_vec(&rule_bundle)?)],
        )
        .await?;
    let rule_p = ctx.preview(&rule_id).await?;
    assert_eq!(
        rule_p["validation"]["valid"], true,
        "{}",
        rule_p["validation"]
    );
    assert_eq!(
        rule_p["validation"]["issue_summary"]["by_code"]["rule_duplicate_in_run"],
        1
    );
    // 1 class + 2 attributes + 1 entity + 1 attribute_fact + 2 rule rows = 7,
    // minus 1 duplicate rule = 6 committed records.
    assert_eq!(rule_p["summary"]["records_committed"], 6);

    // scope="kb" foreign keys can resolve a record key imported by an earlier run.
    let first_entities = b"record_id,name,type_key\nKBREF-1,\xe8\xb7\xa8\xe5\xba\x93\xe5\xbc\x95\xe7\x94\xa8\xe6\x9e\x9c,food\n".to_vec();
    let first = ctx
        .upload(
            "kb fk seed",
            Some("mapped"),
            vec![("entities.csv".into(), first_entities)],
        )
        .await?;
    ctx.preview(&first).await?;
    ctx.commit(&first).await?;
    let second_entities =
        b"record_id,name,type_key\nKBREF-2,\xe5\x8f\xa6\xe4\xb8\x80\xe4\xb8\xaa\xe6\x9e\x9c,food\n"
            .to_vec();
    let second_facts = b"record_id,subject_ref,subject,subject_type,predicate,phrase,object,object_type\nKF1,KBREF-1,\xe8\xb7\xa8\xe5\xba\x93\xe5\xbc\x95\xe7\x94\xa8\xe6\x9e\x9c,food,has_symptom,\xe5\xb8\xb8\xe8\xa7\x81\xe8\xa1\xa8\xe7\x8e\xb0,\xe5\xa4\xb4\xe7\x97\x9b,symptom\n".to_vec();
    let kb_fk = ctx
        .upload(
            "kb fk consumer",
            Some("mapped"),
            vec![
                ("entities.csv".into(), second_entities),
                ("facts.csv".into(), second_facts),
            ],
        )
        .await?;
    let kb_fk_uuid = kb_fk.parse::<Uuid>()?;
    let kb_res = ontonexus_store::dataset_imports::list_resources(&ctx.pool, kb_fk_uuid).await?;
    let facts_res = kb_res
        .iter()
        .find(|r| r.resource_key == "table:0" && r.role.as_deref() == Some("relation_facts"))
        .expect("facts resource");
    let mut facts_schema = facts_res.schema.clone();
    facts_schema["foreign_keys"] = json!([{
        "fields": ["subject_ref"],
        "reference": {
            "filename": "entities.csv",
            "resource_key": "table:0",
            "fields": ["record_id"],
            "scope": "kb"
        }
    }]);
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        kb_fk_uuid,
        json!({"resources": [{"resource_id": facts_res.id, "schema": facts_schema}]}),
    )
    .await?;
    let kb_p = ctx.preview(&kb_fk).await?;
    assert_eq!(kb_p["validation"]["valid"], true, "{}", kb_p["validation"]);

    // Duplicate upload content is recorded once, warned, and exposes no resources.
    let dup = ctx
        .upload(
            "duplicate content",
            Some("mapped"),
            vec![
                ("dup_a.csv".into(), b"key,label\ndup_class,Dup\n".to_vec()),
                ("dup_b.csv".into(), b"key,label\ndup_class,Dup\n".to_vec()),
            ],
        )
        .await?;
    let dup_p = ctx.preview(&dup).await?;
    assert_eq!(
        dup_p["validation"]["valid"], true,
        "{}",
        dup_p["validation"]
    );
    assert!(
        dup_p["validation"]["issue_summary"]["by_code"]["duplicate_file_content"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );
    assert_eq!(dup_p["files"][1]["status"], "duplicate");
    assert_eq!(dup_p["summary"]["resources"], 1);

    // Preview byte limit is enforced for workbook decompressed selected-sheet XML.
    let Some(limited) = Ctx::with_cfg(|c| c.dataset_import_preview_max_bytes = 50).await? else {
        return Ok(());
    };
    let over = limited
        .upload_fixture("multi_sheet.xlsx", "byte limit", Some("bundle"))
        .await?;
    let before = snapshot(&limited).await?;
    let err = limited.preview(&over).await.unwrap_err();
    assert_eq!(
        err.downcast_ref::<ontonexus_core::AppError>()
            .and_then(invalid_code),
        Some("preview_limit_exceeded")
    );
    assert_eq!(before, snapshot(&limited).await?);
    limited.cleanup().await?;
    ctx.cleanup().await
}

#[tokio::test]
async fn validation_issue_code_matrix_ontology_facts_and_rules() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let food_id = ontonexus_store::ontology::create_entity_type(
        &ctx.pool,
        ctx.kb,
        "food",
        "Food",
        "#123456",
        "circle",
        &[],
        "",
    )
    .await?;
    let ax = ontonexus_core::models::RelationAxioms::default();
    let seeded = ontonexus_store::ontology::create_relation_type(
        &ctx.pool,
        ctx.kb,
        "seeded_rel",
        "Seeded",
        "state",
        ax.clone(),
        "",
        "relation",
        &[food_id],
        &[food_id],
        None,
        None,
    )
    .await?;
    let _ = seeded;
    let builtin = ontonexus_store::ontology::create_relation_type(
        &ctx.pool,
        ctx.kb,
        "builtin_rel",
        "Builtin",
        "state",
        ax,
        "",
        "relation",
        &[food_id],
        &[food_id],
        None,
        None,
    )
    .await?;
    sqlx::query("UPDATE relation_types SET builtin=true WHERE id=$1")
        .bind(builtin)
        .execute(&ctx.pool)
        .await?;

    let ontology = json!({
        "classes": [
            {"key": "symptom", "label": "症状"},
            {"key": "bad-key", "label": "Bad"},
            {"key": "selfp", "label": "Self", "parents": ["selfp"]},
            {"key": "ca", "label": "A", "parents": ["cb"]},
            {"key": "cb", "label": "B", "parents": ["ca"]},
            {"key": "dupcls", "label": "One"},
            {"key": "dupcls", "label": "Two"}
        ],
        "relations": [
            {"key": "builtin_rel", "label": "Changed", "kind": "relation", "temporal": "eternal",
             "domains": ["food"], "ranges": ["food"]},
            {"key": "bad_temporal", "label": "BT", "kind": "relation", "temporal": "weird",
             "domains": ["food"], "ranges": ["symptom"]},
            {"key": "bad_attr", "label": "BA", "kind": "attribute", "datatype": "weird",
             "domains": []},
            {"key": "attr_link", "label": "AL", "kind": "attribute", "datatype": "text",
             "domains": ["food"], "inverse_of": "seeded_rel"},
            {"key": "subself", "label": "SS", "kind": "relation", "temporal": "eternal",
             "domains": ["food"], "ranges": ["symptom"], "sub_property_of": "subself"},
            {"key": "unknown_inv", "label": "UI", "kind": "relation", "temporal": "eternal",
             "domains": ["food"], "ranges": ["symptom"], "inverse_of": "nope"},
            {"key": "link_attr", "label": "LA", "kind": "relation", "temporal": "eternal",
             "domains": ["food"], "ranges": ["symptom"], "inverse_of": "attr_link"},
            {"key": "q_self", "label": "QS", "kind": "relation", "temporal": "eternal",
             "domains": ["food"], "ranges": ["symptom"], "qualifiers": ["q_self"]},
            {"key": "q_not_attr", "label": "QN", "kind": "relation", "temporal": "eternal",
             "domains": ["food"], "ranges": ["symptom"], "qualifiers": ["seeded_rel"]},
            {"key": "bad_domain", "label": "BD", "kind": "attribute", "datatype": "text",
             "domains": ["missing_cls"]}
        ],
        "attributes": [
            {"key": "seeded_rel", "label": "Kind Conflict", "datatype": "text",
             "domains": ["food"]}
        ]
    });
    let oid = ctx
        .upload(
            "matrix ontology",
            Some("mapped"),
            vec![("ontology.json".into(), serde_json::to_vec(&ontology)?)],
        )
        .await?;
    let (valid, found) = ctx.issue_codes(&oid).await?;
    assert!(!valid);
    for code in [
        "bad_key",
        "self_parent",
        "parent_cycle",
        "ontology_conflict_in_run",
        "builtin_immutable",
        "ontology_kind_conflict",
        "ontology_temporal_invalid",
        "ontology_datatype_invalid",
        "attr_needs_class",
        "attr_has_no_link",
        "sub_property_self",
        "unknown_relation",
        "link_target_is_attr",
        "qualifier_is_self",
        "qualifier_not_attribute",
        "unknown_class_key",
    ] {
        assert!(
            found.contains(&code.to_string()),
            "ontology missing {code}: {found:?}"
        );
    }

    let facts = json!({
        "classes": [{"key": "symptom", "label": "症状", "parents": ["food"]}],
        "relations": [
            {"key": "treats", "label": "治疗", "kind": "relation", "temporal": "state",
             "domains": ["food"], "ranges": ["symptom"]},
            {"key": "knows", "label": "认识", "kind": "relation", "temporal": "eternal",
             "domains": ["food"], "ranges": ["symptom"]}
        ],
        "attributes": [
            {"key": "score", "label": "分数", "datatype": "number", "unit": "mg", "domains": ["food"]},
            {"key": "free", "label": "自由数值", "datatype": "number", "domains": ["food"]},
            {"key": "text_attr", "label": "文本", "datatype": "text", "domains": ["food"]}
        ],
        "entities": [
            {"record_id": "E1", "name": "苹果", "type_key": "food"},
            {"record_id": "E2", "name": "头痛", "type_key": "symptom"},
            {"record_id": "E1", "name": "苹果", "type_key": "food"},
            {"record_id": "E_EMPTY", "name": "", "type_key": "food"},
            {"record_id": "E_LONG", "name": "最".repeat(101), "type_key": "food"}
        ],
        "relation_facts": [
            {"record_id": "F1", "subject": "苹果", "subject_type": "food", "predicate": "treats",
             "object": "头痛", "object_type": "symptom"},
            {"record_id": "F2", "subject": "苹果", "subject_type": "food", "predicate": "unknown_rel",
             "object": "头痛", "object_type": "symptom"},
            {"record_id": "F3", "subject": "苹果", "subject_type": "food", "predicate": "score",
             "object": "头痛", "object_type": "symptom"},
            {"record_id": "F4", "subject": "苹果", "subject_type": "food", "predicate": "treats",
             "object": "头痛", "object_type": "symptom", "marks": "start", "when": "2024-01"},
            {"record_id": "F5", "subject": "苹果", "subject_type": "food", "predicate": "knows",
             "object": "头痛", "object_type": "symptom", "marks": "start"},
            {"record_id": "F6", "subject": "苹果", "subject_type": "food", "predicate": "knows",
             "object": "苹果", "object_type": "food"},
            {"record_id": "F7", "subject": "苹果", "subject_type": "food", "predicate": "treats",
             "object": "头痛", "object_type": "symptom", "marks": "start", "direction": "reverse"},
            {"record_id": "F8", "subject": "苹果", "subject_type": "food", "predicate": "knows",
             "object": "头痛", "object_type": "symptom", "when": "2024-01"},
            {"record_id": "F9", "subject": "苹果", "subject_type": "food", "predicate": "knows"},
            {"record_id": "F10", "subject": "苹果", "subject_type": "food", "predicate": "knows",
             "object": "头痛", "object_type": "symptom", "qualifiers": {"mood": "spoken"}},
            {"record_id": "F11", "subject": "Acme", "subject_type": "food", "predicate": "treats",
             "object": "acme", "object_type": "symptom", "marks": "start"}
        ],
        "attribute_facts": [
            {"record_id": "A0", "subject": "苹果", "subject_type": "food", "attribute": "score", "value": "350", "unit": "mg"},
            {"record_id": "A1", "subject": "苹果", "subject_type": "food", "attribute": "score", "value": "abc", "unit": "mg"},
            {"record_id": "A2", "subject": "苹果", "subject_type": "food", "attribute": "score", "value": "350", "unit": "kg"},
            {"record_id": "A3", "subject": "苹果", "subject_type": "food", "attribute": "free", "value": "1", "unit": "kg"},
            {"record_id": "A4", "subject": "苹果", "subject_type": "food", "attribute": "text_attr", "value": "hi-unit", "unit": "kg"},
            {"record_id": "A5", "subject": "苹果", "subject_type": "symptom", "attribute": "score", "value": "350", "unit": "mg"},
            {"record_id": "A6", "subject": "苹果", "subject_type": "food", "attribute": "knows", "value": "x"},
            {"record_id": "A7", "subject": "苹果", "subject_type": "food", "attribute": "no_attr", "value": "x"},
            {"record_id": "A8", "subject": "苹果", "subject_type": "food", "attribute": "text_attr", "value": "hi-time", "when": "2024-01"},
            {"record_id": "A9", "subject": "苹果", "subject_type": "food", "attribute": "text_attr"}
        ],
        "business_rules": [
            {"name": "", "subject_type": "food", "conditions": [{"predicate": "score", "op": "gte", "operand": 1}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}},
            {"name": "NoCond", "subject_type": "food", "conditions": [],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}},
            {"name": "SideY", "subject_type": "food",
             "conditions": [{"predicate": "score", "op": "gte", "operand": 1, "side": "y"}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}},
            {"name": "SideZ", "subject_type": "food",
             "conditions": [{"predicate": "score", "op": "gte", "operand": 1, "side": "z"}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}},
            {"name": "BadOp", "subject_type": "food",
             "conditions": [{"predicate": "score", "op": "weird", "operand": 1}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}},
            {"name": "BadOperand", "subject_type": "food",
             "conditions": [{"predicate": "score", "op": "gte", "operand": "abc"}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}},
            {"name": "UnknownClass", "subject_type": "nope",
             "conditions": [{"predicate": "score", "op": "gte", "operand": 1}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}},
            {"name": "UnknownPred", "subject_type": "food",
             "conditions": [{"predicate": "nope", "op": "gte", "operand": 1}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}},
            {"name": "NotAttrCond", "subject_type": "food",
             "conditions": [{"predicate": "treats", "op": "gte", "operand": 1}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}},
            {"name": "ComputedConc", "subject_type": "food",
             "conditions": [{"predicate": "score", "op": "gte", "operand": 1}],
             "conclusion": {"kind": "computed", "predicate": "text_attr"}},
            {"name": "BadConc", "subject_type": "food",
             "conditions": [{"predicate": "score", "op": "gte", "operand": 1}],
             "conclusion": {"kind": "nonsense"}},
            {"name": "NoPred", "subject_type": "food",
             "conditions": [{"predicate": "score", "op": "gte", "operand": 1}],
             "conclusion": {"kind": "attribute", "value": "x"}},
            {"name": "NoVal", "subject_type": "food",
             "conditions": [{"predicate": "score", "op": "gte", "operand": 1}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr"}},
            {"name": "NoClassRule", "subject_type": "food",
             "conditions": [{"predicate": "score", "op": "gte", "operand": 1}],
             "conclusion": {"kind": "typing"}},
            {"name": "ConflictRule", "subject_type": "food",
             "conditions": [{"predicate": "score", "op": "gte", "operand": 1}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}},
            {"name": "ConflictRule", "subject_type": "food",
             "conditions": [{"predicate": "score", "op": "gte", "operand": 2}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}},
            {"name": "DupRule", "subject_type": "food", "expected_matches": 99,
             "conditions": [{"predicate": "score", "op": "gte", "operand": 300}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}},
            {"name": "DupRule", "subject_type": "food",
             "conditions": [{"predicate": "score", "op": "gte", "operand": 300}],
             "conclusion": {"kind": "attribute", "predicate": "text_attr", "value": "x"}}
        ]
    });
    let fid = ctx
        .upload(
            "matrix facts and rules",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec(&facts)?)],
        )
        .await?;
    let (valid, found) = ctx.issue_codes(&fid).await?;
    assert!(!valid);
    for code in [
        "state_relation_marks_required",
        "unknown_relation_key",
        "not_a_relation",
        "entity_name_required",
        "entity_name_too_long",
        "record_duplicate_in_run",
        "entity_type_mismatch",
        "marks_not_applicable",
        "self_loop_statement",
        "domain_range_mismatch",
        "time_mention_unresolved",
        "missing_required_field",
        "reserved_qualifier",
        "attribute_value_unreadable",
        "attribute_unit_mismatch",
        "attribute_unit_not_declared",
        "unit_not_applicable",
        "not_an_attribute",
        "unknown_attribute_key",
        "bad_rule_name",
        "no_conditions",
        "condition_side_without_join",
        "bad_condition_side",
        "bad_op",
        "bad_operand",
        "unknown_class",
        "unknown_predicate",
        "unsupported_conclusion_kind",
        "bad_conclusion",
        "no_predicate",
        "no_value",
        "no_class",
        "rule_name_conflict_in_run",
        "rule_duplicate_in_run",
        "expected_matches_mismatch",
    ] {
        assert!(
            found.contains(&code.to_string()),
            "facts/rules missing {code}: {found:?}"
        );
    }
    ctx.cleanup().await
}

#[tokio::test]
async fn binding_and_entity_conflicts_use_contract_codes() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let base = json!({
        "classes": [
            {"key": "food", "label": "食物"},
            {"key": "symptom", "label": "症状"}
        ],
        "relations": [{
            "key": "has_symptom", "label": "常见表现", "kind": "relation", "temporal": "eternal",
            "domains": ["food"], "ranges": ["symptom"]
        }],
        "entities": [
            {"record_id": "E1", "name": "苹果", "type_key": "food"},
            {"record_id": "E2", "name": "头痛", "type_key": "symptom"}
        ],
        "relation_facts": [{
            "record_id": "F1", "subject": "苹果", "subject_type": "food",
            "predicate": "has_symptom", "phrase": "常见表现",
            "object": "头痛", "object_type": "symptom"
        }]
    });
    let base_id = ctx
        .upload(
            "binding base",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec(&base)?)],
        )
        .await?;
    let bp = ctx.preview(&base_id).await?;
    assert_eq!(bp["validation"]["valid"], true, "{}", bp["validation"]);
    ctx.commit(&base_id).await?;
    let done =
        ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, base_id.parse()?).await?;
    assert_eq!(done.status, "completed", "error={:?}", done.error);
    assert_eq!(
        ctx.count("SELECT count(*) FROM phrase_bindings WHERE kb_id=$1 AND decided_by='import'")
            .await?,
        1
    );

    // ambiguous_entity_match: two live same-name/type candidates.
    let food_id: Uuid =
        sqlx::query_scalar("SELECT id FROM entity_types WHERE kb_id=$1 AND key='food'")
            .bind(ctx.kb)
            .fetch_one(&ctx.pool)
            .await?;
    let symptom_id: Uuid =
        sqlx::query_scalar("SELECT id FROM entity_types WHERE kb_id=$1 AND key='symptom'")
            .bind(ctx.kb)
            .fetch_one(&ctx.pool)
            .await?;
    for _ in 0..2 {
        sqlx::query(
            "INSERT INTO entities(id,kb_id,type_id,canonical_name,type_source)
             VALUES($1,$2,$3,'歧义果','extracted')",
        )
        .bind(Uuid::now_v7())
        .bind(ctx.kb)
        .bind(food_id)
        .execute(&ctx.pool)
        .await?;
    }
    let amb = ctx
        .upload(
            "ambiguous entity",
            Some("mapped"),
            vec![(
                "bundle.json".into(),
                serde_json::to_vec(&json!({
                    "entities": [{"record_id": "E_AMB", "name": "歧义果", "type_key": "food"}]
                }))?,
            )],
        )
        .await?;
    let (valid, codes) = ctx.issue_codes(&amb).await?;
    assert!(!valid);
    assert!(
        codes.contains(&"ambiguous_entity_match".into()),
        "{codes:?}"
    );

    // binding_conflict_import: prior import binding has a different target.
    let ax = ontonexus_core::models::RelationAxioms::default();
    ontonexus_store::ontology::create_relation_type(
        &ctx.pool,
        ctx.kb,
        "other_rel",
        "其他关系",
        "eternal",
        ax.clone(),
        "",
        "relation",
        &[food_id],
        &[symptom_id],
        None,
        None,
    )
    .await?;
    let conflict_import = ctx
        .upload(
            "phrase existing import conflict",
            Some("mapped"),
            vec![(
                "bundle.json".into(),
                serde_json::to_vec(&json!({
                    "relation_facts": [{
                        "record_id": "F2", "subject": "梨", "subject_type": "food",
                        "predicate": "other_rel", "phrase": "常见表现",
                        "object": "头痛", "object_type": "symptom"
                    }]
                }))?,
            )],
        )
        .await?;
    let (valid, codes) = ctx.issue_codes(&conflict_import).await?;
    assert!(!valid);
    assert!(
        codes.contains(&"binding_conflict_import".into()),
        "{codes:?}"
    );

    // binding_conflict: same phrase signature with two different target predicates in one run.
    let conflict_run = ctx
        .upload(
            "phrase in-run conflict",
            Some("mapped"),
            vec![(
                "bundle.json".into(),
                serde_json::to_vec(&json!({
                    "relation_facts": [
                        {
                            "record_id": "F3", "subject": "苹果", "subject_type": "food",
                            "predicate": "has_symptom", "phrase": "同义表现",
                            "object": "头痛", "object_type": "symptom"
                        },
                        {
                            "record_id": "F4", "subject": "梨", "subject_type": "food",
                            "predicate": "other_rel", "phrase": "同义表现",
                            "object": "头痛", "object_type": "symptom"
                        }
                    ]
                }))?,
            )],
        )
        .await?;
    let (valid, codes) = ctx.issue_codes(&conflict_run).await?;
    assert!(!valid);
    assert!(codes.contains(&"binding_conflict".into()), "{codes:?}");

    // type_binding_conflict: existing import type binding points at another class.
    let other_class = ontonexus_store::ontology::create_entity_type(
        &ctx.pool,
        ctx.kb,
        "other_food",
        "其他食物",
        "#334455",
        "circle",
        &[],
        "",
    )
    .await?;
    let changed = sqlx::query(
        "UPDATE type_bindings SET type_id=$2
          WHERE kb_id=$1 AND kind_word='food' AND decided_by='import'",
    )
    .bind(ctx.kb)
    .bind(other_class)
    .execute(&ctx.pool)
    .await?
    .rows_affected();
    assert_eq!(changed, 1);
    let type_conflict = ctx
        .upload(
            "type binding conflict",
            Some("mapped"),
            vec![(
                "bundle.json".into(),
                serde_json::to_vec(&json!({
                    "entities": [{"record_id": "E_TB", "name": "新果", "type_key": "food"}]
                }))?,
            )],
        )
        .await?;
    let (valid, codes) = ctx.issue_codes(&type_conflict).await?;
    assert!(!valid);
    assert!(codes.contains(&"type_binding_conflict".into()), "{codes:?}");
    ctx.cleanup().await
}

#[tokio::test]
async fn http_error_registry_body_rejections_and_job_terminal_codes() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let invalid_code = |e: &ontonexus_core::AppError| -> Option<&'static str> {
        match e {
            ontonexus_core::AppError::Invalid { code, .. } => Some(*code),
            _ => None,
        }
    };
    let auth = format!("Bearer {}", ctx.session);
    let upload_url = format!("/api/v1/kbs/{}/dataset-imports", ctx.kb);
    let boundary = "----http-matrix";
    let upload_request = |body: Vec<u8>, content_type: String| -> anyhow::Result<Request<Body>> {
        Ok(Request::builder()
            .method("POST")
            .uri(&upload_url)
            .header(header::AUTHORIZATION, &auth)
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(body))?)
    };

    // Multipart upload validation codes.
    let body = multipart_parts(boundary, Some("no files"), None, &[]);
    let (status, json) = send_json(
        &ctx.app,
        upload_request(body, format!("multipart/form-data; boundary={boundary}"))?,
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json["code"], "no_files");

    let (status, json) = send_json(
        &ctx.app,
        upload_request(Vec::new(), "multipart/form-data".into())?,
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json["code"], "bad_upload");

    // A body stream error while reading one file part -> upload_read_failed.
    let prefix = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"classes.csv\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    );
    let stream = futures_util::stream::once(async move {
        Ok::<_, std::io::Error>(axum::body::Bytes::from(prefix))
    })
    .chain(futures_util::stream::once(async {
        tokio::task::yield_now().await;
        Err(std::io::Error::other("simulated upload stream failure"))
    }));
    let req = Request::builder()
        .method("POST")
        .uri(&upload_url)
        .header(header::AUTHORIZATION, &auth)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from_stream(stream))?;
    let (status, json) = send_json(&ctx.app, req).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json["code"], "upload_read_failed");

    let csv = b"key,label\nfood,\xe9\xa3\x9f\xe7\x89\xa9\n";
    let long_name = "a".repeat(121);
    let body = multipart_parts(
        boundary,
        Some(&long_name),
        Some("mapped"),
        &[("classes.csv", csv)],
    );
    let (status, json) = send_json(
        &ctx.app,
        upload_request(body, format!("multipart/form-data; boundary={boundary}"))?,
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json["code"], "bad_name");

    let body = multipart_parts(
        boundary,
        Some("bad mode"),
        Some("weird"),
        &[("classes.csv", csv)],
    );
    let (status, json) = send_json(
        &ctx.app,
        upload_request(body, format!("multipart/form-data; boundary={boundary}"))?,
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json["code"], "bad_mode");

    let body = multipart_parts(
        boundary,
        Some("bad fmt"),
        Some("mapped"),
        &[("x.exe", b"not allowed")],
    );
    let (status, json) = send_json(
        &ctx.app,
        upload_request(body, format!("multipart/form-data; boundary={boundary}"))?,
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json["code"], "unsupported_file_format");

    let many: Vec<(&str, &[u8])> = (0..21).map(|_| ("classes.csv", csv.as_slice())).collect();
    let body = multipart_parts(boundary, Some("too many"), Some("mapped"), &many);
    let (status, json) = send_json(
        &ctx.app,
        upload_request(body, format!("multipart/form-data; boundary={boundary}"))?,
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json["code"], "too_many_files");

    // Direct service boundary: total upload bytes above 100 MiB.
    let big_a = vec![0u8; 50 * 1024 * 1024 + 1];
    let big_b = vec![0u8; 50 * 1024 * 1024 + 1];
    let err = crate::dataset_import::create_import(
        &ctx.state,
        ctx.user,
        ctx.kb,
        Some("too big".into()),
        Some("mapped".into()),
        vec![
            crate::dataset_import::RawUpload {
                filename: "a.csv".into(),
                bytes: big_a,
            },
            crate::dataset_import::RawUpload {
                filename: "b.csv".into(),
                bytes: big_b,
            },
        ],
    )
    .await
    .unwrap_err();
    assert_eq!(invalid_code(&err), Some("total_upload_too_large"));
    let oversized = vec![0u8; 64 * 1024 * 1024 + 1];
    let err = crate::dataset_import::create_import(
        &ctx.state,
        ctx.user,
        ctx.kb,
        Some("too large file".into()),
        Some("mapped".into()),
        vec![crate::dataset_import::RawUpload {
            filename: "huge.csv".into(),
            bytes: oversized,
        }],
    )
    .await
    .unwrap_err();
    assert_eq!(invalid_code(&err), Some("file_too_large"));

    // Valid upload creates the draft import.
    let body = multipart_parts(
        boundary,
        Some("http matrix"),
        Some("mapped"),
        &[("classes.csv", csv)],
    );
    let (status, created) = send_json(
        &ctx.app,
        upload_request(body, format!("multipart/form-data; boundary={boundary}"))?,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["import"]["id"].as_str().unwrap().to_string();
    let import_id = id.parse::<Uuid>()?;
    let resources = ontonexus_store::dataset_imports::list_resources(&ctx.pool, import_id).await?;
    let rid = resources[0].id;

    // PATCH JSON body rejection + mapping error codes.
    let patch_url = format!("/api/v1/kbs/{}/dataset-imports/{id}/mapping", ctx.kb);
    for (body, expected) in [
        ("{not json".to_string(), "invalid_mapping"),
        (
            json!({"resources": [{"resource_id": Uuid::now_v7(), "ignored": true}]}).to_string(),
            "unknown_resource",
        ),
        (
            json!({"resources": [{"resource_id": rid, "role": "bogus"}]}).to_string(),
            "unknown_role",
        ),
        (
            json!({"resources": [{"resource_id": rid, "header_rows": 2}]}).to_string(),
            "unsupported_header_rows",
        ),
    ] {
        let req = Request::builder()
            .method("PATCH")
            .uri(&patch_url)
            .header(header::AUTHORIZATION, &auth)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))?;
        let (status, json) = send_json(&ctx.app, req).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{json}");
        assert_eq!(json["code"], expected, "{json}");
    }

    // Template body rejection + duplicate name conflict.
    let tpl_url = format!("/api/v1/kbs/{}/dataset-import-templates", ctx.kb);
    let req = Request::builder()
        .method("POST")
        .uri(&tpl_url)
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{bad"))?;
    let (status, json) = send_json(&ctx.app, req).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json["code"], "invalid_template");
    let tpl = json!({
        "name": "http-template",
        "mapping": {
            "version": 1, "selector": {"role": "ontology.classes"}, "header_rows": 1,
            "dialect": {}, "schema": {"fields": [
                {"source_name": "key", "target": "key", "type": "string", "required": true}
            ]},
            "mapping": {"version": 1, "constants": {}, "qualifiers": {}, "evidence": {}, "options": {}}
        }
    });
    for (expected_status, expected_code) in [
        (StatusCode::OK, None),
        (StatusCode::CONFLICT, Some("template_name_conflict")),
    ] {
        let req = Request::builder()
            .method("POST")
            .uri(&tpl_url)
            .header(header::AUTHORIZATION, &auth)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(tpl.to_string()))?;
        let (status, json) = send_json(&ctx.app, req).await?;
        assert_eq!(status, expected_status, "{json}");
        if let Some(code) = expected_code {
            assert_eq!(json["code"], code, "{json}");
        }
    }

    // Non-integer issue paging is a bad_issue_filter 422.
    let req = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/v1/kbs/{}/dataset-imports/{id}/issues?page=abc",
            ctx.kb
        ))
        .header(header::AUTHORIZATION, &auth)
        .body(Body::empty())?;
    let (status, json) = send_json(&ctx.app, req).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json["code"], "bad_issue_filter");

    // Commit state checks: draft -> import_not_ready; queued -> import_already_running.
    let commit_url = format!("/api/v1/kbs/{}/dataset-imports/{id}/commit", ctx.kb);
    let req = Request::builder()
        .method("POST")
        .uri(&commit_url)
        .header(header::AUTHORIZATION, &auth)
        .body(Body::empty())?;
    let (status, json) = send_json(&ctx.app, req).await?;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(json["code"], "import_not_ready");
    let p = ctx.preview(&id).await?;
    assert_eq!(p["validation"]["valid"], true, "{}", p["validation"]);
    sqlx::query("UPDATE dataset_imports SET status='queued' WHERE id=$1")
        .bind(import_id)
        .execute(&ctx.pool)
        .await?;
    let req = Request::builder()
        .method("POST")
        .uri(&commit_url)
        .header(header::AUTHORIZATION, &auth)
        .body(Body::empty())?;
    let (status, json) = send_json(&ctx.app, req).await?;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(json["code"], "import_already_running");

    // Job-time terminal plan_invalid when the stored validation version is corrupt.
    let bad_plan = ctx
        .upload(
            "corrupt plan version",
            Some("mapped"),
            vec![("classes.csv".into(), csv.to_vec())],
        )
        .await?;
    ctx.preview(&bad_plan).await?;
    let bad_plan_id = bad_plan.parse::<Uuid>()?;
    sqlx::query(
        "UPDATE dataset_imports SET validation = jsonb_set(validation, '{version}', '2')
          WHERE id=$1",
    )
    .bind(bad_plan_id)
    .execute(&ctx.pool)
    .await?;
    let err = ctx.commit(&bad_plan).await.unwrap_err();
    assert!(
        format!("{err:#}").contains("plan_invalid"),
        "unexpected error: {err:#}"
    );
    let failed =
        ontonexus_store::dataset_imports::get_import(&ctx.pool, ctx.kb, bad_plan_id).await?;
    assert_eq!(failed.status, "failed");
    assert!(
        failed
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("plan_invalid"),
        "{:?}",
        failed.error
    );

    // cancel_not_allowed on a completed import.
    let done = ctx
        .upload(
            "completed cancel",
            Some("mapped"),
            vec![("classes.csv".into(), csv.to_vec())],
        )
        .await?;
    ctx.preview(&done).await?;
    ctx.commit(&done).await?;
    let req = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/v1/kbs/{}/dataset-imports/{done}/cancel",
            ctx.kb
        ))
        .header(header::AUTHORIZATION, &auth)
        .body(Body::empty())?;
    let (status, json) = send_json(&ctx.app, req).await?;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(json["code"], "cancel_not_allowed");
    ctx.cleanup().await
}

#[tokio::test]
async fn issue_persistence_cap_keeps_full_jsonl_report_blob() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let mut csv = String::from("name,type_key\n");
    for _ in 0..5005 {
        csv.push_str(",food\n");
    }
    let id = ctx
        .upload(
            "issue cap",
            Some("mapped"),
            vec![("entities.csv".into(), csv.into_bytes())],
        )
        .await?;
    let p = ctx.preview(&id).await?;
    let validation = &p["validation"];
    assert_eq!(validation["valid"], false);
    let total = validation["issue_summary"]["total"].as_u64().unwrap();
    assert!(total > 5000, "{total}");
    assert_eq!(
        validation["issue_summary"]["persisted"].as_u64().unwrap(),
        5000
    );
    let sha = validation["issue_summary"]["report_sha256"]
        .as_str()
        .expect("report sha");
    let bytes = ctx.state.blob.get(sha).await?;
    assert_eq!(
        bytes.len() as u64,
        validation["issue_summary"]["report_bytes"]
            .as_u64()
            .unwrap()
    );
    assert_eq!(
        bytes
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .count() as u64,
        total
    );
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM dataset_import_issues WHERE import_id=$1")
            .bind(id.parse::<Uuid>()?)
            .fetch_one(&ctx.pool)
            .await?;
    assert_eq!(stored, 5000);
    ctx.cleanup().await
}

async fn knowledge_call(
    ctx: &Ctx,
    suffix: &str,
    payload: Option<Value>,
) -> anyhow::Result<(StatusCode, Value)> {
    let path = format!("/api/v1/kbs/{}/knowledge-{suffix}", ctx.kb);
    let req = if payload.is_some() {
        Request::post(path)
    } else {
        Request::get(path)
    };
    send_json(
        &ctx.app,
        req.header(header::AUTHORIZATION, format!("Bearer {}", ctx.session))
            .header(header::CONTENT_TYPE, "application/json")
            .body(payload.map_or_else(Body::empty, |v| Body::from(v.to_string())))?,
    )
    .await
}

#[tokio::test]
async fn knowledge_review_is_scoped_serialized_and_frozen() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let id = ctx
        .upload_fixture("multi_sheet.xlsx", "review", Some("bundle"))
        .await?;
    ctx.preview(&id).await?;
    ctx.commit(&id).await?;
    let query = format!("reviews?import_id={id}&purpose=demo&scope=adult");
    let context = json!({"import_id":id,"purpose":"demo","scope":"adult"});
    assert_eq!(
        knowledge_call(&ctx, &query, None).await?.0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE kb_members SET role='admin' WHERE kb_id=$1 AND user_id=$2")
        .bind(ctx.kb)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let (status, page) = knowledge_call(&ctx, &query, None).await?;
    assert_eq!(status, StatusCode::OK, "{page}");
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 5);
    assert!(items.iter().all(|v| v["state"] == "pending"));
    let fact = items
        .iter()
        .find(|v| v["target"]["kind"] == "relation_fact")
        .unwrap();
    let rule = items
        .iter()
        .find(|v| v["target"]["kind"] == "rule")
        .unwrap();
    let decision = |item: &Value| json!({"context":context,"target_sha256":item["target_sha256"],"reason":"Fixture independently checked","decision":"approved"});
    let (a, b) = tokio::join!(
        knowledge_call(&ctx, "reviews", Some(decision(fact))),
        knowledge_call(&ctx, "reviews", Some(decision(fact)))
    );
    let (mut a, mut b) = (a?, b?);
    if a.0 != StatusCode::OK {
        std::mem::swap(&mut a, &mut b);
    }
    assert_eq!(a.0, StatusCode::OK, "{a:?}");
    assert_eq!(b.0, StatusCode::CONFLICT, "{b:?}");
    let rid = a.1["id"].as_str().unwrap();
    let (status, other) = knowledge_call(&ctx, &query.replace("demo", "other"), None).await?;
    assert_eq!(status, StatusCode::OK);
    assert!(other["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["state"] == "pending"));
    let (status, first) =
        knowledge_call(&ctx, "snapshots", Some(json!({"context":context}))).await?;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["status"], "draft");
    assert_eq!(first["supported_objects"], 1);
    let sid = first["id"].as_str().unwrap();
    let get = format!("snapshots/{sid}");
    let (status, before) = knowledge_call(&ctx, &get, None).await?;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert_eq!(before["snapshot_sha256"], first["snapshot_sha256"]);
    let revoke = format!("reviews/{rid}/revoke");
    for status in [StatusCode::OK, StatusCode::CONFLICT] {
        assert_eq!(
            knowledge_call(&ctx, &revoke, Some(json!({"reason":"Source withdrawn"})))
                .await?
                .0,
            status
        );
    }
    sqlx::query("UPDATE attribute_rules SET enabled=false,updated_at=now() WHERE kb_id=$1")
        .bind(ctx.kb)
        .execute(&ctx.pool)
        .await?;
    assert_eq!(
        knowledge_call(&ctx, "reviews", Some(decision(rule)))
            .await?
            .0,
        StatusCode::CONFLICT
    );
    let (_, second) = knowledge_call(
        &ctx,
        "snapshots",
        Some(json!({"context":context,"parent_id":sid})),
    )
    .await?;
    assert_eq!(second["supported_objects"], 0, "{second}");
    assert_eq!(second["excluded_sources"], 5);
    assert_eq!(knowledge_call(&ctx, &get, None).await?.1, before);
    assert!(
        sqlx::query("UPDATE knowledge_snapshots SET manifest='{}' WHERE kb_id=$1")
            .bind(ctx.kb)
            .execute(&ctx.pool)
            .await
            .is_err()
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM knowledge_reviews WHERE kb_id=$1")
            .await?,
        2
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM audit_events WHERE kb_id=$1 AND action LIKE 'knowledge.%'")
            .await?,
        4
    );
    ctx.cleanup().await
}

#[tokio::test]
async fn knowledge_expiry_rejection_scope_and_audit_rollback() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let id = ctx
        .upload_fixture("multi_sheet.xlsx", "expiry", Some("bundle"))
        .await?;
    ctx.preview(&id).await?;
    ctx.commit(&id).await?;
    sqlx::query("UPDATE kb_members SET role='admin' WHERE kb_id=$1 AND user_id=$2")
        .bind(ctx.kb)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let query = format!("reviews?import_id={id}&purpose=test&scope=one");
    let context = json!({"import_id":id,"purpose":"test","scope":"one"});
    let (_, list) = knowledge_call(&ctx, &query, None).await?;
    let item = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["target"]["kind"] == "attribute_fact")
        .unwrap();
    let mut body = json!({"context":context,"target_sha256":item["target_sha256"],"decision":"approved","reason":"Check expiry"});
    body["valid_until"] = json!(chrono::Utc::now() - chrono::Duration::hours(1));
    let (code, _) = knowledge_call(&ctx, "reviews", Some(body.clone())).await?;
    assert!(code.is_client_error());
    body["valid_until"] = Value::Null;
    // Scoped to this test KB. An audit error must roll back the review event.
    let guard = format!("review_{}", ctx.kb.simple());
    sqlx::query(&format!(
        "ALTER TABLE audit_events ADD CONSTRAINT {guard} CHECK
        (kb_id <> '{}' OR action <> 'knowledge.review') NOT VALID",
        ctx.kb
    ))
    .execute(&ctx.pool)
    .await?;
    let failed = knowledge_call(&ctx, "reviews", Some(body.clone())).await;
    sqlx::query(&format!("ALTER TABLE audit_events DROP CONSTRAINT {guard}"))
        .execute(&ctx.pool)
        .await?;
    assert_eq!(failed?.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        ctx.count("SELECT count(*) FROM knowledge_reviews WHERE kb_id=$1")
            .await?,
        0
    );
    body["valid_until"] = json!(chrono::Utc::now() + chrono::Duration::seconds(2));
    let (code, accepted) = knowledge_call(&ctx, "reviews", Some(body.clone())).await?;
    assert_eq!(code, StatusCode::OK, "{accepted}");
    let (_, other) = knowledge_call(&ctx, &query.replace("scope=one", "scope=two"), None).await?;
    assert!(other["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["review"].is_null()));
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    let (_, page) = knowledge_call(&ctx, &query, None).await?;
    assert!(page["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["state"] == "expired"));
    body["previous_id"] = accepted["id"].clone();
    body["valid_until"] = Value::Null;
    body["decision"] = json!("rejected");
    let (code, rejected) = knowledge_call(&ctx, "reviews", Some(body)).await?;
    assert_eq!(code, StatusCode::OK, "{rejected}");
    assert_eq!(rejected["decision"], "rejected");
    let (_, snapshot) = knowledge_call(&ctx, "snapshots", Some(json!({"context":context}))).await?;
    assert_eq!(snapshot["supported_objects"], 0);
    sqlx::query("UPDATE kb_members SET role='viewer' WHERE kb_id=$1 AND user_id=$2")
        .bind(ctx.kb)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let get = format!("snapshots/{}", snapshot["id"].as_str().unwrap());
    assert_eq!(
        knowledge_call(&ctx, &get, None).await?.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        knowledge_call(&ctx, &query, None).await?.0,
        StatusCode::FORBIDDEN
    );
    ctx.cleanup().await
}

async fn snapshot_action(
    ctx: &Ctx,
    snapshot: &Value,
    action: &str,
) -> anyhow::Result<(StatusCode, Value)> {
    knowledge_call(
        ctx,
        &format!("snapshots/{}/{action}", snapshot["id"].as_str().unwrap()),
        (action != "replay").then(|| json!({"snapshot_sha256":snapshot["snapshot_sha256"]})),
    )
    .await
}

#[tokio::test]
async fn knowledge_publish_two_sources_revoke_and_replay() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let bundle = json!({
        "classes":[{"key":"food","label":"食物"}],
        "attributes":[{"key":"taste","label":"味道","datatype":"text","domains":["food"]}],
        "entities":[{"name":"苹果","type_key":"food"}],
        "attribute_facts":[{"record_id":"A1","subject":"苹果","subject_type":"food","attribute":"taste","phrase":"味道","value":"甜","evidence":{"quote":"来源甲"}}]
    });
    let second = json!({"record_id":"A2","subject":"苹果","subject_type":"food","attribute":"taste","phrase":"口味","value":"甜","evidence":{"quote":"来源乙"}});
    let id = ctx
        .upload(
            "release",
            Some("mapped"),
            vec![
                ("bundle.json".into(), serde_json::to_vec(&bundle)?),
                ("attribute_facts.jsonl".into(), serde_json::to_vec(&second)?),
            ],
        )
        .await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]
    );
    ctx.commit(&id).await?;
    sqlx::query("UPDATE kb_members SET role='admin' WHERE kb_id=$1 AND user_id=$2")
        .bind(ctx.kb)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let c = json!({"import_id":id,"purpose":"qa","scope":"fixture"});
    let draft = || knowledge_call(&ctx, "snapshots", Some(json!({"context":c})));
    let (_, list) = knowledge_call(
        &ctx,
        &format!("reviews?import_id={id}&purpose=qa&scope=fixture"),
        None,
    )
    .await?;
    assert_eq!(list["total"], 2, "{list}");
    let sources = list["items"].as_array().unwrap();
    let target = |i: usize| &sources[i]["target"];
    assert_eq!(target(0)["fact"], target(1)["fact"]);
    assert_ne!(target(0)["document"], target(1)["document"]);
    let key = format!("attribute_fact:{}", target(0)["fact"].as_str().unwrap());
    let mut policy = json!({"purpose":"qa","scope":"fixture","required":[format!("rule:{}",Uuid::now_v7())],"signoff":"fixture only"});
    assert_eq!(
        knowledge_call(&ctx, "policies", Some(policy.clone()))
            .await?
            .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let (code, missing) = knowledge_call(&ctx, "policies", Some(policy.clone())).await?;
    assert_eq!(code, StatusCode::OK, "{missing}");
    let (_, incomplete) = draft().await?;
    assert_eq!(incomplete["warnings"][0]["code"], "critical_missing");
    policy["previous_id"] = missing["id"].clone();
    policy["required"] = json!([key]);
    let (code, configured) = knowledge_call(&ctx, "policies", Some(policy)).await?;
    assert_eq!(code, StatusCode::OK, "{configured}");
    let (_, pending) = draft().await?;
    assert_eq!(pending["warnings"][0]["code"], "critical_unapproved");
    assert_eq!(
        snapshot_action(&ctx, &pending, "publish").await?.0,
        StatusCode::CONFLICT
    );
    let mut approvals = Vec::new();
    for source in sources {
        let (status, approved) = knowledge_call(
            &ctx,
            "reviews",
            Some(json!({"context":c,"decision":"approved",
            "target_sha256":source["target_sha256"],"reason":"test fixture"})),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{approved}");
        approvals.push(approved["id"].as_str().unwrap().to_owned());
    }
    let (_, obsolete) = draft().await?;
    let policy_change = json!({"purpose":"qa","scope":"fixture","required":[key],
        "signoff":"fixture new revision","previous_id":configured["id"]});
    assert_eq!(
        knowledge_call(&ctx, "policies", Some(policy_change.clone()))
            .await?
            .0,
        StatusCode::OK
    );
    assert_eq!(
        knowledge_call(&ctx, "policies", Some(policy_change))
            .await?
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        snapshot_action(&ctx, &obsolete, "publish").await?.0,
        StatusCode::CONFLICT
    );
    let (_, first) = draft().await?;
    assert_eq!(first["supported_objects"], 1);
    let mut wrong = first.clone();
    wrong["snapshot_sha256"] = json!("00".repeat(32));
    assert_eq!(
        snapshot_action(&ctx, &wrong, "publish").await?.0,
        StatusCode::CONFLICT
    );
    let (code, ready) = snapshot_action(&ctx, &first, "publish").await?;
    assert_eq!(code, StatusCode::OK, "{ready}");
    assert_eq!(ready["status"], "ready");
    assert_eq!(
        snapshot_action(&ctx, &first, "publish").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        snapshot_action(&ctx, &ready, "validate").await?.0,
        StatusCode::OK
    );
    let (_, old) = snapshot_action(&ctx, &ready, "replay").await?;
    assert_eq!(old["support"][&key].as_array().unwrap().len(), 2);
    let (_, stale) = draft().await?;
    let paths: Vec<_> = approvals
        .iter()
        .map(|rid| format!("reviews/{rid}/revoke"))
        .collect();
    let revoke =
        |i: usize| knowledge_call(&ctx, &paths[i], Some(json!({"reason":"withdraw fixture"})));
    // Hold both repeatable-read views open until the revocation commits.
    // Neither publication nor validation may return stale approval.
    let mut blocker = ctx.pool.begin().await?;
    let pid: i32 = sqlx::query_scalar(
        "SELECT pg_backend_pid() FROM documents WHERE kb_id=$1 LIMIT 1 FOR UPDATE",
    )
    .bind(ctx.kb)
    .fetch_one(&mut *blocker)
    .await?;
    let withdraw =
        async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let waiting:bool=sqlx::query_scalar(
                    "SELECT count(*) >= 2 FROM pg_stat_activity WHERE datname=current_database()
                      AND $1=ANY(pg_blocking_pids(pid))")
                    .bind(pid).fetch_one(&ctx.pool).await?;
                    if waiting {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                Ok::<_, sqlx::Error>(())
            })
            .await??;
            assert_eq!(revoke(0).await?.0, StatusCode::OK);
            blocker.commit().await?;
            Ok::<_, anyhow::Error>(())
        };
    let (publication, validation, withdrawn) = tokio::join!(
        snapshot_action(&ctx, &stale, "publish"),
        snapshot_action(&ctx, &ready, "validate"),
        withdraw
    );
    withdrawn?;
    let (status, result) = validation?;
    assert_eq!(status, StatusCode::CONFLICT, "{result}");
    eprintln!("concurrent revoke during validation: {status}");
    let (status, error) = publication?;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert_eq!(
        ctx.count("SELECT count(*) FROM knowledge_snapshots WHERE kb_id=$1 AND status='ready'")
            .await?,
        1
    );
    eprintln!("concurrent revoke before release commit: {status}");
    assert_eq!(
        snapshot_action(&ctx, &stale, "publish").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        snapshot_action(&ctx, &ready, "validate").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(snapshot_action(&ctx, &ready, "replay").await?.1, old);
    let (_, single) = draft().await?;
    let (code, next) = snapshot_action(&ctx, &single, "publish").await?;
    assert_eq!(code, StatusCode::OK, "{next}");
    let (_, new) = snapshot_action(&ctx, &next, "replay").await?;
    assert_eq!(new["support"][&key], json!([sources[1]["target_sha256"]]));
    // The document and statement still exist, but the sole evidence chunk
    // of the remaining approval is no longer current.
    let document = target(1)["document"].as_str().unwrap().parse::<Uuid>()?;
    // Changing the passage alone must not retain the earlier approval.
    let original_text: String = sqlx::query_scalar("SELECT text FROM chunks WHERE document_id=$1")
        .bind(document)
        .fetch_one(&ctx.pool)
        .await?;
    sqlx::query("UPDATE chunks SET text=text||' changed' WHERE document_id=$1")
        .bind(document)
        .execute(&ctx.pool)
        .await?;
    let status = snapshot_action(&ctx, &next, "validate").await?.0;
    eprintln!("structured chunk changed, validate={status}");
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(snapshot_action(&ctx, &next, "replay").await?.1, new);
    sqlx::query("UPDATE chunks SET text=$2 WHERE document_id=$1")
        .bind(document)
        .bind(original_text)
        .execute(&ctx.pool)
        .await?;
    assert_eq!(
        snapshot_action(&ctx, &next, "validate").await?.0,
        StatusCode::OK
    );
    // A version mismatch or a missing upstream document must block new use
    // even if the old payload and its digest are still intact.
    for (change, restore) in [
        (
            "UPDATE fact_evidence SET doc_version=doc_version+1 WHERE document_id=$1",
            "UPDATE fact_evidence SET doc_version=doc_version-1 WHERE document_id=$1",
        ),
        (
            "UPDATE documents SET missing_since=now() WHERE id=$1",
            "UPDATE documents SET missing_since=NULL WHERE id=$1",
        ),
    ] {
        assert!(
            sqlx::query(change)
                .bind(document)
                .execute(&ctx.pool)
                .await?
                .rows_affected()
                > 0
        );
        assert_eq!(
            snapshot_action(&ctx, &next, "validate").await?.0,
            StatusCode::CONFLICT
        );
        assert_eq!(draft().await?.0, StatusCode::CONFLICT);
        assert_eq!(snapshot_action(&ctx, &next, "replay").await?.1, new);
        sqlx::query(restore)
            .bind(document)
            .execute(&ctx.pool)
            .await?;
        assert_eq!(
            snapshot_action(&ctx, &next, "validate").await?.0,
            StatusCode::OK
        );
    }
    let replaced = sqlx::query("UPDATE chunks SET superseded_at=now() WHERE document_id=$1")
        .bind(document)
        .execute(&ctx.pool)
        .await?;
    assert_eq!(replaced.rows_affected(), 1);
    assert_eq!(
        snapshot_action(&ctx, &next, "validate").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(draft().await?.0, StatusCode::CONFLICT);
    assert_eq!(snapshot_action(&ctx, &next, "replay").await?.1, new);
    assert_eq!(revoke(1).await?.0, StatusCode::OK);
    sqlx::query("UPDATE chunks SET superseded_at=NULL WHERE document_id=$1")
        .bind(document)
        .execute(&ctx.pool)
        .await?;
    eprintln!("superseded evidence: validation and draft blocked, replay and withdrawal retained");
    let (_, empty) = draft().await?;
    assert_eq!(empty["supported_objects"], 0);
    assert_eq!(
        snapshot_action(&ctx, &empty, "publish").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        snapshot_action(&ctx, &next, "validate").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM knowledge_snapshots WHERE kb_id=$1 AND status='ready'")
            .await?,
        2
    );
    assert_eq!(
        ctx.count(
            "SELECT count(*) FROM audit_events WHERE kb_id=$1 AND action='knowledge.publish'"
        )
        .await?,
        2
    );
    // Historical reconstruction must not touch the live evidence.
    sqlx::query("UPDATE documents SET deleted_at=now() WHERE kb_id=$1")
        .bind(ctx.kb)
        .execute(&ctx.pool)
        .await?;
    assert_eq!(snapshot_action(&ctx, &ready, "replay").await?.1, old);
    assert_eq!(draft().await?.0, StatusCode::CONFLICT);
    eprintln!("two documents, one fact: {ready} -> {next} -> {empty}");
    ctx.cleanup().await
}

// Manually transcribed SEC exhibits, not an extraction or legal reasoning test.
#[tokio::test]
async fn knowledge_contract_amendments_keep_separate_citations() -> anyhow::Result<()> {
    let Some(mut ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let rows = [
        ("Blackbaud HQ amendment 8", "10.4", "2020-06-09", "https://www.sec.gov/Archives/edgar/data/1280058/000128005820000038/a2020q210-qexx104.htm"),
        ("Blackbaud HQ amendment 9", "10.5", "2020-06-23", "https://www.sec.gov/Archives/edgar/data/1280058/000128005820000038/a2020q210-qexx105.htm"),
    ];
    // CI uses the transcribed fixture. Acceptance additionally requires the
    // private SEC visible-text corpus and binds the digests to each locator.
    let archive = std::env::var_os("ONTONEXUS_TEST_EDGAR_DIR").map(std::path::PathBuf::from);
    let mut locators = std::collections::BTreeMap::new();
    let mut effective_dates = std::collections::BTreeMap::new();
    for (idx, (_, exhibit, deadline, url)) in rows.iter().enumerate() {
        let mut locator = "Phase 2 Exercise Deadline (Section 13.2)".to_string();
        let mut effective = ["2020-05-26", "2020-06-08"][idx].to_owned();
        if let Some(dir) = &archive {
            use sha2::{Digest, Sha256};
            let expected = [
                "37abfaa277cdc2fee141ed2b75037e745e1bd955f74811160ce52f65542427a0",
                "c0ec8ee4b73c2a1d842dbb2700b616a2b0580580a46f542534f9d3308b3b4f9d",
            ][idx];
            let filename = url.rsplit('/').next().unwrap();
            let text = std::fs::read_to_string(dir.join(format!("{filename}.txt")))?;
            let sha: String = Sha256::digest(text.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            assert_eq!(sha, expected);
            let lines = text.lines().collect::<Vec<_>>();
            assert_eq!(lines.len(), [66, 70][idx]);
            assert!(lines[0].starts_with(&format!("EX-{exhibit} ")) && lines[0].contains(filename));
            let date = |s: &str| {
                chrono::NaiveDate::parse_from_str(s.trim(), "%B %e, %Y")
                    .unwrap()
                    .to_string()
            };
            effective = date(
                lines[8]
                    .split_once("entered into as of ")
                    .unwrap()
                    .1
                    .split_once(" (")
                    .unwrap()
                    .0,
            );
            let (label, extended) = lines[22].split_once('|').unwrap();
            assert!(label.contains("Phase 2 Exercise Deadline") && label.contains("Section 13.2"));
            assert_eq!(date(extended), *deadline);
            locator.push_str(&format!(" | SEC visible text L8,L22 sha256={sha}"));
            eprintln!("EDGAR {url} visible_sha256={sha} effective={effective} deadline={deadline}");
        }
        locators.insert(*exhibit, locator);
        effective_dates.insert(*exhibit, effective);
    }
    let bundle = json!({
        "classes":[{"key":"amendment","label":"Amendment"}],
        "attributes":[{"key":"exercise_deadline","label":"Exercise deadline","datatype":"date","domains":["amendment"]}],
        "entities":rows.iter().map(|(name,..)|json!({"name":name,"type_key":"amendment"})).collect::<Vec<_>>(),
        "attribute_facts":rows.iter().copied().map(|(name,exhibit,date,url)|json!({
            "record_id":format!("0001280058-20-000038-{exhibit}"),"subject":name,"subject_type":"amendment",
            "attribute":"exercise_deadline","phrase":"Exercise deadline","value":date,
            "evidence":{"source_url":url,"source_version":exhibit,"locator":locators[exhibit]}
        })).collect::<Vec<_>>()
    });
    let id = ctx
        .upload(
            "lease",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec(&bundle)?)],
        )
        .await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]
    );
    ctx.commit(&id).await?;
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let c = json!({"import_id":id,"purpose":"qa","scope":"lease"});
    let query = format!("reviews?import_id={id}&purpose=qa&scope=lease");
    let (_, list) = knowledge_call(&ctx, &query, None).await?;
    assert_eq!(list["total"], 2, "{list}");
    let mut required = Vec::new();
    use ontonexus_reason::decision::{Finding, Verdict};
    use ontonexus_store::knowledge_snapshots::{preview_revisions, Version};
    let mut dates = std::collections::BTreeMap::new();
    let mut ids = Vec::new();
    for (name, exhibit, date, url) in rows {
        let item = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["target"]["subject_name"] == name)
            .unwrap();
        let t = &item["target"];
        assert_eq!(t["value"]["value"], date, "{t}");
        assert_eq!(
            t["source_evidence"],
            json!([{"source_url":url,"source_version":exhibit,"locator":locators[exhibit]}])
        );
        let effective = effective_dates[exhibit].clone();
        dates.insert(
            item["target_sha256"].as_str().unwrap().to_owned(),
            effective,
        );
        required.push(format!("attribute_fact:{}", t["fact"].as_str().unwrap()));
        let (status, approval) = knowledge_call(
            &ctx,
            "reviews",
            Some(json!({"context":c,"decision":"approved",
            "target_sha256":item["target_sha256"],"reason":"engineering fixture only"})),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{approval}");
        ids.push(approval["id"].as_str().unwrap().to_owned());
    }
    let config = json!({"schema":"revision.v1","candidate":"Blackbaud HQ/13.2","predicate":"exercise_deadline","verified_through":"2020-06-15","dates":dates});
    let (code,policy)=knowledge_call(&ctx,"policies",Some(json!({"purpose":"qa","scope":"lease","required":required,"signoff":"engineering fixture only","decision":config}))).await?;
    assert_eq!(code, StatusCode::OK, "{policy}");
    let (_, draft) = knowledge_call(&ctx, "snapshots", Some(json!({"context":c}))).await?;
    assert_eq!(draft["supported_objects"], 2);
    let (code, ready) = snapshot_action(&ctx, &draft, "publish").await?;
    assert_eq!(code, StatusCode::OK, "{ready}");
    assert_eq!(
        snapshot_action(&ctx, &ready, "validate").await?.0,
        StatusCode::OK
    );
    let (_, frozen) = knowledge_call(
        &ctx,
        &format!("snapshots/{}", ready["id"].as_str().unwrap()),
        None,
    )
    .await?;
    assert_eq!(frozen["manifest"]["policy"]["decision"], config);
    let sid = ready["id"].as_str().unwrap().parse()?;
    let path = format!("snapshots/{sid}/as-of");
    let query_day = |day: &str| json!({"snapshot_sha256":ready["snapshot_sha256"],"day":day});
    let (_, with_history) = knowledge_call(&ctx, &query, None).await?;
    assert_eq!(
        with_history["history"][0]["revision"]["candidate"],
        config["candidate"]
    );
    let mut forged = query_day("2020-06-01");
    forged["dates"] = json!({});
    assert!(!knowledge_call(&ctx, &path, Some(forged))
        .await?
        .0
        .is_success());
    let run = |day| {
        preview_revisions(
            &ctx.pool,
            ctx.kb,
            ctx.user,
            sid,
            Version {
                snapshot_sha256: ready["snapshot_sha256"].as_str().unwrap().into(),
            },
            day,
        )
    };
    for (day, expected, index, inactive) in [
        ("2020-06-01", "2020-06-09", 0, Finding::NotYetEffective),
        ("2020-06-08", "2020-06-23", 1, Finding::Superseded),
        ("2020-06-15", "2020-06-23", 1, Finding::Superseded),
    ] {
        let result = run(day.parse()?).await?;
        let (status, reply) = knowledge_call(&ctx, &path, Some(query_day(day))).await?;
        assert_eq!(status, StatusCode::OK, "{reply}");
        assert_eq!(reply["value"], expected);
        assert_eq!(
            reply["trace"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["status"] == "active")
                .count(),
            1
        );
        assert_eq!(result.verdict, Verdict::Allow);
        assert_eq!(result.effect.as_deref(), Some(expected));
        assert_eq!(result.trace.len(), 2);
        let source = result
            .trace
            .iter()
            .find(|r| r.id == required[index])
            .unwrap();
        assert_eq!(source.finding, Finding::Support(expected.into()));
        assert_eq!(
            dates[&source.version].to_string(),
            ["2020-05-26", "2020-06-08"][index]
        );
        assert!(result
            .trace
            .iter()
            .any(|r| r.id == required[1 - index] && r.finding == inactive));
        eprintln!(
            "snapshot={sid} day={day} exhibit={} {result:?}",
            rows[index].1
        );
    }
    assert!(run("2020-06-16".parse()?).await.is_err());
    let (_, early) = knowledge_call(&ctx, &path, Some(query_day("2020-05-25"))).await?;
    assert_eq!(early["verdict"], "needs_review");
    assert!(early["value"].is_null());
    assert_eq!(
        knowledge_call(&ctx, &path, Some(query_day("2020-06-16")))
            .await?
            .0,
        StatusCode::CONFLICT
    );
    let mut state = ctx.state.clone();
    state.decision_preview = false;
    let mut disabled = crate::api::router(state, &Default::default());
    std::mem::swap(&mut disabled, &mut ctx.app);
    assert_eq!(
        knowledge_call(&ctx, &path, Some(query_day("2020-06-15")))
            .await?
            .0,
        StatusCode::NOT_FOUND
    );
    std::mem::swap(&mut disabled, &mut ctx.app);
    let persisted: Value =
        sqlx::query_scalar("SELECT manifest FROM knowledge_snapshots WHERE kb_id=$1 AND id=$2")
            .bind(ctx.kb)
            .bind(sid)
            .fetch_one(&ctx.pool)
            .await?;
    assert_eq!(persisted, frozen["manifest"]);
    eprintln!(
        "lease persisted policy={} items={}",
        persisted["policy"]["decision"], persisted["items"]
    );
    let (code, old) = snapshot_action(&ctx, &ready, "replay").await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        knowledge_call(
            &ctx,
            &format!("reviews/{}/revoke", ids[0]),
            Some(json!({"reason":"fixture withdrawal"}))
        )
        .await?
        .0,
        StatusCode::OK
    );
    assert_eq!(
        snapshot_action(&ctx, &ready, "validate").await?.0,
        StatusCode::CONFLICT
    );
    assert!(run("2020-06-15".parse()?).await.is_err());
    assert_eq!(
        knowledge_call(&ctx, &path, Some(query_day("2020-06-15")))
            .await?
            .0,
        StatusCode::CONFLICT
    );
    let (_, next) = knowledge_call(&ctx, "snapshots", Some(json!({"context":c}))).await?;
    assert_eq!(next["supported_objects"], 1);
    assert_eq!(next["warnings"][0]["key"], required[0]);
    assert_eq!(
        snapshot_action(&ctx, &next, "publish").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(snapshot_action(&ctx, &ready, "replay").await?.1, old);
    // Changing a source locator must invalidate only that source's approval.
    let changed = sqlx::query(
        "UPDATE statement_qualifiers q SET value=to_jsonb('changed'::text)
        FROM dataset_import_fact_inputs i WHERE i.kb_id=$1 AND i.statement_id=q.fact_id
          AND q.role='evidence.locator' AND i.fact_id=$2",
    )
    .bind(ctx.kb)
    .bind(
        required[1]
            .strip_prefix("attribute_fact:")
            .unwrap()
            .parse::<Uuid>()?,
    )
    .execute(&ctx.pool)
    .await?;
    assert_eq!(changed.rows_affected(), 1);
    let (_, updated) = knowledge_call(&ctx, &query, None).await?;
    let changed_item = updated["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["target"]["subject_name"] == rows[1].0)
        .unwrap();
    assert_eq!(changed_item["state"], "pending");
    assert_eq!(
        changed_item["target"]["source_evidence"][0]["locator"],
        "changed"
    );
    assert_eq!(snapshot_action(&ctx, &ready, "replay").await?.1, old);
    eprintln!("lease kb={} import={id} ready={} sha={} cited dates=2020-06-09,2020-06-23 withdrawal=409 replay=unchanged",ctx.kb,ready["id"],ready["snapshot_sha256"]);
    ctx.cleanup().await
}

// FIB-01 checks import and isolation only. Never approve these pending records.
#[tokio::test]
async fn knowledge_fib01_real_pending_subset() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/kangyang/dataset");
    let cases = [
        ("西兰花", "ATTR-FOOD-00788", "KY-DIET-000278", "747447", 2.4),
        ("猕猴桃", "ATTR-FOOD-00401", "KY-DIET-000254", "327046", 3.0),
        ("梨", "ATTR-FOOD-00292", "KY-DIET-000273", "746773", 3.1),
    ];
    let mut files = Vec::new();
    for name in ["ontology.json", "entities.json"] {
        files.push((name.to_string(), std::fs::read(dir.join(name))?));
    }
    for (file, key) in [
        ("knowledge_atoms.jsonl", "knowledge_id"),
        ("entity_attributes.jsonl", "attribute_id"),
    ] {
        let mut subset = Vec::new();
        for line in std::fs::read_to_string(dir.join(file))?.split_inclusive('\n') {
            let row: Value = serde_json::from_str(line)?;
            if cases
                .iter()
                .any(|&(_, a, k, ..)| row[key] == a || row[key] == k)
            {
                assert_eq!(row["review_status"], "pending");
                subset.extend_from_slice(line.as_bytes());
            }
        }
        files.push((file.into(), subset));
    }
    let mut rules: Value =
        serde_json::from_slice(&std::fs::read(dir.join("business_rules.json"))?)?;
    let defs = rules["rule_defs"].as_array_mut().unwrap();
    defs.retain(|r| r["rule_key"] == "high_fiber_tag");
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0]["review_status"], "pending");
    assert_eq!(defs[0]["expected_matches"], 60);
    // Only the count is subset-specific. Keep the original definition.
    defs[0]["expected_matches"] = json!(2);
    files.push(("business_rules.json".into(), serde_json::to_vec(&rules)?));
    let id = ctx.upload("FIB-01", Some("bundle"), files).await?;
    let preview = ctx.preview(&id).await?;
    let validation = &preview["validation"];
    assert_eq!(validation["valid"], true, "{validation}");
    assert_eq!(validation["rules"][0]["expected_matches"], 2);
    ctx.commit(&id).await?;
    check_fact_inputs(&ctx, id.parse()?, id.parse()?, 6).await?;
    let mut derived: Vec<String> = sqlx::query_scalar(
        "SELECT e.canonical_name FROM derived_facts d
        JOIN entities e ON e.id=d.subject_id WHERE d.kb_id=$1 AND d.invalidated_at IS NULL",
    )
    .bind(ctx.kb)
    .fetch_all(&ctx.pool)
    .await?;
    derived.sort();
    assert_eq!(derived, ["梨", "猕猴桃"]);
    sqlx::query("UPDATE kb_members SET role='admin' WHERE kb_id=$1 AND user_id=$2")
        .bind(ctx.kb)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let (_, list) = knowledge_call(
        &ctx,
        &format!("reviews?import_id={id}&purpose=qa&scope=FIB-01"),
        None,
    )
    .await?;
    assert_eq!(list["total"], 7, "{list}");
    let items = list["items"].as_array().unwrap();
    assert!(items
        .iter()
        .all(|i| i["state"] == "pending" && i["review"].is_null()));
    for (name, attr, atom, fdc, value) in cases {
        for key in [attr, atom] {
            let row = items.iter().find(|i| i["target"]["key"] == key).unwrap();
            let t = &row["target"];
            assert_eq!(t["subject_name"], name);
            assert_eq!(
                t["source_evidence"][0]["source_url"],
                format!("https://fdc.nal.usda.gov/food-details/{fdc}/nutrients")
            );
            if key == attr {
                assert_eq!(t["value"]["value"].as_f64(), Some(value));
                assert_eq!(t["source_evidence"][0]["knowledge_id"], atom);
            } else {
                assert_eq!(t["object_name"], "膳食纤维");
            }
        }
    }
    let (_, draft) = knowledge_call(
        &ctx,
        "snapshots",
        Some(json!({"context":{"import_id":id,"purpose":"qa","scope":"FIB-01"}})),
    )
    .await?;
    assert_eq!(draft["supported_objects"], 0);
    assert_eq!(draft["excluded_sources"], 7);
    assert_eq!(
        snapshot_action(&ctx, &draft, "publish").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        ctx.count("SELECT count(*) FROM knowledge_snapshots WHERE kb_id=$1 AND status='ready'")
            .await?,
        0
    );
    eprintln!(
        "FIB-01 kb={} import={id} derived={derived:?} draft={draft} publish=409 ready=0",
        ctx.kb
    );
    ctx.cleanup().await
}

#[tokio::test]
async fn knowledge_cross_batch_reuse_and_withdrawal() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let mut ids = Vec::new();
    for (record, phrase) in [("A", "味道"), ("B", "口味"), ("A", "味道")] {
        let bundle = json!({
            "classes":[{"key":"food","label":"食物"}],
            "attributes":[{"key":"taste","label":"味道","datatype":"text","domains":["food"]}],
            "entities":[{"name":"苹果","type_key":"food"}],
            "attribute_facts":[{"record_id":record,"subject":"苹果","subject_type":"food",
                "attribute":"taste","phrase":phrase,"value":"甜","evidence":{"locator":record}}]
        });
        let id = ctx
            .upload(
                record,
                Some("mapped"),
                vec![("bundle.json".into(), serde_json::to_vec(&bundle)?)],
            )
            .await?;
        let preview = ctx.preview(&id).await?;
        assert_eq!(
            preview["validation"]["valid"], true,
            "{}",
            preview["validation"]
        );
        ctx.commit(&id).await?;
        ids.push(id);
    }
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let (a, b, copy) = (&ids[0], &ids[1], &ids[2]);
    let context =
        json!({"import_id":copy,"additional_import_ids":[b,a,a],"purpose":"qa","scope":"multi"});
    let query =
        format!("reviews?import_id={a}&additional_import_ids={b},{copy}&purpose=qa&scope=multi");
    let draft = || knowledge_call(&ctx, "snapshots", Some(json!({"context":context})));
    let (_, list) = knowledge_call(&ctx, &query, None).await?;
    assert_eq!(list["total"], 2, "{list}");
    let sources = list["items"].as_array().unwrap();
    let find = |key: &str| sources.iter().find(|i| i["target"]["key"] == key).unwrap();
    let first = find("A");
    let second = find("B");
    assert_eq!(first["target"]["fact"], second["target"]["fact"]);
    assert_eq!(first["target"]["source_import"], a.as_str());
    assert_eq!(second["target"]["source_import"], b.as_str());
    let key = format!(
        "attribute_fact:{}",
        first["target"]["fact"].as_str().unwrap()
    );
    let policy = json!({"purpose":"qa","scope":"multi","required":[key],"signoff":"fixture only"});
    assert_eq!(
        knowledge_call(&ctx, "policies", Some(policy)).await?.0,
        StatusCode::OK
    );
    let mut approvals = Vec::new();
    for (source, batch) in [(first, a), (second, b)] {
        let (code,r)=knowledge_call(&ctx,"reviews",Some(json!({"context":context,"target_sha256":source["target_sha256"],"decision":"approved","reason":"fixture only"}))).await?;
        assert_eq!(code, StatusCode::OK, "{r}");
        assert_eq!(r["import_id"], batch.as_str());
        approvals.push(format!("reviews/{}/revoke", r["id"].as_str().unwrap()));
    }
    let (_, d) = draft().await?;
    assert_eq!(d["supported_objects"], 1, "{d}");
    let (code, ready) = snapshot_action(&ctx, &d, "publish").await?;
    assert_eq!(code, StatusCode::OK, "{ready}");
    let (_, old) = snapshot_action(&ctx, &ready, "replay").await?;
    assert_eq!(old["support"][&key].as_array().unwrap().len(), 2);
    assert_eq!(
        snapshot_action(&ctx, &ready, "validate").await?.0,
        StatusCode::OK
    );
    let (_, listed) = knowledge_call(&ctx, &query, None).await?;
    assert_eq!(listed["history"][0]["id"], ready["id"]);
    let (_, alone) = knowledge_call(
        &ctx,
        &format!("reviews?import_id={a}&purpose=qa&scope=multi"),
        None,
    )
    .await?;
    assert_eq!(alone["total"], 1);
    assert_eq!(alone["history"], json!([]));
    let mut bad = context.clone();
    bad["additional_import_ids"] = json!([Uuid::now_v7()]);
    assert_eq!(
        knowledge_call(&ctx, "snapshots", Some(json!({"context":bad})))
            .await?
            .0,
        StatusCode::CONFLICT
    );
    let revoke = |i: usize| {
        knowledge_call(
            &ctx,
            &approvals[i],
            Some(json!({"reason":"withdraw fixture"})),
        )
    };
    assert_eq!(revoke(1).await?.0, StatusCode::OK);
    assert_eq!(
        snapshot_action(&ctx, &ready, "validate").await?.0,
        StatusCode::CONFLICT
    );
    let (_, single) = draft().await?;
    let (status, next) = snapshot_action(&ctx, &single, "publish").await?;
    assert_eq!(status, StatusCode::OK, "{next}");
    assert_eq!(
        snapshot_action(&ctx, &next, "replay").await?.1["support"][&key],
        json!([first["target_sha256"]])
    );
    assert_eq!(revoke(0).await?.0, StatusCode::OK);
    let (_, empty) = draft().await?;
    assert_eq!(empty["supported_objects"], 0);
    assert_eq!(
        snapshot_action(&ctx, &empty, "publish").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(snapshot_action(&ctx, &ready, "replay").await?.1, old);
    eprintln!(
        "multi kb={} imports={ids:?} release={} remaining={} sources=2/1/0",
        ctx.kb, ready["id"], next["id"]
    );
    ctx.cleanup().await
}

#[tokio::test]
async fn knowledge_explicit_correction_replaces_source_without_inheriting_approval(
) -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let upload = |amount: f64| {
        ctx.upload("correction fixture",Some("mapped"),vec![("bundle.json".to_string(),serde_json::to_vec(&json!({
        "classes":[{"key":"product","label":"Product"}],
        "attributes":[{"key":"weight","label":"Weight","datatype":"number","domains":["product"]}],
        "entities":[{"name":"Test product","type_key":"product"}],
        "attribute_facts":[{"record_id":"W1","subject":"Test product","subject_type":"product","attribute":"weight","phrase":"Weight","value":amount,"evidence":{"locator":"sheet 1"}}]
    })).unwrap())])
    };
    let old = upload(120.0).await?;
    ctx.preview(&old).await?;
    ctx.commit(&old).await?;
    let new = upload(120.1).await?;
    let preview = ctx.preview(&new).await?;
    assert_eq!(
        preview["validation"]["issue_summary"]["by_code"]["record_key_conflict"], 1,
        "{preview}"
    );
    let mut correction: Value = sqlx::query_scalar(
        "SELECT raw FROM dataset_import_issues WHERE import_id=$1 AND code='record_key_conflict'",
    )
    .bind(new.parse::<Uuid>()?)
    .fetch_one(&ctx.pool)
    .await?;
    correction["actor_id"] = json!(Uuid::now_v7());
    correction["reason"] = json!("Restore source precision");
    let patch = |c: Value| {
        send_json(
            &ctx.app,
            Request::builder()
                .method("PATCH")
                .uri(format!(
                    "/api/v1/kbs/{}/dataset-imports/{new}/mapping",
                    ctx.kb
                ))
                .header(header::AUTHORIZATION, format!("Bearer {}", ctx.session))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"options":{"correction":c}}).to_string()))
                .unwrap(),
        )
    };
    assert_eq!(patch(correction.clone()).await?.0, StatusCode::FORBIDDEN);
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let context = |id: &str| json!({"import_id":id,"scope":"fixture","purpose":"qa"});
    let query = |id: &str| format!("reviews?import_id={id}&purpose=qa&scope=fixture");
    let (_, list) = knowledge_call(&ctx, &query(&old), None).await?;
    let item = &list["items"][0];
    let old_key = format!(
        "attribute_fact:{}",
        item["target"]["fact"].as_str().unwrap()
    );
    let (_, policy) = knowledge_call(
        &ctx,
        "policies",
        Some(
            json!({"purpose":"qa","scope":"fixture","required":[old_key],"signoff":"fixture only"}),
        ),
    )
    .await?;
    let approve = |id: &str, i: &Value| {
        knowledge_call(
            &ctx,
            "reviews",
            Some(
                json!({"context":context(id),"decision":"approved","target_sha256":i["target_sha256"],"reason":"fixture only"}),
            ),
        )
    };
    assert_eq!(approve(&old, item).await?.0, StatusCode::OK);
    let draft = |id: &str| knowledge_call(&ctx, "snapshots", Some(json!({"context":context(id)})));
    let (_, d) = draft(&old).await?;
    let (code, ready) = snapshot_action(&ctx, &d, "publish").await?;
    assert_eq!(code, StatusCode::OK, "{ready}");
    let (_, frozen) = snapshot_action(&ctx, &ready, "replay").await?;
    let mut invalid = correction.clone();
    invalid["reason"] = json!(" ");
    assert_eq!(patch(invalid).await?.0, StatusCode::UNPROCESSABLE_ENTITY);
    let (code, patched) = patch(correction.clone()).await?;
    assert_eq!(code, StatusCode::OK, "{patched}");
    assert_eq!(
        patched["import"]["options"]["correction"]["actor_id"],
        json!(ctx.user)
    );
    let preview = ctx.preview(&new).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]
    );
    assert_eq!(
        snapshot_action(&ctx, &ready, "validate").await?.0,
        StatusCode::OK
    );
    ctx.commit(&new).await?;
    assert_eq!(
        snapshot_action(&ctx, &ready, "validate").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(snapshot_action(&ctx, &ready, "replay").await?.1, frozen);
    let (_, retired) = knowledge_call(&ctx, &query(&old), None).await?;
    assert_eq!(retired["items"][0]["state"], "inactive", "{retired}");
    assert_eq!(draft(&old).await?.1["supported_objects"], 0);
    let (_, next) = knowledge_call(&ctx, &query(&new), None).await?;
    let current = &next["items"][0];
    assert_eq!(current["state"], "pending", "{next}");
    assert_eq!(current["target"]["value"]["value"], 120.1);
    assert_eq!(current["target"]["key"], "W1");
    assert_eq!(current["target"]["correction"]["previous_import_id"], old);
    assert_eq!(
        current["target"]["correction"]["previous_fact"],
        item["target"]["fact"]
    );
    assert_eq!(
        current["target"]["correction"]["previous_sha256"],
        item["target"]["content_sha256"]
    );
    assert_eq!(
        current["target"]["correction"]["reason"],
        correction["reason"]
    );
    assert_eq!(approve(&new, current).await?.0, StatusCode::OK);
    let (_, blocked) = draft(&new).await?;
    assert_eq!(blocked["warnings"][0]["code"], "critical_missing");
    let new_key = format!(
        "attribute_fact:{}",
        current["target"]["fact"].as_str().unwrap()
    );
    assert_eq!(knowledge_call(&ctx,"policies",Some(json!({"purpose":"qa","scope":"fixture","previous_id":policy["id"],"required":[new_key],"signoff":"updated fixture"}))).await?.0,StatusCode::OK);
    let (_, revised) = draft(&new).await?;
    let (code, release) = snapshot_action(&ctx, &revised, "publish").await?;
    assert_eq!(code, StatusCode::OK, "{release}");
    let duplicate = upload(120.1).await?;
    ctx.preview(&duplicate).await?;
    ctx.commit(&duplicate).await?;
    check_fact_inputs(&ctx, duplicate.parse()?, new.parse()?, 1).await?;
    assert_eq!(
        ctx.count(
            "SELECT count(*) FROM audit_events WHERE kb_id=$1 AND action='knowledge.correct'"
        )
        .await?,
        1
    );
    // Correct only the locator, keeping the same typed fact. Even when
    // activation fails at the last audit write the prior head must survive.
    let meta=ctx.upload("locator",Some("mapped"),vec![("bundle.json".into(),serde_json::to_vec(&json!({
        "classes":[{"key":"product","label":"Product"}],
        "attributes":[{"key":"weight","label":"Weight","datatype":"number","domains":["product"]}],
        "entities":[{"name":"Test product","type_key":"product"}],
        "attribute_facts":[{"record_id":"W1","subject":"Test product","subject_type":"product","attribute":"weight","phrase":"Weight","value":120.1,"evidence":{"locator":"sheet 2"}}]
    }))?)]).await?;
    ctx.preview(&meta).await?;
    let mut change: Value = sqlx::query_scalar(
        "SELECT raw FROM dataset_import_issues WHERE import_id=$1 AND code='record_key_conflict'",
    )
    .bind(meta.parse::<Uuid>()?)
    .fetch_one(&ctx.pool)
    .await?;
    change["actor_id"] = json!(ctx.user);
    change["reason"] = json!("Correct locator");
    let mut stale = change.clone();
    stale["previous_import_id"] = json!(old);
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        meta.parse()?,
        json!({"options":{"correction":stale}}),
    )
    .await?;
    assert!(ctx.preview(&meta).await.is_err());
    crate::dataset_import::patch_mapping(
        &ctx.state,
        ctx.kb,
        meta.parse()?,
        json!({"options":{"correction":change}}),
    )
    .await?;
    let preview = ctx.preview(&meta).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]
    );
    let guard = format!("correct_{}", ctx.kb.simple());
    sqlx::query(&format!("ALTER TABLE audit_events ADD CONSTRAINT {guard} CHECK (kb_id <> '{}' OR action <> 'knowledge.correct') NOT VALID",ctx.kb))
        .execute(&ctx.pool).await?;
    let failed = ctx.commit(&meta).await;
    sqlx::query(&format!("ALTER TABLE audit_events DROP CONSTRAINT {guard}"))
        .execute(&ctx.pool)
        .await?;
    assert!(failed.is_err());
    assert_eq!(ctx.count("SELECT count(*) FROM dataset_import_record_map WHERE kb_id=$1 AND record_key='W1' AND NOT current_version AND corrected_at IS NULL AND previous_import_id IS NOT NULL").await?,1);
    assert_eq!(
        snapshot_action(&ctx, &release, "validate").await?.0,
        StatusCode::OK
    );
    let job_id: i64 = sqlx::query_scalar("SELECT job_id FROM dataset_imports WHERE id=$1")
        .bind(meta.parse::<Uuid>()?)
        .fetch_one(&ctx.pool)
        .await?;
    let job = ontonexus_store::jobs::Job {
        id: job_id,
        kind: "dataset_import_run".into(),
        payload: json!({"kb_id":ctx.kb,"import_id":meta}),
        attempts: 2,
        max_attempts: 3,
        locked_at: chrono::Utc::now(),
    };
    crate::dataset_import::run_commit_job(&ctx.state, &job, ctx.kb, meta.parse()?).await?;
    let (_, updated) = knowledge_call(&ctx, &query(&meta), None).await?;
    let latest = &updated["items"][0];
    assert_eq!(latest["state"], "pending", "{updated}");
    assert_eq!(latest["target"]["fact"], current["target"]["fact"]);
    assert_eq!(latest["target"]["correction"]["previous_import_id"], new);
    assert_eq!(latest["target"]["source_evidence"][0]["locator"], "sheet 2");
    assert_eq!(
        snapshot_action(&ctx, &release, "validate").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(draft(&duplicate).await?.1["supported_objects"], 0);
    eprintln!("locator-only correction {meta}: stale parent blocked, failed audit rolled back, retry pending");
    eprintln!("correction kb={} original={old} new={new} old_release={} new_release={} historical replay retained",ctx.kb,ready["id"],release["id"]);
    ctx.cleanup().await
}

#[tokio::test]
async fn knowledge_relation_correction_rechecks_authority_and_parent() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let upload = |destination: &str| {
        ctx.upload("delivery routes",Some("mapped"),vec![("bundle.json".into(),serde_json::to_vec(&json!({
        "classes":[{"key":"route","label":"Route"},{"key":"depot","label":"Depot"}],
        "relations":[{"key":"ends_at","label":"Destination","kind":"relation","temporal":"state","domains":["route"],"ranges":["depot"]}],
        "relation_facts":[{"record_id":"ROUTE-1","subject":"Route 9","subject_type":"route","predicate":"ends_at","phrase":"Destination","object":destination,"object_type":"depot","marks":"start","when":"2020-01-01"}]
    })).unwrap())])
    };
    sqlx::query("UPDATE kb_members SET role='admin' WHERE kb_id=$1 AND user_id=$2")
        .bind(ctx.kb)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let original = upload("North").await?;
    ctx.preview(&original).await?;
    ctx.commit(&original).await?;
    let mut proposals = Vec::new();
    for name in ["East", "West", "South"] {
        let id = upload(name).await?;
        ctx.preview(&id).await?;
        let mut change:Value=sqlx::query_scalar("SELECT raw FROM dataset_import_issues WHERE import_id=$1 AND code='record_key_conflict'")
            .bind(id.parse::<Uuid>()?).fetch_one(&ctx.pool).await?;
        change["actor_id"] = json!(ctx.user);
        change["reason"] = json!("Correct destination");
        crate::dataset_import::patch_mapping(
            &ctx.state,
            ctx.kb,
            id.parse()?,
            json!({"options":{"correction":change}}),
        )
        .await?;
        let preview = ctx.preview(&id).await?;
        assert_eq!(
            preview["validation"]["valid"], true,
            "{}",
            preview["validation"]
        );
        proposals.push(id);
    }
    // Run the worker after the proposing admin lost permission.
    sqlx::query("UPDATE kb_members SET role='editor' WHERE kb_id=$1 AND user_id=$2")
        .bind(ctx.kb)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    assert!(ctx.commit(&proposals[0]).await.is_err());
    assert_eq!(ctx.count("SELECT count(*) FROM dataset_import_record_map WHERE kb_id=$1 AND record_key='ROUTE-1'").await?,1);
    let head = || {
        sqlx::query_scalar::<_,Uuid>("SELECT import_id FROM dataset_import_record_map WHERE kb_id=$1 AND record_key='ROUTE-1' AND current_version")
        .bind(ctx.kb).fetch_one(&ctx.pool)
    };
    assert_eq!(head().await?, original.parse::<Uuid>()?);
    sqlx::query("UPDATE kb_members SET role='admin' WHERE kb_id=$1 AND user_id=$2")
        .bind(ctx.kb)
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    ctx.commit(&proposals[1]).await?;
    assert!(ctx.commit(&proposals[2]).await.is_err());
    assert_eq!(head().await?, proposals[1].parse::<Uuid>()?);
    let (_, list) = knowledge_call(
        &ctx,
        &format!(
            "reviews?import_id={original}&additional_import_ids={}&scope=routes&purpose=qa",
            proposals[1]
        ),
        None,
    )
    .await?;
    assert_eq!(list["total"], 2, "{list}");
    for (name, state) in [("North", "inactive"), ("West", "pending")] {
        let item = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["target"]["object_name"] == name)
            .unwrap();
        assert_eq!(item["state"], state);
    }
    assert_eq!(
        ctx.count(
            "SELECT count(*) FROM audit_events WHERE kb_id=$1 AND action='knowledge.correct'"
        )
        .await?,
        1
    );
    eprintln!("route correction kb={} original={original} winner={} permission loss and stale proposal blocked",ctx.kb,proposals[1]);
    ctx.cleanup().await
}

#[tokio::test]
async fn knowledge_document_push_and_batch_share_only_the_fact() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let bundle = json!({
        "classes":[{"key":"food","label":"食物"}],
        "attributes":[{"key":"taste","label":"味道","datatype":"text","domains":["food"]}],
        "entities":[{"name":"苹果","type_key":"food"}],
        "attribute_facts":[{"record_id":"A","subject":"苹果","subject_type":"food",
            "attribute":"taste","phrase":"味道","value":"甜","evidence":{"locator":"A"}}]
    });
    let batch = ctx
        .upload(
            "fruit",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec(&bundle)?)],
        )
        .await?;
    ctx.preview(&batch).await?;
    ctx.commit(&batch).await?;
    assert_eq!(
        knowledge_call(&ctx, "documents", None).await?.0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let (_, empty) = knowledge_call(&ctx, "documents", None).await?;
    assert_eq!(empty["total"], 0, "{empty}");
    let source = Uuid::now_v7();
    let token = Uuid::now_v7().to_string();
    sqlx::query("INSERT INTO sources(id,kb_id,kind,name,ingest_token) VALUES($1,$2,'statements','fixture',$3)")
        .bind(source).bind(ctx.kb).bind(&token).execute(&ctx.pool).await?;
    let payload = json!({"external_id":"apple","e":[["苹果","食物",true]],
        "s":[[null,"苹果","味道",null,"甜",{},null,null]],"n":[]});
    let (code, response) = send_json(
        &ctx.app,
        Request::post(format!("/api/v1/sources/{source}/statements"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(payload.to_string()))?,
    )
    .await?;
    assert_eq!(code, StatusCode::OK, "{response}");
    let doc =
        ontonexus_store::documents::find_by_external_key(&ctx.pool, source, "statements:apple")
            .await?
            .unwrap()
            .id;
    crate::pipeline::process_document(&ctx.state, doc).await?;
    crate::extraction::extract_document(
        &ctx.state,
        doc,
        ontonexus_core::models::Proposer {
            user_id: None,
            token_id: None,
        },
    )
    .await?;
    align_fruit_fixture(&ctx, doc).await?;
    let (_, docs) = knowledge_call(&ctx, "documents", None).await?;
    assert_eq!(docs["documents"][0]["id"], json!(doc), "{docs}");
    let query = format!("reviews?document_ids={doc},{doc}&purpose=qa&scope=fruit");
    let (_, one) = knowledge_call(&ctx, &query, None).await?;
    assert_eq!(one["total"], 1, "{one}");
    let (_, mixed) = knowledge_call(&ctx, &format!("{query}&import_id={batch}"), None).await?;
    assert_eq!(mixed["total"], 2, "{mixed}");
    let item = &one["items"][0];
    let target = &item["target"];
    assert_eq!(target["source_kind"], "statements");
    let key = format!("attribute_fact:{}", target["fact"].as_str().unwrap());
    let original = mixed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["target"]["source_import"] == batch)
        .unwrap();
    assert_eq!(target["fact"], original["target"]["fact"]);
    for id in [
        original["target"]["document"].clone(),
        json!(Uuid::now_v7()),
    ] {
        assert_eq!(
            knowledge_call(
                &ctx,
                &format!(
                    "reviews?document_ids={doc},{}&purpose=qa&scope=fruit",
                    id.as_str().unwrap()
                ),
                None
            )
            .await?
            .0,
            StatusCode::CONFLICT
        );
    }
    let (code,approved)=knowledge_call(&ctx,"reviews",Some(json!({"context":mixed["context"],"target_sha256":item["target_sha256"],"decision":"approved","reason":"fixture"}))).await?;
    assert_eq!(code, StatusCode::OK, "{approved}");
    assert!(approved["import_id"].is_null());
    let policy = json!({"purpose":"qa","scope":"fruit","required":[key],"signoff":"fixture only"});
    assert_eq!(
        knowledge_call(&ctx, "policies", Some(policy)).await?.0,
        StatusCode::OK
    );
    let (_, draft) =
        knowledge_call(&ctx, "snapshots", Some(json!({"context":one["context"]}))).await?;
    let (code, ready) = snapshot_action(&ctx, &draft, "publish").await?;
    assert_eq!(code, StatusCode::OK, "{ready}");
    assert_eq!(
        snapshot_action(&ctx, &ready, "validate").await?.0,
        StatusCode::OK
    );
    let (_, old) = snapshot_action(&ctx, &ready, "replay").await?;
    let upload = extract_fruit_fixture(&ctx).await?;
    align_fruit_fixture(&ctx, upload).await?;
    let all_query =
        format!("reviews?document_ids={upload},{doc}&import_id={batch}&purpose=qa&scope=fruit");
    let (_, all) = knowledge_call(&ctx, &all_query, None).await?;
    assert_eq!(all["total"], 3, "{all}");
    let items = all["items"].as_array().unwrap();
    assert!(items.iter().all(|i| i["target"]["fact"] == target["fact"]));
    let paper = items
        .iter()
        .find(|i| i["target"]["document"] == json!(upload))
        .unwrap();
    assert_eq!(paper["target"]["source_kind"], "upload");
    assert_eq!(paper["state"], "pending");
    assert_eq!(items.iter().filter(|i| i["state"] == "approved").count(), 1);
    let (code,_)=knowledge_call(&ctx,"reviews",Some(json!({"context":all["context"],"target_sha256":paper["target_sha256"],"decision":"approved","reason":"fixture"}))).await?;
    assert_eq!(code, StatusCode::OK);
    let (_, combined) =
        knowledge_call(&ctx, "snapshots", Some(json!({"context":all["context"]}))).await?;
    let (code, sealed) = snapshot_action(&ctx, &combined, "publish").await?;
    assert_eq!(code, StatusCode::OK, "{sealed}");
    let (_, combined_history) = snapshot_action(&ctx, &sealed, "replay").await?;
    assert_eq!(
        combined_history["support"][&key].as_array().unwrap().len(),
        2
    );
    sqlx::query("UPDATE documents SET missing_since=now() WHERE id=$1")
        .bind(upload)
        .execute(&ctx.pool)
        .await?;
    assert_eq!(
        snapshot_action(&ctx, &sealed, "validate").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        snapshot_action(&ctx, &ready, "validate").await?.0,
        StatusCode::OK
    );
    sqlx::query("UPDATE chunks SET text=text||' ' WHERE document_id=$1")
        .bind(doc)
        .execute(&ctx.pool)
        .await?;
    let (_, changed) = knowledge_call(&ctx, &query, None).await?;
    assert_eq!(changed["items"][0]["state"], "pending");
    assert_eq!(
        snapshot_action(&ctx, &ready, "validate").await?.0,
        StatusCode::CONFLICT
    );
    sqlx::query("UPDATE documents SET deleted_at=now() WHERE id=$1")
        .bind(doc)
        .execute(&ctx.pool)
        .await?;
    assert_eq!(
        knowledge_call(&ctx, &query, None).await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(snapshot_action(&ctx, &ready, "replay").await?.1, old);
    assert_eq!(
        knowledge_call(
            &ctx,
            &format!("reviews/{}/revoke", approved["id"].as_str().unwrap()),
            Some(json!({"reason":"fixture"}))
        )
        .await?
        .0,
        StatusCode::OK
    );
    ctx.cleanup().await
}

async fn align_fruit_fixture(ctx: &Ctx, doc: Uuid) -> anyhow::Result<()> {
    let (incoming, canonical): (Uuid, Uuid) = sqlx::query_as(
        "SELECT st.subject_id,a.subject_id
        FROM fact_evidence fe JOIN facts st ON st.id=fe.fact_id AND st.layer='open'
        JOIN dataset_import_fact_inputs i ON i.kb_id=st.kb_id JOIN facts a ON a.id=i.fact_id
        WHERE fe.document_id=$1",
    )
    .bind(doc)
    .fetch_one(&ctx.pool)
    .await?;
    if incoming != canonical {
        ontonexus_store::resolution::merge_entities(
            &ctx.pool,
            ctx.kb,
            incoming,
            canonical,
            Some(ctx.user),
            "fixture",
        )
        .await?;
    }
    ontonexus_store::materialize::materialize(&ctx.pool, ctx.kb).await?;
    Ok(())
}

// Exercise the real plain-text ingestion and extraction pipeline with a local scripted response.
async fn extract_fruit_fixture(ctx: &Ctx) -> anyhow::Result<Uuid> {
    let text = "苹果的味道是甜。";
    let sha = ontonexus_ingest::structured::canonical::sha256_hex(text.as_bytes());
    ctx.state.blob.put(&sha, text.as_bytes()).await?;
    let doc = ontonexus_store::documents::create_with_version_and_processing(
        &ctx.pool,
        ctx.kb,
        "fruit.txt",
        "text/plain",
        text.len() as i64,
        &sha,
        None,
        None,
        None,
    )
    .await?
    .id;
    crate::pipeline::process_document(&ctx.state, doc).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let router=Router::new().route("/chat/completions",any(||async {
        let output=json!({"e":[["苹果","食物",true]],"s":[["苹果的味道是甜。","苹果","味道",null,"甜",{},null,null]],"n":[]});
        let frame=json!({"choices":[{"delta":{"content":output.to_string()}}]});
        let done=json!({"choices":[{"delta":{},"finish_reason":"stop"}]});
        ([("content-type","text/event-stream")],format!("data: {frame}\n\ndata: {done}\n\ndata: [DONE]\n\n"))
    }));
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    ontonexus_store::settings::upsert(
        &ctx.pool,
        ctx.ws,
        Some(&endpoint),
        None,
        Some("scripted"),
        None,
        None,
        None,
        None,
    )
    .await?;
    let result = crate::extraction::extract_document(
        &ctx.state,
        doc,
        ontonexus_core::models::Proposer {
            user_id: None,
            token_id: None,
        },
    )
    .await;
    task.abort();
    result?;
    Ok(doc)
}

#[tokio::test]
async fn knowledge_simulation_conflict_ruling_and_withdrawal() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let sim: Value = serde_json::from_str(include_str!(
        "../../../scripts/bench/fixtures/fib01-simulation.json"
    ))?;
    assert_eq!(sim["simulation_only"], true);
    let mut ids = Vec::new();
    for r in sim["rows"].as_array().unwrap() {
        // Preserve the source's own field name before mapping to the shared predicate.
        let phrase = match r[0].as_str().unwrap() {
            "NZ-L1026" => "FIBTG",
            "AU-F001905" => "Total dietary fibre",
            _ => "Fiber, total dietary",
        };
        let bundle = json!({
            "classes":[{"key":"food","label":"食物"}],
            "attributes":[{"key":"fiber_g","label":"纤维","datatype":"number","unit":sim["unit"],"domains":["food"]}],
            "entities":[{"name":r[1],"type_key":"food"}],
            "attribute_facts":[{"record_id":r[0],"subject":r[1],"subject_type":"food","attribute":"fiber_g",
                "phrase":phrase,"value":r[2],"evidence":{"source_name":r[3],"locator":r[4],"source_url":r[5]}}]
        });
        let id = ctx
            .upload(
                r[0].as_str().unwrap(),
                Some("mapped"),
                vec![("bundle.json".into(), serde_json::to_vec(&bundle)?)],
            )
            .await?;
        let preview = ctx.preview(&id).await?;
        assert_eq!(
            preview["validation"]["valid"], true,
            "{}",
            preview["validation"]
        );
        ctx.commit(&id).await?;
        ids.push(id);
    }
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let query = format!(
        "reviews?import_id={}&additional_import_ids={}&purpose={}&scope={}",
        ids[0],
        ids[1..].join(","),
        sim["purpose"].as_str().unwrap(),
        sim["scope"].as_str().unwrap()
    );
    let (_, list) = knowledge_call(&ctx, &query, None).await?;
    assert_eq!(list["total"], 4, "{list}");
    let context = &list["context"];
    let item = |name: &str| {
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["target"]["key"] == name)
            .unwrap()
    };
    let key = format!(
        "attribute_fact:{}",
        item(sim["required_test_record"].as_str().unwrap())["target"]["fact"]
            .as_str()
            .unwrap()
    );
    let mut policy =
        json!({"purpose":"qa","scope":sim["scope"],"signoff":sim["signoff"],"required":[key]});
    assert!(!knowledge_call(&ctx, "policies", Some(policy.clone()))
        .await?
        .0
        .is_success());
    policy["purpose"] = sim["purpose"].clone();
    assert_eq!(
        knowledge_call(&ctx, "policies", Some(policy)).await?.0,
        StatusCode::OK
    );
    let draft = || knowledge_call(&ctx, "snapshots", Some(json!({"context":context})));
    let decide = |name: &str, decision: &str, previous: Value| {
        knowledge_call(
            &ctx,
            "reviews",
            Some(json!({
                "context":context,"target_sha256":item(name)["target_sha256"],"decision":decision,
                "previous_id":previous,"reason":format!("{} {name} {decision} - isolated fixture",sim["signoff"])
            })),
        )
    };
    let mut reviews = Vec::new();
    for name in ["US-327046", "NZ-L1026", "US-747447", "AU-F001905"] {
        let (status, review) = decide(name, "approved", Value::Null).await?;
        assert_eq!(status, StatusCode::OK, "{review}");
        reviews.push(review["id"].clone());
    }
    let (_, blocked) = draft().await?;
    let (_, original) = snapshot_action(&ctx, &blocked, "replay").await?;
    let clash = original["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "knowledge_conflict")
        .unwrap();
    assert_eq!(clash["sources"].as_array().unwrap().len(), 2);
    assert_eq!(blocked["excluded_sources"], 2);
    assert_eq!(
        snapshot_action(&ctx, &blocked, "publish").await?.0,
        StatusCode::CONFLICT
    );
    let (code, _) = decide("AU-F001905", "rejected", reviews[3].clone()).await?;
    assert_eq!(code, StatusCode::OK);
    let mut counts = Vec::new();
    for step in 0..3 {
        if step > 0 {
            let path = format!("reviews/{}/revoke", reviews[step - 1].as_str().unwrap());
            assert_eq!(
                knowledge_call(&ctx, &path, Some(json!({"reason":"SIMULATION:withdraw"})))
                    .await?
                    .0,
                StatusCode::OK
            );
        }
        let (_, d) = draft().await?;
        let (_, frozen) = snapshot_action(&ctx, &d, "replay").await?;
        let count = frozen["support"][&key].as_array().map_or(0, Vec::len);
        counts.push(count);
        let warnings = d["warnings"].as_array().unwrap();
        assert!(warnings.iter().all(|w| w["code"] != "knowledge_conflict"));
        assert_eq!(warnings.len(), if step == 2 { 2 } else { 1 });
        assert_eq!(warnings[0]["code"], "simulation_only");
        if step == 2 {
            assert_eq!(warnings[1]["code"], "critical_unapproved");
        }
        assert_eq!(
            snapshot_action(&ctx, &d, "publish").await?.0,
            StatusCode::CONFLICT
        );
        eprintln!(
            "SIMULATION ONLY kb={} draft={} hash={} support={count} warnings={} publish=409",
            ctx.kb, d["id"], d["snapshot_sha256"], d["warnings"]
        );
    }
    assert_eq!(json!(counts), sim["expected_support_counts"]);
    assert_eq!(snapshot_action(&ctx, &blocked, "replay").await?.1, original);
    let (_, normal) = knowledge_call(&ctx, &query.replace("SIMULATION:FIB-01", "qa"), None).await?;
    assert!(normal["policy"].is_null());
    assert!(normal["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["state"] == "pending"));
    assert_eq!(
        json!(
            ctx.count("SELECT count(*) FROM knowledge_snapshots WHERE kb_id=$1 AND status='ready'")
                .await?
        ),
        sim["expected_ready_count"]
    );
    eprintln!(
        "SIMULATION ONLY batches={ids:?} conflict_draft={} conflict={} ready=0",
        blocked["id"], clash
    );
    ctx.cleanup().await
}

#[tokio::test]
async fn knowledge_sodium_trace_uses_only_released_inputs() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/kangyang/dataset");
    let cases = [
        (
            "奶油奶酪",
            "ATTR-FOOD-00151",
            "KY-DIET-000834",
            368,
            "not_triggered",
        ),
        ("杂粮面包", "ATTR-FOOD-00249", "KY-DIET-001462", 400, "hit"),
        ("全麦面包", "ATTR-FOOD-00039", "KY-DIET-001461", 408, "hit"),
    ];
    let mut files = Vec::new();
    for name in ["ontology.json", "entities.json"] {
        files.push((name.to_owned(), std::fs::read(dir.join(name))?));
    }
    for (file, key) in [
        ("knowledge_atoms.jsonl", "knowledge_id"),
        ("entity_attributes.jsonl", "attribute_id"),
    ] {
        let mut subset = Vec::new();
        for line in std::fs::read_to_string(dir.join(file))?.split_inclusive('\n') {
            let row: Value = serde_json::from_str(line)?;
            if cases
                .iter()
                .any(|(_, a, k, ..)| row[key] == *a || row[key] == *k)
            {
                assert_eq!(row["review_status"], "pending");
                subset.extend_from_slice(line.as_bytes());
            }
        }
        files.push((file.into(), subset));
    }
    let mut rules: Value =
        serde_json::from_slice(&std::fs::read(dir.join("business_rules.json"))?)?;
    let defs = rules["rule_defs"].as_array_mut().unwrap();
    defs.retain(|r| r["rule_key"] == "high_sodium_advice");
    assert_eq!(defs[0]["review_status"], "pending");
    defs[0]["expected_matches"] = json!(2);
    files.push(("business_rules.json".into(), serde_json::to_vec(&rules)?));
    let id = ctx.upload("Na-01", Some("bundle"), files).await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]
    );
    ctx.commit(&id).await?;
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let c = json!({"import_id":id,"purpose":"engineering","scope":"Na-01"});
    let (_, list) = knowledge_call(
        &ctx,
        &format!("reviews?import_id={id}&purpose=engineering&scope=Na-01"),
        None,
    )
    .await?;
    assert_eq!(list["total"], 7, "{list}");
    let mut required = vec![];
    let mut rule_review = Value::Null;
    let mut versions = std::collections::HashMap::new();
    for i in list["items"].as_array().unwrap() {
        let t = &i["target"];
        if t["kind"] == "relation_fact" {
            continue;
        }
        let (code,approval)=knowledge_call(&ctx,"reviews",Some(json!({"context":c,"decision":"approved","target_sha256":i["target_sha256"],"reason":"isolated engineering fixture only"}))).await?;
        assert_eq!(code, StatusCode::OK, "{approval}");
        if t["kind"] == "rule" {
            rule_review = approval["id"].clone();
            required.push(format!("rule:{}", t["rule"].as_str().unwrap()));
        } else {
            required.push(format!("attribute_fact:{}", t["fact"].as_str().unwrap()));
            versions.insert(t["key"].as_str().unwrap(), i["target_sha256"].clone());
        }
    }
    let (code,p)=knowledge_call(&ctx,"policies",Some(json!({"purpose":"engineering","scope":"Na-01","required":required,"signoff":"isolated engineering fixture only"}))).await?;
    assert_eq!(code, StatusCode::OK, "{p}");
    let (_, draft) = knowledge_call(&ctx, "snapshots", Some(json!({"context":c}))).await?;
    assert_eq!(
        snapshot_action(&ctx, &draft, "rule-trace").await?.0,
        StatusCode::CONFLICT
    );
    let (code, ready) = snapshot_action(&ctx, &draft, "publish").await?;
    assert_eq!(code, StatusCode::OK, "{draft} {ready}");
    let path = format!("snapshots/{}/rule-trace", ready["id"].as_str().unwrap());
    assert!(knowledge_call(&ctx, &path, None).await?.1.is_null());
    assert_eq!(
        knowledge_call(&ctx, &path, Some(json!({"snapshot_sha256":"wrong"})))
            .await?
            .0,
        StatusCode::CONFLICT
    );
    let subject: Uuid = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["target"]["kind"] == "attribute_fact")
        .unwrap()["target"]["subject"]
        .as_str()
        .unwrap()
        .parse()?;
    let ty: Uuid = sqlx::query_scalar("SELECT type_id FROM entities WHERE id=$1")
        .bind(subject)
        .fetch_one(&ctx.pool)
        .await?;
    sqlx::query("UPDATE entities SET type_id=(SELECT id FROM entity_types WHERE kb_id=$1 AND id<>$2 LIMIT 1) WHERE id=$3")
        .bind(ctx.kb).bind(ty).bind(subject).execute(&ctx.pool).await?;
    assert_eq!(
        snapshot_action(&ctx, &ready, "rule-trace").await?.0,
        StatusCode::CONFLICT
    );
    assert!(knowledge_call(&ctx, &path, None).await?.1.is_null());
    sqlx::query("UPDATE entities SET type_id=$1 WHERE id=$2")
        .bind(ty)
        .bind(subject)
        .execute(&ctx.pool)
        .await?;
    let (code, trace) = snapshot_action(&ctx, &ready, "rule-trace").await?;
    assert_eq!(code, StatusCode::OK, "{trace}");
    eprintln!("Na-01 import={id} trace={trace}");
    let result = &trace["result"];
    assert_eq!(result["allowed"], json!([]));
    assert_eq!(result["skipped"], json!([]));
    let rows = result["items"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for (name, key, atom, value, status) in cases {
        let row = rows.iter().find(|r| r["name"] == name).unwrap();
        assert_eq!(row["verdict"], "needs_review");
        let check = &row["checks"][0];
        assert_eq!(check["status"], status);
        assert_eq!(check["value"].as_f64(), Some(value as f64));
        assert_eq!(check["unit"], "mg/100g");
        assert_eq!(check["sources"], json!([versions[key]]));
        assert_eq!(check["record_key"], key);
        assert_eq!(check["evidence"][0]["knowledge_id"], atom);
        assert_eq!(
            check["premises"],
            if status == "hit" {
                json!([check["fact"]])
            } else {
                json!([])
            }
        );
    }
    assert_eq!(snapshot_action(&ctx, &ready, "rule-trace").await?.1, trace);
    assert_eq!(
        ctx.count("SELECT count(*) FROM knowledge_rule_traces WHERE kb_id=$1")
            .await?,
        1
    );
    assert_eq!(
        knowledge_call(
            &ctx,
            &format!("reviews/{}/revoke", rule_review.as_str().unwrap()),
            Some(json!({"reason":"fixture withdrawal"}))
        )
        .await?
        .0,
        StatusCode::OK
    );
    assert_eq!(
        snapshot_action(&ctx, &ready, "rule-trace").await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(knowledge_call(&ctx, &path, None).await?.1, trace);
    ctx.cleanup().await
}

#[tokio::test]
async fn knowledge_mixed_numeric_candidates() -> anyhow::Result<()> {
    let Some(ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let mut facts = vec![];
    for (name, score, risk) in [
        ("item-A", Some(95), 1),
        ("item-B", None, 9),
        ("item-C", None, 2),
        ("item-D", Some(80), 3),
        ("item-E", Some(60), 2),
    ] {
        for (field, value) in [("score", score), ("risk", Some(risk))] {
            if let Some(v) = value {
                facts.push(json!({"record_id":format!("{name}-{field}"),"subject":name,"subject_type":"product","attribute":field,"value":v,"phrase":field}));
            }
        }
    }
    let bundle = json!({
        "classes":[{"key":"product","label":"Product"}],
        "attributes":[{"key":"score","label":"Score","datatype":"number","unit":"pt","domains":["product"]},
            {"key":"risk","label":"Risk","datatype":"number","unit":"pt","domains":["product"]},
            {"key":"tag","label":"Tag","datatype":"text","domains":["product"]}],
        "entities":(["item-A","item-B","item-C","item-D","item-E"].map(|name|json!({"name":name,"type_key":"product"}))),
        "attribute_facts":facts,
        "business_rules":[
            {"rule_key":"X1","name":"Eligibility","subject_type":"product","conditions":[
                {"group":0,"predicate":"score","op":"gte","operand":80},
                {"group":0,"predicate":"risk","op":"lte","operand":3},
                {"group":1,"predicate":"score","op":"gte","operand":90}],
             "conclusion":{"kind":"attribute","predicate":"tag","value":"eligible"}},
            {"rule_key":"X2","name":"Stop","subject_type":"product","conditions":[
                {"group":0,"predicate":"risk","op":"gte","operand":9}],
             "conclusion":{"kind":"attribute","predicate":"tag","value":"stop"}}]
    });
    let id = ctx
        .upload(
            "mixed",
            Some("mapped"),
            vec![("bundle.json".into(), serde_json::to_vec(&bundle)?)],
        )
        .await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]
    );
    ctx.commit(&id).await?;
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let c = json!({"import_id":id,"purpose":"engineering","scope":"mixed"});
    let (_, list) = knowledge_call(
        &ctx,
        &format!("reviews?import_id={id}&purpose=engineering&scope=mixed"),
        None,
    )
    .await?;
    assert_eq!(list["total"], 10, "{list}");
    let mut required = vec![];
    let mut units = json!({});
    let mut effects = json!({});
    for item in list["items"].as_array().unwrap() {
        let t = &item["target"];
        let sha = item["target_sha256"].as_str().unwrap();
        let (code,res)=knowledge_call(&ctx,"reviews",Some(json!({"context":c,"decision":"approved","target_sha256":sha,"reason":"isolated mixed fixture"}))).await?;
        assert_eq!(code, StatusCode::OK, "{res}");
        if t["kind"] == "rule" {
            required.push(format!("rule:{}", t["rule"].as_str().unwrap()));
            effects[sha] = match t["name"].as_str().unwrap() {
                "Eligibility" => json!("support"),
                "Stop" => json!("prohibit"),
                _ => unreachable!(),
            };
        } else {
            required.push(format!("attribute_fact:{}", t["fact"].as_str().unwrap()));
            units[t["predicate"].as_str().unwrap()] = json!("pt");
        }
    }
    let mut policy = json!({"purpose":"engineering","scope":"mixed","required":required,"signoff":"isolated fixture",
        "decision":{"schema":"numeric.v1","effects":effects,"units":units}});
    let mut bad = policy.clone();
    bad["decision"]["schema"] = json!("unknown");
    assert!(!knowledge_call(&ctx, "policies", Some(bad))
        .await?
        .0
        .is_success());
    let (code, p) = knowledge_call(&ctx, "policies", Some(policy.clone())).await?;
    assert_eq!(code, StatusCode::OK, "{p}");
    let (_, draft) = knowledge_call(&ctx, "snapshots", Some(json!({"context":c}))).await?;
    let (code, ready) = snapshot_action(&ctx, &draft, "publish").await?;
    assert_eq!(code, StatusCode::OK, "{draft} {ready}");
    let (code, trace) = snapshot_action(&ctx, &ready, "rule-trace").await?;
    assert_eq!(code, StatusCode::OK, "{trace}");
    eprintln!("mixed import={id} trace={trace}");
    let result = &trace["result"];
    let rows = result["items"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(result["allowed"].as_array().unwrap().len(), 2);
    for (name, verdict) in [
        ("item-A", "allow"),
        ("item-B", "exclude"),
        ("item-C", "needs_data"),
        ("item-D", "allow"),
        ("item-E", "needs_review"),
    ] {
        let row = rows.iter().find(|r| r["name"] == name).unwrap();
        assert_eq!(row["verdict"], verdict, "{row}");
        assert_eq!(
            result["allowed"]
                .as_array()
                .unwrap()
                .contains(&row["subject"]),
            verdict == "allow"
        );
        assert_eq!(row["effect"].is_null(), verdict != "allow");
        let checks = row["checks"].as_array().unwrap();
        assert_eq!(checks.len(), 2);
        let x1 = checks.iter().find(|r| r["role"] == "support").unwrap();
        let x2 = checks.iter().find(|r| r["role"] == "prohibit").unwrap();
        if name == "item-A" {
            assert_eq!(x1["proofs"].as_array().unwrap().len(), 2);
        }
        if name == "item-B" {
            assert_eq!(x1["status"], "missing");
            assert_eq!(x2["status"], "hit");
        }
        if name == "item-D" {
            assert_eq!(x1["premises"].as_array().unwrap().len(), 2);
        }
    }
    policy["previous_id"] = p["id"].clone();
    for unit in policy["decision"]["units"]
        .as_object_mut()
        .unwrap()
        .values_mut()
    {
        *unit = json!("kg");
    }
    let (code, next) = knowledge_call(&ctx, "policies", Some(policy.clone())).await?;
    assert_eq!(code, StatusCode::OK, "{next}");
    assert_eq!(
        snapshot_action(&ctx, &ready, "rule-trace").await?.0,
        StatusCode::CONFLICT
    );
    let path = format!("snapshots/{}/rule-trace", ready["id"].as_str().unwrap());
    assert_eq!(knowledge_call(&ctx, &path, None).await?.1, trace);
    let (_, draft) = knowledge_call(&ctx, "snapshots", Some(json!({"context":c}))).await?;
    let (_, new) = snapshot_action(&ctx, &draft, "publish").await?;
    let (_, new_trace) = snapshot_action(&ctx, &new, "rule-trace").await?;
    assert_eq!(new_trace["result"]["allowed"], json!([]));
    assert!(new_trace["result"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["verdict"] == "needs_data"));
    policy["previous_id"] = next["id"].clone();
    let map = policy["decision"]["effects"].as_object_mut().unwrap();
    let key = map.keys().next().unwrap().clone();
    map.remove(&key);
    assert_eq!(
        knowledge_call(&ctx, "policies", Some(policy)).await?.0,
        StatusCode::OK
    );
    let (_, draft) = knowledge_call(&ctx, "snapshots", Some(json!({"context":c}))).await?;
    assert_eq!(
        snapshot_action(&ctx, &draft, "publish").await?.0,
        StatusCode::CONFLICT
    );
    ctx.cleanup().await
}

// The two thresholds come from the demo rules. Combining them is a test of
// the review queue, never an instruction to an individual.
#[tokio::test]
async fn knowledge_double_nutrient_review_and_rollback() -> anyhow::Result<()> {
    let Some(mut ctx) = Ctx::new().await? else {
        return Ok(());
    };
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/kangyang/dataset");
    let cases = [
        ("番茄酱罐头", "2685579", 417, 356, true),
        ("杂粮面包", "2758995", 400, 198, false),
        ("西兰花", "747447", 36, 303, false),
        ("梨", "746773", 7, 87, false),
    ];
    let mut files = Vec::new();
    for name in ["ontology.json", "entities.json"] {
        files.push((name.to_string(), std::fs::read(dir.join(name))?));
    }
    let mut keys = std::collections::BTreeMap::new();
    let mut attrs = Vec::new();
    for line in std::fs::read_to_string(dir.join("entity_attributes.jsonl"))?.split_inclusive('\n')
    {
        let r: Value = serde_json::from_str(line)?;
        let Some((_, fdc, na, k, _)) = cases.iter().find(|c| r["subject"] == c.0) else {
            continue;
        };
        let expected = match r["attribute_key"].as_str() {
            Some("sodium_mg") => na,
            Some("potassium_mg") => k,
            _ => continue,
        };
        assert_eq!(r["review_status"], "pending");
        assert_eq!(r["unit"], "mg/100g");
        assert_eq!(r["value"].as_f64(), Some(*expected as f64));
        assert_eq!(
            r["source_url"],
            format!("https://fdc.nal.usda.gov/food-details/{fdc}/nutrients")
        );
        assert!(keys
            .insert(
                r["knowledge_id"].as_str().unwrap().to_owned(),
                r["attribute_id"].clone()
            )
            .is_none());
        attrs.extend_from_slice(line.as_bytes());
    }
    assert_eq!(keys.len(), 8);
    let mut atoms = Vec::new();
    for line in std::fs::read_to_string(dir.join("knowledge_atoms.jsonl"))?.split_inclusive('\n') {
        let r: Value = serde_json::from_str(line)?;
        if keys.contains_key(r["knowledge_id"].as_str().unwrap()) {
            atoms.extend_from_slice(line.as_bytes());
        }
    }
    files.push(("entity_attributes.jsonl".into(), attrs));
    files.push(("knowledge_atoms.jsonl".into(), atoms));
    let mut rules: Value =
        serde_json::from_slice(&std::fs::read(dir.join("business_rules.json"))?)?;
    let conditions = ["high_sodium_advice", "high_potassium_advice"].map(|k| {
        rules["rule_defs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["rule_key"] == k)
            .unwrap()["conditions"][0]
            .clone()
    });
    assert_eq!(conditions[0]["operand"], 400);
    assert_eq!(conditions[1]["operand"], 300);
    rules["rule_defs"] = json!([{"rule_key":"dual_review","name":"双条件复核演示","subject_type_key":"food","conditions":conditions,
        "conclusion":{"kind":"attribute","attribute_key":"dietary_caution","value":"进入双条件复核队列"},"expected_matches":1,"review_status":"pending"}]);
    files.push(("business_rules.json".into(), serde_json::to_vec(&rules)?));
    let id = ctx.upload("NaK-01", Some("bundle"), files).await?;
    let preview = ctx.preview(&id).await?;
    assert_eq!(
        preview["validation"]["valid"], true,
        "{}",
        preview["validation"]
    );
    ctx.commit(&id).await?;
    check_fact_inputs(&ctx, id.parse()?, id.parse()?, 16).await?;
    sqlx::query("UPDATE users SET is_admin=true WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let c = json!({"import_id":id,"purpose":"engineering","scope":"NaK-01"});
    let query = format!("reviews?import_id={id}&purpose=engineering&scope=NaK-01");
    let (_, list) = knowledge_call(&ctx, &query, None).await?;
    assert_eq!(list["total"], 17);
    let mut required = vec![];
    let mut units = json!({});
    let mut rule = String::new();
    for i in list["items"].as_array().unwrap() {
        let t = &i["target"];
        assert_eq!(i["state"], "pending");
        if t["kind"] == "relation_fact" {
            continue;
        }
        let sha = i["target_sha256"].as_str().unwrap();
        if t["kind"] == "rule" {
            rule = sha.into();
            required.push(format!("rule:{}", t["rule"].as_str().unwrap()));
        } else {
            required.push(format!("attribute_fact:{}", t["fact"].as_str().unwrap()));
            units[t["predicate"].as_str().unwrap()] = json!("mg/100g");
            assert_eq!(
                keys[t["source_evidence"][0]["knowledge_id"].as_str().unwrap()],
                t["key"]
            );
        }
        let (code,res)=knowledge_call(&ctx,"reviews",Some(json!({"context":c,"decision":"approved","target_sha256":sha,"reason":"isolated NaK-01 queue fixture only"}))).await?;
        assert_eq!(code, StatusCode::OK, "{res}");
    }
    let mut previous = Value::Null;
    let mut last: Option<(Value, Value)> = None;
    for role in ["review", "prohibit", "review"] {
        let (code,p)=knowledge_call(&ctx,"policies",Some(json!({"purpose":"engineering","scope":"NaK-01","required":required,"signoff":"isolated queue fixture","previous_id":previous,
            "decision":{"schema":"numeric.v1","effects":{(rule.clone()):role},"units":units}}))).await?;
        assert_eq!(code, StatusCode::OK, "{p}");
        previous = p["id"].clone();
        if let Some((ref old, ref trace)) = last {
            assert_eq!(
                snapshot_action(&ctx, old, "rule-trace").await?.0,
                StatusCode::CONFLICT
            );
            let path = format!("snapshots/{}/rule-trace", old["id"].as_str().unwrap());
            assert_eq!(knowledge_call(&ctx, &path, None).await?.1, *trace);
        }
        let (_, draft) = knowledge_call(&ctx, "snapshots", Some(json!({"context":c}))).await?;
        let (code, ready) = snapshot_action(&ctx, &draft, "publish").await?;
        assert_eq!(code, StatusCode::OK, "{draft} {ready}");
        let (code, trace) = snapshot_action(&ctx, &ready, "rule-trace").await?;
        assert_eq!(code, StatusCode::OK, "{trace}");
        let saved: Value = sqlx::query_scalar(
            "SELECT to_jsonb(t) FROM knowledge_rule_traces t WHERE kb_id=$1 AND id=$2",
        )
        .bind(ctx.kb)
        .bind(trace["id"].as_str().unwrap().parse::<Uuid>()?)
        .fetch_one(&ctx.pool)
        .await?;
        assert_eq!(saved, trace);
        let rows = saved["result"]["items"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(saved["result"]["allowed"], json!([]));
        for (name, _, na, k, hit) in cases {
            let row = rows.iter().find(|r| r["name"] == name).unwrap();
            assert_eq!(
                row["verdict"],
                if hit && role == "prohibit" {
                    "exclude"
                } else {
                    "needs_review"
                }
            );
            let check = &row["checks"][0];
            assert_eq!(check["status"], if hit { "hit" } else { "not_triggered" });
            assert_eq!(
                check["premises"].as_array().unwrap().len(),
                if hit { 2 } else { 0 }
            );
            for (idx, val) in [na, k].iter().enumerate() {
                let reading = &check["readings"][idx];
                assert_eq!(reading["value"].as_f64(), Some(*val as f64));
                assert_eq!(reading["unit"], "mg/100g");
                assert_eq!(
                    keys[reading["evidence"][0]["knowledge_id"].as_str().unwrap()],
                    reading["record_key"]
                );
            }
        }
        eprintln!("NaK-01 import={id} role={role} saved={saved}");
        last = Some((ready, trace));
    }
    let (ready, trace) = last.unwrap();
    let mut state = ctx.state.clone();
    state.decision_preview = false;
    let normal = std::mem::replace(&mut ctx.app, crate::api::router(state, &Default::default()));
    assert_eq!(
        knowledge_call(&ctx, &query, None).await?.1["decision_preview"],
        false
    );
    assert_eq!(
        snapshot_action(&ctx, &ready, "rule-trace").await?.0,
        StatusCode::NOT_FOUND
    );
    let path = format!("snapshots/{}/rule-trace", ready["id"].as_str().unwrap());
    assert_eq!(knowledge_call(&ctx, &path, None).await?.1, trace);
    let (code, report) = send_json(
        &ctx.app,
        Request::post(format!("/api/v1/kbs/{}/rules/run", ctx.kb))
            .header(header::AUTHORIZATION, format!("Bearer {}", ctx.session))
            .body(Body::empty())?,
    )
    .await?;
    assert_eq!(code, StatusCode::OK, "{report}");
    assert_eq!(report["hits"], 1, "{report}");
    ctx.app = normal;
    assert_eq!(snapshot_action(&ctx, &ready, "rule-trace").await?.1, trace);
    eprintln!("NaK-01 rollback off=404 legacy={report} restored=identical");
    // An account can be disabled after session authentication, before the store transaction.
    sqlx::query("UPDATE users SET deactivated_at=now() WHERE id=$1")
        .bind(ctx.user)
        .execute(&ctx.pool)
        .await?;
    let sid = ready["id"].as_str().unwrap().parse()?;
    assert!(matches!(
        ontonexus_store::knowledge_snapshots::traces::historical(&ctx.pool, ctx.kb, ctx.user, sid)
            .await,
        Err(ontonexus_core::AppError::Forbidden)
    ));
    assert!(matches!(
        ontonexus_store::knowledge_snapshots::traces::run(
            &ctx.pool,
            ctx.kb,
            ctx.user,
            sid,
            ontonexus_store::knowledge_snapshots::Version {
                snapshot_sha256: ready["snapshot_sha256"].as_str().unwrap().to_owned()
            }
        )
        .await,
        Err(ontonexus_core::AppError::Forbidden)
    ));
    ctx.cleanup().await
}

mod virtual_profile;
