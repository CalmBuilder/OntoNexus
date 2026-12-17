# Structured dataset import — code-fit review (multi-role)

- **Status**: Review complete · 2026-12-16 · decisions below adopted in the plan/ADR
- **Reviewed plan**: [structured-import.md](structured-import.md), [ADR 0076](../decisions/0076-structured-dataset-import.md)
- **Reviewed code**: current OntoNexus tree (`crates/ontonexus-*`, `web/src/`, `migrations/`)

## Adopted resolutions (final for v1)

1. **Evidence carrier**: reuse the existing per-Import-Run `statements` source and existing
   document/single-chunk/`fact_evidence` pipeline; no parallel evidence table or document writer.
2. **Binding provenance**: add `decided_by = 'import'` via migration CHECK update +
   `phrase_bindings::decide` + `phrase_alignment::settled` + UI/tests; state marks explicit, never
   `person` or repurposed `ontology`.
3. **Workbook metadata**: use locked `calamine 0.37.0` verified APIs (`sheet_names`,
   `sheets_metadata` visibility, xlsx streaming formula metadata, Xlsx/Xls merges,
   `worksheet_formula`); ODS merge ranges are not exposed, so use existing `zip` + `quick-xml`
   warning scan and no implicit fill / no hand-written XLSX parser.
4. The implementation guardrails in [structured-import.md §0](structured-import.md) are
   non-negotiable for the implementer; changes require updating plan/ADR first.

## Verdict

The contract direction (Frictionless Data–inspired Package/Resource/Table Dialect/Table Schema/
Validation Report) and the multi-sheet/multi-file product flow fit the repository. The first
draft of the write path and a few integration details do **not** fit the current typed-graph
architecture and should be revised before implementation. With the revisions in §3, the plan can
be implemented in the existing crates, module layout, API conventions, job queue and UI design
system without introducing a parallel style.

## Roles and findings

### 1. Architecture / backend integration — **changes required (high)**

- **A-1 (high) — direct typed-fact writer conflicts with the open graph → typed view seam.**
  The plan said the import writer would write typed relation/attribute facts directly through a
  dedicated store path. Current code makes the typed graph a view: `ontonexus-store/src/materialize.rs`
  computes typed facts from live open statements (`facts.layer = 'open'`) plus `phrase_bindings`
  and `type_bindings`, copies evidence/qualifiers/time/confidence and records
  `typed_fact_sources`; `extraction_open.rs` writes open statements and evidence via
  `graph::insert_open_statement` / `graph::add_evidence_located`. A direct typed writer would
  bypass phrase/type binding, temporal reconciliation, source cleanup, review/conflict behavior and
  typed provenance, and would become a second graph write path.
  **Required revision:** structured import must compile its validated records into the existing
  open-statement path (entities + typed kinds, open statements, evidence/qualifiers/time mentions),
  create explicit deterministic property bindings where the contract already names the property,
  then run existing `materialize::materialize` (or enqueue its existing materialization job) and
  existing `reasoning::materialize` for rules. No raw SQL or second typed-fact writer.
  - Existing `phrase_alignment.rs::bind_declared` only auto-binds exact declared **non-state
    relations** with declared domain/range, and never `object_is_value` attributes. For structured
    import, attributes and state relations need an honest deterministic binding provenance. Either
    extend `phrase_bindings.decided_by` (migration + `phrase_bindings` validation + alignment
    `settled` handling + tests, e.g. a new `import` value with recorded marks/direction), or make
    `ontology` binding accepted for this exact contract case; do not masquerade as `person`.
  - Use existing `ontonexus_store::ontology::{create_entity_type,create_relation_type, ...bulk}`
    for class/relation/attribute definitions and existing entity/name/store helpers rather than
    reimplementing validation or inserting ontology rows directly.
  - Existing `owl_import.rs` principle applies: preview and apply share the same plan; commit must
    execute the stored plan/hash, not a second planner.

