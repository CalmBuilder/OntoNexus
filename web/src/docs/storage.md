# Database and graph storage

OntoNexus does not use a standalone graph database such as Neo4j, NebulaGraph or JanusGraph. The knowledge graph is a **graph model logically**, stored physically in a single **PostgreSQL database** with the **pgvector** extension for vector search. Full-text search is provided by embedded **Tantivy**; the job queue and audit ledger also live in PostgreSQL, so no extra Redis, Kafka or Elasticsearch is required.

On a fresh PostgreSQL 17 database, v0.2.0 applies **131 migration scripts** through migration 0144. The public schema has **109 tables, 309 indexes and 60 non-internal triggers**, including the SQLx migration table and its index.

The whole deployment needs only:

| Component | Location | Responsibility |
|---|---|---|
| **PostgreSQL + pgvector** | Docker container or production database cluster | Primary store: accounts, ontology, entities, facts, evidence, rules, document metadata, jobs, audit, etc. |
| **Tantivy full-text index** | Local `data/index/` directory | Keyword full-text search, loaded by the application at startup |
| **Original files** | Local `data/files/` directory | Content-addressed originals of uploaded documents |
| **Credential sealing key** | `data/secret.key` or environment variable | Encrypts model API keys and source tokens; the key never enters the database |
| **Rust service** | Single `ontonexus-server` binary | Serves APIs and frontend assets, runs background workers, full-text index and scheduled jobs |

The basic backup unit is therefore **the PostgreSQL database plus the `data/` directory**.

## Terms in plain language

| Term | Plain-language explanation |
|---|---|
| Table | Like an Excel sheet; each row is one record |
| Primary key | The unique ID of a row, such as an entity ID, document ID or fact ID |
| Foreign key | An ID in one table pointing to another table, ensuring the referenced object really exists |
| Index | Like a book's table of contents, letting the database find rows without scanning everything |
| Partial index | An index over only rows matching a condition, such as currently valid facts, making it smaller and faster |
| Transaction | A group of writes that either all succeed or all fail, never leaving half-written data |
| Constraint | A rule checked automatically by the database, such as “not null” or “must be one of these values” |
| Trigger | Database code that runs automatically on write, such as preventing cross-knowledge-base evidence references |
| Bi-temporal | Recording both “when something was true in the world” and “when the system learned or changed it” |
| Open statement | A statement in the document's own words, before full ontology normalization |
| Typed fact | A fact aligned to canonical ontology relations, entity types and direction |
| Qualifier | Extra information attached to a fact, such as source, confidence, role or target population |
| Evidence | Which document version, chunk and quote supports a fact |
| Materialize | Compute derived results ahead of time and store them for direct querying |
| Embedding | A numeric vector representing the meaning of text, used for semantic similarity search |
| HNSW | An approximate nearest-neighbor index used by pgvector to speed up high-dimensional vector search |
| Full-text index | An inverted word index, like a search-engine directory, for keyword lookup |
| Recursive CTE | PostgreSQL `WITH RECURSIVE` queries that follow relationships across multiple hops |
| Migration | A database schema upgrade script applied forward by number |

## 1. Accounts, organizations, knowledge bases and permissions

Main tables:

`organizations`, `workspaces`, `knowledge_bases`, `users`, `memberships`, `kb_members`, `personal_tokens`, `oidc_identities`, `oidc_flows`, `oidc_exchanges`, `data_source_grants`, `deployment_settings`, `llm_settings`, `model_concurrency`, `alerts`, `alert_reads`, `audit_events`

- `organizations`: organization/company tenant, the outer isolation boundary.
- `workspaces`: collaboration spaces inside an organization.
- `knowledge_bases`: one knowledge graph per knowledge base; the current example deployment has “康养轻量级知识图谱” and “国家卫健委2026老年健康标准图谱”.
- `users`: login accounts with password hash, display name, admin flag and deactivation state.
- `memberships`, `kb_members`: organization membership and per-knowledge-base viewer/editor/owner roles.
- `personal_tokens`: personal access tokens for API, MCP and automation, optionally scoped to capabilities and knowledge bases.
- `oidc_identities`, `oidc_flows`, `oidc_exchanges`: single sign-on identity links, login flows and one-time ID-token exchange records.
- `data_source_grants`: authorization for external data sources.
- `deployment_settings`, `llm_settings`, `model_concurrency`: global deployment settings, model endpoints/credentials and per-model concurrency limits.
- `alerts`, `alert_reads`: system alerts such as failed source syncs or unreachable model endpoints, and read state.
- `audit_events`: append-only audit log recording who did what and when.

