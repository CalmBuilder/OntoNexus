# Structured import contract — multi-role contract/plan/code-fit review

- **Status**: Review complete · 2026-12-16 · findings applied to
  [structured-import-contract.md](structured-import-contract.md),
  [structured-import.md](structured-import.md),
  [0076-structured-dataset-import.md](../decisions/0076-structured-dataset-import.md),
  [README](README.md)
- **Reviewed**: [structured-import-contract.md](structured-import-contract.md) against
  [structured-import.md](structured-import.md), [ADR 0076](../decisions/0076-structured-dataset-import.md),
  and the current repository code (`crates/ontonexus-*`, `migrations/`, `web/src/`).
- **Purpose**: answer three questions before implementation starts:
  1. do the contract and plan agree?
  2. does the contract fit the current code and dependency graph?
  3. is the guidance for an AI coding agent to implement from plan + contract explicit enough?

## Verdict

The architecture and mostly exact shapes fit the current tree, but the first contract draft
had **seven implementation-level inconsistencies** that would have caused AI or human
implementers to code wrong behavior: a KB-wide record-map uniqueness that contradicted
ontology/rule updates, inline processing that still enqueued background jobs, a rule-preview
count definition that could diverge from `reasoning::materialize` fixpoint output, a reserved
evidence/qualifier interaction (`mood`) that would silently drop typed rows, ambiguous
multi-sheet schema compatibility rules, ambiguous cross-file foreign-key references, and a
parser date rule that would have required a forbidden dependency direction
(`ontonexus-ingest` → `ontonexus-extract`). In addition, the contract lacked an explicit
operator manual for combining plan + contract when prompting an AI agent. All findings were
fixed in the same pass; no frozen architecture decision was reversed.

## Roles and findings

### 1. Architecture / code-fit — **changes required (high)**

- **A-1 (high) — record-map uniqueness contradicted ontology/rules update options.**
  The draft DDL had `UNIQUE (kb_id, record_type, record_key)` and the duplicate table applied
  to all record types, while §2.3 also allowed `options.update_ontology` /
  `options.update_rules` to update the same ontology key/rule name in a later run. A second
  import updating an ontology definition or rule would have violated the unique index or been
  blocked as `record_key_conflict`. Fixed: data-record cross-run idempotency/conflict applies
  only to `entity`/`relation_fact`/`attribute_fact`; ontology/rule records are governed by
  their namespace+key / rule-name tables (`content_sha256` distinguishes duplicate vs changed
  definition); record-map indexes are per-import unique plus a **partial** unique index for
  data record types; record keys for ontology use normalized `key` and rules use
  `rule_key`/`name` (stable identity), while `content_sha256` hashes the full canonical record.
- **A-2 (high) — inline import processing would enqueue worker jobs and `bind_declared`.**
  `documents::create_with_version_and_processing` enqueues `process_document`;
  `documents::finish_processing_if_current` enqueues `extract_document` for statements;
  `extraction_open::run_open` enqueues `resolve_time`/`align_types`/`materialize_typed` and
  calls `phrase_alignment::bind_declared`. The draft only mentioned suppressing the first
  `process_document` enqueue, so background jobs could race the commit job, re-run extraction,
  or write temporary `ontology` bindings; no-model commits could enqueue an `align_types` job
  that fails without a chat model. Fixed: contract §2.5/§3/§4.2 now define import-mode
  internal variants (`documents::{create_with_version_and_processing_for_import,
  replace_content_for_import, finish_processing_if_current_for_import}`,
  `pipeline::process_import_statements_document`, `extraction::extract_import_document`) that
  reuse the same parse/chunk/open-extraction/evidence path but suppress all auto-enqueued
  follow-up jobs and `bind_declared`; commit explicitly drives `time_resolution::resolve_document`,
  stage-4 bindings, `materialize`, and `reasoning::materialize`. Existing public
  `process_document`/`extract_document` behavior remains unchanged.
