# Structured dataset import (proposed)

> **Status**: Proposed design · 2026-12-16 · not implemented yet.
> Decision record: [0076](../decisions/0076-structured-dataset-import.md).
> This file is the implementation plan; the current system only has document upload/LLM extraction,
> OWL/TTL ontology import and the statements push interface.

## 0. Implementation guardrails (non-negotiable)

These decisions are final for v1. An implementation that needs to change one stops and updates
this plan + ADR 0076 first; it does not silently invent an alternative path.

- **Reuse the existing crates and module map.** No new crate and no new user-visible `SourceKind`.
  Parser/contract code goes in `crates/ontonexus-ingest/src/structured/`; orchestration in
  `crates/ontonexus-server/src/dataset_import.rs`; routes in
  `crates/ontonexus-server/src/api/dataset_import_routes.rs` registered in `api/mod.rs`; store access
  in `crates/ontonexus-store/src/dataset_imports.rs`; job dispatch in `main.rs::dispatch`. Keep
  `ontonexus_ingest::parse()` document behavior untouched.
- **No second typed-fact path.** Structured records compile to the existing open statement seam
  (entities/kinds/names, open statements, evidence, qualifiers, time mentions) + explicit
  deterministic `phrase_bindings`; existing `materialize` computes the typed view and existing
  `reasoning::materialize` computes rule conclusions. Never insert typed `facts` directly.
- **Evidence uses the existing statements source pipeline.** Each Import Run creates one normal
  `statements` source (config records `structured_import_id`); batch payloads use the existing
  contract validation/ingest/process/extract helpers so documents, single chunks, `fact_evidence`,
  versions, tombstones, cleanup and export stay canonical. No parallel evidence document/chunk
  writer and no parallel evidence table.
- **Binding provenance is `decided_by = 'import'`.** Migration 0127 updates the `phrase_bindings`
  CHECK constraint (inspect the real constraint definition before writing SQL); extend
  `phrase_bindings::decide`'s accepted values and `phrase_alignment::settled` so the model aligner
  never re-asks or overrides an import binding. Never record an import decision as `person` or
  reuse `ontology` for state relations or value attributes. State relations require explicit `marks` from
  the mapping; missing required marks is a preview blocker, not a guess.
- **No shelling out or raw writes.** Server code never calls Python, docker, psql or raw SQL
  outside store modules/migrations. Use existing `AuthUser` + `require_kb`, `ApiResult`,
  `AppError::invalid(code, ...)`, `state.blob`, `audit::record`, `jobs` (`Terminal` for permanent
  failures) and `PATCH` for mapping updates.
- **Workbook facts are verified, not assumed.** Use `calamine 0.37` APIs verified from the locked
  source (see §8/Phase 0): `sheet_names()`, `sheets_metadata()` (`Sheet { name, typ, visible }` /
  `SheetVisible::{Visible,Hidden,VeryHidden}`), xlsx `worksheet_cells_reader` with
  `next_cell_with_formula_metadata()`/`next_cell_with_formula()`, Xlsx/Xls
  `merge_cells_by_sheet_name`/`_by_sheet_id`, and `worksheet_formula`. ODS merge metadata is the
  known gap: use existing `zip` + `quick-xml` to detect spans/covered cells and warn; do not
  silently treat merged cells as ordinary empties and do not hand-write an XLSX parser. Formulas
  use cached values + warning (missing cached value = empty + warning), never evaluate formulas.
- **Preview is read-only and the same plan is committed.** Preview never writes ontology, facts,
  rules, sources or documents; commit verifies the same stored plan/mapping/file hashes. Blockers
  prevent commit; conflict/updates are explicit options; every issue has file/sheet/row/column/
  code/raw value.
- **Frontend follows existing conventions.** `router.tsx` route + `kbRoute.addChildren`,
  `Shell.tsx` TABS entry (or explicit Library subview), zh/en i18n, `api.ts` typed queries,
  `web/DESIGN.md` / `pnpm guard` `ui/` shell and token rules, no new JS spreadsheet library;
  completion explicitly invalidates dataset-import/rules/ontology/graph queries and progress polls
  (or a fully wired AppEvent kind tested across state/useKbEvents/queryDefaults).
- **Do not hallucinate symbols or capabilities.** Before coding, read the current source and the
  locked `calamine 0.37.0` API; never invent a function, migration, constraint name or route shape.
  If a fact is not in code or the crate, stop, record it as an explicit warning/open item, and do
  not claim it. Tests must prove preview no-write, no-model open→binding→materialize (attribute +
  state), retry/resume idempotency, and the Kangyang fixture before calling a phase done.

## 1. Goal

Add a first-class **Structured Import** workflow to a knowledge base so a person can upload
deterministic data files and turn them into a typed graph plus business rules without a model:

- **Formats**: JSON, JSONL/NDJSON, CSV, TSV, XLSX, XLS, ODS.
- **Multi-file**: one import run can contain several files at once.
- **Multi-sheet**: an XLSX/XLS/ODS workbook is an ordered collection of sheet resources; each sheet
  can be mapped to a different role or ignored. Multiple sheets can feed the same role and are
  concatenated only after schema compatibility checks.
- **Content roles**: ontology definitions (classes, relations, attributes), entities, relation
  facts, attribute facts, business rules.
- **Two modes**:
  1. **Standard bundle auto-detection** for our existing dataset files (`ontology.json`,
     `knowledge_atoms.jsonl`, `entity_attributes.jsonl`, `business_rules.json`, `entities.json`).
  2. **Mapped tables** for arbitrary CSV/Excel/JSON tables via a column-mapping wizard.
- **Flow**: Upload/Discover → Map → Preview + validate (no writes) → Commit (checkpointed background job) → History/progress/result/error report.
- **Guarantees**: deterministic (no LLM required), idempotent, auditable, explicit conflicts,
  provenance per imported record, business-rule participation and existing graph invariants.

## 2. Current code audit

Paths below are from the Rust/React tree in this repository.

### 2.1 What exists and can be reused

