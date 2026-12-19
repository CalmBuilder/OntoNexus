# 0076 · A structured dataset import is a contract, not a document upload

- **Status**: Accepted and implemented on `feature/structured-dataset-import` (migration 0127, parser, preview/commit API, import job, wizard, rule/attribute provenance); rollback/replace remains deferred for a later cut
- **Written**: 2026-12-16
- **Reviewed**: [../design/structured-import-review.md](../design/structured-import-review.md) (multi-role code-fit review, 2026-12-16); [../design/structured-import-review-2.md](../design/structured-import-review-2.md) (execution-order, acceptance and consistency review, 2026-12-16); [../design/structured-import-contract-review.md](../design/structured-import-contract-review.md) (contract/plan/code-fit and implementation-guidance review, 2026-12-16); [../design/structured-import-contract-review-2.md](../design/structured-import-contract-review-2.md) (whole-project/end-to-end workflow review, 2026-12-16); [../design/structured-import-readiness-review.md](../design/structured-import-readiness-review.md) (multi-role readiness/go-no-go review: GO for Phase 0, 2026-12-16)
- **Implementation contract**: [../design/structured-import-contract.md](../design/structured-import-contract.md)
  (Dataset Import Package v1 JSON Schema/manifest, API JSON, migration 0127 DDL, transforms,
  error codes, limits, Phase 0 fixture assertions; frozen before coding).
- **Related**: [0054](0054-a-source-may-push-statements-in-the-open-contract.md) (a source may push
  statements; this record is the user-facing typed dataset path beside it),
  [0012](0012-the-ontology-is-a-contract-not-a-suggestion.md) (ontology as contract),
  [0021](0021-a-rule-reads-attributes-and-concludes-a-type.md) and
  [0060](0060-a-rule-definition-has-a-history.md) (business rules and versions),
  [0037](0037-a-relation-carries-its-own-attributes.md) (qualifiers),
  [0044](0044-the-ontology-is-a-view-over-what-documents-say.md) (open statements vs typed graph),
  [0073](0073-a-scenario-pack-is-a-vocabulary-with-its-questions.md) (cold-start vocabulary packs).
  The detailed implementation plan is [../design/structured-import.md](../design/structured-import.md).

## 2026-12-19 amendment on dev

Migration 0131 extends data-record identity for explicit corrections of relation
and attribute facts. The default remains a conflict on different content.
An administrator can pin one completed predecessor and one replacement digest,
record a reason, preview again and commit a separate import. The old map and
the graph evidence survive. Controlled review excludes the retired source and
requires a fresh decision. Historical replay uses the frozen manifest. General
graph replacement and rollback remain outside this amendment.

