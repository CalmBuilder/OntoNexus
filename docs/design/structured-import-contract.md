# Structured import implementation contract — Dataset Import Package v1

> **Status**: Normative implementation contract · 2026-12-16 · frozen for Phase 0; implemented and
> locally verified on `feature/structured-dataset-import` with the implementation clarifications
> below (audit clarifications added 2026-12-17).
> Plan: [structured-import.md](structured-import.md),
> [ADR 0076](../decisions/0076-structured-dataset-import.md),
> reviews: [review 1](structured-import-review.md), [review 2](structured-import-review-2.md),
> [contract review](structured-import-contract-review.md),
> [whole-project contract review](structured-import-contract-review-2.md),
> [readiness/go-no-go review](structured-import-readiness-review.md).
>
> This file turns the plan into names, JSON shapes, SQL, state transitions, limits,
> error codes and fixture assertions. An implementation that needs to change a shape
> here stops and updates this file + the plan + ADR 0076 first. The anti-hallucination
> rule still applies: anything that is not in the current source or the locked
> `calamine 0.37.0` API is listed as **new** below or is not claimed.
>
> Conventions in this document:
> - `[existing]` = the symbol/table/route already exists in this tree (read on
>   2026-12-16); `[new]` = must be added in the phase named; `[changed]` = existing
>   symbol that needs a small, listed change.
> - Code comments in Rust/SQL stay Chinese (repository style); public docs are
>   English; UI copy lives in `web/src/i18n/zh.ts` and `en.ts`.
> - "Package" below always means **Dataset Import Package v1**; it is inspired by
>   Frictionless Data and is not a Frictionless-conformance claim.

## Explicit fact corrections

This dev amendment to ADR 0076 supersedes the 0127 index and duplicate rules
below only for the explicit correction path. The default upload contract still
rejects different content under one key. A preview conflict with an existing
relation or attribute fact includes the following fields in the issue's `raw`
object. Submit those fields and a nonblank reason via the existing mapping PATCH.

```json
{
  "options": {
    "correction": {
      "record_type": "attribute_fact",
      "record_key": "W1",
      "previous_import_id": "<original import UUID>",
      "previous_sha256": "<current canonical record digest>",
      "new_sha256": "<proposed canonical record digest>",
      "reason": "Restore source precision"
    }
  }
}
```

- An administrator can select one correction per import, or clear it with
  `options.correction = null`. The server sets `actor_id` from the authenticated
  user. The option participates in the mapping digest. A fresh preview is mandatory.
- Both the current predecessor and the proposed content must match. The predecessor
  must have a recorded statement and a completed source import. Reusing an open
  identity is allowed only for that predecessor's own statement. A replacement
  must produce a typed fact with verifiable evidence. Entity, ontology and rule
  updates follow their original contracts.
- Migration 0131 limits the data-key unique index to `current_version` rows.
  A staged correction is noncurrent with no `corrected_at`. Completion locks
  the proposing user's grant, conditionally retires the previous mapping, activates
  its successor, advances the knowledge fence and records `knowledge.correct`
  in the transaction that completes the input manifest. A failed switch leaves
  the previous mapping current. Normal reuploads resolve to the current version.
- The previous import ID and digest, reason, actor and activation time enter the
  new review target. Superseded sources become inactive across all reuploads.
  Previously frozen manifests remain unchanged. Changes to typed fact IDs
  require a separate policy review if the old ID was mandatory. Ordinary graph
  queries and derived facts retain their existing semantics.
- Drain import workers before migration. Do not run older binaries against
  a database with multiple versions of the same source key. Keep a pre-upgrade
  backup for rollback.


## 0. Verified code anchors and exact vocabulary

### 0.1 Frozen vocabulary

| Concept | Contract name | Definition |
|---|---|---|
| One attempt | **Import Run** (`dataset_imports` row) | One uploaded multi-file set, its mapping, preview, commit job and history row. Never call this a batch. |
| Addressable table source | **Resource** (`dataset_import_resources` row) | A JSON/JSONL table or one worksheet of XLSX/XLS/ODS. `resource_key = table:<index>` or `sheet:<sheet_index>:<sheet_name>`. |
| Bounded processing chunk | **Resource Batch** | Consecutive canonical records of one Resource compiled into one statements payload/document (or one entity direct-write chunk), bounded by 200 records and 64 KiB compact payload. |
| Per-Resource contract | **Resource Mapping** | Dialect + Table Schema + role/target mappings + transforms/constants/qualifiers/evidence/options, stored in `dataset_import_resources.{dialect,schema,mapping}`. |
| Dry-run result | **Validation Report** | Stored in `dataset_imports.validation`: summary, diff, rule expectations, issue summary and a blob reference for the full issue report. |
| Resume cursor | **Checkpoint** | Last committed `(resource_id, batch_index, record_counts)` in `dataset_import_resources.checkpoint`. |

All three resource indexes are **0-based** (calamine sheet order / discovery order);
JSON `row_number` is 1-based physical row or JSON item/line number (see §2.1).

### 0.2 Verified existing anchors

