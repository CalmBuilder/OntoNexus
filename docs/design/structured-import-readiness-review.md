# Structured import — multi-role readiness / go-no-go review

- **Status**: GO for Phase 0 · conditional GO for Phases 1–5 per §10 gates · 2026-12-16
- **Scope**: whole plan ([structured-import.md](structured-import.md)), contract
  ([structured-import-contract.md](structured-import-contract.md)), ADR
  ([0076](../decisions/0076-structured-dataset-import.md)), prior reviews
  ([1](structured-import-review.md), [2](structured-import-review-2.md),
  [contract 1](structured-import-contract-review.md),
  [contract 2](structured-import-contract-review-2.md)) against the current repository.
- **Question**: is the plan/contract ready to start implementation, and under what gates?

## Verdict

**Yes — start Phase 0 now; do not start Phase 1+ code until Phase 0 exit gates pass.**
No open architecture decision or document contradiction remains that should block Phase 0.
The architecture (open statements → explicit `import` bindings → existing `materialize` /
`reasoning::materialize`; per-run statements source/evidence; pure parser crate;
migration 0127; existing API/UI conventions) fits the current codebase and is internally
consistent across plan/contract/ADR. The remaining items are verification/fixture tasks
that the plan deliberately places in Phase 0, plus post-Phase-0 phase gates.

## Roles and latest pass findings

### 1. Architecture / backend — GO

- Module map matches the repository: no new crate or `SourceKind`; parser in
  `ontonexus-ingest::structured`; store in `ontonexus-store/src/dataset_imports.rs`;
  orchestration/routes/shared statements helper in
  `ontonexus-server::{dataset_import, statements_push, api::dataset_import_routes}`;
  dispatch in `main.rs`.
- Evidence/typed graph path matches current code: statements validation/single-chunk
  ingest/evidence, `materialize` copies evidence and qualifiers to typed rows, import
  bindings `decided_by='import'` protected from model aligners, human `person` still
  overrides, type bindings import before extraction.
- Inline import-mode variants (suppressing `process_document`/`extract_document`/
  follow-up jobs/`bind_declared`) are explicit new internal variants; existing public
  document/statements paths stay unchanged and are regression-gated.
- Worker audit uses `audit::record_opt` with nullable `imported_by`; HTTP uses
  `audit::record`; existing `ApiErr`/`AuthUser`/`require_kb`/`state.blob` conventions used.
- **No blocker.** Phase 2/3 must test the inline variants against existing statements/
  document pipeline tests.

### 2. Data contract / parser — GO (Phase 0 fixtures)

- Package/schema/dialect/transforms/roles/standard bundle mapping are concrete; date
  coercion strict ISO inside `structured` (no illegal `ingest → extract` dependency);
  attribute value parsing uses existing `ontonexus_extract::attribute_value` in
  store/server.
- **Final-pass fixes applied**:
  - **template field shape**: resource schema requires `source_index`, while templates
    match by `source_name` and optional index fallback; contract §1.5 now defines the
    template-compatible field shape + resolution to resource schema fields (removed the
    schema-vs-example contradiction).
  - **calamine cell enum**: explicit conversion for every `Data`/`DataRef` variant,
    including `Error → cell_error` blocker (no silent empty), DateTime/Duration rules
    referencing existing `parsers.rs` conversion behavior without changing `parse()`.
  - **self-referential relation statements**: existing `apply_open_extraction` drops a
    statement whose object resolves to its own subject (`OBJECT_MISSING`); contract now
    blocks preview with `self_loop_statement` instead of silently losing the row.
- **Phase 0 condition**: check in fixtures and narrow calamine tests exactly per §8.1;
  no production parser code before that gate.

### 3. Graph / ontology / rules semantics — GO

- Explicit deterministic signatures/bindings and conflict tables cover new/existing
  ontology, untyped entity adoption, same-name different types, rule create/duplicate/
  update/version and cross-run data record dedup.
- Rule preview = commit uses the same fixpoint evaluator and compares per-rule live
  `derived_facts` counts (not raw hits); `rule_preview_mismatch` is terminal.
- **Final-pass fix applied**: state relation `marks='none'` on a single-moment statement
  is valid mapping input but existing `materialize::span_of` keeps it open-only (no typed
  row). Contract now reports `open_statement_only`, excludes it from
  `expected.typed_statements`/`expect.typed_relation_facts`, keeps its record_map target
  as live open `facts.id`, and asserts typed counts only for typed-expected statements;
  interval state facts with distinct when/ended still type under `marks='none'` using
  the same shared time/shape rule. This removes a hidden typed-count assertion failure.
