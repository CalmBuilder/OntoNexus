# Structured import contract — whole-project / end-to-end workflow review

- **Status**: Review complete · 2026-12-16 · findings applied to
  [structured-import-contract.md](structured-import-contract.md),
  [structured-import.md](structured-import.md),
  [0076-structured-dataset-import.md](../decisions/0076-structured-dataset-import.md),
  [README](README.md)
- **Reviewed**: the contract + plan as a complete product flow against the repository's
  existing schema/provenance rules, KB settings, Library document lifecycle, job runner,
  parser cell model, frontend query conventions and CI/migration checks.
- **Prior**: [structured-import-review.md](structured-import-review.md),
  [structured-import-review-2.md](structured-import-review-2.md),
  [structured-import-contract-review.md](structured-import-contract-review.md).
- **Question answered**: does the workflow remain coherent from upload through preview,
  commit, failure/cancel, Library lifecycle, export/inspection and later re-import across
  the whole project, not just per-function contracts?

## Verdict

The end-to-end flow is implementable and now coherent with the rest of OntoNexus, but the
previous contract pass still had **four workflow-level hazards** that only appear when
looking across modules and time:

1. new import tables lacked the project's established same-import/same-KB provenance
   constraints (migration 0070's invariant);
2. preview validation could overwrite a concurrent PATCH/cancel with a stale validation
   hash;
3. a failed/canceled partial commit conflicted with the earlier PATCH-from-failed and
   "prior completed import" duplicate rules;
4. KB-level switches/lifecycle (Library source/document deletion, `materialize_inferences`,
   auto-alignment/governance jobs, orphan blobs, calamine error cells) were not explicitly
   bounded.

All were fixed in the contract/plan; architecture decisions are unchanged. No remaining
architecture blocker; the remaining risks are implementation/test discipline.

## Whole-project findings

### 1. Project-wide database provenance and invariants — **high**

- **W-1 (high) — new tables could point across imports/KBs.** The draft DDL had ordinary
  single-column FKs (`resource.file_id`, `issue.file_id/resource_id`,
  `record_map.resource_id`, `record_map.import_id`) and `dataset_imports.source_id` only
  referenced `sources(id)`. Migration 0070's existing project invariant ("provenance never
  points across a knowledge base") uses composite `(kb_id, id)` foreign keys, same-import
  composition, and `kb_ownership_is_not_reassigned()` triggers. Fixed in contract §3 DDL:
  - `UNIQUE (import_id, id)` on files/resources; `UNIQUE (id, kb_id)` on imports;
  - composite FKs `(import_id, file_id)`, `(import_id, resource_id)` on resources/issues/
    record_map so children cannot reference another import's rows;
  - composite FK `(import_id, kb_id)` on record_map to `dataset_imports(id, kb_id)`;
  - trigger `dataset_import_source_stays_inside_its_kb` (matching 0070's style) ensuring
    `source_id` belongs to the import's KB;
  - `kb_ownership_is_not_reassigned` triggers on imports, templates, record_map so KB
    ownership is immutable;
  - plan §6.3 updated to state this invariant.
- **W-2 (medium) — `source_id`/source deletion lifecycle.** Verified existing
  `sources::delete` keeps documents (their `source_id` becomes NULL, falling back to
  Uploads). With `dataset_imports.source_id ON DELETE SET NULL`, import history remains
  and evidence rows remain; added explicit lifecycle note in contract §9 and plan §9.1/§6.2
  (no custom source delete behavior).

### 2. Concurrent preview / mapping state — **high**

- **W-3 (high) — stale preview could overwrite a newer PATCH/cancel.** Preview runs
  synchronously (could take seconds on a large bundle); a concurrent PATCH mapping or
  cancel resets mapping/status while preview is still computing. The draft only described
  happy-path state changes. Fixed: preview result persistence is one store transaction
  guarded by `UPDATE dataset_imports ... WHERE id=$1 AND mapping_sha=$computed AND status IN
  ('draft','validated')`; if zero rows (PATCH/cancel raced), issues/validation are rolled
  back and the request returns `409 import_mapping_changed`/`import_not_editable` with no
  state change. All transitions/PATCH/preview acquire the import row lock inside one store
  transaction. Added to contract §4.1/§5.3/§5.4 and plan §6.2/§6.4.
- **W-4 (medium) — schema-drift confirmation could survive a header change.** A stored
  `drift_confirmed: true` might hide drift after `dialect.header_start_row`/template/schema
  changes. Fixed: confirmation is tied to `headers_sha256` fingerprint (normalized trimmed
  headers); preview trusts confirmation only if fingerprint matches; changes re-trigger
  `schema_drift_unconfirmed`.

### 3. Partial failure/cancel lifecycle and idempotency — **high**

- **W-5 (high) — partial writes were inconsistent with editing/dedup rules.** The contract
  allowed PATCH mapping from `failed` back to draft, and cross-run data duplicate checks
  referenced only "prior completed/active import", but a failed or canceled running import
  can already have committed ontology definitions, a source, batch documents, batches,
  entities/typed facts or rules. Editing/re-previewing a failed run on top of unrolled-back
  partial writes (or a new run ignoring those record_map rows) would duplicate/conflict
  unpredictably. Fixed end-to-end:
  - PATCH mapping and preview allowed only from `draft`/`validated`; `failed` is immutable
    for mapping edits/re-preview;
  - `failed` may retry `POST /commit` only with the same stored plan/hash/validation
    (resuming checkpoints/partial writes); otherwise upload a new Import Run;
  - canceled running runs may keep committed batches/rows; v1 has no rollback;
  - cross-run data-record duplicate/conflict checks use **all** prior
    `dataset_import_record_map` rows in the KB whose target rows exist, regardless of the
    prior run's final status (completed/failed/canceled partial/running); a new run skips
    identical already-committed data records and conflicts on changed content; ontology/
    rules are matched against live KB definitions/rules through their conflict/update
    tables;
  - explicitly documented as v1 limitation in contract §9 and plan §9.1/§11.
- **W-6 (medium) — Library deletion after import.** Imported batch documents/source use
  normal Library lifecycle; deleting a batch document invalidates facts supported only by
  it (existing `documents::delete`), and deleting the source keeps documents under Uploads.
  `record_map` is not erased by deletion/rejection; re-importing deleted/rejected data is
  out of v1 (covered by future restore/replace/rollback). Documented in contract §9 and
  plan §9.1 instead of silently promising recovery.
- **W-7 (medium) — abandoned draft/canceled blob lifecycle.** Uploaded files are written
  content-addressed via `state.blob`; no GC exists for unreferenced import blobs in v1.
  Documented as an explicit v1 limitation (cleanup deferred), avoiding fake guarantees.

### 4. Whole-KB settings, governance and review side effects — **medium**

- **W-8 (medium) — KB switches were unspecified.** Existing KB has `materialize_inferences`
  (governs scheduled inference/`run_inference`), auto-extend/auto-type-resolution/
  governance flags, and HTTP handlers enqueue `embed_ontology`/align jobs on ontology/rule
  edits. The contract now states: explicit import commit always calls
  `reasoning::materialize` as part of its own contract regardless the KB periodic
  `materialize_inferences` flag; store-only commit writes do not call `reindex_then_align`
  or enqueue embed/align/governance jobs; import creates no resolution/governance review
  rows; explicit import bindings are `decided_by='import'` and settled for model aligners.
  This prevents unexpected background jobs/review noise and makes no-model tests exact.
- **W-9 (medium) — history visibility across pages.** Dataset-imported ontology/rules appear
  in the normal Ontology/Rules pages and in dataset-import history, not in OWL
  `ontology_imports` history. Documented in contract §9; UI wizard linked to graph/rules/
  ontology/import history via invalidation/query keys.

### 5. Parser cell model and workflow edge cases — **medium**

- **W-10 (medium) — calamine `Data`/`DataRef` cell mapping was not explicit.** Locked
  calamine 0.37 exposes `Empty/Int/Float/String/Bool/DateTime/DateTimeIso/DurationIso/
  Error(CellErrorType)` (plus `SharedString` in `DataRef`). Added exact conversion contract
  in §1.4.1: Empty→missing, Int/Float→number, String/SharedString→string, Bool→boolean,
  DateTime/DateTimeIso→ISO date/datetime using the same Excel serial/ODS time rules already
  in `parsers.rs` (shared/ported inside `structured`, not changing `parse()`),
  DurationIso→ODS time text, Error→blocker `cell_error` (never silent empty). Added
  `cell_error` to validation registry.
- **W-11 (low) — contract wording smells cleaned.** Removed leftover question-mark
  placeholders in coercion rules (`NUL rejected/replaced?` / `one-element array?` now
  definitive) and PATCH role/ignore wording.

### 6. Operations, CI and regression gates — **fits after fixes**

- **W-12 (medium) — migration/CI integration.** New migration 0127 is covered by existing
  CI `sqlx migrate run` and `cargo run -p ontonexus-store --example migrate` before
  `cargo test --workspace`; contract §10 lists the same commands and requires
  `ONTONEXUS_TEST_REQUIRE_DB=1` so DB tests do not silently skip. Provenance triggers reuse
  function `public.kb_ownership_is_not_reassigned()` from migration 0070 (already applied
  before 0127), so ordering is valid.
- **W-13 (medium) — failure/sync preview operational limits.** Preview remains synchronous
  under explicit row/byte caps with 422 `preview_limit_exceeded` and no partial state
  change; commit is checkpointed per Resource Batch with cooperative cancel boundary and
  final-attempt failure marking; no new async validation queue in v1. Verified consistent
  with existing job `Deferred`/`Terminal`/retry conventions and polling UI.

## Changes applied in this review

- `docs/design/structured-import-contract.md`:
  - §3 DDL provenance hardening (composite FKs, same-KB source trigger, KB immutability
    triggers, unique keys for composite references);
  - preview/PATCH/cancel concurrency guard and immutable failed/canceled semantics;
  - duplicate rules over all prior record_map rows; partial-failure/no-rollback rules;
  - KB flag/no-auto-jobs/no-review-row statement; explicit Library delete/re-import and
    blob retention limits;
  - schema-drift header-fingerprint confirmation; calamine cell conversion table +
    `cell_error`; cleaned coercion/PATCH wording.
- `docs/design/structured-import.md`:
  - §6.2 commit semantics (optimistic preview persistence, worker `record_opt`, partial
    failures/immutability, explicit KB flag/no jobs rule);
  - §6.3 provenance constraints/triggers; §6.4 PATCH/preview guards;
  - §9.1/§11 idempotency across failed/canceled partial rows and deletion/re-import limits.
- `docs/design/README.md`, `docs/decisions/0076-structured-dataset-import.md`: review links.

## Remaining risks and watch items

- The Phase 0 live constraint-name query for `type_bindings_decided_by_check` remains
  mandatory before merging migration 0127.
- The composite FKs/triggers and partial unique indexes must be tested against a real
  migrated Postgres (not checked by parser tests); Phase 2/3 DB tests must use
  `ONTONEXUS_TEST_REQUIRE_DB=1`.
- Import-mode extraction/processing variants are the most invasive code path touching
  existing pipeline/extraction; regression tests for normal document upload and statements
  push must be run (contract §10.3/§8.4).
- Partial failed/canceled runs are intentionally not rolled back in v1; the UI must make
  “new Import Run vs retry same failed run” clear, and acceptance should assert the skip/
  conflict behavior of record_map across a prior failed/canceled run.
- Preview sync performance on the full Kangyang bundle should be measured in Phase 3/5;
  limits and checkpointing are the designed escape hatch, not something to bypass with
  hidden async behavior.