- **A-2 (medium) — no new crate; fit the existing module map.**
  Keep the parser/canonical/mapping/validation code under `crates/ontonexus-ingest/src/structured/`
  (the workspace already carries `calamine`, `csv`, `zip`, `chardetng`, `encoding_rs`) and **do not**
  add an optional new `ontonexus-dataset` crate for the first cut. Server orchestration belongs in a
  top-level server module like `owl_import.rs` (`dataset_import.rs`), routes in
  `api/dataset_import_routes.rs` registered in `api/mod.rs`, store access in
  `ontonexus-store/src/dataset_imports.rs` (flat module like `business_rules.rs` / `reasoning.rs`),
  job dispatch in `main.rs::dispatch`. Register module declarations in `main.rs` / `api/mod.rs`.
  Follow existing adjacent test-module convention (`#[cfg(test)] #[path = "..."] mod tests;`,
  `ontonexus_store::test_db::url()` skip-if-unset).

- **A-3 (medium) — migration/table style should match existing imports.**
  Current `ontology_imports` is a compact history table: app-generated `UUID`, `sha256`,
  `filename`, `format`, `byte_size`, `summary JSONB`, `imported_by UUID REFERENCES users(id) ON
  DELETE SET NULL`, `imported_at`, `LEFT JOIN users` in list queries. The new migration should use
  a descriptive name (next number `0127_a_structured_dataset_import_is_a_contract.sql` or similar),
  `Uuid::now_v7()` at write time, same actor nullable FK and JSONB summary/validation/options
  conventions, and explicit `ON DELETE CASCADE`/KB-scoped indexes. Do not invent a separate
  provenance table that the evidence/provenance UI and export do not read: write open statements
  through the existing chunk/document evidence path (`fact_evidence`) and keep row/file/resource
  identity in the import record map/qualifiers or extend existing evidence views deliberately.
  Keep the table set lean for v1: imports, files, resources (per sheet/table), issues, mapping
  templates, record map/checkpoint; fold options/validation summaries into JSONB where the existing
  style does.

- **A-4 (medium) — API style.**
  Register routes in `api/mod.rs`; use `AuthUser` + `require_kb(&state, &user, kb_id,
  Role::Editor/Viewer)` (as `rule_routes.rs`, `jobs_routes.rs`, `ontology_routes.rs` do); return
  `ApiResult<Json<serde_json::Value>>` and `AppError::invalid(code, message)` /
  `invalid_detail` codes. Existing update routes use `PATCH`, not `PUT`; change the mapping update
  endpoint to `PATCH`. Uploads use `state.blob.put(&sha256, &bytes)` like
  `documents_routes::upload`; existing `MAX_UPLOAD_BYTES` / `DefaultBodyLimit` and multipart stream
  handling are the model, while `ontology_routes::read_upload` (single file, 8 MB) is not reusable
  as-is for multi-file structured import. If personal access token writes are required, use the
  existing `SessionOrToken` + `require_write` pattern; otherwise keep session-auth first cut and
  document it.

### 2. Graph / ontology / rules semantics — **changes required (high)**

- **G-1 (high) — attribute facts and rule preview.** Because attributes are `object_value` open
  statements bound through `phrase_bindings` and materialized by `materialize.rs`, the import
  path must bind attribute predicates deterministically (including datatype/unit value parsing via
  the existing materializer) rather than insert typed attribute rows directly. Business rules must
  be created through existing `ontonexus_store::business_rules::create/update` (version history)
  and evaluated by existing `ontonexus_store::reasoning::materialize` / `rule_routes::run_now`
  response shape (`rules`, `hits`, `capped`, `inserted`, `invalidated`, `rounds`, `rounds_capped`).
  Do not write a second rule evaluator for preview: share `ontonexus_reason` evaluation or a
  store-level preview function with the engine; expected match counts must use identical semantics.
- **G-2 (medium) — entity typing.** Structured records know their `type_key`; create/resolve
  entities with the existing type/kind path and persist type source according to existing entity
  semantics, then materialize. Do not change name identity rules; `names` remain claims (0041).
- **G-3 (medium) — ontology validation.** Reuse existing key/temporal/domain/range/Chinese label
  normalization rules from `ontonexus-store/src/ontology.rs`; the plan must not accept a second,
  looser ontology key/label grammar. Existing `create_relation_type` lower-cases labels; the
  preview must show the normalized result (or surface the rule) so preview and applied labels agree.

### 3. Parser / dataset contract — **verified against calamine 0.37.0 source**