- Reserved `mood` qualifier blocked (`reserved_qualifier`); domain/range direction-aware
  checks and missing state marks block in preview.
- **Phase 2/3 conditions**: implement/extract the pure `business_rules` shape validator
  (preview must not call `validate_conclusion`/`ensure_is_a`) and shared fixpoint helper
  (preview includes existing enabled rules; no raw-hit/`inserted` conflation); no-model
  `resolve_import_document` + shared `stated_reading`/`combine`/`span_of`; prove no-model
  attribute + state binding → materialize test and zero model calls with chat configured.

### 4. Database / migration / concurrency / security — GO (verify in Phase 0/2)

- Migration 0127 updates verified `phrase_bindings_decided_by_check` (0113) and the
  `type_bindings` inline check (0065; confirm live generated name via §3 query before
  merging), matches `ontology_imports` style, uses UUIDv7, cascade/KB indexes, JSONB
  summaries, nullable actor FKs.
- Same-import/same-KB provenance now follows migration 0070: composite FKs
  `(import_id, file_id/resource_id)`, `(import_id, kb_id)`, source-same-KB trigger,
  `kb_ownership_is_not_reassigned()` triggers on imports/templates/record_map.
- Preview persistence is optimistic guarded (`mapping_sha`+status) against PATCH/cancel;
  state transitions guarded by row lock/conditional update; failed/canceled partial runs
  immutable with cross-run record_map dedup over all prior written rows; no rollback v1
  documented.
- Data-record partial unique index coexists with ontology/rule update rows; record_map
  content hash supports same-content skip vs different-content conflict.
- **Phase 0/2 verification**: run live constraint query; apply migration 0127 on a
  migrated test DB; test composite FKs/triggers/partial indexes; run preview/PATCH race
  test and failed/canceled partial run test with `ONTONEXUS_TEST_REQUIRE_DB=1`.
- Security limits/zip-bomb/macro/formula/merge/ODS warning policies are explicit; no
  server fetch/file path/subprocess/raw SQL in server files. Preview sync over-limit 422
  no state change.

### 5. Frontend / operations / lifecycle — GO (Phase 4 gate)

- Route `/kb/$kbId/import`, Shell TABS, zh/en i18n, typed `api.ts` methods/types/query
  keys, polling + explicit invalidation list (`dataset-imports`, `dataset-import`,
  `rules`, `ontology`, `graph`, `entity`, `documents`, `sources`), `ui/` shell and
  `pnpm guard/typecheck/build/test` align with current repo.
- KB flags/background-job/review side effects stated: explicit commit always runs
  `reasoning::materialize`; store-only import writes enqueue no embed/align/governance
  jobs and create no review rows; no-model commit does not wait on worker jobs.
- Lifecycle limits stated: source/batch document deletion follows existing Library rules
  (invalidation possible), record_map not erased; re-import of deleted/rejected data and
  blob GC out of v1; dataset history separate from OWL history.
- **Phase 4 condition**: UI smoke/E2E against real API after Phase 2/3 tests; no template
  download fake endpoint; `pnpm` checks green.

### 6. QA / CI / AI implementation discipline — GO

- Contract §8/§10 now give fixture-level assertions, cross-cutting acceptance checklist,
  exact phase-to-file/command map, copy-paste AI task brief, work-unit loop, stop
  conditions and definition of done.
- Phase 0 is a real freeze gate: contract + fixtures + calamine tests + constraint-name
  query + expected Kangyang/multi-sheet/multi-file/negative assertions checked in before
  parser/store/server implementation; security/limit tests belong to Phases 1/2/3, not
  deferred to Phase 5.
- Verification commands match repo CI (`cargo run -p ontonexus-store --example migrate`,
  `ONTONEXUS_TEST_REQUIRE_DB=1 cargo test --workspace`, `cd web && pnpm guard && pnpm
  typecheck && pnpm build && pnpm test`).

## Phase 0 start checklist (mandatory before coding starts)

1. Implement/check in `docs/design/structured-import-contract.md` (done) and fixture
   files under `crates/ontonexus-ingest/tests/fixtures/structured/` (Kangyang uses
   existing `examples/kangyang/dataset/` paths; do not duplicate 23 MB files; Excel/XLS/ODS
   fixtures may be generated offline from selected Kangyang rows per contract §8
   sourcing policy, checked in under `kangyang_derived/` with generator/README/SHA
   manifest and never generated by tests/CI).
