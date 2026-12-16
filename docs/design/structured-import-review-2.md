# Structured dataset import — second review: execution order, acceptance and wording consistency

- **Status**: Review complete · 2026-12-16 · plan and ADR updated to incorporate findings
- **Scope**: implementation order, acceptance completeness and frozen definitions in
  [structured-import.md](structured-import.md) and
  [ADR 0076](../decisions/0076-structured-dataset-import.md)
- **Prior review**: [structured-import-review.md](structured-import-review.md)

## Verdict

The plan is implementable in the current repository, but the first ordering/acceptance pass had
four real risks: commit-stage order could put rules before typed attribute materialization;
graph-aware preview checks were placed in the pure parser crate; several acceptance claims had no
precise pass/fail definition (preview no-write scope, idempotency across retries vs new runs,
duplicate-run behavior, provenance/evidence assertions); and some schema/term details were
inconsistent (`source_id`, `stage`, resource keys, "batch"). All findings below are fixed in the
plan and ADR; no architecture decision was reversed.

## Roles and findings

### 1. Delivery / backend architecture — ordering

- **R-1 (high) — commit order was too coarse.** "ontology → entities → facts → rules →
  materialization" left it ambiguous whether business rules can run before attribute facts become
  typed. Fixed in §6.2/ADR 005: fixed five-stage order:
  1. re-check stored validated plan/hash;
  2. ontology definitions + type/kind bindings;
  3. per-run statements source + Resource Batch ingest/process/extract through existing helpers;
  4. explicit `decided_by='import'` bindings + existing `materialize` with typed-count assertion;
  5. existing `business_rules` creation + existing `reasoning::materialize` with rule-count
     equality assertion.
  Checkpointing is per stage/resource batch, retries resume without duplicates.
- **R-2 (high) — preview could fork from commit semantics.** Graph-aware preview and rule dry-run
  now explicitly live in server/store using the same stored plan and shared `ontonexus_reason`
  evaluator; commit checks the same plan/hash and compares rule counts to preview. Preview is
  frozen as **synchronous v1 under configured limits**; over-limit returns 422
  `preview_limit_exceeded` (no ambiguous 202 path in v1).
- **R-3 (medium) — internal statements-ingest helper and `import` binding support could surface
  only during commit.** Moved their extraction/verification into Phase 2 exit criteria (shared
  helper reused from `handle_statements_push`, migration `decided_by='import'`, `decide`/`settled`
  no-model test) before the Phase 3 commit job.
- **R-4 (medium) — security/limits were deferred to Phase 5.** Parse/limit/zip/encoding tests now
  belong to Phase 1, auth/error/preview-limit/permission tests to Phase 2, and job failure/retry
  tests to Phase 3. Phase 5 is regression/performance/docs only.
- **R-5 (medium) — no-UI-before-contract gate.** Phase order now requires fixture tests in Phase 0,
  parser/validation Phase 1, preview API contract/no-write tests Phase 2, commit/no-model/
  provenance Phase 3, then UI Phase 4 against the tested API.

### 2. Data contract / module boundaries — consistency

- **C-1 (high) — a sentence still said roles map "directly to typed graph objects".** That
  contradicted the adopted open-statement → `decided_by='import'` binding → `materialize` seam.
  Corrected to deterministic compilation into canonical records/open statements with explicit
  contract bindings; no model decides relation meaning.
- **C-2 (medium) — `ontonexus-ingest::structured::validate.rs` claimed graph checks.** `ingest`
  does not depend on store/reason. Corrected: pure table/dialect/schema/cross-resource FK validation
  stays in ingest; graph-aware ontology/entity/fact duplicate checks and rule dry-run live in
  server/store using `ontonexus-store` + `ontonexus-reason`.
- **C-3 (medium) — "batch" was overloaded** (multi-file upload, statements payload, checkpoint
  unit). Added frozen vocabulary: **Import Run** = whole file set/attempt; **Resource** = file/sheet
  table with canonical `resource_key = sheet:<index>:<name>` or `table:<index>`; **Resource Batch** =
  bounded processing chunk of one Resource/statements document/checkpoint; **Checkpoint** =
  committed `(resource_id, batch_index, counts)`. Headings/terminology updated.