| Area | Exact anchor read from source | Status / use |
|---|---|---|
| Next migration | `migrations/0126_a_superseded_chunk_is_found_by_its_age.sql` is the latest; next number is `0127`. | New migration `0127_a_structured_dataset_import_is_a_contract.sql`. |
| Phrase binding CHECK | `migrations/0113_the_ontology_decides_a_phrase_it_declares.sql`: constraint name is **`phrase_bindings_decided_by_check`**, definition `CHECK (decided_by IN ('agent', 'person', 'ontology'))`. | `[changed]` add `'import'`. |
| Type binding CHECK | `migrations/0065_a_kind_word_binds_to_a_class.sql`: `decided_by TEXT NOT NULL DEFAULT 'agent' CHECK (decided_by IN ('agent', 'person'))` (unnamed inline check). | `[changed]` add `'import'`; Phase 0 must confirm the live constraint name (PostgreSQL's generated name is `type_bindings_decided_by_check`) before applying the DDL; do not guess elsewhere. |
| Binding store | `phrase_bindings::{Decision, decide, decide_on, decide_with_delivery, validate_decision, stale}`; `type_bindings::{decide, decide_with_basis (private), decide_and_apply (calls apply), decide_and_apply_if_current, decide_and_apply_human, apply, apply_bound, bound_map, stale}`. `decide_on` also calls `ontology_regressions::record_for_signature` (UPDATE existing cases only, inserts nothing). | `[changed]` accept and protect `import`; `stale` queries currently have no `decided_by` filter → add `AND b.decided_by <> 'import'` (import rows are never stale/re-asked; existing person stale behavior stays intact for negative-binding tests); `[new]` `type_bindings::bind_import` wraps `decide_with_basis` without the `apply` entity projection so stage 3 entity assurance remains the single entity type projector; see §2.4. |
| Alignment | `phrase_alignment::{settled, declared, bind_declared, awaits_marks}`; `type_alignment::{align_types_locked, align_types_reasking}`. `type_alignment.rs` currently tests `b.decided_by != "person"` at **two** places (todo filter and `changed` recheck) and `decide_and_apply_if_current` returns `Acceptance::{Written,KeptPerson,Moved}` (no bool). | `[changed]` `settled` returns true for `import`; both type-alignment predicates exclude `import` too; `KeptPerson` is the "not written" branch (the SQL rejection for a held import also surfaces as `KeptPerson`). |
| Open graph write path | `graph::{insert_open_statement, add_evidence_located, add_statement_qualifier}` and `time_mentions::record`; `extraction_open::{run_open, apply_open_extraction}`; open `facts` layer is `facts.layer = 'open'`; `statement_qualifiers` PK `(fact_id, role, chunk_id)` after migration 0121. `insert_open_statement` finds a live open fact by **`(kb_id, subject_id, trimmed phrase, object_id or object_value)` only** (time/qualifiers are not part of this identity; it reuses the row and calls `attest_earlier`). | `[existing]` canonical target; do not insert typed facts. Plan must block colliding open identities (§2.3 `open_statement_conflict`). |
| Typed view | `materialize::{materialize, try_materialize, Outcome}`; private wrapper `materialize.rs::attribute_value(raw, datatype, unit)` delegates to `ontonexus_extract::attribute_value(datatype, unit, raw)` (argument order differs); `materialize.rs::span_of` is currently private; `reasoning::{materialize, DeriveReport}`. | `[existing]` computed typed facts/derived facts. `[changed]` expose `span_of` (or a public boolean wrapper with identical logic) for preview; do not duplicate time/shape rules. |
| Rules | `business_rules::{create, update, list, matches, versions, ConditionInput, ConclusionInput}`; private `validate_name/validate_conditions/validate_conclusion/validate_join_shape`; `validate_conclusion` for `typing` calls **`ensure_is_a` which INSERTs the builtin `is_a` relation type**; `business_rules::create` maps unique-name races to `duplicate_rule`; `DEFINITION_SQL`/`record_version` compares subject class + conclusion fields + join predicate + conditions (group/seq/side/predicate/op/operand) and **excludes name, description, enabled**; `attribute_rules` has **no `rule_key` column** and `reasoning::attribute_rules` loads `WHERE enabled ORDER BY id`; `ontonexus_reason::rules::{BusinessRule, AttrFact, evaluate_with_pool}`; `rule_routes::run_now` maps `DeriveReport` fields to keys `rules,hits,capped,inserted,invalidated,rounds,rounds_capped`. | `[existing]` validation/versioning/evaluator. `[changed]` extract pure shape validation for preview; preview ref resolution uses staged ontology and must never call `ensure_is_a`. See §2.6. |
| Statements push | `api::sources_routes::{push_statements, push, STATEMENTS_MAX_BYTES = 64 * 1024, STATEMENTS_MAX_ITEMS = 200}`; private `validate_statements_payload` (raw bytes ≤64 KiB, re-serializes stored content with `external_id` and optional `doc_time`; `parse_open_response` accepts `e` named flag bool or number, `s` qualifiers string/number values only — bool values are dropped, object/value must be strings); `pushed_keys::pushed_key`; `ingest_sources::ingest_item_with_outcome` (soft-deleted doc restore calls HTTP-layer `reindex` + `settle_derivations`); `pipeline::process_document`; `extraction::extract_document` → `extraction_open::run_open` (the auto-enqueues of `resolve_time`/`align_types`/`materialize_typed`, `bind_declared`, `apply_bound`, governance jobs and name embeddings live **inside `run_open`**, not in `extraction.rs`); `time_resolution::resolve_document` (pushed source with a configured chat model still asks the model for unresolved mentions) and private `stated_reading` (pre-solves only ISO day/hour/minute/second, not bare year/month); `documents::{create_with_version_and_processing, replace_content_and_enqueue_processing, find_by_external_key}`. | Extract shared statements helper `[new/changed]`; add no-model inline variants (`resolve_import_document`, import-mode `run_open`); HTTP behavior unchanged. |
| Documents/evidence | `documents::create_with_version_and_processing`; unique index `documents_source_key_idx (source_id, external_key)` and `documents_kb_sha_idx (kb_id, sha256) WHERE purged_at IS NULL`; `chunks` text/origin/doc_version; `fact_evidence` PK `(fact_id, chunk_id)` with `document_id`, `doc_version`, `quote`; `add_evidence_located` writes `quote = NULL` in pushed extraction because slot 0 is null. | `[existing]` evidence carrier. Import-mode ingest must not call HTTP `documents_routes::reindex`/`settle_derivations`; soft-deleted/purged matching doc fails `import_evidence_deleted` (§2.5/§4.2). |
| Sources | `sources::create(pool, kb_id, kind, name, config, icon, sync_interval_minutes, sync_cron)` accepts `kind = "statements"` (`SourceKind::Statements.creatable_by_hand() == true`) but has no `ON CONFLICT`/tx idempotency; `Source::extracts()` defaults true; `Source::names_are_identities()` is true only for statements source with `config.names == "identity"`; `sources.ingest_token` is only set by HTTP create (`set_ingest_token`). | `[existing]`; `ensure_source` should use one idempotent SQL INSERT/upsert into `sources` with the same columns (config `{"structured_import_id": ...}`), not `sources::create` retry races. |
| Jobs | `jobs::{enqueue, enqueue_with_max_attempts, enqueue_with_max_attempts_tx, status_in_kb, requeue_failed, failed_count, run_worker}`; `jobs::Job { id,kind,payload,attempts,max_attempts,locked_at }`; `jobs::KB_SCOPE` reads `payload.kb_id`; `job_priority(kind)` from migrations 0116/0123 (`priority 0` = no-chat intake, default unknown kinds = 1); `run_worker` startup orphan recovery sets all `running` jobs back to `queued` (imports stay `running`); `requeue_failed` currently excludes only `hydrate_rss_entry`; `failed_count` counts all failed kinds; `main.rs::dispatch`; `Terminal` in `ontonexus_core`. | `[changed]` add `"dataset_import_run"` dispatch; add it to `job_priority` priority-0 list in migration 0127 + `REINDEX jobs_priority_claim_idx`; exclude it from `jobs::requeue_failed` and `jobs::failed_count` SQL (generic requeue/count must not touch imports); `[new]` `job_id` linkage and worker claim/resume guard allowing `queued|running` with matching `job_id`. |
| Error envelope | `server/src/error.rs::ApiErr`: `Invalid{code,message,detail}` → 422 `{error,code,detail?}`; `CodedConflict` → 409 `{error,code}`; `CodedForbidden` → 403 `{error,code}`; `NotFound` → 404 `{error}`; `Unauthorized` → 401 `{error}`. | `[existing]` all new errors use this envelope. |
| Upload/blob | `MAX_UPLOAD_BYTES = 100 * 1024 * 1024` in `api/mod.rs`; `documents_routes::upload` uses multipart field file names and `state.blob.put(&sha256, &bytes)`; `BlobStore::{put,get,exists,delete}` content-addressed. | `[existing]` reuse; multi-file route adds `DefaultBodyLimit::max(MAX_UPLOAD_BYTES)`. |
| Auth | `AuthUser`, `require_kb(&state, &user, kb_id, Role::Editor|Viewer)` (store `access::require_kb` returns 403 for insufficient role, 404 for not-member/unknown KB). | `[existing]` session-only v1; PAT optional later. |
| Audit | `audit::record(pool, Some(kb_id), actor_id, action, target_kind, target_id, detail)`. | `[existing]`. |
| Parser crate | `ontonexus-ingest` deps include `calamine 0.37`, `csv`, `chardetng`, `encoding_rs`, `quick-xml`, `zip`, `serde_json`, `anyhow`. | `[new]` `serde.workspace = true` and `sha2.workspace = true` were added for structured JSON models and canonical SHA-256 hashes; new module `src/structured/`; `ontonexus_ingest::parse()` untouched. |
| calamine 0.37 API | `open_workbook_auto_from_rs`; `Reader::sheet_names()` (workbook order); `Reader::sheets_metadata()` → `Sheet { name, typ, visible }` with `SheetVisible::{Visible,Hidden,VeryHidden}`; Xlsx `worksheet_cells_reader` + `next_cell_with_formula_metadata()`/`next_cell_with_formula()` + `worksheet_formula`; Xls `worksheet_range`/`worksheet_formula` + `merge_cells_by_sheet_name`/`merge_cells_by_sheet_id`; Xlsx merges same; ODS has `worksheet_formula` but **no merge API**. | Only these are used in v1; ODS merges via `zip` + `quick-xml` (`[new]` `structured/parser.rs`). |
| Web | `router.tsx` `kbRoute.addChildren`; `Shell.tsx` `TABS`; `api.ts` `request<T>` + `ApiError(status,message,code)`; query defaults/stream keys; `web/DESIGN.md` guards via `pnpm guard`. | `[changed]` add route/tab/API/types/i18n. |

New server module map (implementation layout; behavior matches plan §6.1):
`crates/ontonexus-ingest/src/structured/{mod,model,limits,parser,discovery,schema,canonical,validate}.rs`
(parser/workbook/JSON/tabular/ODS scanning in `parser.rs`; discovery/samples in `discovery.rs`),
`crates/ontonexus-store/src/dataset_imports.rs`,
`crates/ontonexus-server/src/dataset_import.rs`,
`crates/ontonexus-server/src/statements_push.rs` (shared statements validation/ingest),
`crates/ontonexus-server/src/api/dataset_import_routes.rs` registered in `api/mod.rs`.
Server integration tests live in `crates/ontonexus-server/src/dataset_import_tests.rs`
(declared from `main.rs` alongside the binary test harness).

## 1. Dataset Import Package v1

### 1.1 Optional manifest (`dataset-manifest.json`) and Package JSON Schema

The server always derives the package from uploaded files + stored mapping rows; the
manifest is an optional self-description, accepted as an ordinary upper-bound file in
an import run only if the user uploads it and maps it to nothing (it is reported as
`field_not_persisted`/ignored, never required). The shape below is the canonical
manifest and the API `ImportDetail` mirrors it with database ids added.

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "https://ontonexus.local/schema/dataset-import-v1.json",
  "title": "Dataset Import Package v1",
  "type": "object",
  "additionalProperties": false,
  "required": ["schema_version", "name", "mode", "files"],
  "properties": {
    "schema_version": { "const": "dataset-import/v1" },
    "name": { "type": "string", "minLength": 1, "maxLength": 120 },
    "mode": { "enum": ["bundle", "mapped"] },
    "options": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "update_ontology": { "type": "boolean", "default": false },
        "update_rules": { "type": "boolean", "default": false }
      }
    },
    "files": {
      "type": "array", "minItems": 1, "maxItems": 20,
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["filename", "format", "resources"],
        "properties": {
          "position": { "type": "integer", "minimum": 0 },
          "filename": { "type": "string", "minLength": 1, "maxLength": 255 },
          "format": { "enum": ["json", "jsonl", "csv", "tsv", "xlsx", "xls", "ods"] },
          "byte_size": { "type": "integer", "minimum": 1 },
          "sha256": { "type": "string", "pattern": "^[0-9a-f]{64}$" },
          "status": { "enum": ["stored", "discovered", "duplicate", "failed"] },
          "resources": {
            "type": "array",
            "items": { "$ref": "#/$defs/resource" }
          }
        }
      }
    }
  },
  "$defs": {
    "resource": {
      "type": "object",
      "additionalProperties": false,
      "required": ["position", "resource_key", "ignored"],
      "properties": {
        "position": { "type": "integer", "minimum": 0 },
        "resource_key": { "type": "string", "minLength": 1 },
        "source_path": { "type": ["string", "null"] },
        "sheet_name": { "type": ["string", "null"] },
        "sheet_index": { "type": ["integer", "null"], "minimum": 0 },
        "sheet_state": { "enum": ["visible", "hidden", "very_hidden", null] },
        "role": { "$ref": "#/$defs/role" },
        "ignored": { "type": "boolean" },
        "header_rows": { "const": 1 },
        "dialect": { "$ref": "#/$defs/dialect" },
        "schema": { "$ref": "#/$defs/schema" },
        "mapping": { "$ref": "#/$defs/mapping" },
        "row_count": { "type": ["integer", "null"], "minimum": 0 },
        "header_guess": { "type": "object" },
        "status": { "enum": ["discovered", "previewed", "running", "done", "failed", "skipped"] },
        "checkpoint": { "$ref": "#/$defs/checkpoint" },
        "stats": { "type": "object" },
        "error": { "type": ["string", "null"] }
      }
    },
    "role": {
      "enum": [
        "ontology.classes", "ontology.relations", "ontology.attributes",
        "entities", "relation_facts", "attribute_facts", "business_rules", null
      ]
    },
    "dialect": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "encoding": { "type": "string", "default": "utf-8" },
        "delimiter": { "type": ["string", "null"], "minLength": 1, "maxLength": 1 },
        "quote_char": { "type": "string", "minLength": 1, "maxLength": 1, "default": "\"" },
        "escape_char": { "type": ["string", "null"], "minLength": 1, "maxLength": 1 },
        "header_start_row": { "type": "integer", "minimum": 1, "default": 1 },
        "skip_empty_rows": { "type": "boolean", "default": true },
        "trim_headers": { "type": "boolean", "default": true }
      }
    },
    "schema": {
      "type": "object",
      "additionalProperties": false,
      "required": ["fields"],
      "properties": {
        "fields": {
          "type": "array", "minItems": 1, "maxItems": 512,
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["source_index", "source_name", "target", "type"],
            "properties": {
              "source_index": { "type": "integer", "minimum": 0 },
              "source_name": { "type": "string" },
              "target": { "type": "string", "minLength": 1 },
              "type": { "enum": ["string", "number", "integer", "boolean", "date", "datetime", "json", "string_array"] },
              "required": { "type": "boolean", "default": false },
              "missing_values": { "type": "array", "items": { "type": "string" }, "default": [""] },
              "transform": { "oneOf": [{ "type": "null" }, { "$ref": "#/$defs/transform" }, { "type": "array", "items": { "$ref": "#/$defs/transform" } }] },
              "constraints": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                  "enum": { "type": "array", "items": {} },
                  "min": { "type": "number" },
                  "max": { "type": "number" },
                  "unique": { "type": "boolean", "default": false }
                }
              }
            }
          }
        },
        "primary_key": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
        "unique_keys": { "type": "array", "items": { "type": "array", "items": { "type": "string" }, "minItems": 1 } },
        "foreign_keys": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["fields", "reference"],
            "properties": {
              "fields": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
              "reference": {
                "type": "object",
                "additionalProperties": false,
                "required": ["filename", "resource_key", "fields"],
                "properties": {
                  "filename": { "type": "string", "minLength": 1 },
                  "resource_key": { "type": "string" },
                  "fields": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                  "scope": { "enum": ["run", "kb"], "default": "run" }
                }
              }
            }
          }
        }
      }
    },
    "transform": {
      "oneOf": [
        { "type": "object", "additionalProperties": false, "required": ["kind"], "properties": { "kind": { "const": "trim" } } },
        { "type": "object", "additionalProperties": false, "required": ["kind", "delimiter"], "properties": { "kind": { "const": "split" }, "delimiter": { "type": "string", "minLength": 1 }, "escape": { "type": ["string", "null"] }, "trim_items": { "type": "boolean", "default": true }, "drop_empty": { "type": "boolean", "default": true } } },
        { "type": "object", "additionalProperties": false, "required": ["kind"], "properties": { "kind": { "const": "json_parse" } } },
        { "type": "object", "additionalProperties": false, "required": ["kind", "value"], "properties": { "kind": { "const": "constant" }, "value": {} } },
        { "type": "object", "additionalProperties": false, "required": ["kind", "map"], "properties": { "kind": { "const": "value_map" }, "map": { "type": "object", "additionalProperties": true }, "on_unmapped": { "enum": ["keep", "error", "null"], "default": "keep" }, "default": {} } },
        { "type": "object", "additionalProperties": false, "required": ["kind"], "properties": { "kind": { "const": "fill_merged" }, "direction": { "enum": ["down", "right", "down_then_right"], "default": "down" } } }
      ]
    },
    "mapping": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "version": { "const": 1, "default": 1 },
        "constants": { "type": "object", "additionalProperties": true },
        "qualifiers": { "type": "object" },
        "evidence": { "type": "object" },
        "options": { "type": "object" }
      }
    },
    "checkpoint": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "batch_index": { "type": ["integer", "null"], "minimum": 0 },
        "record_counts": {
          "type": "object",
          "properties": {
            "records_read": { "type": "integer", "minimum": 0 },
            "records_committed": { "type": "integer", "minimum": 0 },
            "records_duplicate_skipped": { "type": "integer", "minimum": 0 },
            "statements": { "type": "integer", "minimum": 0 },
            "entities": { "type": "integer", "minimum": 0 }
          }
        },
        "updated_at": { "type": ["string", "null"], "format": "date-time" }
      }
    }
  }
}
```

Minimal manifest example:

```json
{
  "schema_version": "dataset-import/v1",
  "name": "康养轻量级知识图谱 v2",
  "mode": "bundle",
  "options": { "update_ontology": false, "update_rules": false },
  "files": [
    { "position": 0, "filename": "ontology.json", "format": "json",
      "resources": [
        { "position": 0, "resource_key": "table:0", "source_path": "/classes", "role": "ontology.classes", "ignored": false },
        { "position": 1, "resource_key": "table:1", "source_path": "/relations", "role": "ontology.relations", "ignored": false },
        { "position": 2, "resource_key": "table:2", "source_path": "/attributes", "role": "ontology.attributes", "ignored": false }
      ] },
    { "position": 1, "filename": "knowledge_atoms.jsonl", "format": "jsonl",
      "resources": [
        { "position": 0, "resource_key": "table:0", "role": "relation_facts", "ignored": false }
      ] }
  ]
}
```

### 1.2 Resource identity, discovery and ordering

- Files are stored in upload order with `dataset_import_files.position` 0..n-1;
  duplicate sha256 in the same run is recorded once with `status = "duplicate"` and a
  warning `duplicate_file_content`, and exposes no resources.
- `format` is chosen by extension **and** magic bytes (§7.3). A mismatch is a file-level
  blocker `file_magic_mismatch`, never a guessed parser. `.ndjson` is accepted as an
  extension but normalized to stored `format = "jsonl"` (the DB CHECK enum has no
  `ndjson` value); `filename` keeps the original extension.
- A `.csv`/`.tsv`/`.jsonl`/`.ndjson` file yields one resource `table:0`.
- A `.json` file:
  - top-level array of objects → one resource `table:0` (`source_path = ""`);
  - top-level object with recognized bundle arrays → resources in this fixed order:
    `classes` → `table:0` (`source_path = "/classes"`), `relations` → `table:1`,
    `attributes` → `table:2`, `entities` → next index, `attribute_defs` → next,
    `rule_defs` → next; if the top-level object is a single record (no known arrays),
    it is a one-row resource `table:0`;
  - any top-level array element that is not an object is a blocker
    `json_unsupported_shape` at that 1-based item `row_number`.
- A workbook exposes every sheet in `sheet_names()` order (calamine workbook order,
  never zip entry order). `sheet_index` is 0-based; `sheet_state` maps
  `SheetVisible::{Visible,Hidden,VeryHidden}` → `"visible"|"hidden"|"very_hidden"`.
  `resource_key = format!("sheet:{}:{}", sheet_index, sheet_name)`; parsing a key uses
  `splitn(3, ':')` so colons in a sheet name stay in the name.
  Hidden and very_hidden sheets are discovered with `ignored = true` by default and a
  warning `sheet_hidden_ignored`; explicitly setting `ignored = false` + a role imports
  them and replaces that warning with info `hidden_sheet_selected`.
- `source_path` is the JSON Pointer-ish path (`/classes`, `/rule_defs/0` not used; arrays
  are tables) or `null` for tabular/workbook resources. `table:<n>` is 0-based within
  the file in the fixed discovery order above.
Implementation clarifications (required by the frozen negative fixtures and
multi-file expectations; shapes above are unchanged):
- A top-level JSON object may also contain role-named arrays `relation_facts`,
  `attribute_facts`, `business_rules`; they are split into resources after the
  standard bundle arrays using generic flat-object auto-schema (so
  `negative/state_missing_marks.json` and `negative/unknown_keys.json` expose their
  fact tables and role/schema inference works without a PATCH). Generic JSON array /
  JSONL auto-schema uses the union of object keys in first-seen order (not only the
  first row), so optional keys such as `when`, `marks`, `direction` or `qualifiers`
  appearing on later rows are mapped instead of becoming `field_not_persisted`.
- Generic tabular/JSON resources whose filename does not name a role infer the role
  from canonical headers (`key,label,...`, `name,type_key`, `subject,predicate,...`,
  `attribute,value,...`, `rule_key,name,conditions,conclusion`), including the
  Chinese header aliases used by the GB18030 fixture.
- Auto-schema declares `primary_key=["record_id"]` when a mapped `record_id` target
  exists (and discovery preserves that schema instead of flattening to fields only),
  and a `relation_facts.subject_ref` column without declared foreign keys is checked
  against the run's `entities` resource `record_id` primary key (so `duplicate_pk.csv`
  and `multi_file`/`multi_file_bad_fk` need no manual PATCH for these standard checks).
  Explicit `schema.foreign_keys` always takes precedence.
- A tabular file named `entity_attributes.*` maps to `attribute_facts` (not
  `entities`), matching the JSONL standard bundle filename rule; `entities.*` maps to
  `entities` and `entity_attributes.tsv/csv` infer schema from their headers.

### 1.3 Standard bundle auto-detection (`mode = "bundle"`)

Detection inspects filename + top-level shape; every rule is deterministic and a
detected resource still appears in the preview for the user to ignore/remap.

| File | Detection signature | Role / resource split | Canonical mapping (source → canonical) |
|---|---|---|---|
| `ontology.json` | object with arrays `classes`, `relations`, `attributes` | `classes` → `ontology.classes`; `relations` → `ontology.relations`; `attributes` → `ontology.attributes` | classes: `key→key, label→label, description→description`; relations: `key→key, label→label, kind→kind (default relation), temporal→temporal (default state), description→description, domains→domains, ranges→ranges, functional/inverse_functional/is_transitive/is_symmetric/is_asymmetric/is_irreflexive→same, inverse_of→inverse_of, sub_property_of→sub_property_of, qualifiers→qualifiers`; `relation_category` is recognized but not persisted (`field_not_persisted`, aggregated per resource/field). attributes: `key,label,datatype,unit,domains,description`. |
| `entities.json` | top-level array with objects carrying `name` + `type_key` | one resource `entities` | `name→name, type_key→type_key, aliases→aliases`; `type` (display label) is not persisted (`field_not_persisted`, aggregated). |
| `knowledge_atoms.jsonl` | JSONL objects with `knowledge_id`, `subject.name`, `predicate` | one resource `relation_facts` | `knowledge_id→record_id`; `subject.name→subject`; `subject.type_key→subject_type`; `predicate→predicate`; `predicate_label→phrase` (fallback `predicate`); `object.name→object`; `object.type_key→object_type`; `value→value` (when `object` absent); `qualifiers→qualifiers`; `evidence` object + `knowledge_text` → canonical evidence (`quote = knowledge_text` when non-empty, otherwise `evidence.quote`); `evidence.*` scalar keys all compile to `evidence.<key>` qualifiers. All other top-level fields — including array/object values such as Kangyang `applicable_population`/`usage` — are not persisted and emitted once per resource/field as `field_not_persisted` (warning; never silently dropped). |
| `entity_attributes.jsonl` | JSONL objects with `attribute_key`, `value` | one resource `attribute_facts` | `attribute_id→record_id` (fallback `knowledge_id`); `subject_graph→subject` (fallback `subject`); `subject_type→subject_type`; `attribute_key→attribute`; `attribute_label→phrase` (fallback `attribute_key`); `value→value`; `unit→unit`; evidence from `source_name,source_url,source_version,source_locator→evidence.locator` (`source_locator` key is named `locator` in canonical evidence), `raw_value→evidence.raw_value`; `knowledge_id→evidence.knowledge_id`; all other fields not persisted → aggregate `field_not_persisted`. |
| `business_rules.json` | object with arrays `attribute_defs`, `rule_defs` | `attribute_defs` → `ontology.attributes` (uses `subject_type` as single domain); `rule_defs` → `business_rules` | attribute_defs: `key,label,datatype,unit,subject_type→domains[0],description`. rule_defs: `rule_key→rule_key, name→name, description→description, subject_type_key→subject_type, conditions→conditions` (each `{group?,attribute_key→predicate,op,operand,side?}`), `conclusion→conclusion` (`{kind,attribute_key→predicate,value}` or typing `{kind:"typing",class/type_key}`); **`rule_key` is provenance/record-key metadata only — `attribute_rules` has no `rule_key` column and the value lives in `dataset_import_record_map.record_key` / API responses, not as a `field_not_persisted` warning**; `expected_matches` is kept for preview comparison (warning `expected_matches_mismatch` when computed count differs); `threshold_basis`, `review_status`, `rule_name` are not persisted → aggregate `field_not_persisted`. |

Auto-detection only applies when the file matches one of the rows above (and the user has
not overridden the role); anything else starts unassigned and requires mapping before
preview (`resource_role_required` blocker if non-ignored). Unmapped files can be marked
`ignored` by the user through `PATCH mapping`? Files themselves have no ignore flag in
v1; to ignore a whole file the user sets `ignored = true` on each of its resources
(UI does this with one action).

### 1.4 Physical table contract: dialect, schema, types, transforms

#### 1.4.1 Dialect

`dialect` JSON fields (defaults in parentheses) apply to CSV/TSV/JSON/JSONL and sheet
reading:

- `encoding` (`"utf-8"`): CSV/TSV/JSON/JSONL only. BOM UTF-8/UTF-16LE/BE is stripped;
  otherwise `chardetng` detects; UTF-8 or decoded (including GB18030) with warning
  `encoding_assumed` when not UTF-8. JSON/JSONL must be UTF-8.
- `delimiter` (`","` for csv, `"\t"` for tsv, otherwise detected among `, ; \t |` from
  the first 20 non-empty lines with consistent field counts; ambiguity falls back to the
  default and issues `delimiter_guessed` info).
- `quote_char` (`"\""`), `escape_char` (`null` = doubled quote; a single char is an
  explicit escape), both single Unicode scalar values.
- `header_start_row` (`1`): 1-based physical row where the single header row begins.
- `skip_empty_rows` (`true`), `trim_headers` (`true`).
- `header_rows` is a separate integer column fixed to `1` in v1. Any other value is
  `422 unsupported_header_rows` on `PATCH mapping`/preview request; stacked multi-row
  headers remain an open product choice (plan §11).

Workbook policies (independent of dialect):
- prose `sheet_name`/`sheet_index` are read-only; user cannot rename sheets.
- Only the selected sheet is read into rows, sequentially; workbook metadata is read
  first. Dense/streaming reads use calamine APIs listed in §0.2; no full workbook load
  in the importer.
- Formula cells: read cached value when present (warning `formula_cached_value` per
  cell); if cache absent the cell is empty + warning `formula_without_cached_value`;
  formulas are never evaluated and formula text is kept in `raw` of the issue only.
- Merged cells: anchor cell has its value; covered cells are empty by default with
  warning `merged_cells_present` (one issue per merged range, anchor row/col in fields,
  `raw = {"range":"A2:A3"}`). Only an explicit `fill_merged` transform fills covered
  cells (down/right/down_then_right) and records info `merged_cells_filled` with range
  and filled cell count. For ODS: `zip` + `quick-xml` scans `content.xml` for
  `table:number-columns-spanned`, `table:number-rows-spanned`, `table:covered-table-cell`
  to derive ranges; if the scan cannot run because XML is missing/unrecognized, emit
  warning `merged_cells_unverified` instead of pretending no merges exist.
- Hidden sheets default `ignored=true`; `merged_cells` and formula warnings are only
  emitted for non-ignored resources.
- Workbook raw cell conversion (`calamine 0.37` `Data`/`DataRef` variants) must be
  explicit, never `to_string()`-by-accident: `Empty` → missing; `Int`/`Float` → number;
  `String`/`SharedString` → string; `Bool` → boolean; `DateTime`/`DateTimeIso` → ISO
  date/datetime raw text using the same Excel serial/ODS time conversion rules already
  implemented in `crates/ontonexus-ingest/src/parsers.rs` (shared helper extracted inside
  `structured/`, not via changing `parse()`); `DurationIso` → ODS time text as in the
  existing renderer; `Error(CellErrorType)` → blocker `cell_error` with the cell's error
  label in `raw` (never treated as empty).

#### 1.4.2 Table Schema and field types

Canonical `schema` has `fields`, optional `primary_key`, `unique_keys`, `foreign_keys`
(see §1.1). Each field binds one physical column (`source_index` 0-based, A=0;
`source_name` display header) to one canonical `target` (role field or
`qualifiers.<role>` / `evidence.<field>`; see §2 for role targets). `source_index`
survives blank headers, so mapping is stable; a column with no target is ignored.

Pipeline per cell, strictly in this order:
1. Raw value from parser: JSON scalar/object for JSON/JSONL; decoded string for
   CSV/TSV; cached cell value (number/bool/date/error/empty) for workbook. Excel date
   cells keep their date semantics from calamine; serial numbers are not guessed as dates.
2. Missing detection: raw is empty cell / null / trimmed text in `missing_values`
   (default `[""]`); missing + `required: true` → `missing_required_field`; otherwise
   field value is `None` (canonical null), not `""`.
3. Transforms in order (array applied left-to-right; a single object is a one-element
   list; `null` = no transform). `fill_merged` is a grid-level transform and may be the
   only transform in the field, applied before header/row extraction; combining it with
   others is `invalid_transform` (422 on PATCH).
4. Type coercion according to `field.type`; failure → `type_coercion_failed` (error,
   includes raw). Coercion is strict and never silently turns garbage into a value:

| `type` | Accepted input | Canonical value | Notes |
|---|---|---|---|
| `string` | string; number/bool/date scalar → deterministic text | trimmed string (max 32,768 chars; longer → `cell_too_long`) | Embedded NUL is rejected (`type_coercion_failed`) rather than silently rewritten. |
| `number` | JSON number (finite) or trimmed decimal string `[+-]?digits(.digits)?([eE][+-]?digits)?` (allow thousands separators `,` and spaces) | `f64` value | Non-finite rejected; `integer` additionally requires integral value. |
| `integer` | as number, integral only | integer-valued number/string | `1.5` → error. |
| `boolean` | bool or trimmed case-insensitive `true|false|yes|no|1|0|是|否` | bool | matches `normalize_attr_value("bool")` vocabulary. |
| `date` | Strict ISO calendar date `YYYY-MM-DD` or `YYYY-MM`; canonical output same precision | string | Table-schema coercion is intentionally strict ISO. Fuzzy/named dates stay in free text or are transformed by explicit mapping before coercion; `ontonexus-ingest` must not depend on `ontonexus-extract`. `datetime` accepts RFC3339 `YYYY-MM-DDTHH:MM[:SS](Z|±HH:MM)` and preserves it. Attribute-fact values are still read by existing `ontonexus_extract::attribute_value` in store/server preview (§2.2). |
| `json` | JSON text (CSV/Excel cell) or already parsed JSON value for JSON inputs | JSON value | invalid JSON → error. |
| `string_array` | JSON array cell, or string split by the field's `split` transform | array of non-empty trimmed strings | A bare scalar string without `split` is `type_coercion_failed`; list inputs must be JSON arrays or split explicitly. |

Constraints after coercion: `enum` (string/number/bool comparison on canonical value) →
`constraint_enum_violation`; `min`/`max` numeric only → `constraint_range_violation`;
`unique` (and `primary_key`/`unique_keys`) checks per resource → `constraint_unique_violation`
or `duplicate_primary_key`; missing key component → `primary_key_missing`. Cross-resource
foreign keys declared in `schema.foreign_keys` are checked after all resources' fields
are mapped. A reference is resolved by `(filename, resource_key, fields)` among non-ignored
files/resources of the run (a bare `resource_key` is ambiguous because `resource_key` is
unique per file, not per run); missing/ambiguous/unknown target → error
`foreign_key_reference_invalid`; values must match a target key/unique value in the
run (or existing KB when `scope="kb"` and lookup exists), else `foreign_key_missing`.
Implementation clarification: the target resource must still exist among the run's
non-ignored resources; for `scope="kb"` the server extends the target key set with
existing KB values for single-field references whose role/canonical target has a
lookup (`ontology.*` `key`; `business_rules` `name`/`rule_key`; data roles'
`record_id`/`external_id`/`knowledge_id` from `dataset_import_record_map`; `entities`
`name` from live canonical/`known_as` names). Composite or unsupported lookups remain
run-only and therefore fail `foreign_key_missing` unless present in the run.

**Multiple resources mapped to the same role** are concatenated at the canonical-record
layer only when their mapped canonical schemas are compatible. The compatibility
signature is the sorted set of `(target, type, required)` for all active mapped fields
plus the exact `primary_key` list; differing signatures (missing/extra target, type
change, requiredness change, different primary key) block with
`multi_sheet_schema_incompatible` error naming both files/resource keys. Compatible
resources are validated independently for rows/constraints, then treated as one
canonical role stream for cross-resource duplicate-record-key and rule/ontology checks.

Duplicate/blank headers: trimmed header labels empty → `header_blank`; duplicate labels
within one header row → `header_duplicate`; missing header row → `header_missing`.
Composite keys are represented as canonical value arrays; single keys as scalar string
(value scalar text).

#### 1.4.3 Transforms JSON

```json
{"kind":"trim"}
{"kind":"split","delimiter":"|","escape":"\\","trim_items":true,"drop_empty":true}
{"kind":"json_parse"}
{"kind":"constant","value":"food"}
{"kind":"value_map","map":{"F":"female","M":"male"},"on_unmapped":"keep","default":null}
{"kind":"fill_merged","direction":"down"}
```

- `split` splits a string on `delimiter`; if `escape` is non-null, a single backslash
  escapes the next char (including delimiter/backslash); empty items dropped when
  `drop_empty`; with `on_unmapped: "error"` a `value_map` miss is `type_coercion_failed`.
- `value_map` compares the string form of the input against `map` keys; unmapped →
  keep / `type_coercion_failed` / `null` (field missing) / `default` value when
  `default` is present.
- `constant` ignores the cell (still counts as one field value; if field is `required`
  a non-null constant satisfies it).
- JSON-typed fields can use `json_parse`; nested canonical fields (`conditions`,
  `conclusion`, `domains`, `ranges`, `aliases`, `qualifiers` object) use JSON cells or
  mapped scalar columns (`qualifiers.<role>`, `evidence.<field>`).

#### 1.4.4 Qualifier and evidence structure

Canonical record qualifiers are `map<string, string|number|boolean>` (after transforms);
keys trimmed non-empty; duplicate role keys in a JSON object are rejected by mapping
validation (`qualifier_role_conflict`); column mappings with same target role collapse
only if values equal, else issue `qualifier_role_conflict` error. The role `mood` is reserved by the existing typed
materializer (`materialize.rs::no_mood_spoken()` excludes statements carrying a speaking
`mood` qualifier from typed rows); a structured import mapping must not emit qualifier
role `mood` — preview blocks with `reserved_qualifier` error rather than producing
untyped rows silently. When compiled to statements slot 5, booleans become
`"true"`/`"false"`, numbers become their canonical decimal text via `literal` semantics;
object/array values are rejected (`type_coercion_failed`). The open extractor attaches an
entity id to a qualifier whose text equals a listed `e` entity name (existing behavior);
otherwise it is stored as string value in `statement_qualifiers`.

Canonical evidence is `map<string, string|number|boolean>`; standard keys are
`source_name`, `source_url`, `source_version`, `locator`, `quote` and arbitrary additional
scalar keys are allowed. Because the statements push contract requires slot 0 (`quote`)
to be `null`, evidence fields are compiled into statement qualifiers named
`evidence.<key>` (e.g. `evidence.source_url`, `evidence.quote`). The canonical evidence
carrier remains the per-batch document/chunk + `fact_evidence` row created by existing
`apply_open_extraction` (`quote = NULL`, `document_id`, `doc_version`), and row location
is in `dataset_import_record_map`. No second evidence table exists.

### 1.5 Resource Mapping, templates and mapping hash

`resource.mapping` JSON is `{ "version": 1, "constants": {...}, "qualifiers": {...}, "evidence": {...}, "options": {...} }`.
Role target fields (canonical names accepted in `schema.fields[].target`) are:

| Role | Canonical targets (required marked `*`) |
|---|---|
| `ontology.classes` | `key*`, `label*`, `description`, `parents` (`string_array`; alias `parent` scalar) |
| `ontology.relations` | `key*`, `label*`, `kind` (`relation` default), `temporal` (`state|event|eternal`, default `state`), `description`, `domains`, `ranges`, `functional`, `inverse_functional`, `is_transitive`, `is_symmetric`, `is_asymmetric`, `is_irreflexive`, `inverse_of`, `sub_property_of`, `qualifiers` (`string_array` of attribute keys) |
| `ontology.attributes` | `key*`, `label*`, `datatype*` (`text|number|date|bool`), `unit`, `domains` (at least one required by store), `description` |
| `entities` | `record_id` (fallback `external_id`), `name*`, `type_key*`, `aliases` |
| `relation_facts` | `record_id` (fallback `external_id`/`knowledge_id`), `subject*`, `subject_type*`, `subject_ref`, `predicate*`, `phrase`, `object*` (when property kind=relation), `object_type*` (when object), `object_ref`, `value` (only for attribute kind; normally use `attribute_facts`), `qualifiers` (`qualifiers.<role>`), `evidence` (`evidence.<field>`), `when`, `ended`, `marks` (`start|end|none`), `direction` (`forward` default | `reverse`) |
| `attribute_facts` | `record_id` (fallback `external_id`/`knowledge_id`), `subject*`, `subject_type*`, `subject_ref`, `attribute*`, `phrase`, `value*`, `unit`, `qualifiers`, `evidence`, `when`, `ended` |
| `business_rules` | `rule_key` (fallback `record_id`/`external_id`), `name*`, `description`, `subject_type*` (alias `subject_type_key`), `conditions*` (`json` array), `conclusion*` (`json` object), `review_status` (recognized but not persisted) |

`mapping.constants` supplies canonical values for any target not mapped from a column
(e.g. `{"marks":"start"}` or `{"subject_type":"food"}`); a constant is overridden by a
mapped column if both exist (mapped column wins; preview shows effective value). For
column targets `qualifiers.<role>`, a non-missing cell adds that role/value only when
non-empty; `evidence.<field>` similarly. A `json` target `qualifiers`/`evidence` maps
one cell object, merged with column targets (duplicate role conflict as above).

**Template JSON** (stored in `dataset_import_templates.mapping`):

```json
{
  "version": 1,
  "selector": { "role": "relation_facts", "sheet_name_pattern": "facts*" },
  "dialect": { "delimiter": ",", "header_start_row": 1, "encoding": "utf-8" },
  "header_rows": 1,
  "schema": {
    "fields": [
      {"source_name": "record_id", "target": "record_id", "type": "string", "required": false},
      {"source_name": "subject", "target": "subject", "type": "string", "required": true}
    ],
    "primary_key": ["record_id"],
    "unique_keys": [],
    "foreign_keys": []
  },
  "mapping": { "version": 1, "constants": {}, "qualifiers": {}, "evidence": {}, "options": {} }
}
```

Template `schema.fields` uses a template-compatible field object: `source_name` is
required, `source_index` is optional fallback, and other properties
(`target,type,required,missing_values,transform,constraints`) have the same meaning as
in resource schema. On application the server resolves each template field to the
current resource's `source_index` (matching `source_name`, else optional fallback) and
writes a full resource schema field with the required `source_index`, target, type and
constraints; unmatched template fields become drift (`schema_drift_missing_column`), new
current columns are `schema_drift_new_column`.

Templates match columns by `source_name` first; `source_index` is only a fallback when
the template field has no `source_name` match and the current header at that index is
blank/unmatched. Applying a template (`PATCH mapping` entry with `template_id`) compares
current trimmed headers with template field `source_name`s and emits:
- `schema_drift_missing_column` (warning) for each template column absent now;
- `schema_drift_new_column` (info) for each current column absent in template;
- resource `mapping.options.template_id` and `mapping.options.schema_drift` are recorded;
  if any missing/new mismatch exists and the current header fingerprint is not confirmed,
  preview adds blocker `schema_drift_unconfirmed` (error). `mapping.options.schema_drift`
  stores `headers_sha256` (SHA-256 of the compact JSON array of normalized trimmed header
  labels) and the template/schema signature. A PATCH with `confirm_schema_drift: true`
  stores `drift_confirmed_headers_sha256 = headers_sha256`; preview only trusts the
  confirmation when the recomputed header fingerprint matches, so changing
  `dialect.header_start_row`, sheet/header rows or template/schema invalidates the old
  confirmation and the drift blocker reappears.

**Mapping hash** (`dataset_imports.mapping_sha`): SHA-256 hex over the canonical compact
JSON (keys sorted, no whitespace) of:

```json
{
  "version": 1,
  "options": { "update_ontology": false, "update_rules": false },
  "files": [
    { "position": 0, "filename": "...", "sha256": "...", "format": "..." }
  ],
  "resources": [
    { "position": 0, "resource_key": "...", "role": "...", "ignored": false,
      "header_rows": 1, "dialect": {}, "schema": {}, "mapping": {} }
  ]
}
```

Sorted by file `position`, then resource `position`. It is computed/stored on create and
every PATCH; `validated_sha` stores the hash accepted by the last successful preview.
Commit recomputes it from DB rows and requires `validated_sha == mapping_sha == computed`.
Any change to files/resources/mapping/options clears `validated_sha` and `validation`.

## 2. Canonical records, bindings and open-statement compilation

### 2.1 Canonical record, row numbering and record key

Every non-ignored Resource yields canonical records after transforms/coercion.
`row_number` is:
- CSV/TSV: 1-based physical line number (header line included; multi-line quoted
  records use the record's starting line number);
- workbook sheets: 1-based physical Excel/ODS row number (header at
  `header_start_row`; first data row is `header_start_row + 1`);
- JSONL/NDJSON: 1-based line number of the JSON object;
- JSON array/top-level table: 1-based index of the array item/object.

`record_key` is computed by one shared function
`ontonexus_ingest::structured::canonical::record_key(role, &record)` used by preview,
record_map and commit:
1. mapped `primary_key` (single scalar value, or compact JSON array string for
   composite keys; stringified canonical values) if declared;
2. else canonical id field when present (`record_id`, `external_id`, or
   `knowledge_id` for standard bundle), same stringification;
3. else stable role identity where the ontology/rule model already defines one:
   - ontology.classes / ontology.relations / ontology.attributes: normalized `key`;
   - business_rules: `rule_key` if present, else `name`;
4. else `sha256:<hex>` over compact canonical JSON of the role's core identity fields:
   - entities: `{name,type_key}` (aliases are content, not identity);
   - relation_facts/attribute_facts: `{subject,subject_type,predicate/attribute,phrase,object,object_type,value,unit,when,ended,marks,direction}`.
   JSON keys sorted lexicographically, UTF-8, no insignificant whitespace. The same
   function returns `content_sha256` (SHA-256 of the full canonical record JSON including
   qualifiers/evidence) for duplicate comparison; ontology/rules use content hash only
   after their namespace/name conflict tables have decided create/update/duplicate.

Cross-run uniqueness scope for data records (`entity`, `relation_fact`, `attribute_fact`) is
`(kb_id, record_type, record_key)` + `content_sha256`; ontology/rule keys are matched by their
namespace/key or rule name under the conflict/update table in §2.3.

### 2.2 Canonical role records (JSON examples)

```json
// ontology.classes
{"key":"food","label":"食物","description":"可食用物品","parents":[]}
// ontology.relations (relation_category accepted from bundle is not persisted)
{"key":"has_symptom","label":"常见表现","kind":"relation","temporal":"eternal",
 "domains":["disease"],"ranges":["symptom"],"description":"...","is_transitive":false}
// ontology.attributes
{"key":"potassium_mg","label":"钾含量（mg/100g）","datatype":"number","unit":"mg/100g",
 "domains":["food"],"description":"..."}
// entities
{"record_id":"E1","name":"苹果","type_key":"food","aliases":["红苹果"],"external_id":null}
// relation_facts
{"record_id":"F1","subject":"苹果","subject_type":"food","predicate":"treats","phrase":"治疗",
 "object":"头痛","object_type":"symptom","when":"2024-01-01","ended":null,"marks":"start",
 "direction":"forward","qualifiers":{"证据定位":"HP:0002315"},"evidence":{"source_url":"https://example.test/1"}}
// attribute_facts
{"record_id":"A1","subject":"苹果","subject_type":"food","attribute":"potassium_mg","phrase":"钾含量",
 "value":"350","unit":"mg/100g","qualifiers":{},"evidence":{"source_name":"USDA"}}
// business_rules
{"rule_key":"high_potassium_advice","name":"高钾食物提示","description":"...","subject_type":"food",
 "conditions":[{"group":0,"predicate":"potassium_mg","op":"gte","operand":300}],
 "conclusion":{"kind":"attribute","predicate":"dietary_caution","value":"高钾食物：限制摄入并遵医嘱"}}
