<div align="center">

<img src="assets/banner.webp" alt="OntoNexus — Knowledge graphs and rule-based decision support" width="1000">

# OntoNexus

**A general-purpose platform for knowledge graphs and rule-based decisions**

[![Website](https://img.shields.io/badge/WEBSITE-CALMBUILDER.GITHUB.IO%2FOntoNexus-4FD1C5?style=flat-square&labelColor=161B22&logo=githubpages&logoColor=FFFFFF)](https://calmbuilder.github.io/OntoNexus/)
[![Rust](https://img.shields.io/badge/Rust-stable-F74C00?style=flat-square&labelColor=161B22&logo=rust&logoColor=FFFFFF)](https://www.rust-lang.org)
[![Postgres](https://img.shields.io/badge/PostgreSQL-pgvector-4169E1?style=flat-square&labelColor=161B22&logo=postgresql&logoColor=FFFFFF)](https://www.postgresql.org)
[![Version](https://img.shields.io/badge/version-v0.2.1-0B1118?style=flat-square&labelColor=161B22)](#status)
[![中文](https://img.shields.io/badge/LANG-%E4%B8%AD%E6%96%87-DA3633?style=flat-square&labelColor=161B22)](README.md)

[Quick start](#quick-start) · [Decisions](#knowledge-based-decisions) · [Example](#example) · [Demos](#demos) · [Features](#features) · [Architecture](#architecture) · [Docs](#documentation) · [Upgrade](#status)

</div>

**OntoNexus** turns documents, spreadsheets and business data into a knowledge graph with dates and source evidence. Ask which contract clause applied on a given day, or check which actions a set of rules allows and what evidence is missing. Each decision can be traced to the knowledge and rule versions used at the time.

Run one Rust service and PostgreSQL on your own network. The interface defaults to Chinese. Switch to English in the user menu.

> **[v0.2.1 release notes](https://github.com/CalmBuilder/OntoNexus/releases/tag/v0.2.1)** · Open **Docs → Case studies** to trace care and fan inspection results to their sources. This patch also fixes cross-workspace links and improves automatic upgrades with `app.sh`.

## Quick start

### Run with Docker Compose

For a new installation, use Docker and Compose v2.

```bash
git clone https://github.com/CalmBuilder/OntoNexus.git
cd OntoNexus/docker
cp .env.example .env
# Set a unique ONTONEXUS_DB_PASSWORD in .env before the first start
docker compose --profile app up -d
```

Register at <http://localhost:1516>. The first account becomes the system administrator. A public knowledge base is created that everyone can read. Use a restricted knowledge base for sensitive material. For existing installations, keep your `.env` and read the [upgrade notes](#status).

- **Try an import** by downloading the [example dataset](examples/kangyang/README.md) from the structured import wizard. Preview the mappings and validation results before submitting. This works without a model.
- **Ask questions** by configuring chat and embedding models under **Administration → Models**, then uploading a document and waiting for processing to finish.
- **Review the evidence** under **Review → Overview → Review knowledge by purpose**. Select a completed import or a document linked to facts, enter the purpose and scope, then load the entries.

<details>
<summary>Build a Docker image from source or develop locally</summary>

To build from the current checkout, run this in `docker/`.

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml --profile app up -d --build
```

Local development requires Linux, Docker Compose v2, Python 3, stable Rust, Node.js 20+ and pnpm. Run `./app.sh` from the repository root for the first start and again after updating your local checkout. The API listens on port `1516` and the development UI is at <http://localhost:5173>. Check the ports first. The script may stop processes that you own if they occupy these ports.

```bash
./app.sh              # equivalent to ./app.sh start
./app.sh status       # check processes, frontend, proxy, API and migrations
./app.sh logs api
./app.sh restart api  # restart only the API after changing runtime settings
./app.sh restart      # restart all components
./app.sh stop         # keep database volumes
```

- **Local updates**. The launcher checks source files, migrations, embedded manuals and the backend executable. It keeps the old service running during compilation, replaces an outdated process even if healthy and reuses current processes on repeat starts. It never pulls Git updates.
- **Capacity**. The build directory requires 3 GiB of free space. On Linux the launcher can use temporary storage in an executable `/dev/shm` when memory is sufficient. Set `CARGO_TARGET_DIR` to choose another location. The bundled database uses PostgreSQL clients in its container. External databases need compatible `psql`, `pg_dump` and `pg_restore` on the host.
- **Before upgrades**. For an existing database with pending migrations or a changed backend, the launcher checks the migration history and backup space, stops the local API and archives PostgreSQL and the data directory under `.app/backups/`. Pause any other writers first. A new empty database needs no backup.
- **Recovery**. Keep `data/secret.key` or your configured key and environment settings separately. The archive excludes the key. Run `sha256sum -c <archive-name>.sha256` in the backup directory. Point the CLI at a separate target database and check the restore plan with `ontonexus restore --from <archive-path> --target-data-dir <empty-directory> --dry-run`. If migration fails, the launcher reports the error and preserves the backup without overwriting the database.

</details>

## Knowledge-based decisions

| Step | What you do | What you can verify |
|---|---|---|
| Review sources | Check text, facts and rules for a purpose and scope. Specify mandatory checks. | Import batches, document versions, quotes and review reasons |
| Publish a snapshot | Check for conflicts, missing items and invalid approvals before publishing inside the knowledge base. | The original evidence, later corrections or withdrawals and current validity |
| Preview rules | Select a date and scope supporting rules, prohibitions and warnings to individual actions. | Which conditions matched, which restrictions applied and which values were missing |
| Rehearse with virtual profiles | Grant access by object, purpose and action. Use separate submitter and reviewer accounts. | Profile versions, unit conversions, review records and simulated delivery |

### Configuration and limits

Docker uses `docker/.env`. The local backend uses `.env` at the repository root. Apply changes with `docker compose --profile app up -d` or `./app.sh restart api`, respectively.

| Setting | Default | Effect |
|---|---|---|
| `ONTONEXUS_DECISION_PREVIEW` | `true` | Enable rule previews and date-specific lookup |
| `ONTONEXUS_VIRTUAL_PROFILES` | `false` | Enable virtual profile rehearsals on an isolated test database with synthetic data |
| `ONTONEXUS_VIRTUAL_FIELD_LIMIT` | `64` | Limit new templates and combined rule packages to 1–64 fields |

Virtual profiles use simulated sign-off. Only reviewed, allowed actions appear in the simulated delivery. Production use of real personal profiles remains disabled. See the [acceptance scope](docs/design/knowledge-acceptance.md).

## Example

**Why can a technician inspect a fan but not lubricate it?** In this synthetic example the fan has run for five 30-minute cycles, or 150 minutes. The fan is locked and no vibration reading is available.

| Action | Result | Evidence |
|---|---|---|
| Inspect | Allowed | Runtime meets the 120-minute threshold |
| Lubricate | Excluded | Runtime meets the 150-minute threshold, but the lock prohibits lubrication alone |
| Check vibration | Insufficient data | The missing measurement stays unknown until supplied |

For domains covered by the existing rule types and conversions, reuse the engine by configuring the ontology, knowledge, rules, profiles and templates. Compare the [equipment template](examples/virtual-profiles/equipment.v1.json) and the [care template](examples/virtual-profiles/care.v1.json) for field labels, enumerations and units. Templates define fields. A full run also needs reviewed, published rules.

The [verification report and reproduction steps](docs/design/stage3-generic-verification.md) cover live model extraction, API import, three accounts in Chromium and database checks. The model extracts candidate conditions, the rules evaluate them and a reviewer confirms what can be delivered.

Open **Docs → Case studies** (`/docs/demos`) to download the [examples](examples/README.md). Trace a food label to its nutrient data in the [care example](examples/kangyang/README.md), then follow a work order back to the readings and team in the [fan inspection example](examples/fan-inspection/README.md). Use a separate empty knowledge base for each exercise. Both work offline.

### Other use cases

| Scenario | What you can ask | Reference |
|---|---|---|
| Contract amendments | Which payment terms applied on a given day and which amendment introduced them? | [Contract corpus](scripts/bench/corpora/contracts/README.md) |
| Personnel records | Who led the project then? When did the system learn of the change? | [Temporal QA benchmarks](scripts/bench/README.md) |
| Agent integration | Can an agent read entities, paths and changes in one knowledge base and propose writes for review? | [MCP guide](web/src/docs/mcp.md) |
| Observations | How can an external system push timestamped statements and preserve history? | [Push contract](docs/decisions/0054-a-source-may-push-statements-in-the-open-contract.md) |

## Demos

[![Login and graph overview, click for MP4](assets/videos/01-login-and-graph.gif)](assets/videos/01-login-and-graph.mp4)

[Login and graph overview](assets/videos/01-login-and-graph.mp4) · [Entity search and history](assets/videos/02-entity-and-history.mp4) · [Ontology workbench and governance review](assets/videos/03-ontology-and-review.mp4)

## Features

### Knowledge and data ingestion

- **Multi-format documents**: upload PDF, DOCX, PPTX, XLSX, XLS, ODS, CSV, TSV, Markdown, HTML or plain text, with legacy encodings detected on the way in.
- **Structured dataset import**: upload multi-file JSON, JSONL, CSV, TSV, XLSX, XLS or ODS workbooks through the import wizard, map columns, preview validation and commit ontology, entities, relation/attribute facts and business rules without a model; the import page also offers a downloadable template generated from the Kangyang example (a ready-to-upload JSON/JSONL bundle plus CSV/Excel header samples); see the [Kangyang example dataset](examples/kangyang/).
- **Scans, images and recordings**: scans and images are read by a MinerU service or a Volcengine Ark vision model; recordings are transcribed with speaker labels by a `diarized_json` transcription model (video files are not read yet — extract the audio track first).
- **Scheduled sources**: web pages, RSS, GitHub, Jira, Notion, WebDAV and S3-compatible buckets sync on a schedule; everything else comes in through the API.
- **Hybrid search and chat**: Tantivy full-text plus pgvector embeddings fused with RRF; streamed answers carry inline citations that open the source passage.

### Ontology, graph and reasoning

Built-in ontology packs include schema.org, W3C Org, PROV-O, FOAF and IOF Core. The bitemporal graph tracks when each fact held and when the system learned it. Corrections preserve previous versions.

- **Online ontology workbench**: edit class hierarchies, relations, attributes, disjointness and axioms visually; ontology packs are ready at creation, and new terms surface for confirmation.
- **Semantic extraction**: entities, relations and temporal normalization; every fact carries an evidence quote; vector + ontology recall with LLM adjudication resolves ambiguity, traceable and reversible.
- **Entity resolution and review**: exact name/alias, embedding similarity and model adjudication in three stages; low-confidence extractions, suspected duplicates and cardinality conflicts go to a human review queue, with undoable merges.
- **Reasoning and derivation**: ontology axioms compile into temporal Datalog rules; forward chaining derives new facts with validity, confidence and full derivation paths.
- **Conflict detection**: detects temporal conflicts, self-loop/asymmetry/transitive-cycle/cardinality violations and ontology defects; retract, relax or keep both, with human confirmation.
- **Decision ledger**: confirming or rejecting facts, merging or reverting entities, rebuilding the graph — every action records who, when and a snapshot of the object. The ledger is append-only and outlives its objects.

### Agents and integration

- **Agent harness and agentic RAG**: the built-in agent searches documents, reads an entity's facts as of any date or changes in a window, queries mounted databases and runs multi-step tool calls.
- **MCP server**: every knowledge base is an MCP server with fine-grained token permissions, so Claude Desktop, Cursor, Workbuddy and custom agents can connect; writes stay proposals until a person confirms.
- **Ontology2SQL**: mount Postgres, MySQL, ClickHouse, Trino (Iceberg / Delta Lake / Hive), Databricks, Snowflake and more; the agent proposes table-to-ontology mappings for human confirmation, then answers questions over structured data.
- **Any OpenAI-compatible model**: works with DeepSeek, Qwen, GLM, Ollama, vLLM and other endpoints, including fully air-gapped deployments.

### Enterprise readiness

- **Multi-user and permissions**: per-knowledge-base members and roles (owner / admin / editor / viewer); open or invitation-only restricted bases.
- **One complete web app**: system console, graph browser, ontology workbench, review center, data mappings and library in one UI.
- **Lean stack**: one Rust service and one Postgres with pgvector; full-text index embedded and job queue is a table — no extra middleware.

## Architecture

```mermaid
flowchart LR
  subgraph Sources["Knowledge sources"]
    Docs["Documents / spreadsheets / recordings / images"]
    Connectors["Web / RSS / GitHub / Jira / Notion / WebDAV / S3"]
    API["Push API / MCP write proposals"]
  end

  subgraph Server["ontonexus-server · one Rust binary"]
    Ingest["Parse · chunk · hash dedupe"]
    Search["Tantivy full-text + pgvector + RRF"]
    Extract["Extraction · entity resolution · time normalization"]
    Graph["Bitemporal knowledge graph"]
    Ontology["Ontology workbench · axiom reasoning · conflict detection"]
    Review["Review queue · agent adjudication · decision ledger"]
    Snapshot["Purpose review · frozen snapshot"]
    Evaluate["Rule preview · review"]
    Profile["Virtual profile (optional)"]
    Interface["Web console · Chat · MCP · Ontology2SQL"]
  end

  DB[("PostgreSQL + pgvector")]
  Files[("Data dir: originals / index")]

  Docs --> Ingest
  Connectors --> Ingest
  API --> Ingest
  Ingest --> Search
  Ingest --> Extract --> Graph
  Graph --> Ontology
  Ontology --> Review
  Graph --> Snapshot --> Evaluate --> Interface
  Profile --> Evaluate
  Graph --> Interface
  Review --> Interface
  Server --> DB
  Server --> Files
```

## Benchmarks

The repository includes offline-reproducible public evaluation corpora and benchmark scripts:

- **Typed-graph public benchmark corpus**: 100 self-authored synthetic enterprise documents, 668 labeled facts (626 same-sentence / 42 cross-sentence), 126 unique entities and 20 ontology relation types; the offline validator passes out of the box. See [`scripts/bench/corpora/README.md`](scripts/bench/corpora/README.md).

  ```bash
  node scripts/bench/validate-corpus.mjs --corpus redocred-100 --sample 2
  node scripts/bench/typed.mjs --corpus redocred-100 --label run1 --judge 200
  ```

- **More evaluation harnesses**: temporal QA, entity resolution, recall, governance, mappings and competency questions in [`scripts/bench/README.md`](scripts/bench/README.md).

## The CalmBuilder Nexus family

- **SemaNexus** — Universal semantic layer for structured data; helps agents understand business meaning and query data
- **MemoraNexus** — Enterprise unified memory engine; helps AI retain, recall and reflect on experience
- **TabulaNexus** — High-fidelity spreadsheet parsing and structured ingestion engine
- **Super-SAG** — Enterprise AI knowledge base for gathering material, finding evidence, cited Q&A and connecting agents
- **OntoNexus** — Ontology-driven bitemporal trusted knowledge graph platform for facts, time, evidence and trustworthy decisions

## Documentation

- [Structured import](docs/design/structured-import.md) · [Knowledge review and snapshots](docs/design/knowledge-acceptance.md) · [Review packages](docs/design/review-package.md) · [Fan rehearsal](docs/design/stage3-generic-verification.md)

- [Database and graph storage](web/src/docs/storage.md) · [MCP guide](web/src/docs/mcp.md) · [Ingestion contract](web/src/docs/ingest.md)
- [Design documents](docs/design/README.md) · [Architecture decision records (ADRs)](docs/decisions/README.md) · [Kangyang example dataset](examples/kangyang/README.md)
- [Benchmark guide](scripts/bench/README.md) · [Public benchmark corpus](scripts/bench/corpora/README.md)
- [Brand and trademark assets](assets/brand/README.md)
- [Security policy](SECURITY.md) · [Contributing](CONTRIBUTING.md)

## Roadmap

- [x] Purpose-based review, frozen snapshots, date lookup and replay
- [x] Per-action rules, field templates and virtual profile rehearsals
- [ ] Check agent tool calls against ontology constraints and rules
- [ ] Expand connectors and large-scale document benchmarks

## Status

**v0.2.1** adds no database migrations over v0.2.0. Upgrading from v0.1.1 applies forward-only migrations `0128–0144`. Back up PostgreSQL and `data/` and keep your deployment configuration before upgrading. Existing `ONTONEXUS_IMAGE` settings in `docker/.env` override the new default.

Pin `ghcr.io/calmbuilder/ontonexus:0.2.1` and run the following in `docker/`. The backend applies migrations on startup.

```bash
docker compose --profile app pull app
docker compose --profile app up -d
docker compose --profile app logs --tail 80 app
```

The database password is applied when the volume is first initialized. Update the database role as well if you change it later. Read the [security policy](SECURITY.md) before exposing the service publicly.

## Community and contributing

- 🐛 [Issues](https://github.com/CalmBuilder/OntoNexus/issues): bug reports, design questions and feature requests
- 🤝 [Contributing](CONTRIBUTING.md): local setup, pre-push checks and DCO sign-off
- 💬 Discussions, ontology pack requests and practical experience are welcome