2. Add narrow `crates/ontonexus-ingest/tests/structured_fixtures.rs` calamine 0.37 tests
   (`sheet_visibility.xlsx`, `formula_cache.xlsx`, `merged.xlsx`, `merged.xls`,
   `merged.ods`, `merged_unverified.ods`, `many_sheets.xlsx`, `multi_sheet.xlsx`,
   `multi_sheet_same_role*.xlsx`); run `cargo test -p ontonexus-ingest
   structured_fixtures` and existing `ontonexus-ingest` tests.
3. Run the §3 constraint query against a migrated test DB; record/confirm the real
   `type_bindings` CHECK constraint name and migration 0127 DDL syntax/provenance
   triggers on Postgres (no production migration code before this check).
4. Encode expected issue codes/counts/Kangyang counts in the fixture harness per §8.2/
   §8.3 (accounting for builtin `known_as`/`is_a` rows and fullwidth/halfwidth entity
   normalization; include no-model time/zero-model-call and open-identity conflict test
   specs); do not hard-code fixture numbers outside harness.
5. Phase 0 exit: contract + fixtures frozen; no production code changed; then Phase 1
   may start in `crates/ontonexus-ingest/src/structured/`.

Validation run isolation (contract §8/plan §9.0): every DB/API/UI acceptance or manual
verification creates its own fresh validation KB (unique name) and never imports into an
existing Kangyang/user KB; expected results are derived from fixture files/checked-in
manifests (`business_rule_conclusions.jsonl` semantic fields), with optional read-only
semantic diff against an existing reference KB; cleanup touches only harness-created
KBs/workspaces. Code-fit note verified in `kbs::create`/`kbs::delete`: the first KB of a
workspace is `is_default` and cannot be deleted via `kbs::delete`, so test cleanup either
creates a non-default validation KB in an existing workspace and deletes it, or deletes a
dedicated throwaway workspace (cascade); never deletes a pre-existing/default KB.

**Second readiness check after validation-KB/sourcing updates: still GO for Phase 0**
(no new architecture blocker). The fresh-KB rule, Office fixture generation policy and
the code-fit cleanup note above are now in contract §8/§10 and plan §9.0/§9.4; proceed
with the Phase 0 checklist exactly as listed above.

**Third code-fit check (after user asked for strict real-code adaptation):**
- Found and fixed a real job-queue detail: `job_priority(kind)` (migrations 0116/0123)
  returns 1 for unknown kinds, so a new `dataset_import_run` job would sit behind model
  extraction backlog and not use the non-chat reserve slots. Migration 0127 now
  `CREATE OR REPLACE FUNCTION job_priority` with `dataset_import_run` in priority 0
  plus `REINDEX INDEX jobs_priority_claim_idx`; contract §0.2/§3 and plan §6.3 updated.
- Verified `examples/kangyang/dataset/business_rule_conclusions.jsonl` has exactly 280 rows with
  per-rule counts 86/16/89/60/29 matching the contract oracle, `KB_SCOPE` reads
  `payload.kb_id` (so the job payload/detail route works), `kbs::create` default-KB
  cleanup rule is documented, and record_map same-import retry upsert semantics are
  written in §3 schema notes.
- **Verdict remains GO for Phase 0; no new blocker.**

**Fourth code-fit audit (strict source re-read of §0.2/§2/§3/§4/§8 against current code):**
Found and fixed (docs only) these real mismatches; none changes the architecture/Phase 0
verdict, but implementers must follow the updated contract:
1. **Worker retry/orphan recovery would no-op**: `jobs::run_worker` startup orphan
   recovery only requeues `running` jobs; transient retry sets job `queued` while import
   stays `running`. Contract's old claim guard `WHERE status='queued'` would skip every
   retry/orphan. State machine/§4.2 now uses `WHERE id=... AND job_id=$job AND status IN
   ('queued','running')`, resumes persisted stage/checkpoints, no-ops on
   canceled/completed/failed/stale job id. `jobs::requeue_failed` (SQL excludes only
   `hydrate_rss_entry`) and `jobs::failed_count` now excluded `dataset_import_run` so
   generic retry/count UI doesn't touch imports.