- **P-1 (medium) — verified calamine 0.37.0 capabilities and known ODS merge gap.**
  Current `ontonexus-ingest/src/parsers.rs` already uses calamine `open_workbook_auto_from_rs`,
  `sheet_names`, `worksheet_cells_reader` (streaming cell reader for xlsx), `worksheet_range` and
  `merge_cells_by_sheet_name`, plus date/number/merge flattening helpers. Locked `calamine 0.37.0`
  source confirms `Reader::sheet_names()` in workbook order, `Reader::sheets_metadata()` returning
  `Sheet { name, typ, visible }` with `SheetVisible::{Visible, Hidden, VeryHidden}`, xlsx
  `next_cell_with_formula_metadata()`/`next_cell_with_formula()` (cached value + formula metadata),
  Xlsx/Xls `merge_cells_by_sheet_name`/`_by_sheet_id`, and `worksheet_formula` for xlsx/xls/ods.
  ODS merge ranges are not exposed by calamine 0.37; handle them with existing `zip` + `quick-xml`
  span/covered-cell detection + warning (no implicit fill) and never hand-write an XLSX parser.
  Phase 0 adds narrow fixture tests for these verified APIs rather than a broad spike.
- **P-2 (medium) — keep document parsing isolated.** Do not change `ontonexus_ingest::parse()`'s
  document behavior or its 2000-row rendering limits; add a separate `structured` entry point and
  tests. Reuse existing `ParseWarning`-style stable code strings for issues rather than ad-hoc
  prose.
- **P-3 (low) — canonical types placement.** Put physical table/canonical/mapping/validation types
  in `ontonexus-ingest::structured`; server route request/response types stay in the API module;
  store models/rows stay in `ontonexus-store`. Avoid leaking storage structs into the parser crate.

### 4. Frontend / UX / design guard — **needs explicit wiring**

- **F-1 (medium) — route/navigation wiring is missing from the first plan.** A dedicated page needs:
  `web/src/router.tsx` route under `kbRoute` and addition to `kbRoute.addChildren`; an entry in
  `web/src/pages/Shell.tsx` `TABS` (otherwise the tab title fallback in `usePageTitle` is blank and
  there is no nav affordance); if a legacy flat path is desired, extend `KbScope.tsx` page union and
  legacy route redirects; update both `web/src/i18n/zh.ts` and `en.ts`; add typed methods and query
  keys in `web/src/api.ts`. Decide whether the entry is a top-level tab ("导入") or a Library
  subview; do not add a hidden orphan route.
- **F-2 (medium) — follow `web/DESIGN.md` guard rules.** Pages must use the `web/src/ui/` shell
  (`Button`, `Input`, `Dialog`, `Dropdown`/`SearchSelect`, `Table`, `PageHeader`, `Status`,
  `DangerConfirm`, etc.), token colours, the five type sizes and six spacing steps, and both
  language dictionaries. `pnpm guard` runs in the build and rejects raw `<button>/<input>/<select>`,
  raw colours and off-scale utilities. Reuse existing upload/drop, pagination (`Pager`), and
  `RulePanel` patterns.
- **F-3 (medium) — event/query invalidation.** Current `AppEvent` kinds are
  `document|review|pending|graph|source|alert`; `useKbEvents` does not invalidate `["rules",...]` or
  an import query. Either add explicit query invalidation after import mutations/completion
  (including rules, ontology, graph overview/neighborhood, dataset-import history) and use polling
  for job progress, or add a real `import` event kind consistently in `state.rs`, `useKbEvents.ts`,
  `queryDefaults.ts`, and tests. Do not assume existing events refresh everything.
- **F-4 (low) — no frontend spreadsheet JS dependency.** Parse previews server-side (consistent
  with the backend contract); keep the frontend to upload, mapping forms, previews, issue tables
  and progress polling.

### 5. Security / permissions / operations / audit — **fits with details pending**

- **S-1 (medium) — use existing authorization and error seams.** `require_kb`/`Role` and optional
  `SessionOrToken::require_write`; `AuthUser` routes do not accept personal access tokens. Audit
  entries via `ontonexus_store::audit::record(pool, Some(kb_id), actor, action, "dataset_import",
  Some(import_id), json!(...))`. Blob uploads use `state.blob` and sha256 content addressing; no
  filesystem paths, no subprocess/psql/docker calls in server code.