- **A-3 (medium) — worker audit cannot require a user actor.**
  `audit::record` takes `actor_id: Uuid` but a background job has no session actor and
  `imported_by` is nullable (`ON DELETE SET NULL`). Fixed §5.10: HTTP actions use
  `audit::record`, worker `committed`/`failed` use existing `audit::record_opt` with
  `imported_by: Option<Uuid>` read from the import row.
- **A-4 (medium) — type binding kind-word choice needed to be explicit.**
  Existing `type_bindings` is keyed by normalized `kind_word` and the Kangyang script historically
  bound Chinese class labels. The contract now explicitly fixes imported `e.kind` and
  `type_bindings.kind_word` to the canonical normalized `type_key` (not display label): stable
  identifiers, no label collisions, no silent label binding; existing prose alignment behavior
  is unchanged. This matches `bound_map()`/`resolve_handle` lookup semantics.
- **A-5 (low) — settled holder return value wording.** `type_bindings::decide_and_apply_if_current`
  returns the existing `Acceptance::KeptPerson` variant when a write is rejected; contract now
  states that this false/not-written outcome covers any settled holder (`person` or `import`)
  without requiring an enum rename; the doc comment/SQL predicates are the required changes.

### 2. Data contract / parser — **changes required (high/medium)**

- **D-1 (high) — cross-file foreign key reference was ambiguous.** `schema.foreign_keys.reference`
  only had `resource_key`, but `resource_key` is unique per file, not per run (two files could
  both have `table:0`). Fixed JSON Schema/reference rules: reference requires `(filename,
  resource_key, fields)` (plus scope); missing/ambiguous target is
  `foreign_key_reference_invalid`, values missing are `foreign_key_missing`.
- **D-2 (high) — date coercion depended on a crate the parser cannot depend on.**
  `ontonexus-ingest` does not depend on `ontonexus-extract` (and extract does not depend on
  ingest; adding extract would pull LLM dependencies into the parser). Fixed Table Schema
  `date`/`datetime` coercion to strict ISO formats implemented in `structured`; attribute-fact
  value reading remains the existing `ontonexus_extract::attribute_value` in store/server
  preview (§2.2), preserving one value parser on the store side.
- **D-3 (medium) — multi-sheet same-role compatibility rules were implied but not defined.**
  Added exact compatibility signature `(target, type, required)` sorted set + exact
  `primary_key` list; incompatibility blocks with `multi_sheet_schema_incompatible` naming both
  resources; compatible resources concatenate at canonical-record layer and are validated as
  one role stream for cross-resource duplicate/rule/ontology checks. Added
  `multi_sheet_same_role.xlsx` positive/negative fixture expectations.
- **D-4 (medium) — `rows_read` was ambiguous.** Defined as data rows/items after header and
  empty-row skipping across non-ignored resources (header rows excluded); aligned with
  ValidationReport sample counts.
- **D-5 (low) — duplicate qualifier-key wording overclaimed serde behavior.** Replaced with
  explicit mapping-validation rejection (`qualifier_role_conflict`) and constant-column-value
  equality rule.

### 3. Graph / ontology / rules semantics — **changes required (high)**

- **G-1 (high) — reserved qualifier `mood` would break typed assertions silently.**
  Existing `materialize.rs::no_mood_spoken()` excludes any open statement with a speaking
  `mood` qualifier from typed rows. If structured import allowed a mapped qualifier role
  `mood`, preview could expect a typed row and commit would silently produce fewer typed facts.
  Fixed: preview blocks qualifier role `mood` with `reserved_qualifier`; registry updated.
- **G-2 (high) — preview rule count definition could diverge from `reasoning::materialize`.**
  The draft compared preview rule counts to `derived_facts` but did not state the fixpoint
  requirement or that one rule hit can yield multiple temporal rows. Fixed §2.6: shared helper
  must run the same multi-round fixpoint including typing conclusions feeding later rule
  subject scopes; `expected_matches` = number of live `derived_facts` rows per rule
  (unique DerivedKey incl. interval) that `reasoning::materialize` will produce, not raw
  `RuleHit` count; `hits`/`capped` reported separately; commit compares per-rule live
  `derived_facts` counts and fails terminally on mismatch.