| Area | Existing code | Reusable idea | Limit for structured import |
|---|---|---|---|
| KB creation | `web/src/pages/MyKbs.tsx`, `crates/ontonexus-server/src/api/kbs.rs` | Base creation and role checks | No dataset import entry |
| Document upload | `crates/ontonexus-server/src/api/documents_routes.rs::upload`, `web/src/pages/Library.tsx` | Multipart upload, blob store by sha256, document versions, KB-scoped permissions | Feeds `process_document` → parsing/chunking/LLM extraction; not a structured contract |
| Spreadsheet/CSV parsing | `crates/ontonexus-ingest/Cargo` deps `calamine`, `csv`, `zip`, `chardetng`; `parsers.rs` parses xlsx/xls/ods/csv/tsv | Format/encoding/date/merge handling experience; workspace already has dependencies | It renders tables to Markdown for extraction; xlsx path has a 2000-row render limit and discards raw row/column semantics |
| Ontology import | `crates/ontonexus-server/src/api/ontology_routes.rs::{preview_import,apply_import,list_imports}`, `owl_import` | Two-step upload → preview plan → apply → history; Editor permission; upload size cap; audit/event refresh | Only OWL/RDF/TTL; no JSON/CSV/Excel, no graph entities/facts |
| Statements push | `sources_routes.rs::push_statements`, `pipeline.rs` (`pushed_statements`), `extraction_open.rs` | Deterministic contract parse without a model; identity/version/tombstone semantics; evidence as document | 64 KiB/200-item cap; `e/s/n` open contract has no property/class slot; reaches typed facts through phrase alignment; integration interface, not a UI workflow |
| Business rules | `api/rule_routes.rs`, `store::business_rules`, `store::reasoning`, `web/src/pages/RulesPanel.tsx` | Rule CRUD, condition/conclusion validation, version history, matches, materialized `derived_facts`, `list_rules`/`rule_matches` tools | No batch/import preview path; no rule/attribute dataset mapping |
| Jobs | `store::jobs` (`FOR UPDATE SKIP LOCKED`), `server/src/main.rs::dispatch` | Retry/backoff, job dedupe, worker concurrency, progress persistence patterns | No dataset import job/stage/checkpoint yet |
| Frontend patterns | `Ontology.tsx` `ImportPanel` (preview/apply/file picker), `Library.tsx`, `RulesPanel.tsx`, `api.ts` | Wizard patterns, React Query invalidation, role-aware buttons, i18n | No multi-sheet/multi-file import page |

### 2.2 Gaps

- No backend canonical model, parser, mapper, validator, diff/preview planner or idempotent writer
  for structured data.
- No multipart endpoint accepting several dataset files and exposing per-file/per-sheet resources.
- No tables for import runs, files/resources, mapping profiles, row issues, checkpoints or
  provenance links.
- No UI for workbook sheet selection, column mapping, preview diff and import progress.
- Rule/attribute bulk import exists only as Python scripts using REST plus direct database writes
  (`kangyang/scripts/import_business_rules.py`), not as server code.
- No tests or acceptance fixtures for multi-sheet/multi-file structured imports.

## 3. Reference hierarchy, conformance boundary and prior art

We do not copy code. The references are not peers; they have one primary contract source and two
supplementary roles, so the design cannot drift into a patchwork of unrelated models:

1. **Primary reference — Frictionless Data**: the data contract, table dialect, table schema, keys,
   constraints and validation report.
2. **Supplementary flow reference — Airbyte Protocol**: only checkpoint/resume, schema-drift
   detection and idempotent destination semantics for the commit job. Its connector vocabulary is
   not part of our public API, database names or UI.
3. **Parser edge-case supplements — SheetJS and ExcelJS**: workbook/sheet structure, cell semantics,
   multi-sheet pitfalls and bounded-memory row reading. They do not define a contract or workflow.

### 3.1 Primary reference: Frictionless Data — package, dialect, schema, validation report