2. **Preview would write via rule validation**: `business_rules::validate_conclusion`
   calls `ensure_is_a`, which INSERTs builtin `is_a` for typing conclusions. Contract now
   extracts a pure shape validator; preview resolves refs against staged ontology and
   uses a synthetic `is_a` placeholder, never calls `validate_conclusion`/`ensure_is_a`;
   commit creates/reuses `is_a` at stage 5. Preview fixpoint includes **all existing
   enabled stored rules** merged with planned changes (existing `attribute_rules` loads
   `WHERE enabled ORDER BY id`, and typing conclusions feed later rules), attributes
   counts via final `wanted` map (`attribute_rule_id`), not raw `RuleHit`/`inserted`.
3. **Rule identity code mismatch**: `attribute_rules` has no `rule_key` column (now
   documented as provenance/record_map key only), and `DEFINITION_SQL`/`record_version`
   excludes `name/description/enabled` (contract no longer claims description is part
   of definition equality); `business_rules::create` unique race maps to `duplicate_rule`.
4. **True extraction side effects live in `extraction_open::run_open`**, not
   `extraction.rs`; there it enqueues `resolve_time`/`align_types`/`materialize_typed`,
   calls `bind_declared`, `apply_bound`, governance jobs, review/pending emits, name
   embeddings. Contract enumerates suppression at `run_open` import-mode. Also
   `time_resolution::resolve_document` asks a configured chat model for unresolved
   pushed time mentions, and `stated_reading` only pre-solves day+ ISO (not year/month);
   contract adds no-model `resolve_import_document` shared with preview using
   `stated_reading`, corrects the `parse_time` oracle, clarifies unresolved grade C
   behavior (`span_of` moment=false → typed NULL bounds, not open-only), and exposes
   shared `span_of`.
5. **Open statement identity collapse**: `graph::insert_open_statement` dedups by
   `(kb_id, subject_id, trimmed phrase, object_id|object_value)` ignoring time/qualifiers;
   two different-time canonical facts would silently merge/change validity. Added
   `open_statement_conflict` blocker for within-run/live-existing collisions, and defined
   `record_batch_facts` lookup and `count_run_typed_statements` precisely (excludes
   builtin name facts).
6. **Builtin rows in Kangyang assertions**: entity/name writes create builtin `known_as`
   attribute type/facts (`create_entity`/`names::record`), so fresh Kangyang KB has 34
   relation_types (33 planned + builtin known_as), not 33; assertions now filter
   `builtin=false`/account for it (typing rules add builtin `is_a`). Verified Kangyang
   fullwidth/halfwidth entity names normalize together (`normalize_name`) so 983
   attribute facts reuse 1378 entities (not 1399); documented canonical name matching
   (canonical_name or known_as, live, same type/untyped adoption) and `specific_type`
   fill.
7. **Binding/helper details**: use new `type_bindings::bind_import` wrapping private
   `decide_with_basis` without `decide_and_apply`'s `apply` projection (projection in
   stage 2 would retype out-of-plan entities and turn previewed `retype/extracted` into
   `reused/aligned`; stage 3 owns entity typing), skip no-op person/import same-binding
   writes so `decided_at` isn't refreshed, `Acceptance::{Written,KeptPerson,Moved}` (no bool),
   `phrase_bindings::stale`/`type_bindings::stale` currently have no decided_by filter
   (add `<> 'import'`, preserving existing person stale behavior), both `type_alignment.rs` `!= "person"` guards
   must exclude import, `decide_on` updates existing regression cases only, qualifiers
   parser accepts strings/numbers only (bool must be rendered text), `.ndjson` maps to
   stored format `jsonl`, import-mode ingest doesn't call HTTP reindex/settle on
   deleted doc (terminal `import_evidence_deleted`), and preview/commit writes package
   blobs only through `state.blob` (no DB blob table). Calamine 0.37 methods and
   `kb_ownership_is_not_reassigned()`/`0070` trigger reused verified.
- **Verdict remains GO for Phase 0; no new architecture blocker.** Phase 0 fixture
  harness should encode the builtin/normalization/time notes above; plan/ADR/contract
  updated together.

## Remaining post-start risks (not blockers)

- Live Postgres verification of composite FKs/triggers/partial unique indexes and the
  generated `type_bindings` constraint name.
- Import-mode pipeline/extraction refactor must prove existing statements push and
  document extraction behavior unchanged (regression suite).
- Rule preview fixpoint equivalence for typing chains (v1 Kangyang covers attribute
  rules; add a typing-chain test if rules allow it).
- Preview sync performance on Kangyang full bundle; if actual timing is too slow, use
  limits/checkpoint design — do not silently add async preview without plan/ADR update.
- Failed/canceled partial runs are intentionally immutable/no-rollback in v1; UI copy
  and acceptance must make retry vs new run clear.