- **S-2 (medium) — job retry semantics.** Existing jobs retry with quadratic backoff unless an
  error is wrapped in `ontonexus_core::Terminal`. Validation/conflict errors should be terminal and
  leave the import failed with its report; transient DB/IO errors retry and resume from persisted
  resource checkpoints without duplicating records. Use `jobs::enqueue` integration and
  `jobs::status_in_kb` / existing status polling; do not create a second worker loop.
- **S-3 (medium) — limits and archive safety.** Enforce file count, per-file/total bytes,
  sheet/row/column/cell limits, decompressed zip size/entry limits, encoding fallback and
  hidden/merged/formula policies; reuse existing upload size model (`MAX_UPLOAD_BYTES = 100 MiB`
  currently set in `api/mod.rs`) and document configurable limits. Reject unknown/macro binaries;
  never evaluate formulas or follow external links.

### 6. Product / QA — **fits with acceptance criteria**

- **Q-1 (medium) — acceptance fixtures match the real repo.** Keep the Kangyang bundle
  acceptance counts (14079 atoms, 1378 entities, 983 attribute facts, 5 rules, 280 rule conclusions
  / M-QA-16/M-QA-17 behavior) plus multi-sheet and multi-file fixtures. Note the repo's existing
  Kangyang data count is a fixture baseline; the final expected numbers come from the checked-in
  `examples/kangyang/dataset/` at implementation time.
- **Q-2 (medium) — tests follow existing harness.** Use `ontonexus_store::test_db::url()` skip
  convention for DB tests, adjacent `#[path = "..."]` API test modules, and add a no-model test
  proving open-statement → explicit binding → `materialize` works for state relations/attributes
  (mirroring `phrase_alignment_declared_tests.rs`). Add a test that preview writes no rows to
  ontology/facts/rules and a retry test that resumes without duplicates.
- **Q-3 (low) — docs conventions.** Design docs/decisions are English; code comments are Chinese;
  UI copy lives in zh/en i18n. Update `docs/design/README.md` and `docs/decisions/README.md` with
  links when the plan lands.

## Required revisions to the plan (all incorporated after this review)

1. Replace the direct typed writer with **open statements → explicit deterministic bindings
   (including state relations/attributes, with honest binding provenance) → existing
   `materialize` + existing `reasoning::materialize`**, reusing store ontology/entity/name/rule
   helpers. No new typed-fact write path, no raw SQL, no subprocess/psql.
2. Drop the optional new crate; pin modules to `ontonexus-ingest::structured`,
   `ontonexus-server::{dataset_import, api::dataset_import_routes}`,
   `ontonexus-store::dataset_imports`, and existing `main.rs`/`api/mod.rs` registration; use
   existing test file patterns.
3. Align DB style/names with `ontology_imports` and migration conventions; retain existing
   `fact_evidence` provenance path and keep the v1 table set lean.
4. Change mapping update to `PATCH`; specify `AuthUser`/`require_kb`, `SessionOrToken` option,
   blob store, error codes, audit, job `Terminal` retry behavior, and existing response shapes.
5. Wire frontend explicitly: `router.tsx`, `Shell.tsx TABS` (or deliberate Library subview),
   `KbScope` if legacy path, zh/en i18n, `api.ts`, query invalidation/polling, `web/DESIGN.md`
   components/tokens and `pnpm guard` compliance; no new spreadsheet JS dependency.
6. Binding provenance is fixed to `decided_by = 'import'` (migration CHECK + `decide`/`settled` +
   tests); workbook metadata uses the verified calamine 0.37.0 APIs above, with narrow Phase 0
   fixture tests and an explicit ODS merge warning path — no hand-written XLSX parser and no
   unverified metadata promises.

## Remaining product choices (not architecture blockers)

- Replace/upsert and rollback depth (first cut: strict idempotent append/duplicate-skip + explicit
  conflict gates).
- Stacked headers beyond `header_rows`, CSV rule layout, and zip bundles (multi-file upload is in
  scope; zip is deferred). Preview is synchronous under limits in v1 (over-limit 422).