Reference: [Table Schema](https://datapackage.org/standard/table-schema),
[Data Package / Table Dialect / Table Schema](https://framework.frictionlessdata.io/docs/guides/describing-data.html),
[validation report](https://framework.frictionlessdata.io/docs/guides/validating-data).

Frictionless Data defines a layered contract: a **Data Package** (`resources` container), a
**Data Resource** (path, format, media type, encoding, schema), **Table Dialect**
(`delimiter`, `headerRows`, quote/escape/line terminator), **Table Schema** (`fields` with
types/formats/constraints, `missingValues`, `primaryKey`, `uniqueKeys`, `foreignKeys`), and a
**Validation Report** grouped per task/resource with row/column labels, stats and errors.

**Adopted conformance subset (v1):**
- Package → Resource model; a resource is a file or one workbook sheet, addressed by a stable
  resource key;
- per-resource table dialect: encoding, delimiter, header rows, sheet, missing-value sentinels;
- per-resource table schema: field types, required/constraints, `missingValues`, primary key,
  unique keys and foreign-key references across resources;
- validation report grouped by resource with row number, column/field, error code, message, raw
  value, counts and downloadable full report;
- duplicate column labels and missing required fields are explicit errors; no silent coercion.

**OntoNexus extensions (our layer, not part of Frictionless):**
- resource `role` and graph mapping fields (`ontology.*`, `entities`, `relation_facts`,
  `attribute_facts`, `business_rules`);
- transforms, constants, qualifiers and source-evidence columns;
- graph preview diff, conflict gates, expected business-rule match counts and rule dry-run;
- import run/history, mapping templates, idempotent record keys, provenance links and audit.

**Explicitly out of scope in v1:** claiming full Frictionless compliance, implementing every
Frictionless field type/format, remote resources/registry lookup, or fetching data by URL. Our
contract is named **Dataset Import Package v1** and described as *inspired by Frictionless Data;
not a Frictionless-conformance claim*.

### 3.2 Supplementary flow reference: Airbyte Protocol — checkpoints and idempotent sink

Reference: [Airbyte Protocol](https://docs.airbyte.com/platform/understanding-airbyte/airbyte-protocol),
[checkpointing](https://airbyte.com/blog/checkpointing).

Airbyte's protocol separates schema discovery from a user-configured replication plan and emits
records with state/checkpoint messages so a sync can resume; declared schemas detect schema changes,
delivery is at-least-once and destinations deduplicate or upsert by primary keys.

**Borrowed execution ideas only:**
- persist a per-resource checkpoint (`resource_id`, batch index, record counts) and resume after the
  last committed batch;
- at-least-once commit job + idempotent destination using primary/natural record keys;
- detect schema drift when a saved mapping template is reused against changed headers and show a
  diff instead of silently mapping wrong columns;
- report progress per resource.

**Not adopted:** Airbyte's connector protocol vocabulary and sync-mode framework. Our public
lifecycle is `Upload/Discover → Map → Preview → Commit → History`; our terms are **Import Run**,
**Resource**, **Resource Mapping**, **Validation Report** and **Checkpoint**. Terms such as
`catalog`, `configured catalog`, `stream` and `read` are not used in our API, database tables or UI.

### 3.3 Parser edge-case supplement: [SheetJS/sheetjs](https://github.com/SheetJS/sheetjs)

Reference: [Workbook object model](https://docs.sheetjs.com/docs/csf/book), [import example](https://docs.sheetjs.com/docs/getting-started/examples/import).

- SheetJS represents a workbook as an ordered `SheetNames` list plus a `Sheets` map; every sheet can
  be read independently. Its documentation distinguishes raw values from formatted text, supports
  `header: 1` array rows, header detection/`sheet_to_json` options, and exposes merged ranges
  (`!merges`) and hidden/merged-cell caveats.
- **Borrowed ideas**: model a workbook as an ordered collection of sheet resources, never as "the
  first sheet"; keep header-row selection, raw vs formatted cell values and merged cells explicit;
  report empty/hidden/merged sheets and cells instead of silently dropping them.
- **Not borrowed**: the JS library itself; our parser lives in `ontonexus-ingest` with Rust crates
  (`calamine`, `csv`, `zip`, `chardetng`).

### 3.4 Parser edge-case supplement: [exceljs/exceljs](https://github.com/exceljs/exceljs)

Reference: [README](https://github.com/exceljs/exceljs/blob/master/README.md), [streaming reader](https://github.com/exceljs/exceljs/blob/master/UPGRADE-4.0.md), issues [#2790](https://github.com/exceljs/exceljs/issues/2790), [#3064](https://github.com/exceljs/exceljs/issues/3064), [#2663](https://github.com/exceljs/exceljs/issues/2663).

- ExcelJS offers a streaming `WorkbookReader` with per-worksheet and per-row iteration; its issue
  tracker documents bugs around >100 sheets, sheet order/names and race conditions. Full workbook
  loading keeps all sheets in memory.
- **Borrowed ideas**: two-phase workbook open — first read workbook relationships/central
  directory/metadata for ordered sheet names, visibility, dimensions and merges; then read rows
  incrementally for one selected sheet at a time. Do not rely on archive entry order for sheet order
  or names; cap sheet count; process sheets sequentially so memory is bounded by one sheet; test
  100+ sheets, hidden/empty sheets and workbook-created files.
- **Limits**: implement the two-phase pattern in Rust rather than proxying a Node API.

### 3.5 Unified vocabulary

| Concept | Canonical term | Meaning |
|---|---|---|
| One import attempt | **Import Run** | One uploaded multi-file set, mapping, preview, commit job and history row |
| One addressable table source | **Resource** | A JSON/JSONL table or one worksheet of an Excel/ODS file; `resource_key = sheet:<sheet_index>:<sheet_name>` or `table:<index>` |
| A bounded processing chunk of one Resource | **Resource Batch** | Rows in one statements document/checkpoint unit (size-limited by record/byte caps); "batch" is not the whole multi-file upload |
| Dialect + schema/mapping per resource | **Resource Mapping** | Header row, encoding/delimiter/sheet, field mapping/transforms, role, record key |
| Dry-run validation result | **Validation Report** | Per-resource counts, row/column issues, ontology/graph diff, expected rule matches |
| Resume cursor | **Checkpoint** | Last committed `(resource_id, batch_index, record_counts)` for retry/resume |
| Workflow steps | **Upload/Discover → Map → Preview → Commit → History** | Public UI and API flow names; map update invalidates validation |
| Multi-file set | **files in one Import Run** | Avoid calling the whole upload a "batch"; one run may contain many Resources × Resource Batches |

### 3.6 Summary of borrowed ideas

| Source | Role | Borrowed model | Where it lands in our design |
|---|---|---|---|
| Frictionless Data | **Primary contract reference** | Package/Resource/Dialect/Schema; primary/foreign keys; validation report | Package contract, per-resource mapping, validation report/issues API, cross-resource references |
| Airbyte Protocol | Flow supplement | Per-resource checkpoint/resume; schema drift; at-least-once + idempotent sink | Commit job stages/checkpoint, retry/resume, template drift warning, idempotent record keys |
| SheetJS | Parser edge-case supplement | Workbook = ordered sheet resources; raw/formatted values; headers; merges | Workbook discovery, `dataset_import_resources`, sheet mapping/preview, merge/formula warnings |
| ExcelJS | Parser edge-case supplement | Metadata-first two-phase open; one-sheet-at-a-time bounded memory; multi-sheet limits | Parser design in `ontonexus-ingest::structured::table_reader`, sheet-count tests |

## 4. Contract design

### 4.1 Package layer (`DatasetImportPackage` v1)

An import run has a KB, operator, name and one or more uploaded files. At preview time the server
turns files into **resources** (a JSON/JSONL file is one or more logical resources; an Excel file
is one resource per sheet). A standard bundle is recognized by filenames and object keys; an
arbitrary table gets a resource role and mapping from the wizard.

Optional `dataset-manifest.json` (future export/template-friendly form) can describe the same
structure so a saved package is self-describing. It is optional in the first cut; the mapping
stored on the import run already acts as the package contract.

### 4.2 Physical table contract

Per resource (`file_id`, `sheet_name`, `sheet_index`):

- **Dialect**: encoding (`utf-8` default, detect UTF-16/GB18030 via `chardetng`), delimiter
  (`csv`, `tsv`, auto-detect among `,;\t|`), quote/escape, `header_rows` (default 1, user-selectable
  with preview; support multi-row stacked headers later), `sheet_name/index`, `skip_empty_rows`.
- **Schema** (per mapped column):
  - `source_name` (original header), `source_index` (column position, A/B/C),
  - `field` (canonical target field),
  - `type` (`string|number|integer|boolean|date|datetime|json|string_array`),
  - `required`, `missing_values` (default `[""]`), `dtype_override` if Excel mixed cell types,
  - `transform` (trim, split multi-value delimiter, JSON parse, fixed constant, map values),
  - `constraints` (non-empty, enum, min/max, unique) — validated before graph checks.
- **Workbook metadata** reported in the resource: sheet visibility/state (`visible|hidden|very_hidden`),
  row/column dimensions, merged ranges, formula cell count. Policies:
  - Hidden sheets are ignored unless explicitly selected; reported in the Upload/Discover output.
  - Formula cells use the cached value if present and emit `formula_cached_value` warning; formula
    evaluation is out of scope. Cells with no cached value are empty + warning.
  - Merged cells are not implicitly filled. The wizard can choose an explicit fill-down/right
    transform (`fill_merged`), recorded in mapping, and the preview shows the filled values.
  - Duplicate/blank header labels produce blockers (or require user rename mapping); column
    positions are preserved so mapping is stable even with blank headers.
- **Primary key**: optional user-selected column(s) or a deterministic natural key for record
  identity/idempotency; no PK means the record key is computed from canonical fields (documented in
  the plan/result).

### 4.3 Graph mapping contract

Each resource chooses one role and maps columns to canonical fields. Standard roles:

| Role | Canonical fields |
|---|---|
| `ontology.classes` | `key`, `label`, `parent?`, `description?` |
| `ontology.relations` | `key`, `label`, `temporal?`, `relation_category?`, `domains[]`, `ranges[]`, `is_transitive?`, `is_symmetric?`, `inverse_of?`, `sub_property_of?`, `description?` |
| `ontology.attributes` | `key`, `label`, `datatype`, `unit?`, `domains[]`, `description?` |
| `entities` | `name`, `type_key`, `aliases[]?`, `external_id?`, `properties?` |
| `relation_facts` | `subject`, `subject_type?`, `predicate`, `object`, `object_type?`, `record_id?`, `qualifiers?`, `evidence?`, `when?`, `ended?` |
| `attribute_facts` | `subject`, `attribute`, `value`, `unit?`, `record_id?`, `qualifiers?`, `evidence?` |
| `business_rules` | `rule_key?`, `name`, `description?`, `subject_type_key`, `conditions[]`, `conclusion{...}`, `review_status?` |

Roles compile deterministically into canonical records/open statements with explicit contract
bindings; no model call decides what a relation means. Qualifiers and evidence are supported as
structured columns (`qualifiers.<key>`,
`evidence.source_name/url/version/locator/quote`) or JSON-valued columns. Nested fields like
`conditions` / `domains` use JSON cells in CSV/Excel or normalized child sheets (`rule_conditions`)
with a rule key reference in a later cut; the first cut can require JSON cells for complex fields
and the standard bundle JSON files for rules.

**Standard roles auto-detection**: inspect filename + top-level keys/headers:
- `knowledge_atoms.jsonl` rows with `knowledge_id`, `predicate`, `subject`, `object` →
  `relation_facts`
- `entity_attributes.jsonl` rows with `attribute_key`, `value` → `attribute_facts`
- `business_rules.json` with `attribute_defs`, `rule_defs` → `ontology.attributes` + `business_rules`
- `ontology.json` with `classes`, `relations`, `attributes` → ontology roles
- `entities.json` array with `name`, `type_key` → `entities`
- Excel/CSV sheets named `classes/relations/attributes/entities/facts/attribute_facts/rules` (with
  header aliases) → suggested role; anything else needs user mapping.

### 4.4 Saved templates

A template stores per-resource mapping by sheet-name pattern + column header names (not only by
column index; index is a fallback) plus dialect and transforms. Reusing a template against changed
headers shows a schema-drift diff and blocks until the user confirms/updates the mapping.

## 5. Multi-sheet and multi-file behavior (explicit requirements)

### 5.1 Workbook discovery and sheet resources (Excel/XLS/ODS)

1. Parse workbook metadata first: sheet names in workbook order, sheet index, state, dimensions,
   merged ranges and formula presence. Do not load all sheet values.
2. Return `resources[]`: each sheet has a resource key `sheet:<sheet_index>:<sheet_name>` (scoped by `file_id`; the canonical database example is `sheet:2:名称`), row/column counts
   (bounded sample), guessed role from sheet name/header signature, header-row candidate and schema
   sample; hidden/empty sheets are shown with their state.
3. For each selected sheet, read rows incrementally via a bounded row reader; mapping validation and preview
   operate **per resource** and aggregate to the run; a sheet ignored by the user contributes zero
   rows and a recorded reason.
4. Multiple sheets mapped to the same role are concatenated at the canonical-record layer only if
   their mapped physical schemas (field types/required) are compatible; otherwise the preview
   reports a blocker naming both resources. Cross-sheet foreign keys are resolved against the
   union of resources in the run.
5. Sheet/row/cell limits are enforced before/during reading; an exceeded limit is a blocker error,
   not silent truncation. Workbook files are zip-protected with decompressed-size/entry-count
   limits to avoid zip bombs.

### 5.2 Multi-file import runs

1. One upload may contain multiple files (JSON/JSONL/CSV/Excel; duplicate content by sha256 is
   reported and skipped/rejected explicitly). Files are stored in the blob store; file metadata and
   sha256 are recorded.
2. Discovery walks every file → resources; the wizard groups by file and sheet; standard bundle
   roles can be accepted in one action, mapped tables show one mapping card per resource.
3. Preview validates the whole batch before any write: global schema, duplicate record keys across
   resources/files, entity references across files, cross-file foreign keys, ontology references,
   rule expected-match counts. Summary shows per-file and per-sheet counts; issue report includes
   file/sheet/row/column.
4. Commit order is derived from roles, not upload order: `ontology.*` → `entities` →
   `relation_facts` / `attribute_facts` → `business_rules` → materialize. A job processes one
   resource/batch at a time; the run exposes progress per resource, per-file/sheet counts and
   status. Each committed batch writes a checkpoint (`resource_id`, batch index, record counts);
   retry resumes after the last checkpoint with idempotent record keys. Overall status is never
   `completed` unless every non-ignored resource is completed.
5. An import run can also contain references to entities already in the base (by name+type or external id);
   preview separates new vs existing entities and duplicate facts, and conflicting existing rule or
   ontology definitions are blocked unless an explicit update option is chosen.
6. Zip/tar archives are **not** in the first cut; multi-file upload covers the batch use case.
   Adding archive upload later only wraps the same discovery function with archive scanning/limits.

## 6. Backend design

### 6.1 New modules

- `crates/ontonexus-ingest/src/structured/` (no new crate in v1; keep the existing ingest crate
  and leave `ontonexus_ingest::parse` document behavior unchanged):
  - `format.rs`: format/encoding detection, magic-byte checks, limits.
  - `workbook.rs`: metadata-first workbook open; sheet list/state/dimensions/merges; bounded row
    reader per sheet; uses `calamine`/`csv`/`chardetng`/`zip` (do not reuse Markdown table renderer or its
    2000-row limit).
  - `json.rs`: JSON array/object and JSONL incremental reading; standard bundle schema detection.
  - `canonical.rs`: canonical resource/field/record types, role schemas, record key derivation.
  - `mapping.rs`: header matching, template application, transforms, constants, qualifiers/evidence.
  - `validate.rs`: pure table-level validation only — dialect/schema/constraint/cross-resource
    foreign-key checks and issue codes (Frictionless-style task/row/field/code/stats). Graph-aware
    ontology/entity/fact duplicate checks and rule dry-run live in the server/store using existing
    `ontonexus-store` + `ontonexus-reason`; `ontonexus-ingest` must not depend on store/reason.
- `crates/ontonexus-store/src/dataset_imports.rs`: run/file/resource/template/issue/provenance/
  checkpoint tables and queries.
- `crates/ontonexus-server/src/dataset_import.rs`: orchestration: upload discovery, mapping/preview,
  commit job, progress/result assembly, rule/ontology/graph writer integration.
- `crates/ontonexus-server/src/api/dataset_import_routes.rs`: REST endpoints; register in
  `api/mod.rs`.
- `crates/ontonexus-server/src/main.rs::dispatch`: job kind `dataset_import_run` (and later
  `dataset_import_validate` if previews move async).

### 6.2 Store/write path: use the open-graph → typed-view seam

Structured import is deterministic, but it is not a second typed-fact write path. It reuses the
existing graph seams (review findings A-1/G-1):

- **Ontology definitions**: call existing `ontonexus_store::ontology::{create_entity_type,
  create_relation_type, ...bulk}` functions and their validation (key/temporal/domain/range/
  label normalization) with explicit conflict rules; the preview shows the normalized result.
  Never insert ontology rows directly.
- **Entities, kinds and names**: reuse existing entity/name/type-binding helpers; a structured
  `type_key` resolves through ontology keys and records type provenance according to existing
  entity semantics. Names remain claims (0041).
- **Open statements**: compile every relation/attribute record into an open statement using the
  existing open-statement path (`graph::insert_open_statement` semantics), with evidence from the
  source columns (`graph::add_evidence_located`), qualifiers (`graph::add_statement_qualifier`)
  and time mentions where applicable. Evidence lives in the existing document/chunk +
  `fact_evidence` model so Library, citations, provenance and export keep working. The import
  record map links source file/sheet/row to the created entities/facts/rules; do not create a
  separate evidence table that evidence/export views ignore. **Decision (v1):** each Import Run
  creates one normal `statements` source (`name = "结构化导入 · <run name>"`, config stores
  `structured_import_id`) when at least one non-duplicate row is committed (an all-duplicate run
  writes nothing and leaves `source_id` NULL), and resource batches go through a shared internal
  form of the existing `handle_statements_push` validation + `ingest_item_with_outcome` pipeline
  (not HTTP token auth),
  producing the canonical document/single-chunk/`fact_evidence` rows. `dataset_imports.source_id`
  links the run to that source; `external_id` is deterministic
  `dataset:<import_id>:<resource_key>:batch:<n>`; the source is visible in Library for
  transparency; do not set `names: "identity"` unless a later ADR changes the default.
- **Explicit deterministic bindings**: the contract already names the property key. Call
  `ontonexus_store::phrase_bindings::decide` with the resolved relation/attribute and direction,
  and for state relations write the contract/mapping marks. Do not rely on model alignment and do
  not route through phrase guessing. Existing `phrase_alignment::declared` only auto-binds exact
  declared non-state relations whose object is not a value, so **decision (v1)** adds an honest
  `decided_by = 'import'` value: update the `phrase_bindings` CHECK constraint in migration 0127
  (read the existing constraint first rather than guessing its name), extend
  `phrase_bindings::decide`'s accepted values, and update `phrase_alignment::settled` so the model
  aligner never re-asks or overrides an import binding (human editing in Review still wins through
  existing routes). State relations carry explicit `marks` from the contract/mapping (missing marks
  is a preview blocker). A machine/contract decision is never recorded as `person` and `ontology`
  is not repurposed for attributes/states. UI/audit tests cover the new source value.
- **Typed materialization**: enqueue existing `phrase_bindings::MATERIALIZE_KIND` / call existing
  `ontonexus_store::materialize::materialize` (respecting its advisory lock) after batches. The
  existing view computes typed facts and `typed_fact_sources` from open statements + explicit
  bindings; no direct typed `facts` inserts.
- **Business rules**: reuse existing `business_rules::create` validation/versioning and existing
  `reasoning::materialize` (or the existing `materialize_inferences` job). Expected match counts
  in preview share the `ontonexus_reason` evaluator / shared store preview function with the rule
  engine — no second rule evaluator. Response field names follow `rule_routes::run_now`
  (`rules`, `hits`, `capped`, `inserted`, `invalidated`, `rounds`, `rounds_capped`).
- **Commit stage order (fixed for v1)**:
  1. re-check the stored validated plan/hash (fail if stale);
  2. create/update ontology classes, relations and attributes through existing store functions
     and ensure required kind/type bindings exist before statements extraction;
  3. create/attach the per-run `statements` source (`dataset_imports.source_id`) and ingest each
     Resource Batch through the shared internal statements validation/ingest helper; process and
     extract each batch document to open statements/evidence before dependent stages (or queue and
     wait for the existing document/extraction jobs — never assume asynchronous extraction already
     finished);
  4. write explicit `decided_by = 'import'` phrase bindings (direction, relation/attribute, state
     `marks`) and run existing `materialize`; assert typed counts match plan;
  5. create business rules through existing `business_rules` APIs and run existing
     `reasoning::materialize`; compare rule conclusion counts with preview before marking
     completed.
  Each stage and Resource Batch stores a checkpoint and is safe to retry: job retries within the
  same Import Run skip already-committed batches by deterministic `external_id`/record keys. A new
  Import Run on identical content is reported in preview as duplicate canonical record keys and
  skipped by default (no new facts/rules; source/document only created/updated for rows actually
  imported); explicit update/replace is out of v1.
- **Commit semantics**: preview and commit share one stored plan and mapping hash (the
  `owl_import.rs` principle); commit records audit via `audit::record`, emits existing
  `state.emit_graph`/`emit_review` (progress is polled in v1; no new `AppEvent` kind unless
  `state.rs`, `useKbEvents.ts` and `queryDefaults.ts` are updated together), and wraps permanent
  validation/conflict errors in `ontonexus_core::Terminal` so jobs do not retry them. Transient
  DB/IO errors retry and resume from persisted resource checkpoints without duplicates.

### 6.3 Database schema (migration `0127_a_structured_dataset_import_is_a_contract.sql`)

The same migration updates the `phrase_bindings` CHECK constraint to allow `decided_by =
'import'` (inspect the existing constraint definition in migrations and recreate it with the new
value) alongside the new import tables below. IDs are app-generated `Uuid::now_v7()` at write time;
all KB-owned tables use `ON DELETE CASCADE` and explicit KB-scoped indexes.

- `dataset_imports`: app-generated `UUID` (`Uuid::now_v7()` at write time), `kb_id`, `imported_by`
  (`UUID REFERENCES users(id) ON DELETE SET NULL`, matching `ontology_imports`), `name`, `status`
  (`draft|validated|queued|running|completed|failed|canceled`), `stage` (nullable progress label
  for the current commit stage), `mode` (`bundle|mapped`), `source_id` (nullable
  `UUID REFERENCES sources(id) ON DELETE SET NULL`, set at commit; links the per-run statements
  source), `mapping_sha`, `options jsonb`, `summary jsonb`, `validation jsonb`,
  `created_at/validated_at/started_at/finished_at/updated_at`, `error`. Keep options/validation
  summaries in JSONB as the existing import history does; history lists join users and order newest
  first (limit 50 pattern). Any file/resource/mapping change resets status to `draft`, clears
  `validated_at` and the stored validation/hash so commit cannot use a stale plan.
- `dataset_import_files`: `id`, `import_id`, `filename`, `format`, `byte_size`, `sha256`,
  `status`, `error` (blob already content-addressed by sha256 in `state.blob`).
- `dataset_import_resources`: `id`, `import_id`, `file_id`, `resource_key` (e.g. `sheet:2:名称`),
  `sheet_name`, `sheet_index`, `sheet_state`, `role`, `dialect jsonb`, `header_rows`,
  `schema jsonb`, `mapping jsonb`, `row_count`, `header_guess`, `ignored`, `status`,
  `checkpoint jsonb`, `stats jsonb`, `error`.
- `dataset_import_issues`: `id`, `import_id`, `file_id`, `resource_id`, `sheet_name`, `row_number`,
  `column_name`, `severity` (`error|warning|info`), `code`, `message`, `raw jsonb`; cap persisted
  rows and keep a full downloadable report in blob storage.
- `dataset_import_templates`: `id`, `kb_id`, `name`, `mapping jsonb`, `created_by`
  (`UUID REFERENCES users(id) ON DELETE SET NULL`) and timestamps, following existing ownership/
  audit conventions.
- `dataset_import_record_map`: `import_id`, `resource_id`, `row_number`, `record_key`,
  `record_type`, `target_id`, `created_at` (idempotency/audit/rollback and row locator). Existing
  `fact_evidence` stays the evidence source and links to document/chunk; no parallel evidence
  table is added in v1. If row-locator columns are later exposed in evidence/export views, update
  those views with the same migration/tests.

### 6.4 API design (`/api/v1/kbs/{kb_id}/dataset-imports`)

Routes are registered in `api/mod.rs`. Handlers use `AuthUser` + `require_kb(&state, &user,
kb_id, Role::Editor/Viewer)` (as `rule_routes.rs`/`ontology_routes.rs`/`jobs_routes.rs` do), return
`ApiResult<Json<serde_json::Value>>` and use `AppError::invalid(code, message)` /
`invalid_detail(...)`. If personal-access-token writes are required later, use the existing
`SessionOrToken` + `require_write` pattern. Uploads use `state.blob.put(&sha256, &bytes)` like
`documents_routes::upload`, and the existing `MAX_UPLOAD_BYTES`/multipart model is the limit model;
preview and commit return the same stored plan hash.

- `POST /` (multipart, multiple files, optional `name`, `mode`): create draft run; store files in
  blob store; parse quick discovery metadata (formats, sheets, headers, row estimates); return
  `import_id`, files/resources and detected roles/schema samples. Editor+.
- `GET /`: paginated import history with status/summary/creator/timestamps.
- `GET /{import_id}`: run detail, files/resources, current stage, counts, errors summary.
- `PATCH /{import_id}/mapping`: save per-resource role/dialect/header rows/field mappings/transforms
  and options; resets status to `draft`/clears validation; returns mapping hash and refreshed schema
  preview.
- `POST /{import_id}/preview`: validate all non-ignored resources and compute graph diff + rule
  dry-run matches; store validation summary/issues; no ontology/graph/rule/source/document writes
  (draft import rows/blob uploaded during create are allowed); return counts, diff summary,
  expected rule matches, sampled rows and issue stats. In v1 preview runs synchronously under
  configured preview row/byte limits (CPU work in `spawn_blocking`); over-limit returns 422
  `preview_limit_exceeded` (no 202 validation job in v1 — async preview is deferred).
- `GET /{import_id}/issues?severity=&code=&resource_id=&page=&per=` and
  `GET /{import_id}/issues/download` (CSV/JSONL full report).
- `POST /{import_id}/commit`: require validated status + matching mapping/file hashes; Editor+;
  enqueue `dataset_import_run`; return 202 status/job id. Reject conflicts unless explicit option;
  reject if resources added/changed since preview.
- `POST /{import_id}/cancel`: cancel draft/queued run; running job cooperates at batch boundary.
- Templates: `GET/POST/DELETE /dataset-import-templates` under KB.
- Optional `GET /dataset-imports/template.xlsx` / template descriptors (or static frontend
  template download) for standard workbook sheets.

Permissions: upload/map/preview/commit/cancel require `Editor` (same as ontology/rule editing);
history/templates visible to KB readers at least; audit records `dataset.import.created`,
`dataset.import.committed`, `dataset.import.failed`.

## 7. Frontend design

Add a dedicated route `/kb/$kbId/import` in `web/src/router.tsx` and add it to
`kbRoute.addChildren`; add the matching entry to `web/src/pages/Shell.tsx` `TABS` (so nav and
`usePageTitle` work; if it is intentionally a Library subview instead, wire it there explicitly — no
hidden orphan route), extend `web/src/pages/KbScope.tsx` only if a legacy flat `/import` redirect is
wanted, and add both `web/src/i18n/zh.ts` and `en.ts` keys plus typed methods/query keys in
`web/src/api.ts`. New page `web/src/pages/DatasetImport.tsx` plus step components. Follow
`web/DESIGN.md` and `web/scripts/style-guard.mjs`: use the `web/src/ui/` shell (`Button`, `Input`,
`Dialog`, `Dropdown`/`SearchSelect`, `Table`, `Pager`, `Status`, `Segmented`, `DangerConfirm`),
token colours/type/spacing scales; no raw `<button>/<input>/<select>`, raw colours or off-scale
utilities. Do not add a client-side spreadsheet JS dependency: previews come from server APIs.
On completion explicitly invalidate dataset-import, `rules`, `ontology`, and graph overview/
neighborhood queries; progress polls the import status in v1. Existing `useKbEvents` does not
invalidate `rules` or import queries, so either do this explicitly in the page mutations or add a
real event kind consistently in `state.rs`, `useKbEvents.ts`, `queryDefaults.ts` and tests.

Wizard:

1. **Upload & discover**: drag/drop multi-file upload; show per file format/size/status, per sheet
   (name, visibility, row/column counts, guessed role, header row) and standard-bundle auto-detection;
   option to download a standard Excel template.
2. **Map resources**: one card per file/sheet/table; choose role or ignore; choose header row and
   column mappings per canonical field; show 20-row raw/mapped preview; transforms and qualifiers;
   save/apply mapping template; schema-drift banner when applying a template to changed headers.
3. **Preview & validate**: summary cards (files/sheets ignored/rows/entities new vs existing/facts/
   attributes/rules/expected rule matches/errors/warnings); ontology/rule diff lists; per-resource
   row issue table with filters and downloadable report; commit button disabled while blockers
   exist; conflict resolution options explicit.
4. **Commit & progress**: start import; poll run status showing stages and per-resource progress/
   counts; cancel if queued; completion summary links to graph, ontology business rules, imported
   evidence/provenance; failure shows error and resume/retry if safe.
5. **History**: list runs with name/files/status/counts/creator/time; open detail, issues download,
   reuse mapping template; re-import from same files later.

## 8. Validation, security and limits

- **File/format**: allowed extension + magic bytes; reject executables/macros; encoding detection
  (UTF-8, UTF-16 BOM, GB18030 fallback with warning); delimiter detection per resource; archive/
  workbook decompressed-size, entry count and sheet count limits; cell length/count limits.
- **Table schema**: required fields, missing-value sentinels, type coercion errors, duplicate/blank
  header labels, duplicate primary keys, constraints (unique/enum/min/max), empty sheets.
- **Graph**: ontology key format/uniqueness/kind/datatype/domain-range/axiom cycles; entity names/
  duplicate facts/record keys; conflicting existing ontology/rule definitions; self-loops policy;
  rule condition op/operand shape and attribute subject types; expected match count computed by the
  shared `ontonexus_reason` evaluator/preview function used by the rule engine.
- **Errors**: structured codes and stable JSON; never commit silently dropping records. Strict mode
  is default; optional skip-warning/row policy only if explicitly selected and counted.
- **Permissions**: `require_kb(..., Role::Editor)` for write operations; KB scope enforced on every
  file/resource; tokens read-only history if exposed later; no filesystem paths from user input.
- **Performance**: read rows incrementally, bounded memory per resource; preview limit and batch sizes
  configurable; `spawn_blocking` for CPU parsing; no full workbook load; progress updates batched
  to avoid DB churn. The locked `calamine 0.37.0` source confirms `sheet_names()` (workbook order),
  `sheets_metadata()` (`Sheet { name, typ, visible }` with `SheetVisible::{Visible,Hidden,
  VeryHidden}`), xlsx streaming `worksheet_cells_reader` with `next_cell_with_formula_metadata()`
  / `next_cell_with_formula()`, Xlsx/Xls `merge_cells_by_sheet_name`/`_by_sheet_id` and
  `worksheet_formula` for xlsx/xls/ods. It does not expose ODS merge ranges; use existing `zip` +
  `quick-xml` to detect ODS spans/covered cells and emit warnings (no implicit fill; if scanning is
  unavailable, report explicit unsupported warning — never silently drop). Phase 0 tests verify
  these APIs with fixtures rather than assuming more.

## 9. Acceptance standards, test plan and definitions

### 9.1 Frozen definitions (tests must assert these)

- **Preview read-only scope**: before commit, only `dataset_imports`/files/resources/issues/blobs
  from the upload draft may be written. Ontology tables, `facts`, `sources`, `documents`,
  `attribute_rules`, `derived_facts` and `audit_events` for commit must be unchanged.
- **Record key**: explicit mapped primary key(s) when provided; else `record_id`/`external_id`/
  `knowledge_id` canonical field when present; else a deterministic hash of canonical role fields
  computed by one shared function used by preview, record_map and commit. Duplicate detection for
  facts/rules across runs uses these keys and existing canonical uniqueness rules.
- **Idempotency scope**:
  - retry/resume inside one Import Run: committed Resource Batches are not repeated; the same
    `external_id` document is unchanged or versioned only if content changed; no duplicate
    open/typed/derived facts, evidence rows or rules; checkpoint advances only after commit;
  - a new Import Run on identical content: preview reports duplicate canonical record keys; commit
    skips them by default (no new facts/rules/documents; if every record is skipped, no source is
    created, `source_id` stays NULL, run completes with zero writes). Replace/update mode is out of
    v1.
- **Rule preview = commit**: expected match counts in Validation Report use the shared
  `ontonexus_reason` evaluator/store preview function; after commit, existing
  `reasoning::materialize` must produce the same counts per rule (test asserts equality; mismatch
  fails the job).
- **Evidence/provenance**: after commit, every imported relation/attribute fact has a
  `fact_evidence` row linked to a document/chunk under the run's `source_id`; its document
  `external_id` is `dataset:<import_id>:<resource_key>:batch:<n>`; source is visible in Library;
  evidence/export views can resolve the document; `dataset_import_record_map` links file/resource/
  row/record_key to created entity/fact/rule target ids.
- **No-model operation**: a complete import (including materialize and business rules) succeeds
  with chat and embedding models unconfigured; statements-source chunks skip embedding as today;
  tests fail if an LLM/embedding client is required.
- **Existing behavior and style**: `ontonexus_ingest::parse()` document tests, existing
  statements/ontology/rules tests stay green; no new crate; server module has no subprocess/psql/
  raw SQL calls; `pnpm guard`, `tsc`, frontend build/tests pass.

### 9.2 Positive acceptance fixtures

1. **Kangyang standard bundle** imported into a fresh KB through the API and the UI wizard:
   ontology classes/relations/attributes imported through existing store paths; current v2 fixture
   baseline expected counts (assert fixture-derived counts, currently 14,079 knowledge atoms /
   1,378 entities / 983 attribute facts / 5 business rules / 280 rule conclusions); one new
   statements source visible in Library with batch documents/chunks/evidence; fact evidence resolves
   to those documents; M-QA-16 and M-QA-17 rule answers/behavior remain correct. Fixture counts
   are taken from checked-in `kangyang/dataset/` at implementation time, not hard-coded blindly.
2. **Multi-sheet workbook** with `classes`, `entities`, `facts`, `attribute_facts`, `rules` sheets
   plus a hidden sheet, a formula cell with cached value, a formula cell without cached value and
   merged header cells: mapped resources import; hidden sheet is reported ignored; cached value used
   with warning; missing cached value is empty + warning; merged cells are not implicitly filled
   (explicit mapping transform if selected); ODS merged-cell path emits the documented warning.
3. **Multi-file Import Run** with entities in one file and facts/references in another: discovery
   lists all files/sheets; preview validates cross-file references; commit follows fixed stage
   order; Library shows one per-run statements source and batch docs; record map points to source
   file/sheet/row.
4. **Multiple sheets to same role**: compatible mapped schemas concatenate/import; incompatible
   schemas block in preview naming both resources (also a negative check).

### 9.3 Negative, permission, security and job-failure acceptance

- Invalid files/formats: binary renamed to .xlsx, executable/macro file, malformed/truncated Excel,
  zip bomb/decompressed-size/sheet/row/cell limits, empty/reserved-only file, preview over-limit
  returns 422 `preview_limit_exceeded` (no 202 job in v1).
- Invalid tables/pack: duplicate/blank headers, missing required field, bad type/coercion, duplicate
  primary key, missing foreign key/reference, unknown ontology key/relation/attribute, conflicting
  ontology key with different kind/datatype, invalid rule operand/condition attribute, rule name
  conflict without explicit option, missing state-relation marks.
- Every blocker blocks commit, produces stable error code with file/sheet/row/column/raw value, and
  leaves ontology/facts/rules/sources/documents untouched; warnings never silently drop rows.
- Permissions: unauthenticated 401; Viewer/read-only gets 403/read-only on upload/map/preview/
  commit/cancel; Editor succeeds; KB scope enforced on all objects; token behavior matches chosen
  `AuthUser`/`SessionOrToken` contract and is tested.
- Jobs: permanent validation/conflict errors are `Terminal` (single attempt, failed status, error
  preserved); injected transient DB/IO failure before/after a committed batch retries and resumes
  without duplicates; job cancellation cooperates at batch boundary; audit records created for
  created/committed/failed actions.

### 9.4 Test harness and regression gates

- Rust unit tests in `ontonexus-ingest::structured` cover formats/encoding/headers/mapping/limits/
  calamine verified APIs/ODS warning; existing `parse()` tests untouched.
- Store/API tests live in adjacent `#[cfg(test)] #[path = "dataset_import_routes_tests.rs"]` and
  `ontonexus_store::test_db::url()` skip-if-unset style; include no-model open→import binding
  (`decided_by='import'`, attribute + state marks) → `materialize` test and preview no-write test.
- Frontend: `pnpm guard` + `tsc --noEmit` + build + vitest; wizard/mapping/query invalidation
  behavior tested (mapping reducer/API contract as available), plus browser smoke for standard
  bundle + multi-sheet + multi-file flows.

## 10. Phases, execution order and exit criteria

The order is deliberate: contract/parser/preview tests must exist before the commit writer; the
commit writer and its no-model/provenance tests must exist before the UI wizard; security/limits
tests ship with the parser/API rather than being deferred to hardening.

| Phase | Scope | Exit criteria (must all pass) |
|---|---|---|
| 0 | ADR 0076 + this plan + Dataset Pack v1 JSON schema/template; fixture files (Kangyang bundle subset/full, multi-sheet, multi-file, invalid cases); narrow calamine 0.37.0 contract tests (sheet order/visibility, xlsx/xls merges, xlsx formula cached+metadata, ODS visibility/formula/merge warning); confirm migration 0127 check-definition design | Fixtures and schema/template checked in; calamine tests pass and ODS merge warning behavior documented; decisions frozen; no code path outside docs/tests changes |
| 1 | `ontonexus-ingest::structured` parsers (JSON/JSONL/CSV/TSV/XLSX/XLS/ODS), workbook metadata-first, mapping/transforms, canonical records, pure table/schema/cross-resource validation, limits/security unit tests; `parse()` untouched | Parser/mapping/validation unit suite passes including negative/limits/ODS warning; existing `parse()` tests pass; no store/reason dependency in ingest |
| 2 | Migration 0127 (import tables + `phrase_bindings` CHECK for `decided_by='import'`); flat store module; shared internal statements-ingest helper extracted/reused from push path; `decide`/`settled` `import` support + no-model binding tests; API routes registered in `api/mod.rs` with existing auth/error/blob helpers; upload/discover/mapping/preview (sync v1) + graph-aware preview/rule dry-run using store/reason; history/templates/issue endpoints; audit | Preview no-write integration tests pass; mapping PATCH resets validation; sync limits/error code tested; `decided_by='import'` migration + binding/materialize test passes without model; API auth/error schemas match tests |
| 3 | Commit job dispatch in `main.rs`; fixed stage order (recheck plan → ontology/type bindings → per-run statements source + batch ingest/process/extract → explicit bindings + materialize → rules + reasoning materialize); checkpoint/retry/duplicate-skip/Terminal semantics; provenance record map + source/evidence links; issue download; stage-4 equality check; audit/events | No-model commit integration tests pass; preview-vs-commit rule counts equal; retry/resume has no duplicates; duplicate run skips by default; Kangyang API acceptance counts/source/evidence assertions pass; permissions/audit verified |
| 4 | `DatasetImport` wizard + router/Shell TABS/KbScope/i18n/api wiring, mapping templates, progress/history, template download, query invalidation/polling; `web/DESIGN.md` guard-compliant UI | UI smoke/E2E on Kangyang bundle, multi-sheet, multi-file; `pnpm guard` + `tsc` + build + vitest pass; progress/status and invalidation work against real API |
| 5 | Hardening/regression/docs: large fixture/performance/memory limits, full existing Rust/frontend suites, migration+docs/README/DATASET_CARD updates, Python scripts reduced to API reference/CLI wrapper or clearly marked legacy; final acceptance checklist audit | Full regression suites pass; limits/performance verified; docs updated; old scripts no longer required for UI capability; no unfinished blockers in §9 |

## 11. Resolved decisions and remaining product choices

Resolved for v1 (implementation must follow §0 and §6.2):

- Evidence carrier = existing per-Import-Run `statements` source + existing document/chunk/
  `fact_evidence` pipeline; source created only when at least one non-duplicate row commits; no
  parallel evidence storage.
- Binding provenance = new `decided_by = 'import'` with CHECK migration, `decide`/`settled` updates,
  explicit state marks and tests; no `person`/`ontology` masquerading.
- Excel metadata = `calamine 0.37` verified APIs as listed in §8; ODS merge gap handled via
  lightweight `zip`+`quick-xml` warning scan (no implicit fill); no hand-written XLSX parser.
- Module/API/UI conventions = §0/§6.1/§6.3/§6.4/§7; preview read-only and synchronous v1 under
  limits (over-limit 422, no async validation job), same stored plan committed; idempotency and
  duplicate-skip definitions frozen in §9.1.

Still open product choices (must not change frozen decisions above without updating ADR 0076):

- Whether a later phase supports explicit "replace existing import run records" and rollback, or
  ships strict idempotent append/duplicate-skip + explicit conflict gates first.
- Multi-row stacked headers in Excel beyond `header_rows` selection and CSV rules table layout
  besides JSON cells.
- Whether zip bundles should be accepted (multi-file upload is in scope; zip is deferred).
