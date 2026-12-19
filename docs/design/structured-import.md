# Structured dataset import

> **Status**: Implemented, merged to `main` and shipped in v0.1.1 (Phases 0–5 verified: ingest structured fixture/formats-limits/parser tests 9 + 11 + 6 passed; server `dataset_import_tests` 27 passed + ignored full Kangyang real-file regression passed; web guard/typecheck/build/vitest 56 files/371 tests; real-browser E2E 177 assertions on 0.1.1 including downloaded template CSV/XLSX samples and the full Kangyang bundle; `examples/kangyang/` tracked as the fixture/example source; audit fixes applied across parser/validation/API/ledger guards on 2026-12-17). · 2026-12-17.
> Decision record: [0076](../decisions/0076-structured-dataset-import.md).
> Implementation contract: [structured-import-contract.md](structured-import-contract.md)
> (Dataset Import Package v1 JSON Schema, API JSON, DDL, transforms, error codes, limits
> and Phase 0 fixture assertions; frozen before coding).
> This file is the implementation plan and acceptance reference; Phases 0–5 are implemented on the
> feature branch.

## 2026-12-19 amendment on dev

[Explicit fact corrections](structured-import-contract.md#explicit-fact-corrections)
extend the original key conflict rules and partial index described below. The
wizard takes the two digests from the conflict report and requires an administrator
to enter a reason. Saving the change invalidates preview. The worker rechecks
authority and the source version before switching the current mapping. Tests
cover stale proposals, audit failure, reupload, changed locators and controlled
release after re-review. This change does not erase earlier graph facts.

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
- **Binding provenance is `decided_by = 'import'`.** Migration 0127 updates both the
  `phrase_bindings` CHECK (`phrase_bindings_decided_by_check`, explicit in 0113) and the
  `type_bindings` CHECK (unnamed inline check from 0065; confirm the live generated name in
  Phase 0) to allow `import`; extend `phrase_bindings::validate_decision`/`decide_on` and
  `type_bindings::decide_with_basis` (via new no-projection `bind_import`), protect import rows in
  their upsert predicates and `stale` queries (`<> 'import'`), and make
  `phrase_alignment::settled` / both `type_alignment.rs` guards treat import bindings as settled
  so the model aligner never re-asks or overrides them (human `person` decisions still win through
  existing Review routes). Never
  record an import decision as `person` or reuse `ontology` for state relations or value
  attributes. Type/kind bindings are written `decided_by='import'` before extraction; state
  relations require explicit `marks` from the mapping; missing required marks is a preview
  blocker, not a guess.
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
  (`examples/kangyang/scripts/import_business_rules.py`), not as server code.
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
  (`csv`, `tsv`, auto-detect among `,;\t|`), quote/escape, `header_rows` (v1 fixed to 1; stacked
  multi-row headers later), `header_start_row` (1-based physical header row, user-selectable with
  preview), `sheet_name/index`, `skip_empty_rows`.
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

Exact target field names, requiredness, transforms, dedup keys and compilation are in
[structured-import-contract.md §1.5/§2](structured-import-contract.md). Rule import in v1 is
explicitly limited to single-entity conditions and `typing`/`attribute` conclusions (computed/
relation/join rules are blocked with coded errors; contract §2.2/§9). Summary:

| Role | Canonical fields |
|---|---|
| `ontology.classes` | `key`, `label`, `description`, `parents[]` (`parent` alias) |
| `ontology.relations` | `key`, `label`, `kind?`, `temporal?`, `description?`, `domains[]`, `ranges[]`, `functional?`, `inverse_functional?`, `is_transitive?`, `is_symmetric?`, `is_asymmetric?`, `is_irreflexive?`, `inverse_of?`, `sub_property_of?`, `qualifiers[]?` (`relation_category` accepted as `field_not_persisted` warning) |
| `ontology.attributes` | `key`, `label`, `datatype`, `unit?`, `domains[]`, `description?` |
| `entities` | `record_id?` (`external_id?` fallback), `name`, `type_key`, `aliases[]?` |
| `relation_facts` | `record_id?`, `subject`, `subject_type`, `subject_ref?`, `predicate`, `phrase?`, `object`, `object_type`, `object_ref?`, `qualifiers?`, `evidence?`, `when?`, `ended?`, `marks?`, `direction?` |
| `attribute_facts` | `record_id?`, `subject`, `subject_type`, `subject_ref?`, `attribute`, `phrase?`, `value`, `unit?`, `qualifiers?`, `evidence?`, `when?`, `ended?` |
| `business_rules` | `rule_key?` (provenance/record_map key only; `attribute_rules` has no `rule_key` column), `name`, `description?`, `subject_type` (`subject_type_key` alias), `conditions[]`, `conclusion{...}` (v1 conclusion kinds `typing`/`attribute`; `review_status`/`expected_matches` handled as contract metadata) |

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
  - `model.rs`: shared serde models for dialect, schema/fields, transforms, mapping, dialect/error
    limits and discovered/validated resources.
  - `limits.rs`: hard limits and preview row/byte defaults from contract §7.1.
  - `parser.rs`: format/encoding detection, magic-byte checks, bounded zip/workbook reading
    (metadata-first sheet list/state/merges; one selected sheet at a time), ODS merge markup scan
    (`zip` + `quick-xml`), JSON/JSONL and CSV/TSV readers; uses `calamine`/`csv`/`chardetng`/`zip`
    (does not reuse the Markdown table renderer or its 2000-row limit).
  - `discovery.rs`: resource discovery/standard-bundle splitting, header role inference, auto-schema
    and bounded samples.
  - `schema.rs`: role target vocabulary, standard bundle schemas, header-to-target inference.
  - `canonical.rs`: canonical record normalization, record key derivation and canonical SHA-256.
  - `validate.rs`: pure table-level validation — header/dialect/schema/transforms/types/constraints,
    cross-resource foreign keys, canonical records, preview limits and issue codes
    (Frictionless-style row/field/code/stats). Graph-aware ontology/entity/fact duplicate checks and
    rule dry-run live in the server/store using existing `ontonexus-store` + `ontonexus-reason`;
    `ontonexus-ingest` must not depend on store/reason/extract (table date coercion is strict ISO
    inside `structured`, not an extract-crate call).
- `crates/ontonexus-store/src/dataset_imports.rs`: run/file/resource/template/issue/provenance/
  checkpoint tables and queries.
- `crates/ontonexus-server/src/statements_push.rs`: shared internal statements validation/ingest
  helper extracted from `api/sources_routes.rs::handle_statements_push`; existing HTTP endpoint
  behavior unchanged.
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
  update_entity_type, create_relation_type, update_relation_type, set_relation_qualifiers,
  add_relation_qualifier}` functions and their validation (key/temporal/domain/range/label
  normalization) with explicit conflict rules; the preview shows the normalized result (relation
  keys lowercased, labels `lower_camel`). Store updates overwrite full axiom structs/unit/parents;
  merge unmapped canonical fields from the existing row first (contract §2.2). Never insert
  ontology rows directly.
- **Entities, kinds and names**: reuse existing entity/name/type-binding helpers; entity names are
  canonicalized with `fold_markdown_markers(normalize_name(name))`; matching uses live canonical/
  `known_as` names + type (untyped adoption via existing `adopt_type` semantics, human-owned
  entities untouched/separate); new entities use `create_entity` and `names::record` (which create
  builtin `known_as` attribute/name facts); `specific_type` is filled via `set_specific_type`.
  A structured `type_key` resolves through ontology keys and records type provenance according to
  existing entity semantics. Names remain claims (0041).
- **Open statements**: compile every relation/attribute record into an open statement using the
  existing open-statement path (`graph::insert_open_statement` semantics), with qualifiers
  (`graph::add_statement_qualifier`) and time words (`time_mentions::record`) where applicable.
  Evidence lives in the existing document/chunk + `fact_evidence` model so Library, citations,
  provenance and export keep working. Exact code-fit rule (contract §1.4.4/§2.5): statements push
  requires slot 0 `quote = null`, so source-column evidence fields compile to statement qualifiers
  named `evidence.<key>` while the batch document/chunk + `fact_evidence` row (quote NULL,
  document_id/doc_version) is the canonical citation carrier; existing `materialize` copies
  evidence/qualifiers to typed facts. The import record map links source file/sheet/row to the
  created entities/facts/rules; do not create a separate evidence table that evidence/export views
  ignore. **Decision (v1):** each Import Run
  creates one normal `statements` source (`name = "结构化导入 · <run name>"`, config stores
  `structured_import_id`) when at least one non-duplicate record is committed (an all-duplicate run
  writes nothing and leaves `source_id` NULL), and resource batches go through a shared internal
  form of the existing `handle_statements_push` validation + `ingest_item_with_outcome` pipeline
  (not HTTP token auth),
  producing the canonical document/single-chunk/`fact_evidence` rows. `dataset_imports.source_id`
  links the run to that source; `external_id` is deterministic
  `dataset:<import_id>:<resource_key>:batch:<n>`; the source is visible in Library for
  transparency; do not set `names: "identity"` unless a later ADR changes the default. The shared
  import-mode pipeline must suppress all side effects currently inside
  `extraction_open::run_open` (auto jobs `resolve_time`/`align_types`/`materialize_typed`,
  `bind_declared`, `apply_bound`, governance jobs, review/pending emits, name embeddings), and use
  new no-model `time_resolution::resolve_import_document` (same `stated_reading` day+ ISO rule;
  never calls a configured chat model). Import-mode ingest must not call HTTP
  `documents_routes::reindex`/`settle_derivations`; a soft-deleted/purged matching doc fails
  terminal `import_evidence_deleted`. Preview/commit must block open-statement identity collisions
  (`open_statement_conflict`, because `insert_open_statement` dedups ignoring time/qualifiers).
- **Explicit deterministic bindings**: the contract already names the property key. Call
  `ontonexus_store::phrase_bindings::decide` with the resolved relation/attribute and direction,
  and for state relations write the contract/mapping marks. Do not rely on model alignment and do
  not route through phrase guessing. Existing `phrase_alignment::declared` only auto-binds exact
  declared non-state relations whose object is not a value, so **decision (v1)** adds an honest
  `decided_by = 'import'` value to both `phrase_bindings` and `type_bindings`: migration 0127
  updates the real `phrase_bindings` CHECK (`phrase_bindings_decided_by_check` from 0113) and the
  `type_bindings` CHECK (verify generated name in Phase 0), extend
  `phrase_bindings::validate_decision`/`decide_on` and `type_bindings::decide_with_basis`/SQL
  conflict predicates, update `phrase_bindings::stale`/`type_bindings::stale` (`NOT IN
  ('person','import')`), both `b.decided_by != "person"` guards in `type_alignment.rs`, and
  `phrase_alignment::settled` so model aligners never re-ask/overwrite import bindings (human
  editing in Review still wins; `Acceptance::KeptPerson` is the rejected-write branch). Type/kind
  bindings are written import-bound in stage 2 before statements extraction via new
  `type_bindings::bind_import` wrapping private `decide_with_basis` *without* the `apply`
  entity projection, so stage 3 entity assurance remains the single entity projector and
  preview/commit actions/types stay identical (no out-of-plan retyping); entities are typed
  deterministically without a model. State relations
  carry explicit `marks` from the contract/mapping (missing marks is a preview blocker). A
  machine/contract decision is never recorded as `person` and `ontology` is not repurposed for
  attributes/states. UI/audit tests cover the new source value.
- **Typed materialization**: enqueue existing `phrase_bindings::MATERIALIZE_KIND` / call existing
  `ontonexus_store::materialize::materialize` (respecting its advisory lock) after batches. The
  existing view computes typed facts and `typed_fact_sources` from open statements + explicit
  bindings; no direct typed `facts` inserts.
- **Business rules**: reuse existing `business_rules::create` validation/versioning and existing
  `reasoning::materialize` (or the existing `materialize_inferences` job). Preview must not call
  `business_rules::validate_conclusion` directly (typing conclusions INSERT builtin `is_a` via
  `ensure_is_a`); share a pure shape validator and resolve refs against staged ontology, with
  commit creating `is_a` idempotently at stage 5. Rule definition identity follows store
  `DEFINITION_SQL` (excludes name/description/enabled); `rule_key` is provenance only. Expected
  match counts in preview share the `ontonexus_reason` evaluator / shared store fixpoint helper
  with the rule engine — no second rule evaluator; preview includes existing enabled stored rules
  merged with planned changes and applies the same `ORDER BY r.id`/fixpoint/`wanted` attribution;
  `expected_matches` means the final live `derived_facts` rows attributed to that rule, not raw hit
  count or `inserted` (contract §2.6). Response field names follow `rule_routes::run_now` (mapped
  from `DeriveReport`: `attribute_rules→rules`, `rule_hits→hits`, `rule_capped→capped`, etc.).
- **Commit stage order (fixed for v1)** (exact steps/assertions in contract §4.2):
  1. re-check the stored validated plan/hash (fail if stale);
  2. create/update ontology classes, relations and attributes through existing store functions and
     write required kind/type bindings with `decided_by = 'import'` before statements extraction;
  3. create/attach the per-run `statements` source (`dataset_imports.source_id`, only when at least
     one non-duplicate record commits) and ensure all planned entities through the deterministic
     entity helper before extraction; ingest each Resource Batch through the shared internal
     statements validation/ingest helper and process/extract/time-resolve each batch document
     inline using import-mode variants that reuse the existing parse/chunk/open-extraction/evidence
     path while suppressing auto-enqueued `process_document`/`extract_document`/all side effects in
     `extraction_open::run_open` (follow-up jobs, `bind_declared`, `apply_bound`, governance/embed)
     and using no-model `time_resolution::resolve_import_document` (stage 4 writes bindings; never
     assume asynchronous extraction already finished); all-duplicate run creates no source and
     `source_id` stays NULL;
  4. write explicit `decided_by = 'import'` phrase bindings (direction, relation/attribute, state
     `marks`) and run existing `materialize`; assert typed counts match plan and map fact record_map
     targets to typed facts;
  5. create/update business rules through existing `business_rules` APIs and run existing
     `reasoning::materialize`; compare per-rule conclusion counts with preview before marking
     completed (mismatch fails the job terminally).
  Each stage and Resource Batch stores a checkpoint and is safe to retry: job retries within the
  same Import Run skip already-committed batches by deterministic `external_id`/checkpoint and
  recheck record_map content hashes. A new Import Run on identical content is reported in preview as
  duplicate canonical record keys and skipped by default (no new facts/rules; source/document only
  created/updated for rows actually imported); explicit update/replace is out of v1.
- **Commit semantics**: preview and commit share one stored plan and mapping hash (the
  `owl_import.rs` principle); preview persistence is an optimistic transaction guarded by current
  `mapping_sha`/status so a concurrent PATCH/cancel cannot be overwritten by stale validation.
  Commit records audit via `audit::record` (HTTP) / `audit::record_opt` (worker with nullable
  `imported_by`), emits existing `state.emit_graph`/`emit_review` (progress is polled in v1; no new
  `AppEvent` kind unless `state.rs`, `useKbEvents.ts` and `queryDefaults.ts` are updated together),
  and wraps permanent validation/conflict errors in `ontonexus_core::Terminal` so jobs do not retry
  them. Transient DB/IO errors retry and resume from persisted resource checkpoints without
  duplicates. The worker handler claim/resume guard accepts `job_id` match with
  `status IN ('queued','running')` (retry leaves import `running`; `jobs::run_worker` startup
  orphan recovery only requeues jobs), and `jobs::requeue_failed`/`jobs::failed_count` exclude
  `dataset_import_run` so import retry is only explicit `POST /{id}/commit`. Explicit import
  commit always runs `reasoning::materialize` for its own contract regardless the KB
  `materialize_inferences` scheduled-job flag, and creates no resolution/governance review rows.
  Failed/canceled runs may have committed partial stages/batches and are immutable in v1 (no
  rollback/editing); a failed run may retry only the same stored plan/hash, while a new run
  treats prior record_map data rows as already imported. A failed retry after its matching batch
  document was deleted/purged fails terminal `import_evidence_deleted` (no HTTP restore side
  effects).

### 6.3 Database schema (migration `0127_a_structured_dataset_import_is_a_contract.sql`)

The same migration updates the `phrase_bindings` CHECK constraint
(`phrase_bindings_decided_by_check` from 0113) and the `type_bindings` CHECK constraint (unnamed
inline check from 0065; confirm its generated name in Phase 0) to allow `decided_by = 'import'`,
replaces `job_priority(kind)` to classify `dataset_import_run` as priority 0 (no-model intake,
with `REINDEX INDEX jobs_priority_claim_idx`, matching 0116/0123), alongside the new import tables
below. Exact DDL, columns, indexes and comments are in
[structured-import-contract.md §3](structured-import-contract.md). IDs are app-generated
`Uuid::now_v7()` at write time; all KB-owned tables use `ON DELETE CASCADE`, explicit KB-scoped
indexes and (matching migration 0070) same-import/same-KB composite foreign keys plus triggers for
source-KB consistency and immutable KB ownership.

- `dataset_imports`: app-generated `UUID` (`Uuid::now_v7()` at write time), `kb_id`, `imported_by`
  (`UUID REFERENCES users(id) ON DELETE SET NULL`, matching `ontology_imports`), `name`, `status`
  (`draft|validated|queued|running|completed|failed|canceled`), `stage` (nullable progress label
  for the current commit stage), `mode` (`bundle|mapped`), `source_id` (nullable
  `UUID REFERENCES sources(id) ON DELETE SET NULL`, set at commit; links the per-run statements
  source; unique partial index for retry safety), `mapping_sha` (current contract hash),
  `validated_sha` (hash accepted by latest preview; cleared on change), `job_id` (latest commit
  job id, no FK), `options jsonb`, `summary jsonb`, `validation jsonb`,
  `created_at/validated_at/started_at/finished_at/updated_at`, `error`. Keep
  options/validation summaries in JSONB as the existing import history does; history lists join
  users and order newest first (limit 50 pattern). Any file/resource/mapping change resets status
  to `draft`, clears `validated_at`, `validated_sha`, validation and issues so commit cannot use a
  stale plan; `mapping_sha` is recomputed.
- `dataset_import_files`: `id`, `import_id`, `position`, `filename`, `format`, `byte_size`,
  `sha256`, `status`, `error` (blob already content-addressed by sha256 in `state.blob`).
- `dataset_import_resources`: `id`, `import_id`, `file_id`, `position`, `resource_key` (e.g.
  `sheet:2:名称`), `source_path` (JSON logical table path), `sheet_name`, `sheet_index`,
  `sheet_state`, `role`, `dialect jsonb`, `header_rows` (v1 fixed 1), `schema jsonb`,
  `mapping jsonb`, `row_count`, `header_guess`, `ignored`, `status`, `checkpoint jsonb` (last
  committed `batch_index` + cumulative `record_counts`), `stats jsonb`, `error`.
- `dataset_import_issues`: `id`, `import_id`, `file_id`, `resource_id`, `sheet_name`, `row_number`,
  `column_name`, `severity` (`error|warning|info`), `code`, `message`, `raw jsonb`, `created_at`;
  persist up to 5000 rows and keep a full downloadable JSONL report in blob storage referenced by
  `dataset_imports.validation.issue_summary.report_sha256`.
- `dataset_import_templates`: `id`, `kb_id`, `name`, `mapping jsonb`, `created_by`
  (`UUID REFERENCES users(id) ON DELETE SET NULL`) and timestamps; unique `(kb_id, name)`.
- `dataset_import_record_map`: `id`, `kb_id`, `import_id`, `resource_id`, `row_number`,
  `record_key`, `record_type`, `content_sha256` (same-content duplicate skip vs different-content
  conflict), `target_id`, `created_at`; unique `(import_id, resource_id, row_number, record_type,
  record_key)` per import and a **partial** unique index `(kb_id, record_type, record_key) WHERE
  record_type IN ('entity','relation_fact','attribute_fact')` for data-record idempotency (ontology
  and rule updates may write later-import rows for the same key/name pointing at the same target
  id; their conflict/update tables govern them). Record keys for ontology definitions use the
  normalized ontology key, rules use `rule_key`/`name`; `content_sha256` is the full canonical
  record hash. Existing `fact_evidence` stays the evidence source and links to document/chunk; no
  parallel evidence table is added in v1. If row-locator columns are later exposed in evidence/
  export views, update those views with the same migration/tests.

### 6.4 API design (`/api/v1/kbs/{kb_id}/dataset-imports`)

Routes are registered in `api/mod.rs`. Handlers use `AuthUser` + `require_kb(&state, &user,
kb_id, Role::Editor/Viewer)` (as `rule_routes.rs`/`ontology_routes.rs`/`jobs_routes.rs` do), return
`ApiResult<Json<serde_json::Value>>` and use `AppError::invalid(code, message)` /
`invalid_detail(...)`. If personal-access-token writes are required later, use the existing
`SessionOrToken` + `require_write` pattern (v1 is session-only). Uploads use
`state.blob.put(&sha256, &bytes)` like `documents_routes::upload`, and the existing
`MAX_UPLOAD_BYTES`/multipart model is the limit model; preview and commit require the same stored
validated hash (`validated_sha = mapping_sha = recomputed`). Exact request/response JSON, issue
fields, error-code registry and template shapes are in
[structured-import-contract.md §5/§7](structured-import-contract.md). Templates are under the KB
as `/api/v1/kbs/{kb_id}/dataset-import-templates`.

- `POST /` (multipart, multiple files, optional `name`, `mode`): create draft run; store files in
  blob store; parse quick discovery metadata (formats, sheets, headers, row estimates); return
  `import_id`, files/resources and detected roles/schema samples. Editor+.
- `GET /`: paginated import history with status/summary/creator/timestamps.
- `GET /{import_id}`: run detail, files/resources, current stage, counts, errors summary.
- `PATCH /{import_id}/mapping`: allowed only from `draft`/`validated` (failed/canceled/completed/
  running are immutable, `409 import_not_editable`); save per-resource role/dialect/header
  rows/field mappings/transforms and options (optional template application + schema-drift
  confirmation keyed to the header fingerprint); resets status to `draft` and clears
  validation/validated hash/issues; returns `{import}` with recomputed `mapping_sha` and refreshed
  schema sample.
- `POST /{import_id}/preview`: validate all non-ignored resources and compute graph diff + rule
  dry-run matches; store validation summary/issues in one transaction guarded by current
  `mapping_sha`/status (`409 import_mapping_changed` if a PATCH/cancel raced); no
  ontology/graph/rule/source/document writes (draft import rows/blob uploaded during create are
  allowed); return counts, diff summary, expected rule matches, sampled rows and issue stats. In
  v1 preview runs synchronously under configured preview row/byte limits (CPU work in
  `spawn_blocking`); over-limit returns 422 `preview_limit_exceeded` (no 202 validation job in v1 —
  async preview is deferred).
- `GET /{import_id}/issues?severity=&code=&resource_id=&page=&per=` and
  `GET /{import_id}/issues/download` (CSV/JSONL full report).
- `POST /{import_id}/commit`: require validated/failed status + matching mapping/file hashes and
  zero error issues; Editor+; enqueue `dataset_import_run`; return **202**
  `{import_id,status:"queued",job_id}`. Reject conflicts unless explicit option; reject if resources
  added/changed since preview with coded 409 (`import_not_ready`, `import_mapping_changed`,
  `import_has_blockers`, `import_already_running`).
- `POST /{import_id}/cancel`: cancel draft/validated/queued/running run; queued job becomes a
  no-op when claimed; running job checks canceled at each stage/batch boundary and stops before
  next write, preserving checkpoints and canceled status.
- Templates: `GET/POST/DELETE /dataset-import-templates` under KB.
- A parametric workbook template download endpoint is **not part of the v1 contract** (no fake
  endpoint). Since 0.1.1 the import page links to a static downloadable sample package generated
  from `examples/kangyang/` (full JSON/JSONL bundle plus CSV/XLSX table samples with canonical
  headers); uploaded archives still need to be extracted first.

Permissions: upload/map/preview/commit/cancel require `Editor` (same as ontology/rule editing);
history/templates visible to KB readers at least; audit records `dataset.import.created`,
`dataset.import.committed`, `dataset.import.failed`.

## 7. Frontend design

Add a dedicated route `/kb/$kbId/import` in `web/src/router.tsx` and add it to
`kbRoute.addChildren`; add the matching entry to `web/src/pages/Shell.tsx` `TABS` (so nav and
`usePageTitle` work; if it is intentionally a Library subview instead, wire it there explicitly — no
hidden orphan route), extend `web/src/pages/KbScope.tsx` only if a legacy flat `/import` redirect is
wanted, and add both `web/src/i18n/zh.ts` and `en.ts` keys plus typed methods/query keys in
`web/src/api.ts` (exact method/type/query-key names in
[structured-import-contract.md §6](structured-import-contract.md)). New page
`web/src/pages/DatasetImport.tsx` plus step components. Follow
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
   (name, visibility, row/column counts, guessed role, header row) and standard-bundle auto-detection.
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
   reuse mapping template when uploading the same files again as a new run (v1 has no direct
   "re-import from history" endpoint).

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
- **Performance**: read rows incrementally, bounded memory per resource; preview row/byte limits
  configurable via `AppConfig` (`dataset_import_preview_max_rows`/`dataset_import_preview_max_bytes`,
  defaults and hard limit table in contract §7.1); Resource Batches bounded by the existing
  statements caps (200 statements / 64 KiB compact payload); `spawn_blocking` for CPU parsing; no
  full workbook load; progress updates batched to avoid DB churn. The locked `calamine 0.37.0`
  source confirms `sheet_names()` (workbook order),
  `sheets_metadata()` (`Sheet { name, typ, visible }` with `SheetVisible::{Visible,Hidden,
  VeryHidden}`), xlsx streaming `worksheet_cells_reader` with `next_cell_with_formula_metadata()`
  / `next_cell_with_formula()`, Xlsx/Xls `merge_cells_by_sheet_name`/`_by_sheet_id` and
  `worksheet_formula` for xlsx/xls/ods. It does not expose ODS merge ranges; use existing `zip` +
  `quick-xml` to detect ODS spans/covered cells and emit warnings (no implicit fill; if scanning is
  unavailable, report explicit unsupported warning — never silently drop). Phase 0 tests verify
  these APIs with fixtures rather than assuming more.

## 9. Acceptance standards, test plan and definitions

### 9.0 Validation KB isolation and reference comparison

Every DB/API/UI acceptance test and manual validation run **creates a fresh throwaway
validation KB** (unique name `validation-structured-import-<fixture>-<uuid/date>`,
`kind="knowledge"`) before uploading fixtures; it never imports into an existing user or
business KB. Because `kbs::create` makes the first KB of a workspace `is_default` (and
`kbs::delete` refuses default KBs), a harness either creates a non-default validation KB
in an existing test workspace and deletes that KB, or creates a dedicated throwaway
workspace/KB and deletes the throwaway workspace (cascade); it tracks and deletes only
KBs/workspaces it created and never touches a pre-existing/default KB or workspace.
Fresh-KB assertions are the primary correctness oracle
(compare counts/keys/typed facts/evidence/record_map/rule conclusions against values
derived from the fixture files and checked-in manifests such as `examples/kangyang/dataset/`
counts and `business_rule_conclusions.jsonl` semantic fields). Optionally, validation
may snapshot an existing reference KB read-only and report semantic diffs (ontology
keys/labels/domain-range, entity name+type sets, typed facts by subject/predicate/value,
rule definitions/derived counts/conclusions) ignoring UUIDs/timestamps/order/legacy
metadata; reference state is never the only oracle and is never mutated. The exact
isolation/comparison policy and cleanup rules are in contract §8.

### 9.1 Frozen definitions (tests must assert these)

- **Preview read-only scope**: before commit, only `dataset_imports`/files/resources/issues/blobs
  from the upload draft may be written. Ontology tables, `facts`, `sources`, `documents`,
  `attribute_rules`, `derived_facts` and `audit_events` for commit must be unchanged.
- **Record key**: explicit mapped primary key(s) when provided; else `record_id`/`external_id`/
  `knowledge_id` canonical field when present; else stable role identity (ontology `key`, rule
  `rule_key`/`name`) or deterministic hash of canonical identity fields computed by one shared
  function used by preview, record_map and commit (algorithm in contract §2.1). Data-record
  duplicate detection across runs (`entity`/`relation_fact`/`attribute_fact`) uses
  `(kb_id, record_type, record_key)` + `content_sha256` in `dataset_import_record_map`: same
  content skipped, different content blocked; ontology/rule updates with explicit options are
  governed by their conflict/update tables and may write new record_map rows for the same key/name.
- **Idempotency scope**:
  - retry/resume inside one Import Run: committed Resource Batches are not repeated; the same
    `external_id` document is unchanged or versioned only if content changed; no duplicate
    open/typed/derived facts, evidence rows or rules; checkpoint advances only after commit;
  - a new Import Run on identical content: preview reports duplicate canonical record keys; commit
    skips them by default (no new facts/rules/documents; if every record is skipped, no source is
    created, `source_id` stays NULL, run completes with zero writes). Prior record_map data rows
    from any run status that wrote them (completed/failed/canceled partial/running) count as
    already-committed and are skipped/conflicted by content hash; replace/update mode is out of v1.
  - failed/canceled runs may have committed earlier ontology/batches/facts/rules before stopping;
    v1 has no compensating rollback. Failed/canceled runs are immutable (no mapping/re-preview);
    failed may retry the same stored plan/hash. Imported source/batch documents follow normal
    Library delete/purge lifecycle (deleting evidence invalidates facts via existing rules);
    record_map is not erased by such deletion and re-importing deleted/rejected data is out of v1.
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
  with chat and embedding models unconfigured, and makes **zero** model calls even when workspace
  chat/embedding settings are configured (`resolve_import_document` forces no-model time
  resolution; pushed extraction already has no model/embedding); statements-source chunks skip
  embedding as today; tests fail if an LLM/embedding client is required.
- **Open-statement identity/time determinism**: `insert_open_statement` dedups ignoring
  time/qualifiers, so preview/commit block `open_statement_conflict`; state relation
  `marks='none'` open-only decision uses shared `stated_reading`+`span_of` semantics (resolved
  single moment only; unresolved grade C time materializes typed with NULL bounds and emits
  `time_mention_unresolved`). Builtin `known_as`/`is_a` rows created by existing helpers are
  excluded from planned ontology/record_map counts/assertions.
- **Existing behavior and style**: `ontonexus_ingest::parse()` document tests, existing
  statements/ontology/rules tests stay green; no new crate; server module has no subprocess/psql/
  raw SQL calls; `pnpm guard`, `tsc`, frontend build/tests pass.

### 9.2 Positive acceptance fixtures

1. **Kangyang standard bundle** imported into a **fresh validation KB** through the API and the
   UI wizard (never into an existing Kangyang/business KB): ontology classes/relations/attributes
   imported through existing store paths; current v2 fixture baseline expected counts (assert
   fixture-derived counts, currently 14,079 knowledge atoms / 1,378 entities / 983 attribute
   facts / 5 business rules / 280 rule conclusions); one new statements source visible in Library
   with batch documents/chunks/evidence; fact evidence resolves to those documents; M-QA-16 and
   M-QA-17 rule answers/behavior remain correct. Fixture counts are taken from checked-in
   `examples/kangyang/dataset/` at implementation time, not hard-coded blindly. Optional read-only
   semantic diff against an existing reference Kangyang KB reports differences without writing to
   it (§9.0/contract §8).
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
  without duplicates (handler guard allows current `job_id` with `status IN
  ('queued','running')`; startup orphan recovery resumes; generic `requeue_failed`/`failed_count`
  exclude `dataset_import_run`); job cancellation cooperates at batch boundary; audit records
  created for created/committed/failed actions; preview-enabled chat model produces zero model
  calls during commit; deleted batch doc retry fails `import_evidence_deleted`.

### 9.4 Test harness and regression gates

- Rust unit tests in `ontonexus-ingest::structured` cover formats/encoding/headers/mapping/limits/
  calamine verified APIs/ODS warning; existing `parse()` tests untouched.
- Store/API tests live in `crates/ontonexus-server/src/dataset_import_tests.rs` (declared from
  `main.rs` alongside the binary test harness) and use
  `ontonexus_store::test_db::url()` skip-if-unset style; each test creates its own fresh
  validation KB via `workspaces::create`/`kbs::create` (or API) and cleans up only what it
  created; include no-model open→import binding (`decided_by='import'`, attribute + state marks)
  → `materialize` test, preview no-write test, and read-only semantic comparison fixture against
  Kangyang expected counts/conclusions.
- Frontend: `pnpm guard` + `tsc --noEmit` + build + vitest; wizard/mapping/query invalidation
  behavior tested (mapping reducer/API contract as available), plus real-browser E2E
  (`scripts/structured_import_browser_e2e.cjs`: standard Kangyang bundle, derived workbook,
  multi-sheet, multi-file, JSONL+TSV, XLS/ODS mapping controls, templates/drift/stale mapping,
  drag/drop upload, empty/over-limit/too-many-files errors, negative fixture matrix, and
  boundary/extreme content including exact 32,768-char cell, 202 facts/201-record batch split,
  52 rule matches, Unicode names and GB18030 warnings).

## 10. Phases, execution order and exit criteria

The order is deliberate: contract/parser/preview tests must exist before the commit writer; the
commit writer and its no-model/provenance tests must exist before the UI wizard; security/limits
tests ship with the parser/API rather than being deferred to hardening. The binding process for
humans and AI coding agents (document precedence, mandatory reading order, phase-to-contract map,
copy-paste task brief, work-unit loop, stop conditions and definition of done) is written in
[structured-import-contract.md §10](structured-import-contract.md).

| Phase | Scope | Exit criteria (must all pass) |
|---|---|---|
| 0 | ADR 0076 + this plan + **implementation contract `structured-import-contract.md` frozen** (Dataset Import Package v1 JSON Schema/manifest, API/DB/error/limit/transform/statement contracts, fixture assertions); fixture files (Kangyang bundle subset/full, multi-sheet, multi-file, invalid cases) + fixture harness per contract §8 sourcing policy (Kangyang JSON/JSONL read directly from `examples/kangyang/dataset/`; Excel/XLS/ODS may be derived offline from Kangyang rows and checked in with generator/README/SHA manifest); narrow calamine 0.37.0 contract tests (sheet order/visibility, xlsx/xls merges, xlsx formula cached+metadata, ODS visibility/formula/merge warning); confirm migration 0127 constraint names and check-definition design against a migrated test DB | Contract + fixtures + schema/template checked in and frozen; Phase 0 exit checklist in contract §8.4 passes; calamine tests pass and ODS merge warning behavior documented; decisions frozen; no code path outside docs/tests changes |
| 1 | `ontonexus-ingest::structured` parsers (JSON/JSONL/CSV/TSV/XLSX/XLS/ODS), workbook metadata-first, mapping/transforms, canonical records, pure table/schema/cross-resource validation, limits/security unit tests; `parse()` untouched | Parser/mapping/validation unit suite passes including negative/limits/ODS warning; existing `parse()` tests pass; no store/reason dependency in ingest |
| 2 | Migration 0127 (import tables with same-import/same-KB provenance constraints/triggers + `phrase_bindings`/`type_bindings` CHECKs for `decided_by='import'` + job_priority); flat store module; shared internal statements-ingest helper extracted/reused from push path; `bind_import`/`decide`/`stale`/`settled`/both type_alignment guards `import` protection + no-model binding/materialize tests; no-model `resolve_import_document` + shared `stated_reading`; public `span_of`; deterministic entity helper; pure `business_rules` shape validator + shared fixpoint helper (preview includes existing enabled rules, no `ensure_is_a` write); `jobs::requeue_failed/failed_count` exclusion; API routes registered in `api/mod.rs` with existing auth/error/blob helpers; upload/discover/mapping/preview (sync v1, optimistic guarded persistence) + graph-aware preview/rule dry-run using store/reason; history/templates/issue endpoints; audit | Preview no-write integration tests pass (including no `ensure_is_a`/`known_as` writes); mapping PATCH resets validation/hash and preview/PATCH race returns conflict without stale writes; provenance FK/trigger tests pass; sync limits/error code tested; `decided_by='import'` migration + type/phrase binding/materialize test passes without model; import-mode time resolution/test with chat configured makes zero model calls; API auth/error schemas match contract samples |
| 3 | Commit job dispatch in `main.rs` + claim/resume guard (`job_id`, `queued|running`); fixed stage order (recheck plan → ontology/type bindings → per-run statements source + entity assurance + batch ingest/process/extract/`resolve_import_document` inline → explicit bindings + materialize + typed/evidence assertions → rules + reasoning materialize + per-rule derived count equality); checkpoint/retry/duplicate-skip/Terminal semantics; failed/canceled partial-write immutability + cross-run record_map skip/conflict; deleted-doc retry `import_evidence_deleted`; import-mode suppression in `extraction_open::run_open`; provenance record map + source/evidence links + issue download; audit/events | No-model commit integration tests pass (zero model calls with chat/embedding configured); preview-vs-commit per-rule derived counts equal; retry/resume/orphan recovery has no duplicates; failed/canceled partial behavior/immutability tested; duplicate run skips by default (all-duplicate source_id NULL); Kangyang API acceptance counts/source/evidence/record_map assertions pass (builtin `known_as`/`is_a` handled); permissions/audit verified |
| 4 | `DatasetImport` wizard + router/Shell TABS/KbScope/i18n/api wiring, mapping templates, progress/history, query invalidation/polling; `web/DESIGN.md` guard-compliant UI (0.1.1 adds static Kangyang template download and CSV/Excel header rules in the help dialog) | UI smoke/E2E on Kangyang bundle, multi-sheet, multi-file; `pnpm guard` + `tsc` + build + vitest pass; progress/status and invalidation work against real API |
| 5 | Hardening/regression/docs: large fixture/performance/memory limits, full existing Rust/frontend suites, migration+docs/README/DATASET_CARD updates, Python scripts reduced to API reference/CLI wrapper or clearly marked legacy; final acceptance checklist audit | Full regression suites pass; limits/performance verified; docs updated; old scripts no longer required for UI capability; no unfinished blockers in §9 |

## 11. Resolved decisions and remaining product choices

Resolved for v1 (implementation must follow §0 and §6.2, and the exact shapes in
[structured-import-contract.md](structured-import-contract.md)):

- Evidence carrier = existing per-Import-Run `statements` source + existing document/chunk/
  `fact_evidence` pipeline; source created only when at least one non-duplicate record of any role
  commits; all-duplicate zero-write run leaves `source_id` NULL; no parallel evidence storage.
- Binding provenance = new `decided_by = 'import'` in both `phrase_bindings` and `type_bindings`
  with CHECK migration, `decide`/`settled`/`type_alignment` updates, explicit state marks and tests;
  import rows protected from model aligners, human `person` still wins; no `person`/`ontology`
  masquerading.
- Workbook metadata = `calamine 0.37` verified APIs as listed in §8/contract §0.2; ODS merge gap
  handled via lightweight `zip`+`quick-xml` warning scan (no implicit fill); no hand-written XLSX
  parser.
- Module/API/UI conventions = §0/§6.1/§6.3/§6.4/§7 and contract §5/§6; preview read-only and
  synchronous v1 under limits (over-limit 422 `preview_limit_exceeded`, no async validation job),
  same stored validated hash committed; idempotency/duplicate-skip definitions frozen in §9.1 and
  contract §2.3/§4.
- Contract freeze gate = Phase 0 contract + fixtures (plan §10, contract §8).
- Explicit import runs `reasoning::materialize` regardless the KB periodic
  `materialize_inferences` flag; store-only writes enqueue no align/embed/governance jobs and
  create no resolution/governance review rows; preview result persistence is guarded against
  concurrent PATCH/cancel; migration 0127 enforces same-import/same-KB provenance with composite
  FKs/triggers matching migration 0070.

Still open product choices (must not change frozen decisions above without updating ADR 0076):

- Whether a later phase supports explicit "replace existing import run records" and rollback, or
  ships strict idempotent append/duplicate-skip + explicit conflict gates first.
- Multi-row stacked headers in Excel beyond `header_rows` selection (v1 `header_rows=1`) and CSV
  rules table layout besides JSON cells.
- Whether zip bundles should be accepted (multi-file upload is in scope; zip is deferred).
- Rule import scope beyond `typing`/`attribute` single-entity conclusions (computed/relation
  conclusions and joined conditions are explicitly rejected in v1 with
  `unsupported_conclusion_kind`/`condition_side_without_join`) and a parametric workbook template
  download endpoint (a static Kangyang template package is shipped from 0.1.1; zip upload remains
  deferred).