- **G-3 (medium) — evidence copying to typed facts needed verification note.** Confirmed in
  `materialize.rs` that `fact_evidence` and `statement_qualifiers` are copied from open
  statements to typed rows; contract now records this as the basis of the typed provenance
  assertion (quote remains NULL for statements-sourced evidence; source quote lives in
  `evidence.quote` qualifier).
- **G-4 (medium) — direction-aware domain/range check added earlier was preserved and linked
  to `domain_range_mismatch`;** no new issue found in behavior, only needed to appear in
  issue registry (done).

### 4. API / DB / jobs / security — **changes required (medium)**

- **S-1 (medium) — issue download `format` invalid was not coded.** Added `bad_format` 422
  to HTTP error registry.
- **S-2 (medium) — endpoint/frontend invalidation parity.** Existing `RulesPanel` invalidates
  `["rules", kbId]`, `["graph"]`, `["entity", kbId]`; contract invalidation list now includes
  `["entity", kbId]` alongside ontology/rules/graph/documents/sources/dataset-import keys.
- **S-3 (medium) — worker failure status visibility.** The contract keeps `job_id` linkage
  and requires job handler to mark import `failed` when a non-terminal error occurs on the
  final attempt (`job.attempts >= job.max_attempts`) so import status never stays `running`
  forever; existing `jobs::mark_failed` behavior unchanged.
- **S-4 (low) — schema notes in §3 updated for partial data-record unique index and update
  semantics; no FGPA/extension change.**

### 5. Frontend / product consistency — **fits with clarifications**

- **F-1 (low) — route/TABS/i18n/API/query keys checked against actual files:**
  `router.tsx` `kbRoute.addChildren`, `Shell.tsx` `TABS`, `api.ts` `request<T>` envelope,
  i18n `Strings = typeof en`, and existing query key heads (`documents`, `sources`, `rules`,
  `ontology`, `graph`, `entity`) match. Invalidation list updated with `entity`.
- **F-2 (low) — UI guidance now explicitly states `pnpm guard && pnpm typecheck && pnpm build
  && pnpm test` matches `web/package.json`; standard template download remains out of v1.**
- **F-3 (low) — rule import scope wording added to plan §4.3 so UI/implementation does not
  present computed/relation/join rules as supported in v1.**

### 6. QA / acceptance / fixtures — **gaps fixed**

- **Q-1 (medium) — no fixture for same-role multiple sheets compatibility/incompatibility.**
  Added `multi_sheet_same_role.xlsx` and `multi_sheet_same_role_bad.xlsx` assertions in
  contract §8.2/§8.3 and negative matrix.
- **Q-2 (medium) — cross-cutting acceptance tests were only in design sections.** Added
  contract §8.4(item 6) explicit checklist: preview no-write snapshot for every negative
  fixture, transient failure retry/resume, terminal single attempt, cancel boundary, no-model
  success with no background job dependency, `rule_preview_mismatch` terminal failure,
  duplicate rerun all-skip/`source_id NULL`, existing parse/statements/ontology/rules suites,
  forbidden grep checks.
- **Q-3 (low) — hidden formula/merge/fixture counts and Kangyang rows originally had a
  calculation typo (`16509`, resources 7).** Corrected to 16499 rows / 8 resources, explicit
  `rows_read` definition, and sample ValidationReport replaced with exact multi-sheet counts
  so the contract example is self-consistent.

### 7. Plan / ADR / docs consistency — **mismatches fixed**

- **P-1 (medium) — plan §6.2 evidence wording could be read as writing source quote directly to
  `fact_evidence.quote`, contradicting statements push slot-0 null.** Plan now points to the
  contract exact rule: evidence fields compile to `evidence.<key>` qualifiers; document/chunk
  + `fact_evidence` (quote NULL) is citation carrier; `materialize` copies evidence.
- **P-2 (medium) — plan commit stage 3 did not state job/bind_declared suppression.** Updated
  to mention import-mode inline variants; contract is normative.