This group answers “who can see and change what”.

## 2. Sources, documents, chunks and full-text search

Main tables:

`sources`, `source_sync_runs`, `documents`, `document_versions`, `document_deletions`, `chunks`, `data_sources`, `kb_data_sources`, `google_drive_files`, `google_drive_flows`, `rss_full_content_entries`, `mapping_exploration_runs`

A source is how knowledge enters the system: uploads, API pushes, structured Statements pushes, custom HTTP pulls, RSS, GitHub, GitLab, Jira, Notion, WebDAV, object storage or Google Drive.

- `sources`: source kind, configuration, sync interval, last sync status/time, checkpoint and push token.
- `source_sync_runs`: history of each source synchronization.
- `documents`: document master rows with filename, MIME type, size, SHA-256, status, document time and version metadata.
- `document_versions`: historical document versions; earlier extracted knowledge keeps pointing at the version it came from.
- `document_deletions`: deletion/tombstone records so evidence and facts can be handled correctly.
- `chunks`: document chunks with text, heading, character offsets, origin (parser/OCR etc.), anchor and optional `embedding` vector. The current deployment has about ten thousand chunks.
- `data_sources`, `kb_data_sources`: mounted external databases/lakehouses used by chat querying and Ontology2SQL, linked to knowledge bases.
- `google_drive_files`, `google_drive_flows`: Google Drive file sync state and OAuth flows.
- `rss_full_content_entries`: RSS full-article hydration entries and retry state.
- `mapping_exploration_runs`: runs that explore external schemas and propose ontology mappings.

Original document bytes are not stored in PostgreSQL; they live under `data/files/`. The full-text index lives under `data/index/`.

## 3. Ontology: the vocabulary and rulebook of the graph

Main tables:

`entity_types`, `entity_type_parents`, `entity_type_disjoint`, `relation_types`, `relation_type_domains`, `relation_type_ranges`, `relation_type_qualifiers`, `phrase_bindings`, `type_bindings`, `type_refinement_pairs`, `concept_mappings`, `concept_mapping_revisions`, `ontology_imports`, `ontology_misses`, `ontology_proposals`, `ontology_defects`, `ontology_agent_reviews`, `ontology_regression_cases`, `competency_questions`

The ontology defines which entities, relations and type combinations are legal.

- `entity_types`: allowed entity types/classes such as disease, symptom, food, nutrient, assessment method.
- `entity_type_parents`: class inheritance/subclass relations.
- `entity_type_disjoint`: classes that cannot both apply to the same entity.
- `relation_types`: allowed relation types such as “has symptom”, “recommended for”, “contraindicated for”.
- `relation_type_domains`, `relation_type_ranges`: allowed subject and object entity types for each relation.
- `relation_type_qualifiers`: qualifier attributes declared on a relation and their definitions.
- `phrase_bindings`: decisions binding a phrase (such as “常见表现”) to a canonical relation; records whether the decision came from a person, agent, ontology or structured import, and import bindings are protected from model aligners.
- `type_bindings`: decisions binding an entity name, source or phrase to an entity type.
- `type_refinement_pairs`: candidate type refinement/retyping pairs.
- `concept_mappings`, `concept_mapping_revisions`: mappings from external tables, columns and SQL expressions to ontology concepts, including revision history.
- `ontology_imports`: imported OWL/RDFS/TTL ontologies.
- `ontology_misses`: ontology terms that extraction or mapping did not recognize, used to grow the ontology.
- `ontology_proposals`, `ontology_defects`, `ontology_agent_reviews`: ontology extension proposals, defect checks and agent review records.
- `ontology_regression_cases`: regression cases protecting ontology behavior.
- `competency_questions`: questions the ontology should be able to answer, used as acceptance criteria.

## 4. The core graph: entities, facts, evidence and qualifiers

Main tables:

`entities`, `facts`, `fact_evidence`, `statement_qualifiers`, `fact_qualifiers`, `typed_fact_sources`, `implied_fact_sources`, `time_mentions`, `fact_conflicts`, `fact_adoptions`, `pending_facts`, `rejected_facts`, `extraction_drops`, `entity_merges`, `entity_retypes`, `resolution_reviews`, `resolution_verdicts`, `phrase_readings`, `name_vectors`, `signature_vectors`

### `entities`: entities

Entities are the nodes: people, places, diseases, foods and concepts.

Typical columns:

- `id`, `kb_id`: entity ID and owning knowledge base
- `type_id`: entity type
- `canonical_name`: canonical name
- `attrs`: extra attributes
- `merged_into`: target entity when this entity was merged away
- `profile_embedding`, `profile_n`: entity profile vector and text count used to build it
- `disambiguator`: disambiguation hint for duplicate names
- `proposed_type`, `specific_type`, `type_source`, `type_resolved_at`: type proposal, refinement and resolution metadata
- `description`: entities without a proper name can exist as descriptions

The current example deployment has about 1,919 entities.

### `facts`: facts, the graph edges

Assertions, relations and attribute values all live in `facts`. It stores entity-to-entity edges as well as entity-to-literal attributes (numbers, text, dates, JSON).

Key columns:

- `subject_id`: subject entity (who/what)
- `predicate_id`: relation or attribute type (what relation)
- `object_id`: object entity (which entity it points to)
- `object_value`: literal value when the object is not an entity
- `layer`: fact layer
  - `open`: open statement preserving the document's words and phrase before full ontology normalization
  - `typed`: typed fact aligned to canonical ontology relations and types
- `phrase`: the phrase used by the source statement
- `from_statement_id`: which source statement produced a typed fact
- `valid_from`, `valid_to`: **world time** — when the statement held in the real world
- `valid_from_precision`, `valid_to_precision`: precision of world-time bounds (year, month, instant, etc.)
- `recorded_at`: **record time** — when the system learned the fact
- `invalidated_at`: when the record was marked invalid on the record axis
- `supersedes`: the older fact replaced by this correction, forming a version chain
- `confidence`: confidence score
- `derived_by_rule`: whether the fact came from a rule
- `implied`: whether it is an implied/derived fact
- `attested_from`, `attested_to`, `attested_by`: evidence attestation interval and source
- `end_after_period`: special end semantics for “after the period ended”
- `corrected_ends`: recorded end-time corrections

The current example deployment has about 37,620 facts.

### What bi-temporal means

The system records two timelines:

1. **World time**: when something was true in the real world, e.g. “was CEO in 2020”.
2. **Record time**: when the system learned, recorded or changed it, e.g. “entered on 2026-12-16, corrected on 2026-12-17”.

This lets the system answer:

- “Was he CEO in 2022?” by replaying world time
- “What did the system record last month?” by replaying record time
- “What facts were corrected, retracted or merged last week?” by reading changes on the record axis

### `fact_evidence`: evidence for facts

Why should a fact be trusted? Each evidence row links a fact to:

- `fact_id`: the supported fact
- `document_id`, `doc_version`: which document version
- `chunk_id`: which chunk
- `quote`: quoted text from the document
- `quote_start`, `quote_end`: character offsets in the chunk
- `attested_at`, `attested_by`: when and by whom the evidence was attested
- `proposed_predicate`: predicate proposed during extraction

The current example deployment has about 48,000 evidence rows.

### `statement_qualifiers` vs `fact_qualifiers`

Both store extra information, but for different layers:

- `statement_qualifiers`: role words and notes on statements/facts, such as source, review status, target population or relation category, optionally linked to a specific `chunk_id` and `entity_id`. With about 408,000 rows it is one of the largest tables, because evidence and context often expand much more than the edges themselves.
- `fact_qualifiers`: declared qualifier attributes attached to typed facts (like relation attributes), typed through `qualifier_type_id`. It is currently empty in the example data but fully supported in the schema.

### Sources and candidate records