- **C-4 (medium) — schema missed columns promised elsewhere.** Added `dataset_imports.source_id`
  (nullable FK to sources, NULL for all-duplicate zero-write runs), `stage`, and clarified mapping
  PATCH resets status to `draft`/clears validation; templates use `created_by`; resource key format
  unified with the schema example.

### 3. Acceptance / QA — completeness

- **Q-1 (high) — "preview writes nothing" was ambiguous.** Frozen: before commit only draft import
  tables/files/resources/issues/blobs may exist; ontology tables, `facts`, `sources`, `documents`,
  `attribute_rules`, `derived_facts` and commit audit rows must be unchanged.
- **Q-2 (high) — idempotency wording covered both job retry and new runs without defining either.**
  Frozen: retry/resume inside one Import Run uses deterministic external_id/checkpoints and tests
  unchanged document/evidence/no duplicate facts/rules; a new run on identical content reports
  duplicate canonical record keys in preview and skips them by default (all-duplicate run: zero
  writes, `source_id` NULL, completed). Replace/update is explicitly out of v1.
- **Q-3 (high) — rule preview = commit was not an asserted acceptance item.** Added shared
  `ontonexus_reason` evaluator requirement and per-rule count equality assertion; mismatch fails job.
- **Q-4 (medium) — provenance/evidence acceptance was weak.** Added assertions for every imported
  fact having `fact_evidence` linked to a document/chunk under the run's source, deterministic
  `external_id`, Library source visibility, record-map file/sheet/row locators, and export/evidence
  resolvability; no-model full import test; regression gates for existing parse/statements/ontology/
  rules tests and `pnpm guard`/build/vitest.
- **Q-5 (medium) — negative/permission/job-failure acceptance missing.** Added explicit blockers
  (bad files/formats/limits, headers/types/keys/FKs, ontology/rule conflicts, missing state marks),
  Viewer 403/401, Editor success, `Terminal` permanent failure, injected transient failure retry/
  resume, audit assertions, and all-duplicate/source NULL behavior.
- **Q-6 (medium) — phase exit criteria were not measurable enough.** Rewrote §10 with explicit
  exit test lists per phase and moved test-driven responsibilities earlier.

### 4. Product / frontend / docs — consistency

- **P-1 (low) — UI acceptance was only "browser flow works".** Added concrete `pnpm guard`, `tsc`,
  build, vitest and browser smoke acceptance for standard bundle, multi-sheet and multi-file runs;
  progress/status and explicit query invalidation are part of Phase 4 exit criteria.
- **P-2 (low) — surviving product choices did not contradict frozen architecture.** Preview-async
  threshold removed from open product choices (v1 sync frozen); remaining choices are replace/
  rollback, stacked headers/CSV rules layout, and zip upload.
- **P-3 (low) — docs consistency.** Review 1's open-questions wording and the ADR/design are aligned;
  review 2 and the plan/ADR reference each other; existing code-fit decisions stay intact.

## Changes applied

- `docs/design/structured-import.md`: fixed mapping wording, added Resource Batch vocabulary,
  unified resource key, split ingest validation vs server graph-aware preview, fixed commit stage
  order and idempotency/duplicate/source semantics, added `source_id`/`stage`/mapping invalidation,
  froze synchronous v1 preview limits, rewrote §9 acceptance definitions/fixtures/negative tests/
  harness and §10 phases/exit criteria, updated §11 resolved decisions.
- `docs/decisions/0076-structured-dataset-import.md`: updated decision 2, rewrote decision 5 for
  run/resource batches and fixed commit order/idempotency, updated decision 6 provenance/
  duplicate-run scope, added decision 10 binding delivery phases/acceptance gates, updated resolved
  choices and review links.
- `docs/design/structured-import-review.md`: removed stale open wording about preview async/calamine
  spike; kept architecture findings unchanged.
- `docs/design/structured-import-review-2.md`: this review (added to `docs/design/README.md`).

The architecture decisions in review 1 (statements evidence carrier, `decided_by='import'`,
calamine 0.37 verified APIs + ODS warning) are unchanged. Only implementation ordering, acceptance
pass/fail definitions and wording/schema consistency were tightened.