```

Role normalisation rules (must match store code):
- Ontology keys are `trim().to_ascii_lowercase()` before validation with the same rule as
  the ontology store's private `validate_key` helper (lowercase `a-z0-9_`, length ≤ 40;
  failure code `bad_key`; the store function itself is not public).
  `ontology.relations` keys from Kangyang (`HAS_SYMPTOM`) therefore become
  `has_symptom`; original raw values remain in issues/record map provenance.
- Relation/attribute labels go through `ontology::lower_camel` before comparison and
  write (preview shows the normalised label, matching `create_relation_type`); class
  labels are trimmed only. Relation `kind` defaults `"relation"`; `temporal` defaults
  `"state"`; attribute `temporal` is always `"state"`; attribute `datatype` must be
  `text|number|date|bool` (`ontology_datatype_invalid` in preview, store
  `datatype must be text / number / date / bool` as last line).
- `parents` are class keys resolved in the union of planned classes + existing KB
  (`unknown_class_key`); self/cycle checks use store codes `self_parent`, `parent_cycle`.
  `create`/`update_entity_type` are used (their private `set_parents` helper handles
  parent rows); on update pass existing color via `None` and existing shape so
  unspecified fields are not reset. Parent order preserves first-as-primary semantics.
  **Update field preservation (exact store signatures):** for `update_ontology=true`
  updates, a canonical field that is absent/unmapped/null preserves the existing DB
  value (label, description, temporal, datatype, unit, axioms, domains, ranges,
  qualifiers) rather than resetting it; creating a new definition uses role defaults
  (`kind=relation`, `temporal=state`, booleans false, empty lists). Explicit
  constants/mapped values overwrite, including a mapped empty array for relation
  domains/ranges/qualifiers (clearing). `update_relation_type(pool, kb_id, id, label,
  temporal, ax: RelationAxioms, description, datatype, unit, domains, ranges)` takes the
  **full** label/temporal/description/axiom struct and overwrites all six booleans and
  `inverse_of`/`sub_property_of` on every call, so commit reads the existing row and
  merges unmapped canonical fields into `RelationAxioms` first; pass `domains/ranges`
  as `Some` only when those fields were mapped/constant (either `Some` rewrites both
  sides, a missing side becomes empty), else `None` to leave the signature untouched;
  pass the existing `unit` when an attribute's unit was not mapped (its UPDATE sets
  `unit = $9` unconditionally for attributes), and pass existing `datatype` when not
  mapped (it only overwrites datatype when `$8 IS NOT NULL`). `kind` is immutable in
  `update_relation_type` (preview blocks kind changes); `update_entity_type(pool,
  kb_id, id, label, color: Option<&str>, shape, parents, description)` keeps color on
  `None` via `COALESCE` and replaces the full parent set, so merge unmapped fields and
  pass existing shape/parents/description/label when not mapped. Store last-line codes
  not already listed here: `builtin_name_attribute` for editing builtin `known_as`
  (preview reports `builtin_immutable`), `bad_key`, `self_parent`, `parent_cycle`,
  `attr_needs_class`, `attr_has_no_link`, `sub_property_self`, `unknown_relation`,
  `link_target_is_attr`, `qualifier_is_self`, `qualifier_not_attribute`; the
  non-`Invalid` validation messages for invalid temporal/datatype/kind are plain
  `Validation` strings (preview uses `ontology_*_invalid` codes).
- Relation/attribute domains/ranges resolve class keys with `unknown_class_key`; a
  relation may have empty domains/ranges (unrestricted); an attribute requires ≥1 domain
  (`attr_needs_class`). `inverse_of`/`sub_property_of` resolve relation keys
  (`unknown_relation`), are forbidden on attributes (`attr_has_no_link`),
  `sub_property_of` cannot be self (`sub_property_self`). `qualifiers` on a relation
  resolve attribute keys and use `set_relation_qualifiers`/`add_relation_qualifier`
  validations (`qualifier_is_self`, `qualifier_not_attribute`). Create definitions
  without forward links first, then update links in a second pass after all definitions
  exist (or order independent staging); `update_relation_type` writes the full axiom
  struct and rewrites domains/ranges when provided. Note `create_entity_type` stores
  class labels as passed (preview trims), while `create_relation_type`/
  `update_relation_type` apply `ontology::lower_camel` themselves.
- `relation_category`, `threshold_basis`, `review_status` and other recognized dataset
  metadata without a store column are emitted as warning `field_not_persisted`
  (aggregated per resource+field) — never silently dropped without a report.
  `expected_matches` is not a warning: it is kept for preview comparison
  (`expected_matches_mismatch` warning on difference). `rule_key` is also not a warning:
  it is the rule's provenance key in `record_map`/API only (no `attribute_rules` column).
- Entity names are trimmed, non-empty, ≤100 characters (matching `graph::update_entity`
  `entity_name_required`/`entity_name_too_long`), NUL stripped by
  `ontonexus_core::without_nul`, then canonicalized exactly like existing resolution:
  `fold_markdown_markers(&resolution::normalize_name(raw))` (`normalize_name` maps
  ideographic space and fullwidth `FF01..FF5E` punctuation such as `（）` to ASCII and
  collapses whitespace; `fold_markdown_markers` strips whole-name Markdown wrappers).
  Apply this canonicalization to canonical-record entity names/aliases and fact
  subject/object names **before** `record_key`/`content_sha256`/payload construction so
  fullwidth/halfwidth spellings of the same entity are one record key; keep raw source
  values only in issue/raw provenance. Store that canonical form in
  `entities.canonical_name`; `names::record` applies the same normalization to aliases.
  Entity matching uses that normalized, case-insensitive
  name against live (`merged_into IS NULL AND description IS NULL`) candidates, where
  the name matches either `canonical_name` or an existing `known_as` name fact
  (`names::has_name_in`), restricted to the resolved `type_id` plus untyped (`type_id
  IS NULL`) candidates for adoption (§2.3). Preview and `ensure_import_entity` MUST use
  the same candidate query: e.g. Kangyang `entity_attributes.jsonl` has halfwidth
  `低脂牛奶(1%)` references that normalize to the fullwidth `低脂牛奶（1%）` entity in
  `entities.json`, so they reuse the same entity (1378 total, not 1399).
- Attribute fact `value`: canonical scalar is rendered to the statement value slot as
  deterministic text (string trimmed; number via `serde_json::Number::to_string` with no
  unnecessary `.0`; boolean `"true"`/`"false"`; date/datetime as ISO text). Preview
  checks it with the exact existing reading function
  `ontonexus_extract::attribute_value(datatype, property.unit, &Value::String(text))`
  and blocks with `attribute_value_unreadable` if it returns `None`; it never invents a
  second value parser. For `number` attributes with a declared unit, `unit` if present
  must trim-equal the declared unit (`attribute_unit_mismatch`); if declared unit is
  present and row unit absent, the value is interpreted in the declared unit (existing
  materializer rule); if the property has no unit and a row unit is non-empty on a
  `number` attribute → blocker `attribute_unit_not_declared`; on non-number attributes
  a non-empty row unit → warning `unit_not_applicable` (value preserved as text).
  `object_is_value = true` in the phrase binding for every `attribute_facts` record.
- Fact predicate/attribute resolution and direction rules:
  - `relation_facts.predicate` must resolve to a `kind='relation'` property
    (`unknown_relation_key`, or `not_a_relation` if it resolves to an attribute);
    `attribute_facts.attribute` must resolve to a `kind='attribute'` property
    (`unknown_attribute_key`, or `not_an_attribute` if relation). Preview checks the
    relation's declared domains/ranges including ancestor classes (matching ontology
    closure logic): `direction=forward` requires subject type ∈ domains and object type
    ∈ ranges; `direction=reverse` swaps them (the statement subject is the property
    object and vice versa, matching `phrase_bindings.direction` / `materialize`);
    attribute facts require subject type ∈ attribute domains (attributes always have
    ≥1 declared domain). Empty domains/ranges means unrestricted for relations, but
    attributes always require a domain from the store. Any mismatch is blocker
    `domain_range_mismatch` (error) with file/resource/row/column/raw. All records of
    the same phrase signature must use one direction and one marks value; preview
    decides the binding once per signature.
- `business_rules` v1 scope: single-entity conditions (side `x`, no join) and conclusion
  kinds `typing` and `attribute` (the shapes in `business_rules::{ConditionInput,
  ConclusionInput}`); `computed`/`relation` conclusions and joined conditions are
  rejected in preview with `unsupported_conclusion_kind` / `condition_side_without_join`
  (explicit v1 boundary, see §9). Condition object accepts `predicate` or
  `attribute_key` (renamed to the store's `predicate_id`); conclusion accepts
  `class` or `type_key` (alias `type`) for `typing`, and
  `predicate`/`attribute_key` + `value` for `attribute`.
  Validation reuses the store's validation split cleanly for staged preview:
  extract a **pure shape validator** from `business_rules::{validate_name,
  validate_conditions, validate_conclusion, validate_join_shape}` (name, non-empty
  conditions, op/side, operand shape, conclusion kind required fields, join shape) and
  share it between create/update and preview; keep the DB reference checks
  (`exists`/`attribute_predicate`/`relation_predicate` + typing's `ensure_is_a`) behind
  the store API. Preview resolves class/predicate keys against the union of staged
  planned ontology + existing KB and reports the same error codes (`bad_rule_name`,
  `no_conditions`, `bad_op`, `bad_condition_side`, `condition_side_without_join`,
  `bad_operand`, `unknown_class`, `unknown_predicate`, `not_an_attribute`,
  `not_a_relation`, `no_class`, `no_predicate`, `no_value`, `bad_conclusion`,
  `no_join_predicate`, `join_without_relation`) without touching the DB. **Preview
  must NOT call `business_rules::validate_conclusion` directly**: for a `typing`
  conclusion that function calls `ensure_is_a`, which INSERTs the builtin `is_a`
  relation type even during a dry run. Preview uses the existing `relation_types` row
  with `key='is_a'` if present (same key-only lookup `ensure_is_a` performs), otherwise
  a synthetic `is_a` predicate in the staged evaluator; commit lets
  `business_rules::create/update` create/reuse it at stage 5 (idempotent; excluded
  from preview ontology counts). If an imported ontology itself defines relation key
  `is_a` (e.g. Kangyang `IS_A`), the existing row is reused by `ensure_is_a` as-is;
  typing-rule fixtures should use a KB without a conflicting `is_a` definition or
  account for this existing behavior.
  `business_rules::create` maps a unique `(kb_id,name)` race to `duplicate_rule`; commit
  treats that as a terminal rule conflict/race (preview would have blocked
  `rule_name_conflict`).

### 2.3 Matches, conflicts and duplicate decision table

All decisions below are computed in preview and rechecked at commit (stage 2/4/5) before
writing; a preview blocker prevents commit unless it is a warning. `options.update_ontology`
and `options.update_rules` default `false`.

| Object / situation | Match key | Default action | Code / severity | With explicit option |
|---|---|---|---|---|
| Ontology definition new in run + KB | namespace (`entity_types` or `relation_types`) + key | create | — | — |
| Same ontology key, same namespace, **within run** | namespace + key | first definition wins; later identical/near-identical skipped | `ontology_duplicate_definition` warning (structural identity ignores `description` only) | — |
| Same ontology key, **within run**, structural fields or label differ | namespace + key | block | `ontology_conflict_in_run` error | remains blocker (two rows cannot be ordered by an option) |
| Same ontology key vs KB, kind mismatch (`relation` vs `attribute`), or key is builtin and would change | key | block | `ontology_kind_conflict` / `builtin_immutable` error | remains blocker |
| Same ontology key vs KB, different definition (label, description, structure, axioms, domains/ranges) | key | block | `ontology_conflict` error | `options.update_ontology=true` → action `update` using `update_entity_type`/`update_relation_type` (and `set_relation_qualifiers`); creates no new row |
| Same ontology key vs KB, identical definition | key | duplicate skip (no write) | `ontology_duplicate_definition` warning | — |
| Class key equals property key | (separate namespaces, matching `owl_import.rs`) | allowed; both may exist | — | — |
| Type/kind word binding new | normalized `type_key` in `type_bindings` | stage 2 writes `decided_by='import'`, bound to class id | — | — |
| Existing type binding `import` same class | `kind_word` | no-op | — | — |
| Existing type binding `import` different class | `kind_word` | block | `type_binding_conflict` error | — |
| Existing type binding `person` same class | `kind_word` | reuse (no overwrite) | — | — |
| Existing type binding `person` different class | `kind_word` | block (human wins) | `type_binding_conflict_person` error | — |
| Existing type binding `agent` | `kind_word` | overwrite with `import` | — | — |
| Entity new in run+KB | `(normalized name, type_id)` | create (ensure entity before statement extraction); store normalized `canonical_name` | — | — |
| Entity matches exactly one live same-name same-type entity (matching `canonical_name` or `known_as` name fact, normalized/case-insensitive) | name + type | reuse existing | — | — |
| Live same-name untyped entity (one candidate, `type_source <> 'human'`; matching canonical/known_as name) | name | adopt the resolved type via existing `resolution::adopt_type` behavior (`type_id` set, `type_source='extracted'`, disambiguators refreshed); record action `retype`; set `specific_type` only if NULL | — | — |
| Multiple live same-name candidates with same matching type, or ambiguous typed/untyped mix | name | block | `ambiguous_entity_match` error | — |
| Same name, different type than an existing typed entity (including human-typed `type_source='human'`) | name + type | create a separate entity (names are claims, 0001/0041); leave the existing/human entity untouched; no merge/review row from import | — | — |
| Live same-name untyped entity with `type_source = 'human'` (cannot be adopted because `adopt_type` excludes human) | name | create a separate typed entity; human entity untouched | — | — |
| Rule new | `name` (unique `(kb_id,name)`) | create through `business_rules::create` (version 1; typing conclusion may create builtin `is_a`, idempotent) | — | — |
| Rule same name, identical structural definition (matching store `DEFINITION_SQL`/`record_version`: normalized subject class + conclusion fields + join predicate + conditions group/seq/side/predicate/op/operand; **excludes name, description, enabled**) | name | duplicate skip (even if description differs; existing versioning ignores description) | `rule_duplicate_definition` warning | — |
| Rule same name vs KB, different structural definition | name | block | `rule_name_conflict` error | `options.update_rules=true` → `business_rules::update` (new version row in `attribute_rule_versions` when definition changed; description-only update writes no new version), record_map points existing rule id |
| Rule same name within run, different structural definition | name | block | `rule_name_conflict_in_run` error | — |
| Rule same name within run, identical structural definition | name | skip duplicate | `rule_duplicate_in_run` warning | — |
| Phrase binding new signature | `(normalize(phrase), subject_type_id, object_type_id, object_is_value)` | stage 4 writes `decided_by='import'` | — | — |
| Existing phrase binding `person` same target/direction/marks | signature | settled/no-op | — | — |
| Existing phrase binding `person` different target/direction/marks | signature | block | `binding_conflict_person` error | human changes it in Review; import never overwrites |
| Existing phrase binding `import` same target/direction/marks | signature | no-op | — | — |
| Existing phrase binding `import` different | signature | block | `binding_conflict_import` error | v1 has no binding replace |
| Existing phrase binding `agent`/`ontology` | signature | overwrite with `import` provenance | — | — |
| Same signature has two records with different target/direction/marks or property | signature | block | `binding_conflict` error | — |
| Fact types do not satisfy resolved relation domain/range (direction-aware) or attribute domain | predicate/attribute + types | block | `domain_range_mismatch` error | — |
| State relation property (`kind='relation'`, `temporal='state'`) without explicit `marks` | signature | block | `state_relation_marks_required` error | — |
| `marks` provided for non-state property or attribute fact | signature | block | `marks_not_applicable` error | — |
| State relation `marks='none'` with a resolved single-moment statement (`span_of` condition `moment = state && from.is_some() && from == to`, i.e. a presolved single `when` date/timestamp or equal resolved `from`/`to`) | statement signature + resolved time | allowed; statement stays in the open graph and is not typed by existing `materialize::span_of` | `open_statement_only` warning (info-level visibility) | — |
| State relation with `marks='none'` whose `when`/`ended` is unresolved (grade C, `from/to NULL`) | statement | allowed; `moment=false`, so existing `span_of` returns validity with NULL bounds and it **does** materialize a typed row; preview must count it in `expected.typed_statements` and emit `time_mention_unresolved` | — | — |
| Relation fact subject/object normalize to same name (`name_key`) | statement row | block | `self_loop_statement` error (existing extraction drops self-referential statements via `OBJECT_MISSING`) | — |
| Mapping emits qualifier role `mood` (trimmed; compare case-insensitively; materializer checks SQL role `mood` after trimming) | qualifier role | block | `reserved_qualifier` error | — |
| Two non-duplicate data records in this run or against a live existing open fact share the same open-statement identity `(kb_id, subject_id normalized, trimmed phrase, object_id or object_value)` (insert_open_statement dedups on exactly this key ignoring time/qualifiers) | open identity | block (unless the record was already skipped as an exact same-content duplicate above, or at commit retry the matching live open fact is evidenced by this same run's batch document under its source) | `open_statement_conflict` error | no replace/merge in v1 |
| **Data record** (`entity`, `relation_fact`, `attribute_fact`) key duplicate **within run**, same `content_sha256` | `(record_type, record_key)` | keep first, skip duplicate | `record_duplicate_in_run` warning | — |
| Data record key duplicate within run or vs any prior import in KB that wrote record_map rows (completed/failed/canceled partial/running), different content | `(record_type, record_key)` | block | `record_key_conflict` error | replace/upsert out of v1 |
| Data record key same content already in any prior import's record_map rows | `(record_type, record_key)` + content hash | skip duplicate | `record_already_imported` info/warning | — |
| Every non-ignored record is a duplicate | run | commit zero writes, `source_id = NULL`, status `completed` | — | — |

**Decision precedence.** Ontology (`entity_type`/`relation_type`/`attribute_type`) and
rule (`rule`) records are resolved by their namespace+key / rule-name tables above;
their `content_sha256` only tells duplicate vs changed definition; `update_ontology` /
`update_rules` may update the same key/name and write a new record_map row for the new
import pointing at the same target id. The generic cross-run `record_key` skip/conflict
table applies only to **data records** (`entity`, `relation_fact`, `attribute_fact`).
Record dedup for data records is checked in preview and rechecked at commit using
`dataset_import_record_map (kb_id, record_type, record_key, content_sha256)`; commit
serializes same-key writes with a per-KB advisory lock and the partial unique index
`dataset_import_record_map_data_key_idx` (`WHERE record_type IN (...)`), then rechecks
content hash: same → skip, different → `record_key_conflict`.

### 2.4 Binding writes (type and phrase)

**Type bindings (stage 2, before extraction).** For every canonical class used by an
entity/fact type key, call new store helper
`type_bindings::bind_import(pool, kb_id, kind_word, words, Some(type_id), "bound", votes)`
(internal call to existing private `decide_with_basis` with updated validation/conflict
SQL; own transaction; **no `type_bindings::apply` projection**) with:
- `decided_by = "import"`, `status = "bound"`, `type_id = class id`,
  `basis = None`, `words` = spellings seen, `votes = {"import": {"class_key": key}}`.
- `kind_word` is `type_bindings::normalize(type_key)`; the emitted `e` kind is the
  canonical `type_key`, deliberately not the class display label (stable identifiers,
  no label-collision between classes). Only the `type_key` binding is written
  `decided_by='import'`; label-based binding for prose documents remains the existing
  model aligner's job unless a later ADR changes this. `specific_type` on imported
  entities becomes the `type_key` (stage 3 `ensure_import_entity` calls
  `resolution::set_specific_type` so entities with no statement batch also get it;
  `set_specific_type` only fills NULL).
- Why not `decide_and_apply`: that public helper immediately runs its projection
  `apply` (sets `type_id`/`type_source='aligned'` on every non-human entity whose
  `specific_type` matches `kind_word`). Doing that in stage 2 before stage 3 entity
  assurance would silently retype pre-existing out-of-plan entities and make an
  untyped planned entity appear as `reused/aligned` instead of the previewed
  `retype/extracted` (via `adopt_type`), breaking preview/commit determinism. Using
  `bind_import` leaves entity typing to stage 3; existing normal extraction still runs
  its existing `apply_bound` as before (import-mode extraction skips it per §2.5).
  Preview entity matching/actions remain exact. Skip calling `bind_import` when the
  preview decision is "existing person same class reuse" or "existing import same
  class no-op" (so `decided_at` is not refreshed); `bind_import` returns `false` only
  for a blocked write/race, which commit treats as terminal `binding_write_blocked`.
- Serialize same-KB import binding/entity writes with the binding/entity native locks
  (`decide_with_basis` row conflict predicate + `create_entity` advisory lock);
  preview/commit re-read current binding before deciding skip/write.
- `type_bindings::decide_with_basis` validation accepts `"import"`; SQL conflict clause
  becomes
  `WHERE (type_bindings.decided_by <> 'person' OR EXCLUDED.decided_by = 'person') AND NOT (type_bindings.decided_by = 'import' AND EXCLUDED.decided_by = 'agent')`.
  This lets person override import/agent, import override agent, import update its own
  row, and prevents the model aligner from overwriting import; preview has already
  blocked person/import conflicts. Exact aligner/stale changes:
  - `type_alignment.rs` has two `b.decided_by != "person"` guards (todo selection and
    final `changed` recheck); both become `!matches!(b.decided_by.as_str(),
    "person" | "import")`.
  - `type_bindings::decide_and_apply_if_current` returns
    `Acceptance::{Written, KeptPerson, Moved}` (no boolean); `KeptPerson` is the
    "rejected by SQL conflict predicate" branch used by the model aligner for any
    settled holder including `import` (`type_alignment` already treats it as settled/not
    written).
  - `type_bindings::stale` SQL currently has no `decided_by` filter; add
    `AND b.decided_by <> 'import'` so it does not report import rows while preserving
    existing person stale semantics (existing negative-binding tests assert person
    decisions become stale after definition edits and reject agent writes).
  - `type_bindings::decide_with_basis` validation currently allows only `agent`/
    `person`; add `import`.

**Phrase bindings (stage 4, after extraction/time resolution).** For each distinct
canonical signature planned from committed relation/attribute records:
- Build/get `PhraseSignature` using the store signature of the extracted open
  statements (phrase normalized via `phrase_bindings::normalize`, subject/object
  entity type ids, `object_is_value = record role == attribute_facts`; counts/examples
  from `phrase_bindings::signatures` when available, else 0/empty).
- If an existing binding is already `person` same target/direction/marks or already
  `import` same target/direction/marks, skip calling `decide` (preview decision is
  reuse/no-op; avoids refreshing `decided_at`) and keep/reuse the binding. Only call
  for new, agent/ontology overwrite, or import overwrite cases; if `decide` returns
  false because a concurrent person/import write won the conflict predicate, terminal
  `binding_write_blocked`.
- Call `phrase_bindings::decide` `[existing]` with:
  ```json
  {
    "relation_type_id": "<resolved relation_types.id>",
    "direction": "forward",
    "status": "bound",
    "votes": {
      "import": {
        "property_key": "has_symptom",
        "direction": "forward",
        "marks": "start"
      }
    },
    "decided_by": "import",
    "basis": null,
    "marks": "start",
    "marks_asked": false
  }
  ```
  `direction` is `forward` unless the mapping/record says `reverse` (all records in one
  signature must agree). `marks` is required `start|end|none` when the property is a
  state relation; otherwise `null`. Attribute bindings always have
  `object_is_value=true`, `object_type_id=NULL`, `marks=null`, `direction` from mapping
  (default `forward`). A state relation with `marks='none'` and a single-moment
  statement is valid input but existing `materialize::span_of` leaves that relation
  open-only (no typed row); preview reports `open_statement_only`, excludes it from
  `expected.typed_statements`, and stage 4 keeps its record_map target as the live open
  `facts.id` instead of forcing a typed target. Statements with both distinct
  `when`/`ended` (interval) materialize as typed even under `marks='none'` per existing
  `span_of` semantics; preview uses the same shared time/shape rule to decide.
- `phrase_bindings::validate_decision` accepts `"import"` (currently hardcoded
  `agent|person|ontology`); `decide_on` SQL conflict clause becomes
  `WHERE (phrase_bindings.decided_by <> 'person' OR EXCLUDED.decided_by = 'person') AND NOT (phrase_bindings.decided_by = 'import' AND EXCLUDED.decided_by IN ('agent','ontology'))`.
  `phrase_alignment::settled` adds `|| b.decided_by == "import"` (so the model aligner
  never asks/replaces it and `bind_declared` skips it); no other phrase-alignment guard
  keys on import (`invalid_agent_direction` is agent-only; `awaits_marks` is harmless
  because import always supplies marks for state relations and null for non-state).
  `phrase_bindings::stale` SQL currently has no `decided_by` filter; add
  `AND b.decided_by <> 'import'` (preserving existing person stale semantics).
  `decide_on` also calls existing
  `ontology_regressions::record_for_signature` for a changed row, which only UPDATEs
  existing matching regression cases (it inserts no rows); keep this side effect
  unchanged. Human review still uses `decide_with_delivery` with `decided_by='person'`
  and can replace import bindings (existing Review UI/API unchanged). Import-mode
  extraction skips `bind_declared` (§2.5), so stage 4 is the only binding writer and
  final provenance is always `import`.

### 2.5 Canonical record → statements contract (exact field table)

Each Resource Batch of `relation_facts`/`attribute_facts` compiles to ONE ordinary
statements push payload accepted by the existing shared validator:

```json
{
  "external_id": "dataset:<import_id>:<resource_key>:batch:<n>",
  "e": [["苹果", "food", 1], ["头痛", "symptom", 1]],
  "s": [[null, "苹果", "治疗", "头痛", null, {"证据定位": "HP:0002315"}, "2024-01-01", null]],
  "n": []
}
```

- `external_id` n is **0-based** per resource; filename in document row is
  `format!("{external_id}.json")`; external_key is `pushed_key(source, external_id)` =
  `statements:<external_id>`; `doc_time` is omitted (null) — processing time is not a
  document date (0064); `deleted` false; `n` is `[]` in v1; envelope contains only these
  allowed keys (`validate_statements_payload` rejects anything else). Pass the compact
  serialized JSON bytes to the shared validator (it checks `raw.len() <= 65,536`), which
  then re-serializes the stored document content with `external_id`, optional
  `doc_time`, and `{e,s,n}`; ingest that returned canonical content (so document sha
  and extraction see exact same payload; per-import `external_id` makes batches of
  different runs byte-distinct under `documents_kb_sha_idx`).
- `e` lists each named entity referenced by records in this batch **exactly once**
  (case/whitespace-folded via `name_key`) as `[name, kind, 1]`: `name` is the canonical
  normalized entity name (`fold_markdown_markers(normalize_name(raw))`, matching
  `entities.canonical_name`/`match_import_entity`), `kind` is the canonical `type_key`
  (lowercase normalized; its `type_bindings` import binding exists from stage 2),
  `named=1`. A name may map to only
  one type per batch; conflicting `(name,type_key)` in one batch is a builder error
  (preview validates `entity_type_mismatch` if one record itself needs it; otherwise the
  batch splitter places differing types in separate batches).
- `s` each record is exactly 8 slots:
  1. `quote`: always `null` (existing `validate_statements_payload` requires null;
     evidence carries the document/chunk; source quote is `evidence.quote` qualifier).
  2. `subject`: exact `e` name spelling of the subject entity.
  3. `phrase`: trimmed canonical `phrase` (required non-empty). Standard bundle default:
     relation `predicate_label` if non-empty else `predicate`; attribute
     `attribute_label` if non-empty else `attribute`. Mapped tables default to
     `predicate`/`attribute` key if `phrase` unmapped.
  4. `object`: exact `e` name spelling for a relation fact; `null` for attribute facts.
  5. `value`: deterministic string (§2.2) for attribute facts; `null` for relation
     facts. Exactly one of slots 4/5 is non-null.
  6. `qualifiers`: JSON object of `role -> scalar` or `null` when empty. Existing
     `open::parse_open_response` accepts **string and number** qualifier values only
     (numbers become text via `literal`; boolean/array/null values are silently dropped
     by the parser, which would fail to persist them). The compiler therefore renders
     every scalar as string (`string` trimmed; number via deterministic number text;
     boolean `"true"`/`"false"`), trims role keys, and drops empty roles/values before
     building the payload. Evidence fields appear as `evidence.<key>`. Existing
     `apply_open_extraction` then turns a qualifier whose text matches a listed `e`
     entity name (or a document-known entity) into an entity qualifier; otherwise it
     stores the string value in `statement_qualifiers` (PK includes `chunk_id`).
     Preview must reject boolean/array/object qualifier values as
     `invalid_transform`/`resource_schema_invalid` rather than let the parser drop
     them; `mood` is blocked (`reserved_qualifier`, trimmed/case-insensitive).
  7. `when`: string or `null`; 8. `ended`: string or `null`. Both are included verbatim
     in the stored document so pushed extraction records `time_mentions` and
     `time_resolution` finds them without a model. The deterministic no-model reader is
     **`time_resolution::stated_reading`**, not merely `ontonexus_extract::parse_time`:
     it pre-solves only ISO dates `YYYY-MM-DD` and zoned timestamps
     `YYYY-MM-DDTHH[:MM[:SS]]` with `Z`/`±HH:MM` (precision day/hour/minute/second);
     bare years/months (`YYYY`, `YYYY-MM`) and natural-language time words stay
     unresolved grade C (`from/to NULL`, `valid_*_grade='C'`). Preview emits warning
     `time_mention_unresolved` for any `when`/`ended` string not equal to what
     `stated_reading` pre-solves (never blocks by itself; §2.3 defines the open-only
     consequence for state relation `marks='none'`). Commit uses the same no-model
     reader via `resolve_import_document` even if the workspace has a chat model
     configured (existing `resolve_document` would ask the model for unresolved
     mentions of a `statements` source when a client is configured, making preview/
     commit differ; the import variant forces the no-model path). Preview must use the
     same shared pure helpers (`stated_reading` + `combine` + `span_of`, or one
     extracted `preview_time_validity` wrapper) so point/interval/ended-only/unresolved
     combinations match: a pre-solved single `when` yields `from == to`; `ended` sets
     `to = ended.to.or(ended.from)`; unresolved grade C leaves its slot NULL (a
     `when`-unresolved + resolved-`ended` statement is end-only, not open-only).
- `n` aliases are not emitted in v1 (entities role records carry `aliases`, written via
  `names::record(None)` in entity assurance; see below). `e` must contain every
  subject/name referenced; existing validator checks this and any failure is a builder
  error (`record_exceeds_batch_limit` or internal failure).

**Batch splitting.** Records are grouped per Resource in plan order, split greedily so
that (a) `s.len() <= 200` (`STATEMENTS_MAX_ITEMS`) and (b) the compact UTF-8 JSON bytes
of the payload ≤ `STATEMENTS_MAX_BYTES` (65,536). When adding the next record would
exceed either limit, close the batch and start `batch+1`; if a single record cannot fit
even alone, preview reports blocker `record_exceeds_batch_limit` (never truncate). The
plan stores per-resource batch counts and expected typed statements so commit/retry
computes the same batch boundaries deterministically (mapping hash covers all inputs;
batch compiler is pure). Draft issue/report JSON order is deterministic.

**Per-run statements source.** `[new]` store helper in `dataset_imports.rs` plus partial
unique index `sources_structured_import_idx` (§3): stage 3 creates **one** normal
`sources` row when at least one non-duplicate record of any role is committed:
- `kind = "statements"`, `name = format!("结构化导入 · {}", run.name)`,
  `config = {"structured_import_id": "<import_id>"}` (plus nothing else; do not set
  `names: "identity"`, do not set `extract:false`), `icon = null`,
  `sync_interval_minutes = null`, `sync_cron = null`, `ingest_token = null`.
- Store `dataset_imports.source_id`; idempotent on retry (unique index on source
  config + `source_id` unique). `ensure_source` must use an idempotent SQL INSERT/upsert
  (select by `kb_id, kind='statements', config->>'structured_import_id'=import_id`,
  lock/reuse existing) instead of `sources::create`, which has no conflict handling and
  would turn retries into unique races. All-duplicate/zero-write run creates no source
  and leaves `source_id = NULL`.
- Stage 3 entity assurance (before statement batches): for every planned entity
  (explicit `entities` records plus entities implicitly referenced by facts), call
  `[new]` store helper `resolution::ensure_import_entity(pool, kb_id, type_id,
  type_key, name, aliases)` implemented inside `resolution.rs` (reusing its private
  helpers/queries, not model/drift heuristics or review creation). `type_key` is passed
  to `set_specific_type`. It performs, deterministic and idempotent:
  - normalize name exactly as resolution (`fold_markdown_markers(normalize_name(name))`)
    and validate trim/non-empty/≤100 code points before write;
  - candidate query = live (`merged_into IS NULL AND description IS NULL`) entities
    whose normalized case-insensitive `canonical_name` OR `known_as` name fact matches,
    restricted to `type_id = target OR type_id IS NULL`; >1 matching same-type holders
    or ambiguous mix is `ambiguous_entity_match` (preview blocks; commit rechecks).
    Expose this as one read-only store helper
    `resolution::match_import_entity(pool, kb_id, type_id, name) -> {action, entity_id?,
    candidates}` (first applied `type_source <> 'human'`, typed, untyped, or ambiguous)
    used by both preview and `ensure_import_entity`, so their candidate query cannot
    drift. Preview calls it only AFTER resolving planned ontology class keys against the
    union staged + existing class ids/placeholders (or passes the planned class key and
    maps types consistently).
  - one same-type holder → reuse (no overwrite); one untyped candidate with
    `type_source <> 'human'` → existing `adopt_type` semantics (`type_id` set,
    `type_source='extracted'`, refresh disambiguators; returns action `retype`); one
    untyped `type_source='human'` or only different-type holders → create separate
    typed entity using `create_entity` (advisory lock on kb+name; it inserts `known_as`
    fact and ensures builtin `known_as` relation type); never consult name-vector/
    profile/type-drift heuristics and never call `create_review`;
  - set `specific_type` via `resolution::set_specific_type(pool, id, normalized_type_key)`
    (only fills NULL, matching extraction) so entity-only resources also carry the
    type key; record aliases via `names::record(pool, kb_id, entity_id, alias, None,
    None)` (same normalization; idempotent value-fact dedup; creates builtin `known_as`
    relation type if absent); return `(entity_id, action: created|reused|retyped)`.
  Explicit `entities` resource rows write record_map rows (type `entity`, target_id
  returned); implicit entities referenced by facts are created but their provenance is
  the fact row's record_map/document evidence. This makes statements extraction find
  pre-typed entities through `bound_map`/`resolve_mention` without invoking model
  heuristics or creating resolution/governance review rows. Note entity creation/name
  recording creates the builtin `known_as` attribute in `relation_types` even in
  entity-only fixtures; assertions on ontology counts must filter `builtin=false` or
  include it explicitly.
- Stage 3 statement batches: use the shared helper `[new]`
  `statements_push::{validate_payload, ingest_for_import}` extracted from
  `api::sources_routes::push_statements`/`handle_statements_push` and
  `ingest_sources::ingest_item_with_outcome` (existing `validate_statements_payload`
  behavior and stored-content serialization unchanged; existing HTTP route behavior
  unchanged). The import path uses import-mode inline variants so no background work
  races the commit and no model job is enqueued:
  - `documents::{create_with_version_and_processing_for_import,
    replace_content_for_import}` (same SQL/versioning, no `process_document` enqueue)
    and `documents::finish_processing_if_current_for_import` (same ready/chunk status
    update, no `extract_document` enqueue). Import-mode ingest does **not** call the
    HTTP-layer `documents_routes::reindex`/`settle_derivations` on soft-deleted doc
    revival; if the existing doc for `(source_id, external_key)` is soft-deleted or
    purged, fail terminal with `import_evidence_deleted` instead of resurrecting it
    (v1 has no restore/replace; new Import Run has a new source/external key).
  - `pipeline::process_import_statements_document` (same parse/chunk/index path;
    statements chunks skip embedding as today; sets `status='ready'` and
    `graph_status='queued'` without enqueuing `extract_document`; commit immediately
    follows with inline extraction). It still writes statement doc blobs through
    `state.blob.put(sha256, bytes)` like `write_blob`.
  - `extraction::extract_import_document` → `extraction_open::run_open` import-mode
    flag (`ExtractionMode::Import` or equivalent): same parse/open-extraction/evidence
    writes as `extract_document`, raising the same `graph_status='done'`/time_context/
    chunk-extracted state, **but suppress all of the side effects currently inside
    `run_open`**: no `jobs::enqueue_unless_queued("resolve_time")`,
    `jobs::enqueue_unless_queued("align_types")`,
    `jobs::enqueue_unless_queued("materialize_typed")`/`bind_declared`, no
    `type_bindings::apply_bound`, no governance/`adjudicate_entities` job, no
    `state.emit_pending`/`state.emit_review`, and no `embed_pending_names`/name-vector
    embedding (pushed extraction already sets `embed=None`; keep that guard). Pushed
    path already creates no pending facts; keep awaiting-nod off. `run_open`/extractor
    may still emit document/graph events, refresh disambiguators, record names/evidence
    and mark chunks extracted. Stage 4 is the only writer of phrase bindings.
  - Then call new `time_resolution::resolve_import_document(state, doc_id)` inline
    (same logic as `resolve_document` for a `statements` source with `client=None`:
    `stated_reading` only; unresolved mentions grade C; no chat-model call even when
    workspace settings have a model) and mark the resource checkpoint (`batch_index`,
    cumulative `record_counts`) and emit existing `state.emit_document`. Existing
    `process_document`/`extract_document`/`resolve_document` behavior for non-import
    callers is unchanged. No-model tests never depend on background worker jobs.
    Retry of the same batch: same external_id/sha yields `Unchanged`; existing doc is
    reprocessed/extracted only when `status != ready` / `graph_status` not done /
    chunks missing; **always call `resolve_import_document` idempotently after ensuring
    extraction state** (it may be the unfinished step if a prior attempt crashed after
    `graph_status='done'`); `insert_open_statement` dedups by open identity and
    evidence/qualifier/time writes are ON CONFLICT idempotent, so no duplicate facts.
    `count_run_typed_statements(pool, source_id)` is defined as: count of distinct live
    open statement ids (`facts.layer='open' AND invalidated_at IS NULL`) that (a) have
    at least one `fact_evidence` row whose chunk's document belongs to a document with
    `source_id = $source_id`, and (b) are linked via `typed_fact_sources` to a live
    typed fact (`facts.layer='typed' AND invalidated_at IS NULL`). It counts distinct
    statement claims (not distinct typed fact rows) so two statements merged into one
    typed fact still count both claims; pre-existing typed facts, builtin `known_as`
    name facts (no `typed_fact_sources`) and open-only statements (no live typed link)
    do not count. Kangyang's 15062 typed statements therefore match both the helper and
    the distinct statement ids in `typed_fact_sources`.
- Fact record_map rows: after each batch extraction, `[new]`
  `dataset_imports::record_batch_facts` resolves each canonical record to its live open
  statement. Since `insert_open_statement` identity is `(kb_id, subject_id, trimmed
  phrase, object_id OR object_value)` and preview blocks collisions
  (`open_statement_conflict`), it looks up the open fact whose subject matches the
  ensured entity, `phrase = trimmed canonical phrase`, object matches entity id or
  `object_value = {"value": text}`, AND which has `fact_evidence` on the just-processed
  batch document's chunk (join `fact_evidence`/`chunks`/`documents` by `document_id`);
  require exactly one live match and write record_map rows with
  `target_id = open fact id`. If no/multiple match, terminal
  `internal_import_invariant` (never guess). After stage 4 materialize, `[new]`
  `dataset_imports::link_fact_targets_to_typed` updates those rows to the typed
  `facts.id` through `typed_fact_sources` for typed-expected statements; open-only
  state-relation statements (`open_statement_only`) keep the live open `facts.id`
  target. Failure to find a typed target for a typed-expected statement fails the typed
  count assertion with `typed_count_mismatch`; every fact record_map row must still
  point at a live fact (`invalidated_at IS NULL`). Open identity collisions with
  pre-existing live open facts are blocked in preview unless the record is an exact
  same-content duplicate skipped before write (this preserves deterministic typed
  evidence and count assertions; merging new evidence into an existing open fact whose
  time/qualifiers/typed evidence belong to another run is not a v1 feature). A retry of
  the same import run may encounter a live open fact already created by its own earlier
  attempt; identify it by evidence on that external_id/batch document under the run's
  `source_id`, reuse it as idempotent partial state, and still require exactly one match
  for the current batch chunk.

### 2.6 Rule preview = commit shared evaluator

- **Shared validation without preview writes.** Extract `[changed]` the pure shape
  checks from `business_rules::{validate_name, validate_conditions,
  validate_conclusion, validate_join_shape}` into a shared validator returning the same
  `AppError::invalid(code, message)` codes (`bad_rule_name`, `no_conditions`, `bad_op`,
  `bad_condition_side`, `condition_side_without_join`, `bad_operand`, `no_class`,
  `no_predicate`, `no_value`, `bad_conclusion`, `no_join_predicate`,
  `join_without_relation`). DB reference checks stay in the store functions; preview
  resolves canonical keys against staged ontology + KB and raises the same codes
  (`unknown_class`, `unknown_predicate`, `not_an_attribute`, `not_a_relation`).
  **Preview never calls `validate_conclusion`/`ensure_is_a`**: for `typing` conclusions
  the store function INSERTs builtin `is_a`; preview uses a synthetic `is_a` placeholder
  if absent and commit lets `business_rules::create/update` create it idempotently.
  `business_rules::create/update` delegate to the shared shape validator; their
  existing DB checks and codes are unchanged.
- **Shared evaluation core.** Extract `[changed]` the business-rule evaluation/fixpoint
  core of `reasoning::resolve` (which calls `ontonexus_reason::rules::evaluate_with_pool`)
  into a shared store function. Inputs are preloaded compiled rules, attribute fact pool
  + spans/meta, entity `type_id` map, class closure/`class_ids`/`is_a`, and any existing
  relation edges/axioms needed by enabled stored rules; `reasoning::materialize` and
  preview both call this function, so there is no second evaluator. Preserve the exact
  existing multi-round loop: `MAX_DEPTH` rounds, each round runs every enabled rule via
  `evaluate_with_pool`, appends new closures to `fact_pool`, derived typing feeds later
  rule subject scopes (`derived_types` / `scoped_by_conclusion`), `provisional`/`wanted`
  dedup by `DerivedKey` including interval (`(subject, predicate, object_id,
  value_key(object_value), from, to)`), and `capped_by_rule` tracking. `wanted` wins are
  attributed to `attribute_rule_id` / `attribute_rule_version_id`; if two rules produce
  the same final `DerivedKey`, the lower `attribute_rules.id` loaded in
  `ORDER BY r.id` order keeps attribution (existing behavior; document/avoid overlapping
  conclusions in fixtures). Do not reimplement rule matching in preview.
- **Preview staged pool must include existing enabled rules too.** Preview loads all
  live typed attribute facts (`facts` typed live with attribute/relation predicates as
  existing `attribute_facts` loader does; plus derived computed attributes if any) and
  merges in staged imported attribute facts normalized with the same
  `ontonexus_extract::attribute_value` call. It merges **existing enabled stored rules**
  (with planned `create`/`update` actions applied in memory; existing rule ids keep
  their DB order) with newly planned rules (placeholder ids sorted in plan order). It
  builds the ontology closure/classes including planned new types/attributes/classes
  and synthetic `is_a` when needed; existing enabled rules of kinds `computed`/`relation`
  are loaded as existing `attribute_rules` does (even though import cannot create those
  kinds), so chains from existing rules into planned rules match commit. Entity
  identities: real UUIDs for existing entities; new entities use deterministic
  placeholder UUID `sha256(fold_markdown_markers(normalize_name(name)) + "\u{0}" +
  type_key)` (same canonical identity as entity assurance, not `record_key`), so
  entity-role and fact-role references line up. Preview runs this staged pool through
  the shared fixpoint helper. `expected_matches` for a planned rule is the count of
  live `derived_facts` rows `reasoning::materialize` would leave/insert for that rule
  (final `wanted` attribution with `attribute_rule_id = rule id` / version id, unique
  `DerivedKey` incl. interval), **not** raw `RuleHit` count and not
  `DerivedReport.inserted`; pre-existing rows that remain count too. `hits`/`capped`
  are reported separately. Preview returns per-rule `{rule_key?, name, action,
  expected_matches, capped}` and total expected matches. `span_of` is shared by
  publishing the existing private helper (same return `Option<Validity>`) or a thin
  public wrapper; preview uses `stated_reading` + `span_of` logic (§2.5) for typed vs
  open-only expectations.
- **Commit comparison.** Stage 5 calls existing `business_rules::create/update` for
  planned rules (using store definition identity; description-only changes remain
  non-versioned), then existing `ontonexus_store::reasoning::materialize(&state.pool,
  kb_id)`. It queries live derived counts per rule (`derived_facts` where
  `attribute_rule_id = id AND invalidated_at IS NULL`, same count
  `business_rules::matches` returns) and compares to preview `expected_matches` for
  every rule reported in preview; mismatch → terminal failure `rule_preview_mismatch`
  (job marked failed, no `completed`). Commit summary stores the `reasoning::materialize`
  `DeriveReport` mapped to `rule_routes::run_now` key names: `attribute_rules→rules`,
  `rule_hits→hits`, `rule_capped→capped`, `inserted→inserted`,
  `invalidated→invalidated`, `rule_rounds→rounds`,
  `rule_rounds_capped→rounds_capped` (plus `per_rule` derived counts and `rounds` used
  for comparison). For Kangyang expected per-rule derived counts are 86, 16, 89, 60, 29
  (total 280).

## 3. Database contract — migration 0127

File: `migrations/0127_a_structured_dataset_import_is_a_contract.sql` (Chinese comments
matching migration style). It both updates the two binding CHECKs and creates the import
tables. Phase 0 verifies the existing constraint names against a migrated database:

```sql
SELECT conname, pg_get_constraintdef(oid)
FROM pg_constraint
WHERE conrelid IN ('phrase_bindings'::regclass, 'type_bindings'::regclass)
  AND contype = 'c'