- `typed_fact_sources`: one typed fact may be supported by multiple source statements; this table records the mapping.
- `implied_fact_sources`: derived facts record which rule, statement and entity produced them.
- `time_mentions`: time expressions in text (“last year”, “2020”, “last month”) and their positions/resolutions.
- `fact_conflicts`: conflicting temporal or content facts that need human adjudication.
- `fact_adoptions`: audit records of facts adopted, rewritten or rejected.
- `pending_facts`: candidate facts waiting for a human nod; they do not enter the graph automatically.
- `rejected_facts`: facts rejected by people, preventing repeated suggestions.
- `extraction_drops`: candidates dropped during extraction and the reason, for diagnostics.
- `entity_merges`: merge history with moved subject/object facts and undo metadata.
- `entity_retypes`: bulk retyping history.
- `resolution_reviews`, `resolution_verdicts`: entity-resolution review queue and cached model verdicts.
- `phrase_readings`: cached phrase readings used during implication-rule materialization.
- `name_vectors`, `signature_vectors`: vectors for name and phrase signatures used in similarity recall.

## 5. Business rules, ontology axioms and reasoning

Main tables:

`rules`, `attribute_rules`, `attribute_rule_conditions`, `attribute_rule_versions`, `implication_rules`, `derived_facts`, `fact_derivations`, `axiom_violations`

- `rules`: rules compiled from ontology axioms such as transitive, symmetric, inverse and sub-property rules.
- `attribute_rules`: user-created business rules, e.g. “foods with potassium ≥ 300 are tagged high-potassium”.
- `attribute_rule_conditions`: rule conditions (attribute, operator, threshold, group).
- `attribute_rule_versions`: historical versions of business rule definitions so old conclusions can still name the definition they used.
- `implication_rules`: rules inferred from phrase or ontology patterns.
- `derived_facts`: conclusions computed by rules, kept separate from asserted facts so “what people said” and “what the engine computed” never blur.
- `fact_derivations`: proof tree recording which premise facts and rules produced each conclusion.
- `axiom_violations`: contradictions or violations detected by ontology axioms.

The current example deployment has about 359 derived facts and 486 derivation links.

## 6. Structured dataset import

Main tables:

`dataset_imports`, `dataset_import_files`, `dataset_import_resources`, `dataset_import_issues`, `dataset_import_templates`, `dataset_import_record_map`

- `dataset_imports`: one import run with status, current stage, mapping hash, validation result, options and commit job ID.
- `dataset_import_files`: uploaded files with size, format, hash and status.
- `dataset_import_resources`: each workbook sheet or CSV/JSON resource with its role (ontology class/relation/attribute, entities, relation facts, attribute facts, business rules), column mappings, transforms and checkpoints.
- `dataset_import_issues`: preview/validation issues with file, sheet, row, column, severity, code and raw value.
- `dataset_import_templates`: saved column-mapping templates reused for matching headers.
- `dataset_import_record_map`: record keys and their target objects, used to skip identical re-imports, detect conflicts and resume failed runs from a batch boundary.

### Knowledge review and virtual profiles

- `dataset_import_fact_inputs` retains the origin of each imported fact. `knowledge_reviews` records review events by purpose and scope.
- `knowledge_snapshots` freezes the evidence for a release. `knowledge_rule_traces` records rule checks so reviewers can replay the reasoning.
- `virtual_profile_versions` and `virtual_profile_grants` separate profile history from permissions. Reports, review decisions and simulated deliveries are stored separately in `virtual_decision_reports`, `virtual_decision_reviews` and `virtual_decision_publications`. Virtual profiles are disabled by default.

## 7. Background jobs, review, chat and governance

Main tables:

`jobs`, `_sqlx_migrations`, `conversations`, `conversation_messages`, `agent_decisions`, `errata_runs`, `errata_actions`

- `jobs`: background job queue. Extraction, alignment, embedding, reasoning, import commits and source syncs are rows here, claimed by workers using database locks. **There is no separate message queue**; status, attempts and errors are in the table.
- `_sqlx_migrations`: which database migrations have been applied.
- `conversations`, `conversation_messages`: chat sessions and message history.
- `agent_decisions`: automated governance decisions.
- `errata_runs`, `errata_actions`: fact errata/correction runs and per-action reason, quote, proposal and status.

## 8. How the database enforces consistency

The database is not just passive storage; it has built-in guards:

- **309 indexes** accelerate common lookups by knowledge base, entity, relation, time and status. `facts` has partial indexes only over currently valid rows (`WHERE invalidated_at IS NULL`), keeping the index smaller and queries faster.
- **60 triggers** automatically enforce invariants on write, such as blocking cross-knowledge-base evidence references and protecting the audit ledger from modification.
- **Foreign keys** ensure facts point to real entities, rule conditions point to real attributes, and so on.
- **CHECK constraints** validate temporal ordering, enumeration values and other domain rules.
- **Unique constraints** protect record keys and namespace keys.
- **Transactions** make a multi-table operation — import commit, entity merge, adjudication — finish all-or-nothing, never leaving half-written graph state.

## 9. Graph traversal, vector search and full-text search

- **Graph traversal and ontology reasoning** use PostgreSQL recursive CTEs (`WITH RECURSIVE`) over `facts`, `entity_type_parents` and related tables to walk multiple hops, class ancestry, timelines and connected entities. Keeping edges, versions, evidence and permissions in one transactional database gives consistent security and bi-temporal semantics.
- **Vector search** stores embeddings in `chunks.embedding` and name-vector tables, indexed with pgvector HNSW for approximate nearest-neighbor lookup of document passages and entity names.
- **Full-text search** uses Tantivy under `data/index/`, with Chinese tokenization and BM25 ranking; results are fused with vector results using RRF (Reciprocal Rank Fusion).
- **Background jobs** are stored in `jobs` with kind, payload, status, attempts, run time and error; workers claim them and support retry/cancel.

## 10. Lifecycle of knowledge in the system

Importing a structured dataset through the UI, for example:

1. **Upload**: files are stored under `data/files/`, metadata in `dataset_import_files` and `dataset_imports`.
2. **Discover resources**: each JSON/CSV file or Excel sheet becomes a row in `dataset_import_resources`; validation issues go to `dataset_import_issues`.
3. **Map and preview**: the user picks roles and column mappings; preview validates read-only and reports diffs/issues without writing graph data; the mapping hash is stored in `dataset_imports.mapping_sha`.
4. **Commit**: a background `dataset_import_run` job is queued in `jobs` and executes fixed stages: plan check → ontology → type/phrase bindings → evidence documents/chunks/open statements → typed fact materialization → business rules → reasoning.
5. **Evidence**: each import creates a normal `statements` source; each record produces document rows/chunks, evidence goes into `fact_evidence`, qualifiers into `statement_qualifiers`, and record mappings into `dataset_import_record_map`.
6. **Query and reasoning**: graph reads join `entities`/`facts`; rule and axiom results go into `derived_facts`/`fact_derivations`; full-text and vector search use Tantivy and pgvector/HNSW.
7. **Audit**: key operations go into `audit_events`; job history stays in `jobs`.

## 11. Why not a standalone graph database

This design has explicit trade-offs:

- **Benefits**: simple deployment (one Rust service plus one PostgreSQL); strong transactional consistency across graph, evidence, permissions, jobs and audit; backup/restore is just PostgreSQL plus `data/`; no extra middleware to operate.
- **Costs**: complex multi-hop traversal and high-concurrency graph queries depend on PostgreSQL query plans, indexes and hardware instead of a native graph storage engine. Bi-temporal versions, evidence and qualifiers also grow data much faster than the edge count alone.
- **Evolution path**: production deployments can use a highly available PostgreSQL primary/replica cluster to improve availability and capacity. If deep traversal later becomes a bottleneck, Neo4j or NebulaGraph can be added as a **read-only traversal projection**, populated from PostgreSQL through outbox/jobs for currently valid relations, while evidence, history, rules and audit remain in PostgreSQL. This avoids the high cost of a full migration.

## 12. Inspecting tables and sizes

With database access, query PostgreSQL catalogs directly:

```sql
-- All application tables
SELECT tablename
FROM pg_tables
WHERE schemaname = 'public'
ORDER BY tablename;

-- Table sizes and estimated row counts
SELECT relname,
       pg_size_pretty(pg_total_relation_size(relid)) AS total_size,
       n_live_tup AS estimated_rows
FROM pg_stat_user_tables
ORDER BY pg_total_relation_size(relid) DESC;
```

The schema is defined by migration scripts in `migrations/`; the application rolls the database forward to the latest version on startup.