See the [correction contract](../design/structured-import-contract.md#explicit-fact-corrections).

## Context

Today the UI can create a base, upload documents for model extraction, import an OWL/RDFS/TTL
ontology and edit business rules in the Rule panel. It cannot upload a deterministic structured
dataset (`json`, `jsonl`, `csv`, `xlsx`) and turn it into ontology, entities, typed facts, attribute
facts and business rules without a model. The `statements` source (0054) accepts the open extraction
contract, enforces a 64 KiB / 200-statement push limit and reaches typed facts only through phrase
alignment; it is an integration interface, not a dataset import workflow. The Kangyang dataset is
currently loaded by Python scripts that call REST plus direct database writes, which is not a
product capability.

Users also import spreadsheets with multiple sheets and multi-file import runs. A workbook is not one
table: sheets can carry different roles (entities, facts, attributes, rules), may be hidden or
empty, carry merged cells and formula cells, and one import run may put related tables in separate files
whose references must validate across files.

## Decisions

**1. Structured import is a KB-level workflow, not a new user-visible `SourceKind`.**
It has its own route, history and job kind. It does not enter the document parsing/chunking/LLM
extraction pipeline, and it does not add a source kind that would have to participate in connector
sync, token push and Library document views.

**2. Deterministic import writes through the existing open-graph → typed-view seam, not a second
typed-fact writer.**
Validated canonical records resolve ontology definitions through existing ontology store functions,
resolve/create entities and names through existing paths, and compile relation/attribute records
into open statements with evidence/qualifiers/time through the existing open-statement evidence
model. Because the contract already names the property, explicit deterministic property bindings are
written through `phrase_bindings` (including attributes and state relations, with honest binding
provenance and marks: **v1 adds `decided_by = 'import'`** to `phrase_bindings` and
`type_bindings` via migration CHECK updates (`phrase_bindings_decided_by_check` from 0113 and the
`type_bindings` generated check from 0065), conflict predicates `phrase_bindings::validate_decision`/
`decide_on` and `type_bindings::decide_with_basis`/new `bind_import` (private write without
`apply` entity projection; stage 3 owns entity typing), `phrase_bindings::stale`/
`type_bindings::stale` (`<> 'import'`, preserving existing person stale behavior), both `b.decided_by != "person"` guards in
`type_alignment.rs` (treating `Acceptance::KeptPerson` as rejected/not written), and
`phrase_alignment::settled`; model aligners never re-ask/overwrite import bindings, human `person`
still wins, never recording a machine decision as `person` and never repurposing `ontology`).
Type/kind bindings are written `decided_by='import'` in stage 2 before statements extraction via
new `type_bindings::bind_import` (no `apply` projection so out-of-plan entities are not silently
retyped and preview/commit entity `retype`/`reused` actions stay identical; existing normal
extraction still calls `apply_bound`; stage 3 owns entity typing). Existing `materialize` computes
the typed view, and business rules use
existing `business_rules` + `reasoning::materialize` with one shared evaluator for preview (preview
uses a pure shape validator + staged ontology resolution, never `validate_conclusion`/`ensure_is_a`
because typing validation INSERTs builtin `is_a`; commit creates/reuses it idempotently). No model,
no Python/docker/psql, no second typed-fact path, and preview and commit share the same stored
plan/hash (the `owl_import.rs` principle). Evidence carrier decision: each Import Run creates one
normal `statements` source (config records `structured_import_id`) and batches reuse the existing
internal statements validation/ingest/process/extract path, producing canonical
document/single-chunk/`fact_evidence` rows; no parallel evidence document writer or evidence table.
Import-mode extraction suppresses all side effects in `extraction_open::run_open` (auto jobs,
`bind_declared`, `apply_bound`, governance, review/pending, name embeddings) and uses new no-model
`time_resolution::resolve_import_document` based on shared `stated_reading` (ISO day+ only;
unresolved grade C) so commit makes zero model calls even with a configured chat model. Open
statement identity in `insert_open_statement` ignores time/qualifiers, so preview/commit block
`open_statement_conflict`; entity assurance creates/reuses rows via existing `create_entity`/
`adopt_type`/`names::record` (builtin `known_as` relation type and name facts are normal side
effects; `is_a` likewise for typing rules).

**3. The contract has three layers: package, physical table, graph mapping.**
- **Package**: an import run contains one or more files; each file exposes resources. A standard
  dataset bundle (our existing `ontology.json`, `knowledge_atoms.jsonl`,
  `entity_attributes.jsonl`, `business_rules.json`) is recognized automatically. A workbook is an
  ordered collection of sheet resources; every sheet is addressable as `file#sheet` and can be
  mapped, ignored or previewed independently.
- **Physical table contract** (borrowing Frictionless Data's Data Package / Table Dialect / Table
  Schema): encoding, delimiter, header rows, field types, constraints, missing values, primary and
  foreign keys, plus workbook-specific metadata (sheet name/index/state, merges, formulas).
- **Graph mapping contract**: each resource selects a role (`ontology.classes`,
  `ontology.relations`, `ontology.attributes`, `entities`, `relation_facts`, `attribute_facts`,
  `business_rules`) and maps columns/fields to that role's canonical fields with explicit
  transforms, constants, qualifiers and evidence fields. Mapping profiles are saved per base.

**4. Multi-sheet is first-class: read workbook metadata before rows and process one sheet at a
time.** Workbook metadata (sheet names, order, visibility, dimensions, merged ranges) is parsed
first; then each sheet is read row-by-row on demand. Hidden sheets are reported and ignored unless
explicitly selected; empty sheets are reported; sheet count and row limits apply. Multiple sheets
may map to the same role and are concatenated only when their mapped schemas are compatible.
Cross-sheet and cross-file references are validated by the preview. Formulas are never evaluated:
the cached value is read when present and the cell is reported with a warning. Merged cells are not
implicitly filled; an explicit fill-down transform may be chosen and is recorded in the mapping.

**5. An import run contains files/resources; each Import Run goes through discover → map →
validate/preview → commit job, processing resources in bounded Resource Batches.**
The full validation plan runs product-side before any write. Preview is read-only for ontology,
facts, rules, sources and documents (only draft import rows/blobs from upload may exist); in v1
preview runs synchronously under configured row/byte limits (over-limit returns 422
`preview_limit_exceeded`; async validation is deferred). Commit executes the stored validated
plan/hash in fixed stage order: (1) re-check plan, (2) ontology definitions and type/kind bindings,
(3) per-run statements source + Resource Batch ingest/process/extract, (4) explicit
`decided_by='import'` bindings + existing `materialize` (typed-count assertion), (5) existing
business-rules creation + existing `reasoning::materialize` (assert rule counts equal preview).
Each stage/resource batch stores a checkpoint; writes use explicit primary key or deterministic
record key; retrying within the same run resumes without duplicates. The worker handler's claim/
resume guard accepts the current `job_id` with `status IN ('queued','running')` (transient retries
leave the import `running`; `jobs::run_worker` startup orphan recovery requeues jobs only), and
`jobs::requeue_failed`/`jobs::failed_count` exclude `dataset_import_run` so generic failed-job
requeue/count UI never touches imports; failed import retry is only explicit `POST /commit`.
Conflict handling is explicit: existing ontology keys/rules with incompatible definitions block by
default; updates require an explicit option. Errors carry file, sheet, row, column, code and raw
value; blockers prevent commit.

**6. Provenance, history and rule participation are retained.**
Each import run records files (sha256), resources, mapping, operator, summary and error report;
a run links to its per-run `statements` source (`source_id`, NULL when all rows are skipped) and
`dataset_import_record_map` maps file/resource/row/record key to created entities/facts/rules.
Imported facts retain evidence from the source columns through existing `fact_evidence`/document/
chunk rows; imported attribute facts and business rules enter the existing rule engine, version
history and derived-fact/premise views. Idempotency scope is exact: retry/resume within one run
reuses the same deterministic `external_id`/checkpoints without duplicate docs/facts/evidence/
rules; a new run on identical content reports duplicate canonical record keys in preview and skips
them by default (zero writes/all-duplicate run completes with `source_id` NULL). The history page
shows counts and outcomes. A later cut adds explicit replace/upsert and rollback.

**7. The UI gets a dedicated structured import page and saves mapping templates.**
`/kb/$kbId/import` provides the wizard: upload multiple files → discover sheets/resources and
auto-detect standard bundle → map columns per resource (with reusable templates) → preview
statistics, diffs, expected rule matches and row issues → confirm and monitor progress → history.
It is wired through the existing `router.tsx`/`Shell.tsx` TABS (or deliberate Library subview),
`KbScope` if a legacy alias is wanted, zh/en i18n, `api.ts`, and `web/DESIGN.md` `ui/` shell/guard;
completion explicitly invalidates rules/ontology/graph/import queries (or adds a fully wired event
kind). The Ontology and Rules pages stay the places to inspect and edit the resulting ontology and
rules.

**8. One primary contract reference: Frictionless Data.**
The data contract, table dialect, schema, keys, constraints and validation report are modeled on the
Frictionless Data Package / Table Resource / Table Dialect / Table Schema / Validation Report
concepts; our contract is `Dataset Import Package v1`, inspired by Frictionless Data and not a claim
of full conformance. OntoNexus extensions (roles, graph mapping, qualifiers/evidence, preview diff,
rule dry-run, conflict policy) stay clearly outside that physical-table core. The Airbyte Protocol
is only an execution supplement for per-resource checkpoint/resume, schema-drift detection and an
idempotent destination; its connector vocabulary is not used in our API, tables or UI. SheetJS and
ExcelJS are only parser edge-case references for workbook/sheet structure, cell semantics and
bounded-memory multi-sheet reading. Public vocabulary is fixed as **Import Run**, **Resource**,
**Resource Mapping**, **Validation Report** and **Checkpoint**; terms such as `catalog`,
`configured catalog`, `stream` and `read` are not used in our design.

**9. Implementation uses the existing crates, modules, API and UI conventions.**
No new crate or user-visible `SourceKind`: parser/contract types live in
`ontonexus-ingest::structured` (existing `parse()` document behavior untouched); server
orchestration lives in `ontonexus-server::dataset_import`, shared statements validation/ingest in
`ontonexus-server::statements_push`, routes in `api/dataset_import_routes.rs` registered in
`api/mod.rs`; store access lives in flat `ontonexus-store/src/dataset_imports.rs`; migration follows
`ontology_imports` naming/style and the next descriptive number; jobs dispatch from
`main.rs::dispatch` with `Terminal` for permanent errors; tests follow adjacent
`#[path]`/`test_db` conventions; uploads use `state.blob`. The normative field/route/DDL/error/
fixture shapes are in [../design/structured-import-contract.md](../design/structured-import-contract.md).
Handlers use
`AuthUser` + `require_kb` and `PATCH` for mapping updates (`SessionOrToken` + `require_write` only
if PAT writes are required). Frontend follows `web/DESIGN.md` guard rules and existing i18n/query
conventions; no new client spreadsheet library is added. Workbook metadata uses the verified
`calamine 0.37.0` APIs (workbook-order `sheet_names`, `sheets_metadata` visibility, xlsx streaming
formula metadata, Xlsx/Xls merge APIs, `worksheet_formula` for xlsx/xls/ods); ODS merge ranges are
the known gap (not exposed by calamine), handled with existing `zip` + `quick-xml` detection +
warnings, no implicit fill and no hand-written XLSX parser. Phase 0 tests verify these APIs with
fixtures. The non-negotiable implementation guardrails in
[../design/structured-import.md §0](../design/structured-import.md) bind the implementer.

**10. Delivery order and acceptance gates are binding.**
Implementation follows [../design/structured-import.md §10](../design/structured-import.md) in order:
contract + fixtures frozen (contract §8.4 gate) → pure parser/validation (with limits/security tests)
→ migration/store/preview API (shared plan/reason evaluator, preview no-write tests) → commit job
(no-model binding/materialize, provenance, retry/duplicate-skip tests, Kangyang acceptance) → UI
wizard (guard/build/E2E) → hardening/regression/docs. No UI before API contract tests, no commit writer before
preview plan types/shared evaluator, and no deferring security limits to the final phase. The
frozen definitions and acceptance criteria in §9 of the design plan are pass/fail gates; changing a
frozen decision requires updating this record and the plan first.

## Consequences

- The UI gains deterministic import for JSON, JSONL, CSV, TSV, XLSX, XLS and ODS, including
  multi-sheet workbooks and multi-file import runs, with no LLM dependency.
- New tables and a new job kind are added; the importer must maintain existing graph invariants
  (open statements → explicit bindings → typed view, evidence, qualifiers, conflicts, audit,
  reasoning) rather than bypassing them.
- The Python import scripts remain useful as CLI/reference tests until the Rust path is proven,
  then can be reduced to API callers or retired.
- Large files need row/sheet/file limits, per-resource checkpoints and bounded memory; a workbook is
  never loaded in full into memory in the target design.

## Dead ends

- **Uploading spreadsheets through the document upload path and hoping the model extracts them
  deterministically.** The documented spreadsheet parser renders tables to Markdown for the model;
  it is not a row/column contract and cannot enforce ontology keys, types, duplicates or rules.
- **Reusing the statements push endpoint as the UI backend.** Its 64 KiB/200-item cap, open
  contract with no property/class slots and phrase alignment are deliberate for push integrations;
  the structured import knows typed keys and must not pass through phrase guessing.
- **Treating a workbook as its first sheet.** Multi-sheet workbooks are common; silently ignoring
  sheets loses data and misreports import counts.
- **A second direct typed-fact writer.** Bypassing the open-statement → binding → `materialize`
  seam would create a parallel typed path beside `typed_fact_sources`, temporal reconciliation,
  source cleanup and evidence views; structured import compiles into the existing seam instead.
- **A second CSV dialect guesser detached from a resource contract.** Frictionless Data separates
  dialect (encoding/delimiter/header rows) from schema (fields/constraints/keys) and reports
  validation per resource; copying that separation avoids hardcoded CSV/Excel assumptions.

## Resolved decisions and remaining product choices

Resolved for v1 (also enforced by the implementation guardrails in
[../design/structured-import.md §0](../design/structured-import.md)):

- Evidence carrier = per-Import-Run normal `statements` source + existing document/single-chunk/
  `fact_evidence` pipeline; no parallel evidence path.
- Binding provenance = `decided_by = 'import'` in both `phrase_bindings` and `type_bindings` with
  migration CHECK/`decide`/`settled`/`type_alignment` protection/tests; explicit state marks;
  never `person`/repurposed `ontology`; human `person` overrides import.
- Workbook metadata = locked `calamine 0.37.0` verified APIs; ODS merge gap handled by existing
  `zip` + `quick-xml` warning scan, no implicit fill; no hand-written XLSX parser; formulas use
  cached values + warnings, never evaluated.
- Formula/merged/hidden defaults: hidden sheets ignored unless selected, merged cells not
  implicitly filled, explicit warnings/blocks as documented in the design plan.
- Code-fit constraints verified against current source: `job_priority(kind)` priority-0 addition
  + reindex; worker claim/resume/requeue exclusion; `run_open` import-mode side-effect suppression;
  no-model `resolve_import_document`/shared `stated_reading`; public `span_of`; preview rule shape
  validation without `ensure_is_a` and staged full enabled-rule fixpoint; `insert_open_statement`
  identity collision blocker; entity normalization/`known_as`/`is_a` builtin side effects and
  fixture counts; failed `dataset_import_run` retry only via explicit commit.

Remaining product choices (do not change frozen architecture decisions without updating this ADR):

- Whether zip bundles should be accepted (multi-file upload is in scope; zip is deferred).
- Replace/upsert semantics and rollback depth: first cut is strict, idempotent append/duplicate-skip
  + explicit conflict gates; a later cut can add replace and undo of an import run.
- Multi-row stacked headers beyond `header_rows` (v1 `header_rows=1`) and CSV rules table layout
  besides JSON cells.
- Rule import beyond `typing`/`attribute` single-entity conclusions (computed/relation conclusions
  and joined conditions are explicitly blocked in v1) and a parametric workbook template generation
  endpoint (a static Kangyang sample template zip is now downloadable from the import page; zip
  upload remains deferred).