ORDER BY conrelid::regclass::text, conname;
```

`phrase_bindings_decided_by_check` is explicit in `0113`; the `type_bindings` inline
check from `0065` is unnamed in SQL and PostgreSQL names it
`type_bindings_decided_by_check` — confirm this query before merging 0127; if a deployed
database has a different name, change the drop statement to that exact name.

```sql
-- 结构化数据集导入：一次 Import Run 是一份带契约的导入计划，不是文档上传。
-- 绑定来源新增 import：契约明确给出的关系/属性/类别词绑定由导入写入，模型对齐器不重问、不覆盖。

ALTER TABLE phrase_bindings
    DROP CONSTRAINT phrase_bindings_decided_by_check,
    ADD CONSTRAINT phrase_bindings_decided_by_check
        CHECK (decided_by IN ('agent', 'person', 'ontology', 'import'));

ALTER TABLE type_bindings
    DROP CONSTRAINT type_bindings_decided_by_check,
    ADD CONSTRAINT type_bindings_decided_by_check
        CHECK (decided_by IN ('agent', 'person', 'import'));

CREATE TABLE dataset_imports (
    id             UUID PRIMARY KEY,
    kb_id          UUID NOT NULL REFERENCES knowledge_bases(id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    -- bundle = 标准包自动识别；mapped = 任意表映射
    mode           TEXT NOT NULL DEFAULT 'mapped' CHECK (mode IN ('bundle', 'mapped')),
    -- draft → validated → queued → running → completed | failed | canceled
    status         TEXT NOT NULL DEFAULT 'draft'
                   CHECK (status IN ('draft', 'validated', 'queued', 'running', 'completed', 'failed', 'canceled')),
    -- 当前/最后提交阶段，草稿与已取消为 NULL
    stage          TEXT CHECK (stage IS NULL OR stage IN
                   ('plan_check', 'ontology', 'type_bindings', 'statements',
                    'materialize', 'rules', 'reasoning', 'done')),
    -- 全重复零写入 run 为 NULL；正常提交指向本 run 的 statements 来源
    source_id      UUID REFERENCES sources(id) ON DELETE SET NULL,
    -- 当前契约（文件 sha + 资源映射 + 选项）的 SHA-256；每次上传/映射修改重算
    mapping_sha    TEXT NOT NULL,
    -- 最近一次成功 preview 接受的契约哈希；映射/文件修改或 PATCH 清空
    validated_sha  TEXT,
    -- {update_ontology, update_rules}
    options        JSONB NOT NULL DEFAULT '{}'::jsonb,
    -- 预览/完成计数摘要（键见 contract §5）
    summary        JSONB NOT NULL DEFAULT '{}'::jsonb,
    -- Validation Report（contract §5）；尚未预览或已失效时为 '{}'
    validation     JSONB NOT NULL DEFAULT '{}'::jsonb,
    -- 失败原因（Terminal 或重试耗尽）；重试排队时清空
    error          TEXT,
    -- 最近一次 commit 任务 id（jobs.id，不设外键：jobs 可清理）
    job_id         BIGINT,
    imported_by    UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    validated_at   TIMESTAMPTZ,
    started_at     TIMESTAMPTZ,
    finished_at    TIMESTAMPTZ,
    -- 供子表按 (import_id, kb_id) 复合外键校验，防止子行指到别的库的导入
    UNIQUE (id, kb_id)
);

CREATE INDEX dataset_imports_kb_idx ON dataset_imports (kb_id, created_at DESC, id DESC);
CREATE UNIQUE INDEX dataset_imports_source_idx ON dataset_imports (source_id)
    WHERE source_id IS NOT NULL;

CREATE TABLE dataset_import_files (
    id         UUID PRIMARY KEY,
    import_id  UUID NOT NULL REFERENCES dataset_imports(id) ON DELETE CASCADE,
    position   INTEGER NOT NULL CHECK (position >= 0),
    filename   TEXT NOT NULL,
    format     TEXT NOT NULL CHECK (format IN ('json', 'jsonl', 'csv', 'tsv', 'xlsx', 'xls', 'ods')),
    byte_size  BIGINT NOT NULL CHECK (byte_size >= 0),
    sha256     TEXT NOT NULL,
    -- stored → discovered | duplicate | failed
    status     TEXT NOT NULL DEFAULT 'stored' CHECK (status IN ('stored', 'discovered', 'duplicate', 'failed')),
    error      TEXT,
    UNIQUE (import_id, position),
    -- 供 resource/issue 用 (import_id, file_id) 证明 file 属于同一 import
    UNIQUE (import_id, id)
);

CREATE INDEX dataset_import_files_import_idx ON dataset_import_files (import_id);

CREATE TABLE dataset_import_resources (
    id           UUID PRIMARY KEY,
    import_id    UUID NOT NULL REFERENCES dataset_imports(id) ON DELETE CASCADE,
    file_id      UUID NOT NULL,
    position     INTEGER NOT NULL CHECK (position >= 0),
    -- file 内唯一：sheet:<0-based index>:<sheet_name> 或 table:<0-based index>
    resource_key TEXT NOT NULL,
    -- JSON 数组/逻辑表在文件里的路径（如 /classes）；表格/工作表为 NULL
    source_path  TEXT,
    sheet_name   TEXT,
    sheet_index  INTEGER CHECK (sheet_index IS NULL OR sheet_index >= 0),
    sheet_state  TEXT CHECK (sheet_state IS NULL OR sheet_state IN ('visible', 'hidden', 'very_hidden')),
    role         TEXT CHECK (role IS NULL OR role IN
                 ('ontology.classes', 'ontology.relations', 'ontology.attributes',
                  'entities', 'relation_facts', 'attribute_facts', 'business_rules')),
    ignored      BOOLEAN NOT NULL DEFAULT FALSE,
    -- v1 固定 1；多行堆叠表头是后续产品选项
    header_rows  INTEGER NOT NULL DEFAULT 1 CHECK (header_rows = 1),
    dialect      JSONB NOT NULL DEFAULT '{}'::jsonb,
    schema       JSONB NOT NULL DEFAULT '{}'::jsonb,
    mapping      JSONB NOT NULL DEFAULT '{}'::jsonb,
    row_count    BIGINT CHECK (row_count IS NULL OR row_count >= 0),
    header_guess JSONB NOT NULL DEFAULT '{}'::jsonb,
    status       TEXT NOT NULL DEFAULT 'discovered'
                 CHECK (status IN ('discovered', 'previewed', 'running', 'done', 'failed', 'skipped')),
    -- Checkpoint：last committed (resource_id, batch_index, record_counts)
    checkpoint   JSONB NOT NULL DEFAULT '{}'::jsonb,
    stats        JSONB NOT NULL DEFAULT '{}'::jsonb,
    error        TEXT,
    UNIQUE (import_id, id),
    UNIQUE (file_id, resource_key),
    UNIQUE (file_id, position),
    FOREIGN KEY (import_id, file_id)
        REFERENCES dataset_import_files (import_id, id) ON DELETE CASCADE
);

CREATE INDEX dataset_import_resources_import_idx ON dataset_import_resources (import_id);
CREATE INDEX dataset_import_resources_file_idx ON dataset_import_resources (file_id);

CREATE TABLE dataset_import_issues (
    id          UUID PRIMARY KEY,
    import_id   UUID NOT NULL REFERENCES dataset_imports(id) ON DELETE CASCADE,
    file_id     UUID,
    resource_id UUID,
    sheet_name  TEXT,
    -- 1-based 物理行/数组下标；资源级/文件级 issue 为 NULL
    row_number  BIGINT CHECK (row_number IS NULL OR row_number >= 1),
    column_name TEXT,
    severity    TEXT NOT NULL CHECK (severity IN ('error', 'warning', 'info')),
    code        TEXT NOT NULL,
    message     TEXT NOT NULL,
    raw         JSONB,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (import_id, file_id)
        REFERENCES dataset_import_files (import_id, id) ON DELETE CASCADE,
    FOREIGN KEY (import_id, resource_id)
        REFERENCES dataset_import_resources (import_id, id) ON DELETE CASCADE
);

CREATE INDEX dataset_import_issues_import_idx ON dataset_import_issues (import_id, severity, code);
CREATE INDEX dataset_import_issues_filter_idx ON dataset_import_issues (import_id, file_id, resource_id, row_number, id);

CREATE TABLE dataset_import_templates (
    id         UUID PRIMARY KEY,
    kb_id      UUID NOT NULL REFERENCES knowledge_bases(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    mapping    JSONB NOT NULL,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (kb_id, name)
);

CREATE INDEX dataset_import_templates_kb_idx ON dataset_import_templates (kb_id, updated_at DESC, id DESC);

CREATE TABLE dataset_import_record_map (
    id              UUID PRIMARY KEY,
    kb_id           UUID NOT NULL REFERENCES knowledge_bases(id) ON DELETE CASCADE,
    import_id       UUID NOT NULL,
    resource_id     UUID NOT NULL,
    row_number      BIGINT NOT NULL CHECK (row_number >= 1),
    record_key      TEXT NOT NULL,
    -- entity_type | relation_type | attribute_type | entity | relation_fact | attribute_fact | rule
    record_type     TEXT NOT NULL CHECK (record_type IN
                    ('entity_type', 'relation_type', 'attribute_type', 'entity',
                     'relation_fact', 'attribute_fact', 'rule')),
    -- 规范化记录的完整内容哈希：跨 run 同 key 同内容跳过，不同内容阻断
    content_sha256  TEXT NOT NULL,
    -- 目标：
    -- entity_type -> entity_types.id；relation_type/attribute_type -> relation_types.id；
    -- entity -> entities.id；relation_fact/attribute_fact -> 类型化 facts.id（stage 4 后回填）；
    -- rule -> attribute_rules.id。target_id 是多态引用，不建外键
    target_id       UUID NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (import_id, resource_id, row_number, record_type, record_key),
    -- 同一 import/同一 KB 的复合外键：防止记录表指向别的 import、别的库
    FOREIGN KEY (import_id, kb_id)
        REFERENCES dataset_imports (id, kb_id) ON DELETE CASCADE,
    FOREIGN KEY (import_id, resource_id)
        REFERENCES dataset_import_resources (import_id, id) ON DELETE CASCADE
);

-- 只有数据记录（实体/关系/属性事实）跨 run 以 record_key 幂等/冲突；
-- 本体与规则允许在显式 update 选项下同 key 更新，故不建 kb 级全类型唯一约束。
CREATE UNIQUE INDEX dataset_import_record_map_data_key_idx
    ON dataset_import_record_map (kb_id, record_type, record_key)
    WHERE record_type IN ('entity', 'relation_fact', 'attribute_fact');
CREATE INDEX dataset_import_record_map_lookup_idx
    ON dataset_import_record_map (kb_id, record_type, record_key, content_sha256);
CREATE INDEX dataset_import_record_map_import_idx ON dataset_import_record_map (import_id, resource_id, row_number);
CREATE INDEX dataset_import_record_map_target_idx ON dataset_import_record_map (target_id);

CREATE UNIQUE INDEX sources_structured_import_idx
    ON sources (kb_id, (config->>'structured_import_id'))
    WHERE kind = 'statements' AND config ? 'structured_import_id';

-- 与 0070 同一不变量：导入来源必须与 import 同库；kb 归属不可过户。
CREATE FUNCTION public.dataset_import_source_stays_inside_its_kb() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF NEW.source_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM public.sources s
         WHERE s.id = NEW.source_id AND s.kb_id = NEW.kb_id
    ) THEN
        RAISE EXCEPTION 'structured import source must belong to the same knowledge base';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER dataset_imports_source_same_kb
    BEFORE INSERT OR UPDATE OF source_id, kb_id ON public.dataset_imports
    FOR EACH ROW EXECUTE FUNCTION public.dataset_import_source_stays_inside_its_kb();

CREATE TRIGGER dataset_imports_keep_their_kb
    BEFORE UPDATE OF kb_id ON public.dataset_imports
    FOR EACH ROW EXECUTE FUNCTION public.kb_ownership_is_not_reassigned();
CREATE TRIGGER dataset_import_templates_keep_their_kb
    BEFORE UPDATE OF kb_id ON public.dataset_import_templates
    FOR EACH ROW EXECUTE FUNCTION public.kb_ownership_is_not_reassigned();
CREATE TRIGGER dataset_import_record_map_keep_their_kb
    BEFORE UPDATE OF kb_id ON public.dataset_import_record_map
    FOR EACH ROW EXECUTE FUNCTION public.kb_ownership_is_not_reassigned();

-- 0127 adds three tables to the 0070 ledger surface (`dataset_imports`,
-- `dataset_import_templates`, `dataset_import_record_map`): source_id is registered as
-- the trigger-covered edge dataset_imports.source_id -> sources.id and
-- dataset_import_record_map.import_id -> dataset_imports.id is a declarative composite
-- FK edge; both have branches in `export_provenance_integrity.sql` (and malformed-row
-- coverage in the store guard test). The ledger guard also accepts column-level
-- trigger protection on direct kb-scoped tables.

-- 结构化导入不调对话模型：按 0116/0123 的「不调模型先认领」规则列入 priority 0，
-- 不排在模型抽取积压后面（函数 IMMUTABLE 改了必须重建索引）。
CREATE OR REPLACE FUNCTION job_priority(kind text) RETURNS smallint
LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT CASE WHEN kind IN ('sync_source', 'process_document', 'hydrate_rss_entry',
                              'embed_ontology', 'memory_ingest', 'build_vector_index',
                              'materialize_inferences', 'materialize_typed', 'noop',
                              'dataset_import_run')
                THEN 0::smallint ELSE 1::smallint END
$$;
REINDEX INDEX jobs_priority_claim_idx;
```

Schema notes:
- All ids are generated in Rust with `Uuid::now_v7()` (matching recent migrations),
  except existing tables.
- `source_id` is nullable as frozen; unique partial source index makes source creation
  retry-safe; deleting the source sets `source_id` NULL.
- `content_sha256` and `kb_id` on `record_map` are required for deterministic data-record
  duplicate skip/conflict; `dataset_import_record_map_data_key_idx` is partial to data
  record types so ontology/rule updates may write new rows for the same key/name in
  later imports (target_id stays the same row id). Writes inside one import retry are
  upsert-idempotent on `(import_id, resource_id, row_number, record_type, record_key)`
  (update/target same content), while a different import writing the same data key is
  rejected by the partial unique index and commit translates it to skip/conflict by
  `content_sha256`. `position`, `source_path`, `job_id`, `validated_sha` are implementation
  fields added here and reflected in the plan.
- `job_priority` replacement + reindex is required so `dataset_import_run` is claimed
  before model-extraction backlog (matching 0116/0123's intake-first mechanism and reserve
  slots); `KB_SCOPE` discovers the job's KB from `payload.kb_id`. The DDL does not touch
  `jobs` state; `jobs::requeue_failed` (store SQL currently excludes only
  `hydrate_rss_entry`) and `jobs::failed_count` must be updated in Rust SQL to exclude
  `dataset_import_run` from generic requeue/count (import retry is only via `POST
  /{id}/commit` with same plan/hash; otherwise Settings would show/requeue import jobs
  that the worker would no-op or confuse).
- `sources::create` validates `creatable_by_hand` (statements is allowed) but is not
  idempotent; `ensure_source` inserts directly with `ON CONFLICT`/locked select matching
  the partial unique index. Entity creation/name recording may create builtin
  `known_as` attribute; typing rules may create builtin `is_a`; neither is in
  preview ontology counts/record_map (assertions filter `builtin=false` or account for
  them).
- Preview writes allowed tables only: `dataset_imports` (status/summary/validation/
  validated_sha/timestamps), `dataset_import_resources` (mapping/status/stats),
  `dataset_import_issues`, and blobs (`state.blob` package bytes under content sha256;
  no DB blob table). It must not call `business_rules::validate_conclusion`,
  `ensure_is_a`, `ensure_known_as`, `names::record`, entity helpers, or any extraction/
  materialization writer. `dataset_import_record_map` stays empty until commit.
- Persisted issue rows are capped at `MAX_ISSUE_ROWS = 5000` per preview (lowest ids in
  deterministic order kept); the complete report is written as JSONL to `state.blob`
  and its sha256 stored at `dataset_imports.validation.issue_summary.report_sha256`
  (`report_bytes` also recorded). `/issues/download` streams from that blob; if the
  report is absent (preview not run) returns 404.

Store API additions/changes (`ontonexus-store`; `dataset_imports` also exposes
`existing_kb_foreign_values` for `scope="kb"` lookups):

| Symbol | Kind | Role |
|---|---|---|
| `dataset_imports::{create_import, list_imports, get_import, update_import_mapping, store_preview, begin_commit, mark_committing, mark_completed, mark_failed, cancel_import, list_files, list_resources, replace_issues, page_issues, ensure_source, save_record, record_batch_facts, link_fact_targets_to_typed, count_run_typed_statements, list_templates, create_template, delete_template}` | new | flat store module with SQL confined here; `begin_commit` updates import + enqueues job in one transaction using `jobs::enqueue_with_max_attempts_tx`; `count_run_typed_statements` defined in §2.5. |
| `documents::{create_with_version_and_processing_for_import, replace_content_for_import, finish_processing_if_current_for_import}` | new | same SQL/versioning/ready-status path as existing functions, skip enqueuing `process_document`/`extract_document`; existing functions unchanged. Import variant treats soft-deleted/purged doc as `import_evidence_deleted`. |
| `ingest_sources::ingest_item_with_outcome_for_import` (`enqueue_processing: false` internal variant) used by `statements_push::ingest_for_import`; existing `ingest_item_with_outcome` behavior unchanged | changed private | reuse identity/versioning/dedup logic; no HTTP `reindex`/`settle_derivations` on deleted-doc path. |
| `pipeline::process_import_statements_document`, `extraction::extract_import_document`, `extraction_open::run_open` import-mode parameter (`apply_open_extraction` behavior unchanged) | new/changed | inline import-mode variants of parse/chunk/open-extraction/evidence path; suppress jobs (`resolve_time`, `align_types`, `materialize_typed`), `bind_declared`, `apply_bound`, governance jobs, review/pending emits, name embeddings; existing public functions unchanged. |
| `time_resolution::{resolve_import_document, stated_reading, combine (pub(crate) or shared preview helper)}` | new/changed | no-model deterministic time resolution for pushed statements (`stated_reading` handles day+ ISO only; unresolved grade C; `combine` matches point/ended semantics), shared with preview; existing `resolve_document` untouched. |
| `materialize::span_of` (make `pub`, or add public bool wrapper with identical logic) | changed | shared time/shape rule used by preview and materialize. |
| `resolution::{match_import_entity, ensure_import_entity}` | new | read-only candidate/action match shared by preview and deterministic entity assurance (no model/review heuristics); `ensure(pool, kb_id, type_id, type_key, name, aliases)` creates/reuses/adopts via `create_entity`/`adopt_type` semantics, sets `specific_type` via `set_specific_type`, records aliases via `names::record(None)`. |
| `business_rules` pure shape validator (extracted from private `validate_*`; not `validate_conclusion`/`ensure_is_a`) | new/extracted | shared shape validation by create/update/preview; preview resolves refs itself, never writes. |
| `reasoning` shared rule evaluation helper | new/extracted | fixpoint `evaluate_with_pool` wrapper shared by `materialize` and preview; includes existing enabled rules + staged changes. |
| `jobs::{requeue_failed, failed_count}` exclude `dataset_import_run`; worker dispatch claim/resume guard | changed | generic retry/count must not touch imports; resume handles `queued|running` with matching `job_id`. |
| `type_bindings::bind_import` | new | wraps private `decide_with_basis` (import accepted + protected) in its own tx without `apply` projection; skips are caller-decided; returns false on blocked/race. |
| `phrase_bindings`/`type_bindings` `import` support + SQL conflict predicates + `stale` exclusion (`<> 'import'`) | changed | see §2.4. |
| `phrase_alignment::settled`, `type_alignment` two `decided_by != "person"` checks | changed | import never re-asked/overwritten by model aligners; `KeptPerson` treated as not written. |

## 4. State machine and commit execution

### 4.1 Status transitions

Allowed states: `draft`, `validated`, `queued`, `running`, `completed`, `failed`,
`canceled`. Every transition is a single store update guarded by current status
(conditional `UPDATE ... WHERE status = ... RETURNING`); a lost race returns a coded
conflict, never a silent overwrite.

| From | Event / endpoint | To | Side effects / guard |
|---|---|---|---|
| — | `POST /dataset-imports` (upload) | `draft` | insert import/files/resources (issues stay empty until preview), compute `mapping_sha`, `validated_sha=null`, `validation='{}'`, audit `dataset.import.created`. |
| `draft` | `PATCH /{id}/mapping` | `draft` | apply mapping/options/template drift; recompute `mapping_sha`; clear `validated_sha`, `validation`, `validated_at`, `error`, `job_id`, timestamps; delete issues; refresh discovery status. |
| `validated` | `PATCH /{id}/mapping` | `draft` | same reset; prior preview invalidated. |
| `draft`/`validated` | `POST /{id}/preview` | `validated` | synchronous validation; on success store `validation`, `validated_sha=mapping_sha`, `validated_at`, summary counts, resource status `previewed`/`skipped`, issues; blockers do **not** prevent `validated` (commit checks them). On 422 `preview_limit_exceeded`/request error: no state/validation/issues change. Result persistence is one transaction guarded by `UPDATE dataset_imports ... WHERE id=$1 AND mapping_sha=$computed AND status IN ('draft','validated')`; if PATCH/cancel raced during validation and mapping/status changed, roll back issues/validation and return 409 `import_mapping_changed` (or `import_not_editable`) with no state change. |
| `validated`/`failed` | `POST /{id}/commit` | `queued` | require `validated_sha IS NOT NULL`, `validated_sha = mapping_sha = recomputed hash`, no `error`-severity issues, no pending conflict options; set `job_id`, `error=null`, `finished_at=null`, enqueue `dataset_import_run` payload `{"kb_id":uuid,"import_id":uuid}` (max_attempts 3) **in the same transaction** via `jobs::enqueue_with_max_attempts_tx`; return 202. `failed` may only retry the same stored plan/hash (resume from checkpoints/partial writes); editing/re-preview requires a new Import Run. |
| `queued` or worker retry/orphan (`running`) | worker dispatches job | `running` | Handler loads import and guards with `UPDATE dataset_imports SET status='running', started_at=COALESCE(started_at, now()), stage=COALESCE(stage,'plan_check') WHERE id=$import AND job_id=$job_id AND status IN ('queued','running') RETURNING ...`; 0 rows → if canceled/completed/failed (or a stale job id not matching current `job_id`) return `Ok(())` so worker finishes the job without touching state; if `status='queued'` first claim sets `stage='plan_check'`; if already `running` (transient retry left it running, or `jobs::run_worker` startup orphan recovery requeued the running job) resume from persisted stage/checkpoints **without resetting stage backwards**. This allows retries/orphan recovery; a guard limited to `queued` would no-op every retry. |
| `running` | retry after transient failure | `running` | queue persist sets job `queued` for backoff while import stays `running`; stage/checkpoints retained; next claim resumes via `status IN ('queued','running')` guard above. |
| `running` | stage failure terminal or `attempts >= max_attempts` (or transient attempts exhausted) | `failed` | set `error` (first 2000 chars), `finished_at`, keep `stage` at failing stage; audit `dataset.import.failed` once (guarded `WHERE status='running'`); terminal errors return `err.context(Terminal)` so queue stops retrying; if queue will stop because attempts maxed on a non-terminal error, handler marks failed first and returns the unwrapped error (queue naturally sets job failed). |
| `running` | all stages complete + assertions pass | `completed` | guarded `WHERE id=$1 AND job_id=$2 AND status='running'`; set `stage='done'`, `finished_at`, `summary` completion counts; audit `dataset.import.committed`; emit graph/review/source events. |
| `running` | worker job orphaned by process exit | `running` | `jobs::run_worker` startup sets running jobs back to `queued` (import row stays `running`); worker reclaims and resumes via handler guard above. |
| `draft`/`validated`/`queued`/`running` | `POST /{id}/cancel` | `canceled` | set `status='canceled'`, `finished_at=now()`, `error=null`; queued job becomes a no-op when claimed; running job checks status at each stage/batch boundary and stops before next write, keeping checkpoints; `canceled` is preserved (job does not overwrite). |
| `completed`/`failed`/`canceled` | `PATCH mapping` / `preview` | — | `409 CodedConflict {code:"import_not_editable"}`. |
| `completed`/`canceled` (or `failed` without stored validation/hash) | `POST /{id}/commit` | — | `409 CodedConflict {code:"import_not_ready"}`. |
| `queued`/`running` | `POST /{id}/commit` | — | `409 CodedConflict {code:"import_already_running"}`. |
| any | `POST /{id}/cancel` on `completed`/`failed`/`canceled` | — | `409 CodedConflict {code:"cancel_not_allowed"}`. |

State transitions/PATCH/preview persistence always acquire the `dataset_imports` row
lock (`SELECT ... FOR UPDATE` or guarded conditional `UPDATE ... WHERE status = ...`)
inside one store transaction; conditional updates that affect zero rows become coded
conflicts. Stage names: `plan_check`, `ontology`, `type_bindings`, `statements`,
`materialize`, `rules`, `reasoning`, `done`. Stage progress is persisted in
`dataset_imports.stage` and resource `status`/`checkpoint`; frontend polls `GET /{id}`
(v1). A failed or canceled running import may already have committed earlier stages or
Resource Batches; v1 has no rollback, so those rows/record_map entries remain in the KB
and are treated as already committed by later runs. `failed` is immutable for mapping
edits/re-preview; retrying `POST /commit` resumes the same plan/hash, while a changed
mapping/data starts a new Import Run. **Job lifecycle details:** `jobs::requeue_failed`
and `jobs::failed_count` exclude `dataset_import_run` (only explicit `POST /commit`
retries an import); retries and orphan recovery rely on the handler's
`job_id` + `status IN ('queued','running')` claim guard, never on re-enqueueing a new
job. Cancel/complete/failed checks in the handler are conditional on
`job_id` and current status, and a stale handler after a new job (not possible in v1
while running) returns `Ok(())` without overwriting newer status.

### 4.2 Fixed commit stage order and assertions

A worker executes exactly this order (no stage reordering; retries resume):

1. **`plan_check`** — reload import/files/resources/options/validation from DB; recompute
   mapping hash; require `validated_sha == mapping_sha == computed`; require stored
   validation has no `error` issues; verify plan grammar/version; mark `stage=plan_check`.
   Failure is terminal (`import_mapping_changed`, `import_has_blockers`,
   `plan_invalid`).
2. **`ontology` + `type_bindings`** — apply ontology create/update for planned
   classes/relations/attributes through `ontology::{create_entity_type, update_entity_type,
   create_relation_type, update_relation_type, set_relation_qualifiers,
   add_relation_qualifier}` (parents are handled inside create/update; merge unmapped
   fields from existing rows as §2.2 requires before update calls); then write implicit
   `decided_by='import'` `type_bindings` for every entity `type_key` used in the plan
   via new `type_bindings::bind_import` (no `apply` projection; skip person-same-class
   reuse and import same-class no-op; false return for a blocked binding is terminal
   `binding_write_blocked`). Record record_map rows for ontology resource rows
   (target type/relation/attribute ids) with content hash. Order: create `entity_types`
   first, then properties, then links (inverse/subproperty) where forward refs were
   staged in pass 1; all writes idempotent by matching preview/decision table (retry
   sees existing compatible definitions as duplicates). Re-read current rows or catch
   store conflict codes when external edits happened after preview; apply
   `update_ontology` policy from the stored plan.
3. **`statements`** — ensure per-run source if any non-duplicate committed record exists
   (`ensure_source`, idempotent direct SQL; §2.5); ensure/assure all planned entities via
   `ensure_import_entity` (record map rows for `entities` resources; implicit entities
   have no entity record_map row); for each non-ignored resource in plan order with
   committed relation/attribute facts, for each batch index > checkpoint `batch_index`
   (or reprocessing an incomplete doc): compile payload, ingest via shared
   `statements_push::ingest_for_import`, process/extract via import-mode inline variants,
   always run `time_resolution::resolve_import_document` inline, record checkpoints +
   fact record_map rows; update resource status/stats; emit existing document/source
   events; check cancellation at each batch boundary. No background/model jobs are
   enqueued (including no `resolve_time`/`align_types`/`materialize_typed`/governance/
   name-embedding; §2.5). Entity-only resources are processed in bounded direct chunks
   (200/batch) with the same checkpoint/counts (no statements document).
4. **`materialize`** — for each planned phrase binding call `phrase_bindings::decide`
   (`decided_by='import'` per §2.4); skip person same-target bindings (reuse), a false
   return from conflict-protected decide is terminal `binding_write_blocked`; then call
   `ontonexus_store::materialize::materialize(&state.pool, kb_id)` (existing advisory
   lock respected). Assert `count_run_typed_statements(pool, source_id)` (definition
   §2.5) equals preview `summary.expected.typed_statements` (else terminal
   `typed_count_mismatch`); update fact record_map target ids to typed fact ids via
   `typed_fact_sources` for typed-expected statements, leaving live open `facts.id`
   targets for planned `open_statement_only` state-relation statements; ensure every
   committed relation/attribute record has a live fact target (typed or documented
   open-only) and `fact_evidence` resolves through a document under `source_id`
   (existing `materialize` copies evidence and statement qualifiers to typed rows,
   verified in `materialize.rs`; builtin `known_as` values are outside these counts).
5. **`rules` + `reasoning`** — create/update rules via `business_rules::{create,update}`
   (record map rows target rule ids; updates produce versions when the store
   `DEFINITION_SQL` definition changes; before update re-compare the current definition
   with the planned one using the same definition identity (excludes
   name/description/enabled) so retry does not write duplicate versions; description-only
   handling follows §2.3; create maps unique race to `duplicate_rule`). `typing`
   conclusions let `business_rules::create/update` create/reuse builtin `is_a`
   idempotently at this stage. Call `reasoning::materialize(&state.pool, kb_id)`;
   compare each preview rule's `expected_matches` with live `derived_facts` count (per
   rule: `attribute_rule_id = id AND invalidated_at IS NULL`) — mismatch is terminal
   `rule_preview_mismatch`; store the `run_now`-mapped report (§2.6) and per-rule counts
   in summary; update resource/run status `completed`, `stage='done'`, audit
   `dataset.import.committed`, emit graph/review/source events.

Error classification: validation/conflict/blocker/builder/assertion errors, deleted
import evidence (`import_evidence_deleted`), and any `ontonexus_core::Terminal` are
terminal (mark `failed`, return `Terminal`). Transient DB/IO/network errors return
unwrapped so `jobs` retries with backoff; before returning a non-terminal error, if
`job.attempts >= job.max_attempts`, mark import `failed` with the error (guarded update
+ audit once) so the UI never sees an eternal `running`, else keep `running` with
checkpoints. All per-batch state transitions store checkpoint only after the batch's
document extraction/time resolution and record_map row writes complete; retry reuses
the deterministic `external_id`/document and checkpoints, always re-runs idempotent
`resolve_import_document`, and `insert_open_statement`/evidence/qualifier/time/name
writes are idempotent, so no duplicate documents, chunks, evidence, open/typed/derived
facts or rules. A terminal failure after earlier stages/batches have committed leaves
those rows in place (no rollback in v1); the import becomes immutable (`failed`) and a
new run matches existing ontology/rules and skips data records already present in
`dataset_import_record_map`. Explicit structured import commit always calls
`reasoning::materialize` as part of its own contract (the KB `materialize_inferences`
flag governs the scheduled inference job/`run_inference` endpoint, not this explicit
import action); store-only ontology/rule/entity writes do not invoke the existing HTTP
handlers' `reindex_then_align`/embedding/auto-extend/governance job enqueues, and import
creates no resolution/governance review rows. Import-time time resolution is forced
no-model (`resolve_import_document`), so commit makes no chat-model calls and preview
expectations remain deterministic even when the workspace has a chat/embedding model
configured.

## 5. API contract

Base: `/api/v1/kbs/{kb_id}/dataset-imports` and
`/api/v1/kbs/{kb_id}/dataset-import-templates`. Register all routes in
`crates/ontonexus-server/src/api/mod.rs`; handlers live in
`api/dataset_import_routes.rs` and follow existing style: `AuthUser`, `require_kb` from
`api::graph_routes`, `ApiResult<Json<serde_json::Value>>`, `AppError::invalid` /
`invalid_detail` / `CodedConflict`, `state.blob`. Session auth only in v1: new handlers
use existing `AuthUser` extractor (cookie/Bearer session JWT; it does not accept
personal access tokens; do not switch these routes to existing `SessionOrToken`, which
does accept PATs with scope/KB reach checks). PAT write APIs remain out of v1 (§9).

| Method & path | Role | Success | Notes |
|---|---|---|---|
| `POST /dataset-imports` | Editor | 200 `{import}` | multipart `files` (repeated), optional `name`, optional `mode`; `DefaultBodyLimit::max(MAX_UPLOAD_BYTES)` on route. |
| `GET /dataset-imports?limit=&offset=` | Viewer | 200 `{imports,total}` | `limit` default 20, clamp 1..50; order `created_at DESC, id DESC`; joins `dataset_imports.imported_by` LEFT JOIN users. |
| `GET /dataset-imports/{import_id}?include_samples=` | Viewer | 200 `{import}` | KB scoped; 404 if not in this KB; `include_samples=true` adds ≤20-row sample per resource. |
| `PATCH /dataset-imports/{import_id}/mapping` | Editor | 200 `{import}` | JSON body below; resets status draft/clears validation; recomputes `mapping_sha`. |
| `POST /dataset-imports/{import_id}/preview` | Editor | 200 `{import}` | synchronous v1 under configured limits; validation stored; over-limit 422 `preview_limit_exceeded`, no state change. |
| `GET /dataset-imports/{import_id}/issues?severity=&code=&resource_id=&page=&per=` | Viewer | 200 `{issues,total,page,per}` | `per` default 20 clamp 1..100, `page` default 0; order `created_at,id`. |
| `GET /dataset-imports/{import_id}/issues/download?format=jsonl|csv` | Viewer | 200 attachment | default `jsonl`; streams blob `validation.issue_summary.report_sha256`; CSV columns fixed below; 404 if no report. |
| `POST /dataset-imports/{import_id}/commit` | Editor | **202** `{import_id,status,job_id}` | require validated/failed with hash/blocks checks; enqueue `dataset_import_run`; 409 codes below. |
| `POST /dataset-imports/{import_id}/cancel` | Editor | 200 `{import_id,status}` | canceled. |
| `GET /dataset-import-templates` | Viewer | 200 `{templates}` | KB scoped; order `updated_at DESC, id DESC`. |
| `POST /dataset-import-templates` | Editor | 200 `{id}` | body `{name,mapping}`; unique KB+name conflict 409 `template_name_conflict`. |
| `DELETE /dataset-import-templates/{template_id}` | Editor | 200 `{ok:true}` | KB scoped 404 if absent. |

Missing/unauthenticated → 401; authenticated non-member or insufficient role →
403/404 via `access::require_kb` (`Forbidden` for low role, `NotFound` for no KB scope);
cross-KB ids always return 404. Audit actions required by §5.10 are
`dataset.import.created`, `dataset.import.committed`, `dataset.import.failed` only;
preview/PATCH must not write `audit_events` (keeps §5.9 preview no-write snapshot
strict).

### 5.1 Shared JSON types

```json
// FileView
{
  "id": "018f...uuid",
  "position": 0,
  "filename": "ontology.json",
  "format": "json",
  "byte_size": 14836,
  "sha256": "e3b0...64hex",
  "status": "discovered",
  "error": null
}

// ResourceView
{
  "id": "018f...uuid",
  "file_id": "018f...uuid",
  "position": 0,
  "resource_key": "table:0",
  "source_path": "/classes",
  "sheet_name": null,
  "sheet_index": null,
  "sheet_state": null,
  "role": "ontology.classes",
  "ignored": false,
  "header_rows": 1,
  "dialect": {},
  "schema": { "fields": [ { "source_index": 0, "source_name": "key", "target": "key", "type": "string", "required": true } ] },
  "mapping": { "version": 1, "constants": {}, "qualifiers": {}, "evidence": {}, "options": {} },
  "row_count": 14,
  "header_guess": { "headers": ["key", "label", "description"], "confidence": "json_keys" },
  "status": "previewed",
  "checkpoint": { "batch_index": null, "record_counts": {}, "updated_at": null },
  "stats": { "records_read": 14, "records_committed": 14, "records_duplicate_skipped": 0 },
  "error": null,
  "sample": {
    "header_row": 1,
    "headers": ["key", "label", "description"],
    "raw_rows": [["disease", "疾病", "老年常见慢性疾病"]],
    "mapped_rows": [{"key": "disease", "label": "疾病", "description": "老年常见慢性疾病"}]
  }
}

// ImportDetail
{
  "id": "018f...uuid",
  "kb_id": "018f...uuid",
  "name": "康养轻量级知识图谱",
  "mode": "bundle",
  "status": "validated",
  "stage": null,
  "source_id": null,
  "imported_by": "018f...uuid",
  "imported_by_name": "管理员",
  "mapping_sha": "9f86d...64hex",
  "validated_sha": "9f86d...64hex",
  "options": { "update_ontology": false, "update_rules": false },
  "summary": {
    "files": 1, "resources": 1, "ignored_resources": 0,
    "records_read": 2, "records_committed": 2, "records_duplicate_skipped": 0,
    "expected": { "typed_statements": 0, "open_statements": 0, "typed_relation_facts": 0, "typed_attribute_facts": 0, "rules_created": 0, "rule_matches": 0 },
    "issues": { "error": 0, "warning": 0, "info": 0 }
  },
  "validation": null,
  "error": null,
  "job_id": null,
  "created_at": "2026-12-16T08:00:00Z",
  "updated_at": "2026-12-16T08:01:00Z",
  "validated_at": "2026-12-16T08:01:00Z",
  "started_at": null,
  "finished_at": null,
  "files": [ /* FileView */ ],
  "resources": [ /* ResourceView, sample present when include_samples=true or on create/patch */ ]
}

// ImportSummary (history list)
{
  "id": "018f...uuid",
  "kb_id": "018f...uuid",
  "name": "康养轻量级知识图谱",
  "mode": "bundle",
  "status": "completed",
  "stage": "done",
  "source_id": "018f...uuid",
  "imported_by_name": "管理员",
  "mapping_sha": "9f86d...64hex",
  "summary": { "records_committed": 16510, "issues": { "error": 0, "warning": 0, "info": 0 } },
  "error": null,
  "created_at": "2026-12-16T08:00:00Z",
  "validated_at": "2026-12-16T08:01:00Z",
  "finished_at": "2026-12-16T08:05:00Z"
}

// Issue
{
  "id": "018f...uuid",
  "import_id": "018f...uuid",
  "file_id": "018f...uuid",
  "resource_id": "018f...uuid",
  "filename": "multi_sheet.xlsx",
  "resource_key": "sheet:4:facts",
  "sheet_name": "facts",
  "row_number": 2,
  "column_name": "formula_note",
  "severity": "warning",
  "code": "formula_cached_value",
  "message": "Formula cell used its cached value; formulas are not evaluated.",
  "raw": "cached-note"
}

// ValidationReport (stored in dataset_imports.validation) — example: multi_sheet.xlsx
{
  "version": 1,
  "mapping_sha": "9f86d...64hex",
  "generated_at": "2026-12-16T08:01:00Z",
  "valid": true,
  "limits": {
    "rows_read": 14,
    "bytes_read": 20480,
    "max_preview_rows": 50000,
    "max_preview_bytes": 67108864
  },
  "summary": {
    "files": 1,
    "resources": 8,
    "ignored_resources": 1,
    "rows_read": 14,
    "records": 14,
    "records_committed": 14,
    "records_duplicate_skipped": 0,
    "expected": {
      "typed_statements": 4,
      "open_statements": 0,
      "typed_relation_facts": 2,
      "typed_attribute_facts": 2,
      "rules_created": 1,
      "rule_matches": 1
    },
    "ontology": {
      "classes": { "create": 2, "update": 0, "duplicate": 0, "conflict": 0 },
      "relations": { "create": 2, "update": 0, "duplicate": 0, "conflict": 0 },
      "attributes": { "create": 2, "update": 0, "duplicate": 0, "conflict": 0 }
    },
    "entities": { "new": 3, "existing": 0, "retyped": 0 },
    "relation_facts": { "create": 2, "duplicate_skipped": 0 },
    "attribute_facts": { "create": 2, "duplicate_skipped": 0 },
    "rules": { "create": 1, "update": 0, "duplicate": 0, "conflict": 0 },
    "issues": { "error": 0, "warning": 4, "info": 0 }
  },
  "diff": {
    "ontology": {
      "classes": [ { "key": "food", "label": "食物", "action": "create", "existing_id": null } ],
      "relations": [ { "key": "treats", "label": "治疗", "kind": "relation", "action": "create", "existing_id": null } ],
      "attributes": [ { "key": "potassium_mg", "label": "钾含量", "action": "create", "existing_id": null } ]
    },
    "entities": {
      "new": 3, "existing": 0, "retyped": 0,
      "samples": [ { "record_key": "E1", "name": "苹果", "type_key": "food", "action": "create", "existing_id": null } ]
    },
    "rules": [
      { "rule_key": "R1", "name": "高钾食物提示", "action": "create", "existing_id": null }
    ],
    "duplicates": { "within_run": 0, "already_imported": 0, "by_record_type": {} }
  },
  "rules": [
    { "rule_key": "R1", "name": "高钾食物提示", "action": "create", "expected_matches": 1, "capped": 0 }
  ],
  "issue_summary": {
    "total": 4,
    "persisted": 4,
    "by_severity": { "error": 0, "warning": 4, "info": 0 },
    "by_code": {
      "formula_cached_value": 1,
      "formula_without_cached_value": 1,
      "merged_cells_present": 1,
      "sheet_hidden_ignored": 1
    },
    "report_sha256": "ab12...64hex",
    "report_bytes": 1234
  }
}
```

Notes:
- `summary.rows_read` counts data rows/items after header and empty-row skipping across
  non-ignored resources (header rows are not counted); `summary.records` = canonical
  records after transforms (non-ignored resources); `records_committed` excludes
  same-run/previously imported data-record duplicates;
  `expected.typed_statements` = distinct canonical statement claims that will
  materialize to typed rows; `expected.open_statements` = committed statements that
  intentionally remain open-only (`open_statement_only`, e.g. state relation `marks='none'`
  with a moment); `expected.typed_relation_facts` and `expected.typed_attribute_facts`
  count committed records by role; rule matches sum per rule (see §2.6 derived-row
  definition). `summary.entities`/`diff.entities` cover distinct planned entities
  (explicit `entities` records plus entities implicitly referenced by facts), matched
  through `resolution::match_import_entity`; implicit entities create no entity-capable
  record_map row (their fact rows carry provenance).
- `ontology.*` counts are preview matched definitions. For Kangyang,
  `attributes.duplicate=7` because `business_rules.json` repeats 7 attribute
  definitions from `ontology.json` (same structure, descriptions differ → warning
  `ontology_duplicate_definition`, skipped).
- `diff.ontology.*.action` ∈ `create|update|duplicate|conflict`; `diff.entities.*.action`
  ∈ `create|reuse|retype|conflict`; `diff.rules.*.action` ∈
  `create|update|duplicate|conflict`.
- Issue rows are persisted up to 5000; `issue_summary.total` is the full count,
  `persisted` the stored count, `report_sha256` points to full JSONL in blob.

### 5.2 `POST /api/v1/kbs/{kb_id}/dataset-imports`

Multipart fields: `files` (one part per file; filename required; multiple allowed),
optional text `name` (default: first filename or `"数据集导入 <date>"`, trimmed ≤120
chars), optional text `mode` (`bundle|mapped`; if omitted server sets `bundle` when all
files match standard signatures else `mapped`). Each file part is checked against §7
limits, magic bytes and duplicates; bytes are stored with `state.blob.put(&sha256, &bytes)`;
discovery metadata is parsed synchronously in `spawn_blocking` (metadata only, no full
sheet load).

Request example (JS FormData shape):

```js
const form = new FormData();
form.append("name", "康养轻量级知识图谱");
form.append("mode", "bundle");
form.append("files", ontologyFile, "ontology.json");
form.append("files", knowledgeAtomsFile, "knowledge_atoms.jsonl");
form.append("files", attributesFile, "entity_attributes.jsonl");
```

Response 200:

```json
{
  "import": {
    "id": "018f...",
    "kb_id": "018f...",
    "name": "康养轻量级知识图谱",
    "mode": "bundle",
    "status": "draft",
    "stage": null,
    "source_id": null,
    "mapping_sha": "9f86...",
    "validated_sha": null,
    "options": { "update_ontology": false, "update_rules": false },
    "summary": { "files": 3, "resources": 5, "ignored_resources": 0 },
    "validation": null,
    "error": null,
    "job_id": null,
    "files": [
      { "id": "018f...", "position": 0, "filename": "ontology.json", "format": "json", "byte_size": 14836, "sha256": "...", "status": "discovered", "error": null }
    ],
    "resources": [
      { "id": "018f...", "file_id": "018f...", "position": 0, "resource_key": "table:0", "source_path": "/classes", "sheet_name": null, "sheet_index": null, "sheet_state": null, "role": "ontology.classes", "ignored": false, "header_rows": 1, "dialect": {}, "schema": {}, "mapping": {}, "row_count": 14, "header_guess": {"headers":["key","label","description"]}, "status": "discovered", "checkpoint": {}, "stats": {}, "error": null, "sample": { "header_row": 1, "headers": ["key","label","description"], "raw_rows": [["disease","疾病","..."]], "mapped_rows": [{"key":"disease","label":"疾病"}] } }
    ]
  }
}
```

### 5.3 `PATCH /api/v1/kbs/{kb_id}/dataset-imports/{import_id}/mapping`

Allowed only from `draft` or `validated` (other states `409 import_not_editable`).
Request semantics: only supplied resources/fields change; omitted resources untouched;
`schema`, `mapping`, `dialect` replace the corresponding JSONB when present; `role: null`
is allowed only with `ignored: true`; setting `ignored: true` clears the stored role,
while `ignored: false` requires a role either in this PATCH or already stored:

```json
{
  "resources": [
    {
      "resource_id": "018f...uuid",
      "ignored": false,
      "role": "relation_facts",
      "header_rows": 1,
      "dialect": { "encoding": "utf-8", "delimiter": ",", "header_start_row": 1 },
      "schema": {
        "fields": [
          { "source_index": 0, "source_name": "record_id", "target": "record_id", "type": "string" },
          { "source_index": 1, "source_name": "subject", "target": "subject", "type": "string", "required": true },
          { "source_index": 2, "source_name": "subject_type", "target": "subject_type", "type": "string", "required": true },
          { "source_index": 3, "source_name": "predicate", "target": "predicate", "type": "string", "required": true },
          { "source_index": 4, "source_name": "phrase", "target": "phrase", "type": "string", "transform": {"kind": "trim"} },
          { "source_index": 5, "source_name": "object", "target": "object", "type": "string" },
          { "source_index": 6, "source_name": "object_type", "target": "object_type", "type": "string" },
          { "source_index": 7, "source_name": "note", "target": "qualifiers.note", "type": "string", "transform": {"kind": "fill_merged", "direction": "down"} }
        ],
        "primary_key": ["record_id"],
        "foreign_keys": []
      },
      "mapping": {
        "version": 1,
        "constants": { "marks": null },
        "qualifiers": { "policy": "columns" },
        "evidence": {},
        "options": {}
      },
      "template_id": null,
      "confirm_schema_drift": false
    }
  ],
  "options": { "update_ontology": false, "update_rules": false }
}
```

Applied template variant: include `"template_id": "018f...uuid"` and optionally
`"confirm_schema_drift": true`; server resolves template in this KB, applies mapping
matching names/fallback indexes, records drift in `mapping.options.schema_drift`.
Response 200 `{ "import": ImportDetail }` with `status = "draft"`, `mapping_sha` new
hash, `validated_sha = null`, `validation = null`, `summary` recomputed discovery
counts, resources include refreshed `schema`/`sample`. Validation errors: 422
`invalid_mapping`, `unknown_resource`, `unknown_role`, `bad_transform`,
`unsupported_header_rows`, `invalid_template`; cross-KB resource/template 404.
Malformed JSON request bodies map to the same stable 422 codes (`invalid_mapping` for
PATCH, `invalid_template` for template create); malformed multipart maps to 422
`bad_upload` and field-body stream failures to 422 `upload_read_failed`.

### 5.4 `POST /api/v1/kbs/{kb_id}/dataset-imports/{import_id}/preview`

Allowed only from `draft` or `validated` (`409 import_not_editable` otherwise). No
request body (or `{}`). Runs synchronous validation in `spawn_blocking` for parsing
and server/store code for graph-aware checks; writes only allowed preview rows/blobs
(§7.4), sets `status = "validated"` on success (even with blockers), stores
`ValidationReport`, `validated_sha = mapping_sha`, issues, issue report blob, resource
status `previewed`/`skipped`, summary. Response 200 `{ "import": ImportDetail }` where
`validation` is the full ValidationReport sample in §5.1 and `resources[].sample` ≤20
rows. Request/limit failure example:

```json
// HTTP 422
{
  "error": "Preview exceeds the configured row limit",
  "code": "preview_limit_exceeded",
  "detail": "rows: 50001 > 50000"
}
```

On 422/409 errors, no validation/hash/status/issues are changed (no orphan issues /
partial report). Blockers are represented as `issues.severity = "error"` and
`validation.valid = false`; commit rejects them with `import_has_blockers`.

### 5.5 Issues endpoints

`GET /api/v1/kbs/{kb_id}/dataset-imports/{import_id}/issues?severity=error&code=&resource_id=&page=0&per=20`:

```json
{
  "issues": [
    {
      "id": "018f...",
      "import_id": "018f...",
      "file_id": "018f...",
      "resource_id": "018f...",
      "filename": "multi_sheet.xlsx",
      "resource_key": "sheet:4:facts",
      "sheet_name": "facts",
      "row_number": 2,
      "column_name": "formula_note",
      "severity": "warning",
      "code": "formula_cached_value",
      "message": "Formula cell used its cached value; formulas are not evaluated.",
      "raw": "cached-note"
    }
  ],
  "total": 1,
  "page": 0,
  "per": 20
}
```

`severity` filter ∈ `error|warning|info`; unknown value or non-integer `page`/`per`
422 `bad_issue_filter`; `code` exact match; `resource_id` UUID scoped to import
(unknown → empty, not 500).
`GET .../issues/download?format=jsonl` returns stored full JSONL blob (each line one
Issue JSON object, same fields); `format=csv` returns UTF-8 CSV with header
`id,import_id,file_id,resource_id,filename,resource_key,sheet_name,row_number,column_name,severity,code,message,raw`
and JSON `raw` serialized as text in the `raw` cell. Content-Disposition attachment
filename `dataset-import-<import_id>-issues.<jsonl|csv>`. If no preview/report stored →
404.

### 5.6 Commit, cancel

`POST /api/v1/kbs/{kb_id}/dataset-imports/{import_id}/commit` request empty body.
Checks in order: KB role Editor; status `queued|running` → `409 import_already_running`;
status not in `validated|failed` or stored validation/hash missing → `409
import_not_ready`; recomputed mapping hash equals `mapping_sha` and `validated_sha`
(`409 import_mapping_changed`); stored validation has zero `error`-severity issues
(`409 import_has_blockers`); enqueue job. Response **202**:

```json
{ "import_id": "018f...uuid", "status": "queued", "job_id": 42 }
```

`POST /cancel` (no body): allowed from `draft|validated|queued|running`; response 200
`{ "import_id": "018f...uuid", "status": "canceled" }`; other states 409
`cancel_not_allowed`. Canceled import remains readable; PATCH mapping is rejected
(`import_not_editable`).

### 5.7 Templates

`GET /dataset-import-templates` response:

```json
{
  "templates": [
    {
      "id": "018f...uuid",
      "kb_id": "018f...uuid",
      "name": "facts CSV v1",
      "mapping": { "version": 1, "selector": { "role": "relation_facts" }, "schema": { "fields": [] }, "mapping": {} },
      "created_by": "018f...uuid",
      "created_by_name": "管理员",
      "created_at": "2026-12-16T08:00:00Z",
      "updated_at": "2026-12-16T08:00:00Z"
    }
  ]
}
```

`POST /dataset-import-templates` body `{ "name": "facts CSV v1", "mapping": {...} }`
(trimmed name 1..80 chars; mapping must match template JSON in §1.5 or 422
`invalid_template`; duplicate KB+name 409 `template_name_conflict`); response
`{ "id": "018f...uuid" }`. `DELETE /dataset-import-templates/{template_id}` response
`{ "ok": true }`; template absent in KB 404. Templates are KB-scoped; any KB reader
may list, Editor creates/deletes.

### 5.8 History / detail / progress

`GET /dataset-imports` joins users for `imported_by_name`; returns `ImportSummary`
rows with summary counts; history limit 50 max (matching `ontology_imports::list_imports`
LEFT JOIN style, newest first). `GET /{import_id}` returns `ImportDetail`; during
queued/running, `stage` and per-resource `status`/`checkpoint`/`stats` plus `job_id`
are polled by the UI; `job_id` can be resolved via existing
`GET /api/v1/kbs/{kb_id}/jobs/{job_id}` for attempts/last_error if needed. File/resource
ids and timestamps are serialized RFC3339 UTC (chrono serde default) exactly like
existing models.

### 5.9 Preview no-write scope (must be tested)

Before commit, allowed writes are only: `dataset_imports` draft fields,
`dataset_import_files`, `dataset_import_resources`, `dataset_import_issues`, issue-report
blobs and uploaded file blobs (`state.blob.put`). Preview must leave row counts and
updated_at unchanged (before/after snapshot) for: `entity_types`, `relation_types`,
`relation_type_domains`, `relation_type_ranges`, `relation_type_qualifiers`, `entities`,
`facts` (all layers), `fact_evidence`, `statement_qualifiers`, `time_mentions`,
`attribute_rules`, `attribute_rule_versions`, `derived_facts`, `sources`, `documents`,
`chunks`, `document_versions`, `jobs`, `audit_events`, `phrase_bindings`,
`type_bindings`, `dataset_import_record_map`, `dataset_import_templates`. No model
client call is made during preview.

### 5.10 Events, audit and permissions

- Emit existing events only: `state.emit_document(kb_id, doc_id)` during batch
  processing, `state.emit_source(kb_id)`, `state.emit_graph(kb_id)`,
  `state.emit_review(kb_id)` after commit completion. Do not add an `AppEvent` kind in
  v1; UI polls import status.
- Audit: HTTP request actions use `audit::record(pool, Some(kb_id), user.id, action,
  "dataset_import", Some(import_id), detail)`; worker completion/failure has no session
  actor and must use `audit::record_opt(pool, Some(kb_id), imported_by, action,
  "dataset_import", Some(import_id), detail)` where `imported_by: Option<Uuid>` is read
  from the import row (NULL is valid per `audit_events.actor_id` nullable convention):
  - `dataset.import.created` on upload `{name,mode,files:[{filename,sha256,byte_size,format}]}`
  - `dataset.import.committed` on worker completion `{mapping_sha,source_id,summary}`
  - `dataset.import.failed` on terminal/exhausted failure `{mapping_sha,stage,error}`
  - Do not record audit events for PATCH mapping or preview (preview no-write snapshot
    includes `audit_events`; only upload/create, commit completion and failure audit).
- Permissions as §5 table: all writes Editor; reads Viewer; KB scope enforced in store
  query for every import/file/resource/issue/template id. Unauthenticated 401; Viewer
  write attempts 403; Editor succeeds.

## 6. Frontend contract

- Route: add `importRoute` under `kbRoute` in `web/src/router.tsx`:
  `path: "import", component: DatasetImport`, and add it to `kbRoute.addChildren`.
  Add `{ to: "/kb/$kbId/import", label: S.nav.import, Icon: Upload }` (lucide icon
  matching existing TABS style) to `web/src/pages/Shell.tsx` `TABS`; `usePageTitle`
  follows from `TABS`. Add `S.nav.import` and `S.datasetImport` to both
  `web/src/i18n/en.ts` and `zh.ts` (`Strings = typeof en` enforces shape; zh terms
  follow the vocabulary map in zh.ts header, e.g. 导入/资源/字段映射/校验预览/提交/历史).
  No `KbScope` flat redirect is required; if one is added it must be deliberate.
- New page `web/src/pages/DatasetImport.tsx` (and step components under
  `web/src/pages/datasetImport/` if needed) follows `web/DESIGN.md` and `pnpm guard`:
  use `ui/` components (`Button`, `Input`, `Textarea`, `Dialog`, `Dropdown`/
  `SearchSelect`, `Table`, `Pager`, `Status`, `Chip`, `Segmented`, `PageHeader`,
  `Panel`, `SettingsCard`, `DangerConfirm`), token colours, five type sizes, six
  spacing steps; no raw `<button>/<input>/<select>`, no raw colours, no client
  spreadsheet library; previews from server.
- `web/src/api.ts` typed methods/types (inside existing `api` object pattern and
  `request<T>`):
  - types: `DatasetImportStatus`, `DatasetImportFormat`, `DatasetImportRole`,
    `DatasetImportFile`, `DatasetImportResource`, `DatasetImportDetail`,
    `DatasetImportSummary`, `DatasetImportIssue`, `ValidationReport`,
    `DatasetImportTemplate`.
  - methods: `datasetImports(kbId,{limit?,offset?})`,
    `createDatasetImport(kbId, formData)`,
    `datasetImport(kbId,id,{includeSamples?})`,
    `patchDatasetImportMapping(kbId,id,body)`,
    `previewDatasetImport(kbId,id)`, `commitDatasetImport(kbId,id)`,
    `cancelDatasetImport(kbId,id)`,
    `datasetImportIssues(kbId,id,filters)`,
    `datasetImportIssueDownloadUrl(kbId,id,format)`,
    `datasetImportTemplates(kbId)`, `createDatasetImportTemplate(kbId,body)`,
    `deleteDatasetImportTemplate(kbId,templateId)`.
- Query keys: `["dataset-imports", kbId]`, `["dataset-import", kbId, importId]`,
  `["dataset-import-issues", kbId, importId, filters]`,
  `["dataset-import-templates", kbId]`.
- Polling: in DatasetImport page, `datasetImport` query uses
  `refetchInterval: (q) => ["queued","running"].includes(q.state.data?.import.status) ? 1000 : false`
  and stops on `completed|failed|canceled`. Existing `useKbEvents` handles
  document/graph/source/review events; it does not invalidate rules/ontology/import
  queries, so on commit success / poll transition to completed/failed invalidate
  explicitly: `["dataset-imports", kbId]`, `["dataset-import", kbId, importId]`,
  `["rules", kbId]`, `["ontology", kbId]`, `["graph", kbId]`, `["entity", kbId]`,
  `["documents", kbId]`, `["sources", kbId]` (matches existing RulesPanel/Library query
  key heads). Do not add a new AppEvent kind in v1.
- Wizard steps: upload/drag-drop multi-file (file input may be raw `<input type=file>`
  per guard exemption; use Button to trigger) → mapping cards per file/sheet (role
  Dropdown, ignore toggle, header/start row, column mapping table with 20-row sample,
  transforms, save/apply/delete templates, schema drift banner) → preview (summary,
  diff, rule expected matches, issue table with severity/code/resource filters,
  download report, commit disabled while errors or validation stale) → commit/progress
  (stage, per-resource checkpoints, cancel) → history/detail (re-open, download issues,
  reuse template). Mapping edit mutation invalidates `["dataset-import",kbId,id]` and
  shows new `mapping_sha`/draft state. A parametric workbook template download endpoint is not in
  the v1 contract; since 0.1.1 the upload card and help dialog link to a static Kangyang sample
  package (`/import-templates/kangyang-import-template.zip`, full bundle + CSV/XLSX samples) and the
  help dialog documents CSV/Excel header rules (see §9).

## 7. Validation, limits and error codes

### 7.1 Limits and configuration

New `AppConfig` fields (flat env style matching existing `ONTONEXUS_` fields):
- `dataset_import_preview_max_rows: usize` default `50_000` (`ONTONEXUS_DATASET_IMPORT_PREVIEW_MAX_ROWS`)
- `dataset_import_preview_max_bytes: usize` default `67_108_864` (64 MiB)
  (`ONTONEXUS_DATASET_IMPORT_PREVIEW_MAX_BYTES`)

Hard limits are constants in `ontonexus-ingest::structured::limits`:

| Limit | Default | Enforcement |
|---|---|---|
| Files per run | 20 | upload 422 `too_many_files` |
| Per-file bytes | 64 MiB | upload 422 `file_too_large` |
| Total upload request bytes | 100 MiB (`MAX_UPLOAD_BYTES`) | body limit/upload 422 `total_upload_too_large`/`file_too_large` |
| Filename | ≤255 UTF-8 bytes, no `/` `\` control chars, basename only | upload 422 `bad_filename` |
| Zip entries per workbook | 1024 | preview error `zip_entry_limit_exceeded` |
| Zip total uncompressed bytes | 512 MiB | preview error `zip_uncompressed_limit_exceeded` |
| Zip uncompressed/compressed ratio | 200× | preview error `zip_ratio_limit_exceeded` |
| Sheets per workbook | 200 | preview error `workbook_sheet_limit_exceeded` |
| Rows per sheet/resource | 200_000 | preview error `sheet_too_many_rows` |
| Columns per sheet/resource | 512 | preview error `sheet_too_many_columns` |
| Cells per sheet | 2_000_000 | preview error `sheet_too_many_cells` |
| Cell text chars | 32,768 | preview error `cell_too_long` |
| Preview rows (all non-ignored resources) | 50_000 (config) | 422 `preview_limit_exceeded`; no report/state change |
| Preview bytes read | 64 MiB (config); definition: raw bytes for CSV/TSV/JSON/JSONL/XLS, decompressed XML bytes of selected sheet entries for XLSX/ODS | 422 `preview_limit_exceeded` |
| Resource Batch | ≤200 statements and ≤64 KiB compact payload (existing `STATEMENTS_MAX_ITEMS`/`STATEMENTS_MAX_BYTES`) | splitter; single record >64 KiB → preview blocker `record_exceeds_batch_limit` |
| Persisted issue rows | 5000 per preview (full JSONL in blob) | store cap |
| Issues page `per` | 1..100 default 20 | clamp |
| History `limit` | 1..50 default 20 | clamp |

A hard limit breach is an `error` issue (blocker) with file/resource/row/column/raw,
never silent truncation; preview limit is a 422 request error with no stored changes.

### 7.2 HTTP error-code registry

Response envelope is `server/src/error.rs::ApiErr`:
`{"error": message}` plus optional `"code"` and `"detail"`.

| Code | HTTP | Kind / recoverable | When |
|---|---|---|---|
| (no code) Unauthorized | 401 | auth, recoverable by login | missing/invalid session |
| (no code) Forbidden | 403 | permission | authenticated but role < required (e.g. Viewer uploading) |
| (no code) NotFound | 404 | scope | unknown KB/import/resource/template/job in KB |
| `no_files` | 422 Invalid | request fix | multipart had no file parts |
| `bad_upload` | 422 Invalid | request fix | malformed multipart |
| `upload_read_failed` | 422 Invalid | request fix | multipart read failure |
| `empty_file` | 422 Invalid | request fix | zero-byte file |
| `file_too_large` | 422 Invalid | request fix | file/upload exceeds limit |
| `too_many_files` | 422 Invalid | request fix | >20 files |
| `total_upload_too_large` | 422 Invalid | request fix | total >100 MiB |
| `bad_filename` | 422 Invalid | request fix | path/control/too long filename |
| `unsupported_file_format` | 422 Invalid | request fix | extension/magic not one of 7 formats or macro-enabled extension |
| `bad_name` | 422 Invalid | request fix | empty/too long run/template name |
| `bad_mode` | 422 Invalid | request fix | not `bundle|mapped` |
| `preview_limit_exceeded` | 422 Invalid | request fix | configured preview rows/bytes exceeded; no state change |
| `unsupported_header_rows` | 422 Invalid | request fix | header_rows ≠ 1 |
| `invalid_mapping` | 422 Invalid (detail) | request fix | malformed PATCH mapping JSON/schema/transform/foreign key |
| `unknown_resource` | 422 Invalid | request fix | PATCH resource id not in import/KB |
| `unknown_role` | 422 Invalid | request fix | role not in enum |
| `bad_transform` | 422 Invalid | request fix | invalid transform shape/combination |
| `invalid_template` | 422 Invalid | request fix | malformed template body/mapping |
| `bad_issue_filter` | 422 Invalid | request fix | issue query parameter invalid |
| `bad_format` | 422 Invalid | request fix | issue download `format` not `jsonl|csv` |
| `import_not_editable` | 409 CodedConflict | state | PATCH/preview from queued/running/completed/failed/canceled |
| `import_not_ready` | 409 CodedConflict | state | commit without validated/failed + stored validation/hash |
| `import_already_running` | 409 CodedConflict | state | commit while queued/running |
| `import_mapping_changed` | 409 CodedConflict | state (re-preview fixes) | current hash ≠ validated_sha/mapping_sha or stale |
| `import_has_blockers` | 409 CodedConflict | state/data (fix mapping or options) | stored validation has error issues |
| `cancel_not_allowed` | 409 CodedConflict | state | cancel from completed/canceled |
| `template_name_conflict` | 409 CodedConflict | request fix | duplicate KB+template name |
| `plan_invalid` | 500/Terminal job | not recoverable without new preview | stored plan fails job-time schema/version check |

Job-time failures (not HTTP) carry `Terminal` and are stored in `dataset_imports.error`:
`typed_count_mismatch`, `rule_preview_mismatch`, `plan_invalid`, `binding_write_blocked`,
`record_key_conflict` (commit recheck), `import_evidence_deleted` (matching
`(source_id, external_key)` document soft-deleted/purged on retry),
`internal_import_invariant`; transient DB/IO/network errors are not coded and retry.
Note `requeue_failed`/`failed_count` exclude `dataset_import_run`; failed imports are
retried only through `POST /{id}/commit` with the same stored plan/hash.

### 7.3 File / workbook safety rules

- Allowed extensions: `.json`, `.jsonl`, `.ndjson`, `.csv`, `.tsv`, `.xlsx`, `.xls`,
  `.ods`; macro/binary formats (`.xlsm`, `.xlsb`, `.xltx`, `.xltm`, `.docm`, `.exe`,
  `.zip`, `.tar`, `.gz` etc.) are rejected 422 `unsupported_file_format` or preview
  error `file_unsupported_format` if renamed. Magic checks: JSON/JSONL first
  non-whitespace `{`/`[` after optional BOM; CSV/TSV text/utf16/utf8 without NUL; XLSX
  `PK\x03\x04` zip with `xl/workbook.xml`; ODS `PK\x03\x04` zip with `mimetype` =
  `application/vnd.oasis.opendocument.spreadsheet` or `content.xml`; XLS OLE magic
  `D0 CF 11 E0 A1 B1 1A E1`. A mismatch is `file_magic_mismatch`.
- XLSX/ODS archives: open with `zip` metadata-only; sum declared `size()` and entry
  count before reading any entry, reject if over compiled limits/ratio, and read each
  entry through a bounded reader (actual bytes limited too; a lying header is caught).
  Reject xlsx containing `xl/vbaProject.bin` (`macro_not_allowed`) and ignore external
  links (`external_links_ignored` warning); never fetch URLs or execute formulas.
- Workbook parse errors (bad zip/XML/truncated) → `workbook_corrupt` error at file or
  resource level; no partial rows committed.
- Encoding detection CSV/TSV: UTF-8 BOM / UTF-16 BOM / `chardetng`; if not UTF-8 emit
  `encoding_assumed` warning with detected label; JSON/JSONL require UTF-8 (invalid →
  `json_parse_error`).
- ODS merge scan: `zip` read `content.xml` via `quick-xml`; detect
  `table:number-columns-spanned` / `table:number-rows-spanned` / `table:covered-table-cell`;
  normalize to ranges; if XML missing/unparseable emit `merged_cells_unverified` warning
  and continue (never silently claim no merges). No hand-written XLSX parser.
- Formula/merge/hidden policies are enforced in parser plus preview/commit (preview
  warnings shown before commit; commit re-reads same cached values and mapping; no
  formula evaluation ever).

### 7.4 Validation issue-code registry (HTTP 200 report issues)

`severity = error` means blocker (blocks commit); warning/info never block and never
silently drop rows. Every issue has `import_id`, optional `file_id`/`resource_id`,
`sheet_name`, `row_number`, `column_name`, `code`, `message`, `raw`.

| Category | Codes (severity) |
|---|---|
| File/format | `file_empty` (error), `file_unsupported_format` (error), `file_magic_mismatch` (error), `macro_not_allowed` (error), `workbook_corrupt` (error), `csv_parse_error` (error), `file_missing` (error, uploaded blob missing), `zip_entry_limit_exceeded` (error), `zip_uncompressed_limit_exceeded` (error), `zip_ratio_limit_exceeded` (error), `workbook_sheet_limit_exceeded` (error), `json_parse_error` (error), `json_unsupported_shape` (error), `duplicate_file_content` (warning), `encoding_assumed` (warning), `delimiter_guessed` (info), `external_links_ignored` (warning), `field_not_persisted` (warning), `field_not_applicable` (warning), `unit_not_applicable` (warning) |
| Workbook | `sheet_hidden_ignored` (warning), `hidden_sheet_selected` (info), `sheet_empty` (warning), `sheet_too_many_rows` (error), `sheet_too_many_columns` (error), `sheet_too_many_cells` (error), `cell_too_long` (error), `cell_error` (error), `formula_cached_value` (warning), `formula_without_cached_value` (warning), `merged_cells_present` (warning), `merged_cells_filled` (info), `merged_cells_unverified` (warning) |
| Table/dialect/schema | `header_blank` (error), `header_duplicate` (error), `header_missing` (error), `missing_required_field` (error), `type_coercion_failed` (error), `constraint_unique_violation` (error), `constraint_enum_violation` (error), `constraint_range_violation` (error), `primary_key_missing` (error), `duplicate_primary_key` (error), `foreign_key_missing` (error), `foreign_key_reference_invalid` (error), `resource_role_required` (error), `resource_dialect_invalid` (error), `resource_schema_invalid` (error), `unknown_field_target` (error), `invalid_transform` (error), `record_exceeds_batch_limit` (error), `empty_resource` (warning), `multi_sheet_schema_incompatible` (error), `qualifier_role_conflict` (error), `reserved_qualifier` (error) |
| Records/identity | `record_duplicate_in_run` (warning), `record_already_imported` (info), `record_key_conflict` (error), `open_statement_conflict` (error), `entity_name_required` (error), `entity_name_too_long` (error), `ambiguous_entity_match` (error), `entity_type_mismatch` (error) |
| Ontology/graph | `bad_key` (error), `ontology_kind_conflict` (error), `builtin_immutable` (error), `ontology_conflict` (error), `ontology_conflict_in_run` (error), `ontology_duplicate_definition` (warning), `unknown_class_key` (error), `unknown_relation_key` (error), `unknown_attribute_key` (error), `ontology_datatype_invalid` (error), `ontology_temporal_invalid` (error), `attr_needs_class` (error), `self_parent` (error), `parent_cycle` (error), `attr_has_no_link` (error), `link_target_is_attr` (error), `sub_property_self` (error), `unknown_relation` (error), `qualifier_is_self` (error), `qualifier_not_attribute` (error), `domain_range_mismatch` (error), `self_loop_statement` (error), `attribute_unit_mismatch` (error), `attribute_unit_not_declared` (error), `attribute_value_unreadable` (error), `state_relation_marks_required` (error), `marks_not_applicable` (error), `binding_conflict` (error), `binding_conflict_person` (error), `binding_conflict_import` (error), `type_binding_conflict` (error), `type_binding_conflict_person` (error), `open_statement_only` (warning), `time_mention_unresolved` (warning) |
| Rules | `bad_rule_name` (error), `no_conditions` (error), `bad_op` (error), `bad_condition_side` (error), `condition_side_without_join` (error), `bad_operand` (error), `unknown_class` (error), `unknown_predicate` (error), `not_an_attribute` (error), `not_a_relation` (error), `no_class` (error), `no_predicate` (error), `no_value` (error), `bad_conclusion` (error), `no_join_predicate` (error), `join_without_relation` (error), `unsupported_conclusion_kind` (error), `rule_name_conflict` (error), `rule_name_conflict_in_run` (error), `rule_duplicate_definition` (warning), `rule_duplicate_in_run` (warning), `expected_matches_mismatch` (warning) |
| Template | `schema_drift_unconfirmed` (error), `schema_drift_missing_column` (warning), `schema_drift_new_column` (info) |

`time_mention_unresolved` is emitted when a `when`/`ended` string is not pre-solvable by
the pushed-statement no-model reader (`time_resolution::stated_reading`: ISO
`YYYY-MM-DD` or zoned `YYYY-MM-DDTHH[:MM[:SS]]` only; bare `YYYY`/`YYYY-MM` and natural
language words count as unresolved); statements still land and
`resolve_import_document` records grade C (`from/to NULL`), but preview reports it
explicitly. `ontonexus_extract::parse_time` alone is broader (accepts year/month) and
must not be used as the preview oracle. `open_statement_conflict` is emitted when a
non-duplicate imported record's open identity collides within the run or with a live
existing open fact (see §2.3/§2.5).

Implementation clarifications for the issue registry:
- Upload-time 422 codes keep the §7.2 names (`empty_file`, `unsupported_file_format`);
  preview/discovery issue codes use the §7.4 names (`file_empty`,
  `file_unsupported_format`). A workbook with a valid header but zero data rows emits
  warning `sheet_empty`; a non-workbook resource with zero data rows emits warning
  `empty_resource`.
- Aggregated resource/field warnings (`field_not_persisted`, mapped non-applicable
  fields such as `review_status`) carry `row_number = NULL`, not `0` (the DB CHECK is
  `row_number IS NULL OR row_number >= 1`). `field_not_applicable` is a warning for a
  recognized mapped target with no persisted effect in that role/record shape (e.g.
  `relation_facts.value` alongside `object`, or `business_rules.review_status`).
- Preview byte accounting follows §7.1: raw bytes once per referenced file for
  CSV/TSV/JSON/JSONL/XLS, and decompressed selected-sheet XML entry bytes per workbook
  resource for XLSX/ODS.
- JSON/JSONL generic auto-schema unions keys across rows; `ontology.relations.qualifiers`
  is `string_array` (not the fact qualifier map). Ambiguous delimiter detection falls
  back to the default delimiter with `delimiter_guessed`; UTF-16 BOM CSV/TSV is valid
  and warns `encoding_assumed`.
- Workbook `sheet_too_many_rows` counts data rows after the header/preamble rows (same
  as CSV/TSV/JSON), while `sheet_too_many_cells` counts the workbook bounding rectangle.
  `csv_parse_error` reports malformed CSV quoting/record syntax; `file_missing` reports
  an uploaded draft file whose blob is absent during preview/commit.

## 8. Phase 0 fixtures and assertions (freeze gate)

Phase 0 must check in the contract above, the JSON Schema/manifest example, and these
fixtures/tests before any parser/store writer code is written. Paths:
`crates/ontonexus-ingest/tests/fixtures/structured/` and
`crates/ontonexus-ingest/tests/structured_fixtures.rs` (narrow calamine tests; existing
`ontonexus_ingest::parse()` tests untouched).

**Fixture sourcing policy (Kangyang + generated Office files):**
- **Kangyang JSON/JSONL source files are used directly from the checked-in
  `examples/kangyang/dataset/` paths** (do not copy or duplicate the 23 MB files): tests resolve
  the repository root via `Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")` (works
  regardless of cargo's current working directory) and read
  `ontology.json`, `entities.json`, `knowledge_atoms.jsonl`, `entity_attributes.jsonl`,
  `business_rules.json` read-only. Full-bundle acceptance assertions use these exact
  files (§8.2); use small test helpers to derive expected counts from the files where
  the fixture contract says so.
- **Excel/XLS/ODS fixtures may be generated offline from Kangyang data and checked in.**
  Yes: workbook fixtures may use rows selected from `examples/kangyang/dataset/` (e.g.
  `ontology.json` classes/relations/attributes as `classes`/`relations`/`attributes`
  sheets, selected `entities.json` rows as `entities`, selected
  `knowledge_atoms.jsonl` rows as `facts`, selected `entity_attributes.jsonl` rows as
  `attribute_facts`, selected `business_rules.json` `rule_defs` as `rules`, plus
  intentionally added hidden/formula/merge sheets). Requirements:
  - check in the generated `.xlsx` / `.xls` / `.ods` binaries under
    `crates/ontonexus-ingest/tests/fixtures/structured/kangyang_derived/` and a
    deterministic generator script + `README.md` manifest next to them (source files,
    record selection/filter, row counts, expected roles/issue codes, SHA-256 of every
    generated file); the generator is a development-time script (Python/LibreOffice/
    openpyxl or equivalent is fine for generating fixtures) and is **never invoked by
    tests or production code**; tests only read the checked-in binaries;
  - choose a small **self-consistent subset** (or the small full ontology + subset
    entities/facts/attributes/rules that reference only included ontology keys and
    entities) so binary fixtures stay small; expected preview/commit counts and rule
    expected matches are computed from the generated subset and frozen in the fixture
    harness/manifest (do not reuse full Kangyang 14079/983/280 counts for a subset);
  - edge-case workbooks (formula cache/missing cache, merged cells/ODS merge warning,
    hidden/very-hidden sheets, 105 sheets, invalid/truncated files) may be generated
    from Kangyang rows with the specific cell features added and must keep the exact
    expectations listed in §8.1/§8.3; macros/zip bombs stay negative fixtures, never
    disguised as positive data;
  - generated files are deterministic at the fixture level (fixed row selection/order,
    fixed workbook metadata/style) and checked in; CI does not regenerate them. Re-run
    the documented generator command and update SHAs/counts together when the fixture
    contract changes.
- All fixtures remain checked in deterministically; no test may depend on network
  access, Python, LibreOffice, or a desktop Excel installation.

**Validation KB isolation and comparison policy (acceptance and manual verification):**
- **Always import into a newly created validation KB, never into an existing business
  KB.** Every API integration test, manual acceptance run and UI smoke run creates a
  fresh throwaway KB (unique name `validation-structured-import-<fixture>-<uuid/date>`,
  `kind="knowledge"`) in a test/validation workspace before uploading fixtures; the
  existing `workspaces::create` + `kbs::create` store path (creator becomes workspace
  owner) or admin/owner-authenticated `POST /workspaces/{id}/kbs` API is the supported
  way. **Cleanup rule:** `kbs::create` marks the first KB in a workspace as
  `is_default` and `kbs::delete`/the KB API refuses to delete default KBs. Therefore a
  harness either (a) creates its validation KB inside a pre-existing test workspace
  after that workspace already has a default KB, then deletes that non-default KB with
  `kbs::delete`, or (b) creates a dedicated throwaway workspace, creates the
  validation KB there, and deletes the whole throwaway workspace with
  `workspaces::delete` (which cascades its KBs including the throwaway default);
  fixtures that create no isolated workspace must create a non-default KB. Never delete
  a pre-existing workspace, a pre-existing KB, or the deployment default KB; track every
  created id and clean only those. A failed test may leave its uniquely named
  validation KB/workspace for debugging only if cleanup touches nothing else.
- **Fresh-KB assertions are the primary correctness oracle**: compare imported counts,
  canonical keys/names/types, typed relation/attribute facts, evidence/source/record_map
  links and rule derived conclusions against values derived from the fixture files
  (`examples/kangyang/dataset/` JSON/JSONL counts/formulas, the checked-in fixture manifest,
  `business_rule_conclusions.jsonl` semantic fields without ids). Empty KB state makes
  duplicate-idempotency and record_map assertions deterministic.
- **Optional comparison with an existing reference KB is read-only.** When validating
  accuracy against an existing live/reference graph (e.g. a Kangyang KB built earlier),
  snapshot/read the reference through existing read APIs/store queries and compare
  semantic sets (ontology keys/labels/domain-range, entity name+type set, typed facts
  grouped by subject/predicate/object-or-value/unit, rule definitions and per-rule
  derived counts/conclusions); ignore UUIDs, timestamps, evidence offsets/IDs, ingestion
  order and legacy metadata differences. Report semantic diffs; never write into or
  overwrite the reference KB and never use a reference KB's present state as the only
  oracle (source fixture expectations + checked-in expected conclusions remain
  authoritative; reference diffs are reported separately).
- **Fixtures never assume a shared mutable KB**: each test starts from its own fresh KB
  even if previous tests in the same DB/workspace created similar data; cleanup and
  unique names prevent cross-test duplicate record_map/source collisions. Manual
  validation steps and acceptance reports must record the validation KB id/name and
  the comparison summary.

### 8.1 calamine 0.37 fixture tests (Phase 0)

| Fixture | Exact content | Required assertions |
|---|---|---|
| `sheet_visibility.xlsx` | sheets in order `First` (visible), `Hidden` (hidden), `VeryHidden` (very hidden), one header+one row each | `sheet_names()` returns that exact workbook order; `sheets_metadata()` yields names/types/`SheetVisible::{Visible,Hidden,VeryHidden}` matching order; parser maps to `visible|hidden|very_hidden`; hidden ignored by default with `sheet_hidden_ignored` warning. |
| `formula_cache.xlsx` | sheet `Data`: `A1="amount"`, `A2` formula `=1+1` with cached numeric `2`, `A3` formula `=2+2` with no cached value | xlsx `worksheet_cells_reader` + `next_cell_with_formula_metadata()`/`next_cell_with_formula()` yields cached `2` for A2 and formula metadata for both; A3 empty/None cached; parser emits `formula_cached_value` (row2,col amount, raw `2`/formula text in raw?) and `formula_without_cached_value` (row3); no formula evaluation. `worksheet_formula` returns formulas for xlsx. |
| `merged.xlsx`, `merged.xls` | sheet `Data`, `A1="label"`, `B1="value"`, `A2:A3` merged, anchor `A2="anchor"`, B2/B3 values; one `.xls` identical | Xlsx `merge_cells_by_sheet_name`/`merge_cells_by_sheet_id` and Xls merge API return `A2:A3`; default parser leaves A3 empty + `merged_cells_present`; mapping with `fill_merged` down yields A3=`anchor` + `merged_cells_filled` info; Xls `worksheet_formula` works. |
| `merged.ods` | sheet `Data` with merged `A2:A3` span + covered cell | calamine finds sheet order/rows/formula only; ODS merge path (`zip`+`quick-xml`) detects `number-rows-spanned`/`covered-table-cell` → `merged_cells_present` range; if XML deliberately has no recognizable table markup in a second fixture `merged_unverified.ods`, `merged_cells_unverified` warning. |
| `many_sheets.xlsx` | 105 tiny sheets named `s001..s105`, rows `["key","label"]` + one row each | `sheet_names()` order is `s001..s105` (not archive order), count 105 ≤ 200, sequential one-sheet reading; `sheet_index` 0..104; `resource_key` `sheet:104:s105`. |
| `multi_sheet.xlsx` | see §8.2 (shared by parser and API tests) | calamine metadata + ODS/xlsx parsing assertions in §8.2. |

### 8.2 Positive fixtures and expected preview/commit assertions

**Kangyang standard bundle** (existing files:
`examples/kangyang/dataset/ontology.json`, `entities.json`, `knowledge_atoms.jsonl`,
`entity_attributes.jsonl`, `business_rules.json`; upload these 5 files only into a
fresh validation KB per the isolation policy above; keep any existing Kangyang KB
read-only for optional semantic comparison):

- Preview (`mode=bundle`): 5 files, 8 logical resources (ontology 3, entities 1,
  knowledge_atoms 1, entity_attributes 1, business_rules 2); rows: 14 classes +
  24 relations + 9 attributes + 1378 entities + 14079 atoms + 983 attributes + 7
  attribute_defs + 5 rule_defs = 16499 rows read (counts asserted from code/fixture
  helper, not hard-coded outside it); valid = true; no error issues; warnings include
  aggregate `field_not_persisted` for the named unrecognized columns in §1.3 and exactly
  7 `ontology_duplicate_definition`; no `expected_matches_mismatch`.
- Expected preview counts: classes create 14 (no duplicates; descriptions nonempty),
  relations create 24 (`has_symptom` etc. lowercase normalized), attributes create 9,
  attributes duplicate 7, entities new 1378, relation_facts create 14079,
  attribute_facts create 983, rules create 5; expected rule matches per rule
  86/16/89/60/29 total 280; `expected.typed_relation_facts = 14079`,
  `expected.typed_attribute_facts = 983`, `expected.typed_statements = 15062`.
- Commit DB assertions (fresh validation KB created by the harness, no model configured;
  optional read-only semantic diff against an existing Kangyang KB records only
  differences, never writes):
  - `entity_types` 14; `relation_types`: planned 24 relation + 9 attribute = 33
    (`builtin=false`) **plus the builtin `known_as` attribute created by entity/name
    writes (`builtin=true, key='known_as'`) = 34 total**; the ontology's own `IS_A`
    relation is one of the 24 planned non-builtin relations (`key='is_a',
    builtin=false`), while no builtin `is_a` is created here because all Kangyang
    rules conclude attributes (typing-rule fixtures add builtin `is_a`); domains/ranges
    match ontology; `entities` live 1378 all typed, no duplicate
    names (per type+name; fullwidth `（）` vs halfwidth `()` names normalize to the
    same canonical entity via `normalize_name`, so 983 attribute facts referencing e.g.
    `低脂牛奶(1%)` reuse the 1378 entities rather than adding 21), `type_bindings`
    bound/decided_by='import' count = 12 used type keys.
  - `sources`: exactly one new `kind='statements'`, name `结构化导入 · <run name>`,
    config `structured_import_id = run.id`; `dataset_imports.source_id` equals it;
    source visible via list/documents; `documents` under source = number of batches
    computed by splitter (≥ ceil(15062/200) and payload-limited), each
    `external_id = dataset:<import_id>:<resource_key>:batch:<n>`, one chunk per doc
    (`chunk_count=1`), `status='ready'`, `graph_status='done'`;
    `fact_evidence` resolves every imported open statement to a chunk/doc under source
    with `document_id`/`doc_version` populated, and after materialize typed facts carry
    evidence rows too; `phrase_bindings` for imported signatures have
    `decided_by='import'` (no `agent`/`ontology` final rows for those signatures;
    imported attribute/relation bindings count equals planned signatures);
    `typed_fact_sources` count of distinct statement ids from run documents = 15062.
  - Live typed facts: relation typed facts = 14079, attribute typed facts = 983
    (plus builtin name facts from entity `known_as` are not counted in these numbers;
    assert by predicate kind / exclude `known_as` builtin; `count_run_typed_statements`
    via `typed_fact_sources` gives 15062 only); rule rows 5 with versions 1;
    `reasoning::materialize` derived counts per rule 86/16/89/60/29 and total 280;
    `dataset_import_record_map` has rows for every committed record (ontology 47,
    entities 1378, relation facts 14079, attribute facts 983, rules 5; duplicate 7 not
    mapped), each with file/resource/row/record_key/target_id and content hash; target
    ids resolve to existing rows; evidence/document locator resolves row →
    file/sheet/row.
  - Existing M-QA-16 (lists all 5 rule names/conditions/conclusions) and M-QA-17
    (帕玛森干酪 conclusions: high sodium/high protein/high calcium etc. per
    `examples/kangyang/demo/qa_cases.json`) remain correct in the acceptance/fixture harness by
    checking the same data-backed conditions/queries (no hard-coded service assertion;
    use the existing fixture's keyword expectations as harness reference).
- Duplicate rerun assertion: a second Import Run on the same 5 files preview reports
  `records_duplicate_skipped = 15062` (plus ontology/entity/rules duplicate counts) and
  no error; commit completes with `source_id = NULL`, zero new/updated rows in
  ontology/facts/rules/sources/documents/record_map, status `completed`. (Does not create
  another `known_as`/source/doc; builtin rows remain from first run.)
- Deterministic import-mode time tests (Phase 2/3 test file, not necessarily Kangyang):
  configure a workspace chat model and assert commit's inline
  `resolve_import_document` makes **zero** model HTTP calls; ISO
  `YYYY-MM-DD`/zoned timestamp presolves as existing `time_resolution_pushed_tests`
  expect; bare `YYYY`/`YYYY-MM`/natural-language words become grade C with NULL
  validity and preview warning `time_mention_unresolved`; state relation `marks='none'`
  single presolved moment is open-only, unresolved-time version materializes typed with
  NULL bounds. Also assert a soft-deleted batch document on failed retry terminates
  `import_evidence_deleted` rather than restoring via HTTP reindex.
- Any fresh-KB fixture that creates entities will also have builtin `known_as`
  relation type/name facts; ontology assertions for fixture roles must filter
  `builtin=false` or expect those builtins (same for `is_a` with typing rules).

**Kangyang-derived Excel bundle** `kangyang_derived/kangyang_bundle.xlsx` (generated
offline from Kangyang data per the sourcing policy above; generator/README/SHA manifest
checked in):
- Workbook sheets map Kangyang rows into the standard roles (e.g. `classes` from
  `ontology.json` classes, `relations` from relations, `attributes` from attributes,
  `entities` from selected `entities.json`, `facts` from selected
  `knowledge_atoms.jsonl`, `attribute_facts` from selected `entity_attributes.jsonl`,
  `rules` from selected `business_rules.json` rule_defs; exact selected keys/row counts
  frozen in the manifest) with a hidden sheet and formula/merged feature sheets as
  needed.
- Preview/commit assertions use the frozen manifest counts for the subset (ontology
  counts matching selected sheets, entities new/selected, relation/attribute facts
  created, rule expected matches computed on the subset); all generated rows flow
  through the same canonical statements/bindings/materialize/rules path as mapped
  tables, proving Excel→Kangyang data parity without depending on external tools at test
  time. Full Kangyang counts remain asserted only for the direct JSON/JSONL standard
  bundle above.

**Same-role multi-sheet fixture** `multi_sheet_same_role.xlsx` (and a negative
`multi_sheet_same_role_bad.xlsx`):
- `entities_a`, `entities_b` two visible sheets with identical mapped signature
  (`record_key: string`, `name: string required`, `type_key: string required`,
  `primary_key=["record_key"]`), rows distinct record keys; mapped to role `entities`.
  Preview/commit concatenates both as one canonical entities stream: entities new = sum
  of rows; no `multi_sheet_schema_incompatible`; record_map rows name their own
  resource_key.
- `entities_bad` same role but one field type/requiredness/primary key differs; preview
  blocks with `multi_sheet_schema_incompatible` naming both resource keys, no writes.
- Multi-sheet same role with compatible mapped schemas is required by plan §9.2(4);
  incompatible variant is the negative check.

**`multi_sheet.xlsx`** (8 sheets, all in workbook order):

| Sheet | State | Content / role | Expected |
|---|---|---|---|
| `classes` | visible | header `key,label,description`; rows `food,食物,...`, `symptom,症状,...` | `ontology.classes`; create 2 |
| `relations` | visible | header `key,label,kind,temporal,domains,ranges`; rows `treats,治疗,relation,state,["food"],["symptom"]`; `associated_with,关联,relation,eternal,["food"],["symptom"]` | `ontology.relations`; create 2 |
| `attributes` | visible | header `key,label,datatype,unit,domains`; rows `potassium_mg,钾含量,number,mg/100g,["food"]`; `dietary_caution,饮食提示,text,,["food"]` | `ontology.attributes`; create 2 |
| `entities` | visible | header `record_key,name,type_key,aliases`; rows `E1,苹果,food,` (aliases JSON `["红苹果"]`), `E2,米饭,food,`, `E3,头痛,symptom,` | `entities`; new 3 (aliases via `names::record`) |
| `facts` | visible | header `col` layout below; rows F1/F2 | `relation_facts`; create 2; state relation F1 marks `start`; F2 eternal |
| `attribute_facts` | visible | header `record_id,subject,subject_type,attribute,phrase,value,unit`; `A1,苹果,food,potassium_mg,钾含量,350,mg/100g`; `A2,米饭,food,potassium_mg,钾含量,100,mg/100g` | `attribute_facts`; create 2; typed values 350/100 under unit |
| `rules` | visible | header `rule_key,name,description,subject_type_key,conditions,conclusion`; row `R1,高钾食物提示,,food,"[{\"group\":0,\"predicate\":\"potassium_mg\",\"op\":\"gte\",\"operand\":300}]","{\"kind\":\"attribute\",\"predicate\":\"dietary_caution\",\"value\":\"高钾食物：限制摄入\"}"` | `business_rules`; create 1; expected_matches 1 (苹果 only) |
| `hidden_extra` | hidden | header `key,label`; row `extra,额外` | ignored default; warning `sheet_hidden_ignored`; row_count not read for commit; variant PATCH `ignored:false, role:"ontology.classes"` imports it (classes 3, info `hidden_sheet_selected`, no `sheet_hidden_ignored`) |

`facts` sheet columns: `record_id,subject,subject_type,predicate,phrase,object,object_type,when,ended,marks,qualifiers_note,formula_note`:
- row 2: `F1,苹果,food,treats,治疗,头痛,symptom,2024-01-01,,start,merged-note,` with
  `formula_note` formula `="cached-note"` whose cached value is `cached-note`;
- row 3: `F2,米饭,food,associated_with,关联,头痛,symptom,,,,` with `formula_note`
  formula `=1+1` no cached value; `qualifiers_note` cells rows 2:3 merged vertically
  with anchor `merged-note` (row 3 covered empty).
- Mapping: `qualifiers_note→qualifiers.note` (no fill by default), `formula_note→
  qualifiers.formula`; `when/ended/marks` mapped; `marks` validation state relation only
  on F1 (different predicate signatures). Expected preview issue codes:
  `formula_cached_value` (row 2, column `formula_note`, raw contains formula metadata),
  `formula_without_cached_value` (row 3), `merged_cells_present` (range `K2:K3` or
  equivalent, anchor row 2), `sheet_hidden_ignored` (hidden_extra). No errors.
- Expected preview counts: `classes.create=2`, `relations.create=2`,
  `attributes.create=2`, `entities.new=3`, `relation_facts.create=2`,
  `attribute_facts.create=2`, `rules.create=1`; `expected.rule_matches=1`;
  `expected.typed_statements=4` (2 relation + 2 attribute).
- Commit assertions: ontology rows 2/2/2; entities 3; typed relation facts: F1 state
  fact with `valid_from` date 2024-01-01 and open end per `marks=start`, F2 eternal
  fact; typed attribute facts 2 values (350,100); rule derived conclusion 1 for 苹果;
  one statements source with two batch documents (one for facts, one for
  attribute_facts; batch indices 0) and evidence rows; record_map links all 10
  committed resources rows; hidden sheet has zero record/lines unless selected.
  Variant tests: `fill_merged` down on `qualifiers.note` yields row3 qualifier
  `"note":"merged-note"` and `merged_cells_filled` info; `hidden_selected` variant
  imports extra class; ODS equivalent `merged.ods` shows ODS warning path.

**Multi-file fixture** `multi_file/`:

- `ontology.json`: object `{"classes":[{"key":"food","label":"食物"},{"key":"symptom","label":"症状"}],"relations":[{"key":"has_symptom","label":"常见表现","kind":"relation","temporal":"eternal","domains":["food"],"ranges":["symptom"]}],"attributes":[]}`
- `entities.csv`: header `record_key,name,type_key`; rows `E1,苹果,food`, `E2,头痛,symptom`
- `facts.csv`: header `record_id,subject_ref,subject,subject_type,predicate,phrase,object,object_type`; row `F1,E1,苹果,food,has_symptom,常见表现,头痛,symptom`

Expected: discovery 3 files/3+ resources; cross-file `subject_ref` resolves to
entities table primary key `record_key` (foreign key check passes); preview counts
classes 2, relations 1, entities 2, relation_facts 1; commit: 1 source, 1 batch doc
for facts, entities created from entities role, `subject_ref` validated; record_map
points F1 to typed fact and E1/E2 to entities; Library shows source and doc. Negative
variant `multi_file_bad_fk/facts.csv` with `subject_ref=missing` → preview error
`foreign_key_missing` (no writes).

### 8.3 Negative fixtures and expected assertion checklist

| Fixture | Expected preview issue code(s) | Expected HTTP / DB assertions |
|---|---|---|
| `negative/binary_as.xlsx` (random bytes named .xlsx) | `file_magic_mismatch` (error) | upload 200; preview valid=false; commit 409 `import_has_blockers`; preview leaves forbidden tables unchanged; no source/docs/facts. |
| `negative/truncated.xlsx` | `workbook_corrupt` (error) | same no-write; `valid=false`; issue has file_id, no resource_id/row. |
| `negative/macro_inside.xlsx` (zip with `xl/vbaProject.bin`) | `macro_not_allowed` (error) | same; file not parsed. |
| generated zip bomb in test (`tiny zip, declared 10 MiB of zeros`) | `zip_ratio_limit_exceeded` (error); entry-count/size variants `zip_entry_limit_exceeded`/`zip_uncompressed_limit_exceeded` | rejected before inflating to 10 MiB; preview no-write; configurable thresholds tested via constants. |
| `negative/duplicate_headers.csv` (`name,name`) | `header_duplicate` (error) | preview no-write; commit blocked. |
| `negative/blank_header.csv` (`name,`) | `header_blank` (error) | same. |
| `negative/bad_types.csv` (mapped number column value `abc`) | `type_coercion_failed` (error) row/column/raw | same. |
| `negative/duplicate_pk.csv` | `duplicate_primary_key` (error) | same. |
| `negative/record_conflict_a.csv` + `record_conflict_b.csv` (same record_id, different value) | `record_key_conflict` (error) | same; commit recheck also rejects. |
| `state_missing_marks.json` (ontology relation `treats` temporal state + fact without marks) | `state_relation_marks_required` (error) | same; with mapping constant `marks:"start"` preview valid and typed relation fact created. |
| `negative/parent_cycle.json` (`a.parents=[b], b.parents=[a]`) | `parent_cycle` (error) | same; no ontology rows. |
| `negative/bad_rule.csv` (rule conditions op `betweenish`) | `bad_op` (error) at rule row/column | same. |
| `negative/unknown_keys.json` (fact predicate/attribute key absent) | `unknown_relation_key` / `unknown_attribute_key` (error) | same. |
| `negative/conflict_ontology.json` against seeded KB with same key different definition | `ontology_conflict` (error) | default blocked; PATCH mapping/options `update_ontology:true` + re-preview valid and action `update`; commit updates existing row via store update, no duplicate row. |
| `preview_over_limit.csv` (6 data rows; config `dataset_import_preview_max_rows=5`) | HTTP 422 `preview_limit_exceeded` | status/validation/validated_sha/issues unchanged; no new issues; no forbidden writes. |
| `gb18030.csv` (valid GB18030 Chinese headers+row) | `encoding_assumed` (warning), valid | parsed with correct Chinese text; no error. |
| `merged_unverified.ods` (ODS zip with missing/unrecognized content table) | `merged_cells_unverified` (warning) | parser does not claim clean merge state; valid if rows otherwise good. |

### 8.4 Phase 0 exit checklist (binding)

Phase 0 does not exit until:
1. `docs/design/structured-import-contract.md` exists and matches real symbols (this
   file), and ADR 0076/plan/design README link it.
2. JSON Schema/manifest + template JSON are checked in; Phase 0 fixture files and
   `structured_fixtures.rs` calamine tests exist and pass (`cargo test -p
   ontonexus-ingest structured_fixtures` and existing `parse()` tests pass).
3. Constraint-name query from §3 has been run against a migrated test DB and the DDL
   draft in §3 is corrected if any name differs.
4. Expected Kangyang/multi-sheet/multi-file counts and issue codes are encoded in the
   fixture harness (even before Phase 2/3 writer exists, parser-level subsets assert
   rows/headers/metadata).
5. No production code path outside docs/tests changes in Phase 0 (narrow calamine
   tests only); Phase 1–5 exit criteria remain those in plan §10, with Phase 2/3 DB
   assertions taken from §8.2–§8.3.
6. Cross-cutting acceptance assertions to encode in Phase 2/3 tests:
   - preview no-write snapshot per §5.9 for every negative fixture;
   - injected transient DB/IO failure before and after a committed batch retries/resumes
     with no duplicate docs/facts/evidence/rules; startup orphan/retry resumes via
     `job_id`+`queued|running`; generic `requeue_failed`/`failed_count` excludes imports;
     terminal validation/conflict failure marks `failed`/`Terminal` once; cancel during
     running stops at batch boundary and preserves `canceled`; deleted batch doc retry
     fails `import_evidence_deleted`;
   - no-model full Kangyang/multi-sheet commit succeeds with chat/embedding unset and no
     background job required, and with chat/embedding configured makes zero model calls
     (`resolve_import_document`/pushed extraction); preview never writes `is_a`/
     `known_as`/ontology/facts; `rule_preview_mismatch` causes terminal failure; state
     marks none open-only vs unresolved-time typed follows shared `stated_reading`+
     `span_of`; open-identity collisions block `open_statement_conflict`; builtin
     `known_as`/`is_a` accounted in fixture assertions;
   - duplicate rerun/all-duplicate run: zero writes + `source_id NULL` + `completed`;
     failed/canceled partial run immutability and new-run skip/conflict against its
     record_map rows; preview/PATCH concurrency race leaves no stale validation;
   - existing `ontonexus_ingest::parse()` tests, statements push HTTP tests, ontology
     and rule suites stay green; `grep` confirms no subprocess/raw SQL in server files;
   - every DB/API/UI acceptance test imports into its own freshly created validation KB
     (unique name) and cleans up only its own KB/workspace; optional reference-KB
     comparison is read-only and semantic (no UUID/time/order-only diffs).

## 9. Explicit v1 boundaries and deferred choices

These are recorded so implementers do not invent a fake capability:

- **Out of v1** (do not implement silently; adding requires plan + ADR update):
  replace/upsert of existing records or rollback of an import run; zip/tar bundle
  upload; stacked multi-row headers (`header_rows > 1` stays 422); CSV normalized child
  tables for rule conditions (rules use JSON cells); `computed`/`relation` rule
  conclusions and joined conditions in imported rules (supported only for `typing`/
  `attribute` single-entity rules; `unsupported_conclusion_kind` /
  `condition_side_without_join` blockers); parametric Excel template generation endpoint
  (a static Kangyang sample zip is downloadable from 0.1.1; zip upload remains deferred);
  personal-access-token writes for import endpoints (session `AuthUser` only);
  `relation_category`/dataset metadata columns without a target store column
  (`field_not_persisted` warning); separate evidence table or direct typed-fact writes
  (never).
- **Failure/cancel and lifecycle limits (explicit)**:
  - failed/canceled runs may have committed earlier ontology/batches/facts/rules before
    stopping; v1 performs no compensating rollback. `failed`/`canceled` runs are immutable
    (no mapping PATCH/re-preview); retry a failed run only with the same plan/hash or
    upload a new run. A new run sees existing KB ontology/rules through the conflict
    tables and skips/conflicts data record keys present in prior `dataset_import_record_map`
    rows regardless of the prior run's final status.
  - imported sources/documents use normal Library lifecycle: deleting the per-run
    `statements` source clears `source_id` (documents fall back to Uploads, evidence rows
    stay); deleting/purging a batch document invalidates facts supported only by it via
    existing `documents::delete` rules. Such deletion/rejection does **not** delete
    `dataset_import_record_map` entries; re-importing previously deleted/rejected data is
    not restored by v1 duplicate-skip (covered by future restore/replace/rollback work).
    If a failed run is retried after its matching `(source_id, external_key)` batch doc
    was soft-deleted/purged, commit fails terminal `import_evidence_deleted` instead of
    resurrecting it through HTTP restore side effects; create a new Import Run (and note
    record_map duplicate-skip limitation above).
  - open-statement identity collisions with a live existing open fact or within a run
    are blocked in preview (`open_statement_conflict`); merging new evidence/time/
    qualifiers into an existing open fact of another run is not a v1 feature. Builtin
    `known_as` (entity/name writes) and `is_a` (typing rules) rows created by existing
    store helpers are normal side effects, not import record_map targets.
  - uploaded draft/canceled import blobs are content-addressed and not garbage-collected
    by this feature in v1; cleanup/retention of unreferenced import blobs is deferred.
  - dataset import history (`dataset_imports`) is separate from OWL ontology import history
    (`ontology_imports`); dataset-imported ontology/rules appear in their normal pages
    and dataset history, not in the OWL import list.
- **Open product choices** (unchanged from plan §11): replace/rollback depth, stacked
  headers + CSV rule layout, zip bundle acceptance, plus the newly recorded rule
  conclusion/join scope above if later requested.
- **Existing behavior protected**: `ontonexus_ingest::parse()` document parsing and its
  tests; existing statements HTTP endpoint validation/limits/auth; existing ontology
  and rule API paths; existing materialize/reasoning outputs; preview read-only scope;
  `decided_by='import'` never written as `person`/`ontology`; state relation `marks`
  never guessed.

## 10. How to implement with the plan + contract (AI/human operating guide)

This section is part of the contract. It exists so an AI coding agent (or a human
implementer) does not have to guess which document wins, where to start, or when a
phase is done.

### 10.1 Authority and conflict rule

Read in this order and resolve conflicts in this order:

1. **Current source code and locked dependency API** — truth for what already exists
   (symbols, signatures, constraint names, routes, frontend query keys). Re-read the
   exact lines before using or changing a symbol; do not rely on memory or on a
   summary. Phase 0 also confirms the live `type_bindings` constraint name per §3.
2. **This contract** — normative for exact JSON shapes, canonical fields, statement
   compilation, SQL/columns/indexes, state transitions, error codes, limits, fixture
   assertions and the implementation guide. If the contract names a new/missing symbol,
   implement it in the module listed in §0.2/§3; do not rename it on a whim.
3. **Plan [structured-import.md](structured-import.md)** — normative for goal,
   sequencing/phases, module map and architecture guardrails (§0); the contract gives
   the exact shapes for that architecture.
4. **ADR [0076](../decisions/0076-structured-dataset-import.md)** — decision record
   and rationale; changing a decision requires updating ADR 0076 + the plan + this
   contract first.

If code and contract disagree on an existing symbol/constraint, **stop and fix the
contract first** (or record a blocker in `structured-import-contract-review.md` /
a new review note); never silently implement a private variant. If an implementation
needs a new error code, column, function, route or UI query, add it to the appropriate
contract table first with `[new]`/status, then implement it. Deviations that are not
written down are failures even if tests pass.

### 10.2 Mandatory reading order before any work unit

For every task/prompt, the implementer reads:

1. `docs/design/structured-import-contract.md` §0 (anchors/new symbols) + the specific
   sections for the task + §7 (errors/limits) + §8 (fixtures/assertions) + this §10;
2. `docs/design/structured-import.md` §0 (guardrails) + the phase row in §10 + the
   relevant §4–§9 subsection;
3. `docs/decisions/0076-structured-dataset-import.md` decisions 2/5/9/10 + resolved
   choices (five minutes, prevents architectural drift);
4. the actual source files named in contract §0.2 for the task (re-read, do not assume):
   e.g. store task → the store module and its tests; API task → `api/mod.rs`, existing
   routes, `error.rs`, `state.rs`, `auth.rs`; frontend task → `router.tsx`, `Shell.tsx`,
   `api.ts`, i18n, `web/DESIGN.md`, target page; migration task → all referenced
   migrations and existing schema style;
5. existing tests/harness for the area (`test_db::url()` skip-or-require convention,
   adjacent `#[path]` server tests, vitest tests).

### 10.3 Phase map, files and verification commands

| Phase | Read contract | Primary files (existing/new) | Must-pass verification |
|---|---|---|---|
| 0 | §0, §1, §3, §8, §10 | docs; `crates/ontonexus-ingest/tests/structured_fixtures.rs` + fixtures (`examples/kangyang/dataset/` read directly; generated Office fixtures under `tests/fixtures/structured/kangyang_derived/` with generator + README/SHA manifest); no production edits | `cargo test -p ontonexus-ingest structured_fixtures`; existing `ontonexus-ingest` tests; constraint-name query from §3 against migrated test DB |
| 1 | §1, §2.1–2.2, §7.1/7.3/7.4, §8.1–8.3 | `crates/ontonexus-ingest/src/structured/{mod,model,limits,parser,discovery,schema,canonical,validate}.rs`; `Cargo.toml` adds `serde.workspace=true` and `sha2.workspace=true`; DO NOT modify `parse()`/`parsers.rs` document behavior | `cargo test -p ontonexus-ingest` (structured unit/fixture tests + existing parse tests); no store/reason/extract dependency in ingest |
| 2 | §2.3–2.4, §3, §5, §7, §8 | migration 0127; `store/src/dataset_imports.rs`, `documents.rs`, `resolution.rs`, `phrase_bindings.rs`, `type_bindings.rs`, `business_rules.rs`, `reasoning.rs`; `server/src/statements_push.rs`, `dataset_import.rs`, `api/dataset_import_routes.rs`, `api/mod.rs`, `main.rs` dispatch | migrate test DB (`ONTONEXUS_DATABASE_URL=... cargo run -p ontonexus-store --example migrate`); `ONTONEXUS_TEST_REQUIRE_DB=1 cargo test -p ontonexus-store`; `ONTONEXUS_TEST_REQUIRE_DB=1 cargo test -p ontonexus-server` (targeted dataset_import/contract tests + existing suites); no-model type/phrase binding→materialize test; preview no-write tests |
| 3 | §2.5–2.6, §4, §5.6/5.8–5.10, §8 | `server/src/dataset_import.rs` commit job, `main.rs` dispatch, `store/src/dataset_imports.rs` helpers, `pipeline.rs`/`extraction_open.rs` import-mode variants, `api/dataset_import_routes.rs` | `ONTONEXUS_TEST_REQUIRE_DB=1 cargo test -p ontonexus-server` + store tests; Kangyang/multi-sheet/multi-file API integration; no-model commit; retry/resume/cancel/Terminal tests; rule preview=commit per-rule counts; evidence/source/record_map assertions |
| 4 | §5 (API samples), §6, §7.2 | `web/src/pages/DatasetImport.tsx` (+ step components), `router.tsx`, `Shell.tsx`, `api.ts`, `i18n/{en,zh}.ts`, `KbScope.tsx` only if alias needed | `cd web && pnpm guard && pnpm typecheck && pnpm build && pnpm test`; browser smoke for bundle/multi-sheet/multi-file; verify explicit query invalidation/polling |
| 5 | all + plan §10 | docs/README/DATASET_CARD, scripts migration/legacy notes, performance tests | full `cargo test --workspace` with migrated test DB; frontend build/tests; limits/performance; no unfinished §9 blocker |

CI/reference commands (from `.github/workflows/checks.yml` and `web/package.json`):
DB migration uses `cargo run -p ontonexus-store --example migrate` against
`ONTONEXUS_DATABASE_URL`; workspace tests use `ONTONEXUS_TEST_REQUIRE_DB=1 cargo test
--workspace`; frontend uses `cd web && pnpm guard && pnpm typecheck && pnpm build &&
pnpm test`. Do not claim a phase done from a test run that skipped DB tests; use
`ONTONEXUS_TEST_REQUIRE_DB=1` when a DB is available.

### 10.4 Work-unit loop (use for every coding task)

1. **Locate the contract row**: name the phase, exact contract section(s), the error
   codes/limits you expect, and the fixture/acceptance assertions you must satisfy.
2. **Verify symbols in source**: grep/read the exact current function/table/route/query
   key; note whether it is `[existing]` or needs `[new]`.
3. **Write the test/fixture first** (or extend the existing one) so the acceptance
   assertion is executable before implementation. Keep fixture expectations in the
   fixture harness, not hard-coded in production.
4. **Implement in the listed module only**:
   - no new crate, no new user-visible `SourceKind`, no raw SQL/subprocess/docker/psql
     in server code (SQL stays in store modules/migrations);
   - no direct typed `facts` inserts; open statements → explicit `import` bindings →
     existing `materialize` → existing `reasoning::materialize`;
   - no LLM/embedding call in preview or commit (and no dependency on background jobs
     for import commit);
   - keep existing `ontonexus_ingest::parse()`, statements HTTP contract/auth,
     ontology/rules APIs and `materialize`/`reasoning` behavior unchanged unless the
     contract explicitly marks a `[changed]` symbol.
5. **Run the targeted tests, then the phase regression checks** from §10.3; if DB is
   required, run migration first and set `ONTONEXUS_TEST_REQUIRE_DB=1`; validation runs
   always create a fresh throwaway validation KB (§8 isolation policy) and never import
   into an existing user/reference KB.
6. **Update documentation/fixtures in the same change if a real symbol/shape differs**:
   contract first, then plan/ADR if a decision/sequence changes, README index links,
   and note the finding in the contract review document. Never leave a mismatch
   between code and contract undocumented.
7. **Report back** with: files changed, contract sections implemented, tests/commands
   run (including whether DB tests ran or skipped), known limitations/blockers. Do not
   report success for unrun tests.

### 10.5 Copy-paste task brief for an AI agent

```text
You are implementing Phase <N> (<task name>) of OntoNexus structured dataset import.
Read in this order before touching code:
1. docs/design/structured-import-contract.md: §0, <exact contract sections>, §7, §8, §10
2. docs/design/structured-import.md: §0, §10 Phase <N>, <relevant subsections>
3. docs/decisions/0076-structured-dataset-import.md decisions 2/5/9/10
4. Current source files: <list the exact files from §0.2 / §10.3 for this task>
Then:
- Re-verify every symbol, constraint, route and query key in the current source.
- Implement ONLY this phase/task in the listed modules; follow [new]/[changed] markers.
- Never guess a function, migration, constraint name, route shape or error code; if
  something is missing, stop and update the contract/plan/ADR first or report a blocker.
- Preserve non-negotiables: no new crate/SourceKind, no raw SQL in server, no direct
  typed facts writes, no model calls in preview/commit, preview read-only, existing
  parse/statements/ontology/rules behavior unchanged, UI obeys web/DESIGN.md guard.
- Add/extend fixtures/tests first; satisfy the exact assertions in §8 and §9.2/§9.3.
- Run: <exact commands from §10.3 for this phase>; report changed files, contract
  sections covered, commands and whether DB tests ran, and any remaining blockers.
Stop and ask/update docs if the contract and code conflict or a required capability is
not covered by the contract.
```

### 10.6 Stop conditions and definition of done

**Stop and do not code** (record a contract review note/blocker instead) when:
- a required symbol/constraint/table/route cannot be found in source and is not
  marked `[new]` with a module;
- the locked `calamine 0.37.0` API does not expose what §0.2/§8 claims (fix the
  contract/fixtures with evidence);
- a task would need a new user-visible capability, protocol term (`catalog`/`stream`/
  `read`), raw SQL in server, direct typed-fact write, model dependency in commit/preview,
  or a change to `ontonexus_ingest::parse()` / statements HTTP behavior;
- a freeze decision in §0/ADR 0076 would be contradicted without updating plan/ADR/
  contract first.

**Definition of done for each phase**: (1) exact contract sections implemented;
(2) §8 fixture assertions and §10.3 phase checks pass, with DB tests actually run
(`ONTONEXUS_TEST_REQUIRE_DB=1`); (3) no forbidden grep hits in server code (subprocess/
psql/docker/raw SQL); (4) existing regression suites for touched areas pass; (5) docs/
README/ADR updated if anything differed; (6) final report states files, tests, skipped
checks, and open items honestly. A task that only compiles or only passes non-DB tests
is not done when its contract section requires DB/API assertions.