- **P-3 (medium) — plan §6.3 record_map wording still said unique `(kb_id, record_type,
  record_key)`.** Updated to partial data-record unique index and ontology/rule update rule;
  plan §9.1 record key wording updated for stable ontology/rule keys and precedence.
- **P-4 (low) — plan cancel wording (draft/queued only) differed from contract (also
  validated/running with boundary cooperation).** Aligned.
- **P-5 (low) — plan §4.3 lacked v1 rule conclusion scope note.** Added pointer to contract
  §2.2/§9.
- **P-6 (low) — contract had duplicate table lines from earlier edits.** Cleaned.

### 8. AI implementation guidance — **was under-specified; now explicit**

- **I-1 (high) — the contract did not say which document wins or how an AI should work
  through plan + contract.** Added contract **§10 “How to implement with the plan + contract
  (AI/human operating guide)”**:
  - authority/conflict order (code/locked API → contract → plan → ADR; stop and update
    contract first on mismatch);
  - mandatory reading order per work unit (anchors, task sections, guardrails, code, tests);
  - phase-to-contract-section/file/verification-command map (Phase 0–5);
  - 7-step work-unit loop (locate contract row → verify symbols → test/fixture first →
    implement in listed modules → targeted + regression checks → update docs if changed →
    report files/tests/blockers);
  - copy-paste AI task brief template with explicit non-negotiables and stop conditions;
  - definition of done and “stop and update docs” conditions;
  - exact repository verification commands (`cargo test -p ...`, migrate example, DB-required
    env var, `pnpm guard/typecheck/build/test`, `cargo test --workspace`).

## Decisions left unchanged / explicitly deferred

- `Type/kind` binding uses canonical `type_key`, not label; label-based binding for prose
  remains existing aligner behavior (no new automatic label binding).
- v1 rule import remains single-entity `typing`/`attribute` conclusions; computed/relation
  conclusions and joined conditions are explicit blockers, recorded as an open product choice.
- Replace/upsert/rollback, zip bundles, stacked headers >1, CSV child-table rule layouts and
  standard workbook template download remain deferred per plan §11/contract §9.
- No new crate, no new user-visible SourceKind, no parallel evidence table, no direct typed
  fact writes, no model call in preview/commit, existing `ontonexus_ingest::parse()` unchanged.

## Changes applied in this review

- `docs/design/structured-import-contract.md`: fixes for A-1..A-4, D-1..D-5, G-1..G-3,
  S-1..S-3, F-1..F-3, Q-1..Q-3 and new §10 operating guide; cleaned duplicate rows;
  added `reserved_qualifier`, `foreign_key_reference_invalid`, `bad_format`;
  partial record-map unique index; inline import-mode variants; stable ontology/rule record
  keys; rule derived-row/fixpoint definition; same-role schema compatibility; FK filename
  requirement; strict ISO table date types; worker `audit::record_opt`; `entity` invalidation.
- `docs/design/structured-import.md`: evidence carrier wording, import-mode stage 3,
  per-rule derived/fixpoint preview contract, partial record_map index/stable keys, cancel
  semantics, v1 rule scope, §10 pointer to contract operating guide.
- `docs/design/README.md`: added this review link alongside contract link.
- `docs/decisions/0076-structured-dataset-import.md`: added contract-review reference in
  Reviewed line; contract reference already present.

## Remaining risks to watch during implementation

- A coding agent must actually run the Phase 0 constraint-name query before writing migration
  0127 (`type_bindings_decided_by_check` generated name); this is deliberately not guessed.
- The import-mode extraction variants (suppressing follow-up jobs and `bind_declared`) are the
  most invasive server-side change; Phase 2/3 tests must prove existing statements push and
  normal extraction behavior stay unchanged.
- `dataset_import_record_map` partial unique index vs concurrent imports must be tested
  (same content → skip, different content → conflict) at commit recheck.
- Rule preview fixpoint must be tested with a typing rule feeding another rule if such data
  is allowed; v1 Kangyang fixture only exercises attribute rules.
- Keep the contract and code in sync when implementing `[new]` symbols; update this review/
  contract before coding if a better real-code name is discovered.
