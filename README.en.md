<div align="center">

<img src="assets/banner.webp" alt="OntoNexus — Enterprise ontology-driven trusted knowledge graph platform" width="1000">

# OntoNexus

**The enterprise ontology-driven trusted knowledge graph platform**
Ontology-driven. Evidence-backed.

[![Website](https://img.shields.io/badge/WEBSITE-CALMBUILDER.GITHUB.IO%2FOntoNexus-4FD1C5?style=flat-square&labelColor=161B22&logo=githubpages&logoColor=FFFFFF)](https://calmbuilder.github.io/OntoNexus/)
[![Rust](https://img.shields.io/badge/Rust-1.85%2B-F74C00?style=flat-square&labelColor=161B22&logo=rust&logoColor=FFFFFF)](https://www.rust-lang.org)
[![Postgres](https://img.shields.io/badge/PostgreSQL-pgvector-4169E1?style=flat-square&labelColor=161B22&logo=postgresql&logoColor=FFFFFF)](https://www.postgresql.org)
[![Version](https://img.shields.io/badge/version-v0.1.1-0B1118?style=flat-square&labelColor=161B22)](#status)
[![中文](https://img.shields.io/badge/LANG-%E4%B8%AD%E6%96%87-DA3633?style=flat-square&labelColor=161B22)](README.md)

[Why OntoNexus](#why-ontonexus) · [Demos](#demos) · [Features](#features) · [Use cases](#use-cases) · [Quick start](#quick-start) · [Architecture](#architecture) · [Benchmarks](#benchmarks) · [Roadmap](#roadmap)

</div>

**OntoNexus (元图中枢)** is the ontology and knowledge-graph hub of the CalmBuilder Nexus family. It puts **ontology**, **bitemporal time awareness** and **evidence provenance** in the base layer, so the knowledge system evolves as material arrives and conflict detection, reasoning and decision making all run against the same editable ontology.

It deploys offline as one Rust binary and one Postgres. An organization can stand up a knowledge foundation, a decision core its agents can trust, and a compliance audit trail on hardware it controls. **The UI defaults to Chinese**; switch to English from the user menu.

## Why OntoNexus

- **Ontology-driven** — The ontology is not a decorative taxonomy: it is the contract shared by extraction, relation constraints, rule inference and conflict detection. Built-in packs include schema.org, W3C Org, PROV-O, FOAF and IOF Core, with an online workbench for editing and versioning.
- **Bitemporal graph** — Every fact records both **world time** (when it held) and **record time** (when the system learned it). Corrections close old versions and link to their replacements instead of overwriting history; the graph at any moment can be replayed.
- **Evidence-backed** — Facts carry provenance and evidence quotes; edges are reified and can hold attributes of their own. Review queues, agent adjudication and an append-only decision ledger form an auditable governance chain.
- **A complete application** — System console, graph browser, ontology workbench, chat and MCP server ship in one ready-to-use web application — not a pile of libraries to assemble yourself.

## Demos

> Recorded against the bundled sample knowledge base. **The interface defaults to Chinese**; English is available from the user menu. Click any preview to open the MP4 clip.

### 1. Login and graph overview

![Login and graph overview demo](assets/videos/01-login-and-graph.gif)

[▶ Watch the HD MP4](assets/videos/01-login-and-graph.mp4)

### 2. Entity search and record history

![Entity search and record history demo](assets/videos/02-entity-and-history.gif)

[▶ Watch the HD MP4](assets/videos/02-entity-and-history.mp4)

### 3. Ontology workbench and governance review

![Ontology workbench and governance review demo](assets/videos/03-ontology-and-review.gif)

[▶ Watch the HD MP4](assets/videos/03-ontology-and-review.mp4)

Source clips live in [`assets/videos/`](assets/videos/); each clip is available as both `.mp4` and `.gif` (GIFs are compressed for inline loading on GitHub).

## Features

### Knowledge and data ingestion

- **Multi-format documents**: upload PDF, DOCX, PPTX, XLSX, XLS, ODS, CSV, TSV, Markdown, HTML or plain text, with legacy encodings detected on the way in.
- **Structured dataset import**: upload multi-file JSON, JSONL, CSV, TSV, XLSX, XLS or ODS workbooks through the import wizard, map columns, preview validation and commit ontology, entities, relation/attribute facts and business rules without a model; the import page also offers a downloadable template generated from the Kangyang example (a ready-to-upload JSON/JSONL bundle plus CSV/Excel header samples); see the [Kangyang example dataset](examples/kangyang/).
- **Scans, images and recordings**: scans and images are read by a MinerU service or a Volcengine Ark vision model; recordings are transcribed with speaker labels by a `diarized_json` transcription model (video files are not read yet — extract the audio track first).
- **Scheduled sources**: web pages, RSS, GitHub, Jira, Notion, WebDAV and S3-compatible buckets sync on a schedule; everything else comes in through the API.
- **Hybrid search and chat**: Tantivy full-text plus pgvector embeddings fused with RRF; streamed answers carry inline citations that open the source passage.

### Ontology, graph and reasoning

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
- **Decision intelligence (in development)**: decision records, replay of understanding and decision course, and scenario-overlay reasoning.

## Use cases

| Who and what | Input | Question and answer | What the base adds over search / RAG |
|---|---|---|---|
| **A contract chain**: legal or procurement facing a master agreement amended several times | Agreement and amendments (PDF / Word) | *Which payment terms applied on 15 March 2024, and who were the parties?* The terms in force that day, the amendment and the original sentence | Facts carry when they held and where they came from; later amendments close earlier terms instead of overwriting them. [Contracts corpus](scripts/bench/corpora/contracts/README.md) |
| **Who held what, when**: HR, finance or research records that change | Announcements, minutes, filings with dates | *Who led project X in Q2 2023, and what did the base know then?* Holder for that period and what was believed at the time, reported separately | Two timelines: when something was true and when the base learned it; corrections link back to replaced records. [Temporal QA bench](scripts/bench/README.md) |
| **An agent that reads the base**: teams using Claude Desktop, Cursor or a custom agent | An existing base; a token scoped to that base over MCP | *Facts about an entity as of a date; the path between two things; what changed last week?* Structured answers with stable identifiers and evidence | Typed, dated facts rather than passages; writes are proposals awaiting human confirmation. [MCP guide](web/src/docs/mcp.md) |
| **Observations from a system**: robotics, monitoring or security tools pushing observations | One push per observation in the extraction contract, with observation time | *Where was this object at 08:05, and where is it now?* The value valid at that moment and the observation behind it | No model between the system and the graph; functional attributes close earlier values when a new observation arrives. [Walkthrough](docs/walkthrough.md) |

## Quick start

Requirements: Docker (local development also needs Rust 1.85+, Node 20+, pnpm).

```bash
git clone https://github.com/CalmBuilder/OntoNexus.git
cd OntoNexus
cd docker
docker compose -f docker-compose.yml -f docker-compose.build.yml --profile app up -d --build
```

Open <http://localhost:1516> and register. The first account automatically becomes the system administrator, and a public knowledge base readable by everyone is created at the same time. Before extracting business documents, configure chat and embedding model endpoints under **Administration → Models**.

> The database password (`ONTONEXUS_DB_PASSWORD` in `docker/.env`, default `ontonexus`) is applied when the data volume is first initialised. To change it on a running deployment, update the database as well: `cd docker && docker compose exec db psql -U ontonexus -c "ALTER USER ontonexus PASSWORD '<new password>'"`; or start over with `cd docker && docker compose --profile app down -v` (deletes all data).

### Local development

`./app.sh` at the repository root builds and installs the release backend at `.app/bin/ontonexus-server` on first start. Restart after changing the backend source. The script checks the source, migrations, bundled docs and build configuration, and rebuilds changed inputs before stopping the old service. Run `./app.sh build` to prepare the release binary separately. You can clean Cargo's `target/` when no build or test is using it. The database starts through Docker Compose under `docker/`, with the first start creating `docker/.env` from `docker/.env.example`. The local frontend uses the Vite dev server.

```bash
./app.sh start       # start database, backend and frontend
./app.sh restart api # rebuild if needed, then restart the backend only
./app.sh status      # show database, process and health status
./app.sh logs api    # follow logs: api, web, db or all
./app.sh restart     # rebuild the backend if needed, then restart all components
./app.sh stop        # stop backend, frontend and database container (volume kept)
```

Both services listen on `0.0.0.0` by default: backend `1516`, frontend `5173`. From the host open `http://<VM-IP>:5173`. Override the backend bind with `ONTONEXUS_BIND_ADDR` and the frontend with `ONTONEXUS_WEB_HOST` / `ONTONEXUS_WEB_PORT`; database port and password live in `docker/.env`. Docker components can also be managed directly with `docker compose up -d db` inside `docker/`.

When `start` finds managed orphan processes left by a previous crash (identified by checkout and service markers), it cleans them up automatically. If the backend or frontend port is held by a local process owned by the current user, it terminates that process (TERM first, then KILL; protected system processes and processes owned by other users are refused) before starting. A recorded process that is alive but fails its readiness check is restarted automatically. `stop` also cleans up managed leftovers without PID records.

Equivalent manual startup:

```bash
# 1. Postgres with pgvector
cd docker && docker compose up -d db && cd ..

# 2. Backend on :1516, runs migrations on startup
cargo run -p ontonexus-server

# 3. Frontend on :5173, proxying /api to the backend, on all interfaces
cd web && pnpm install && pnpm dev -- --host 0.0.0.0
```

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

- [MCP guide](web/src/docs/mcp.md) · [Ingestion contract](web/src/docs/ingest.md)
- [Design documents](docs/design/README.md) · [Architecture decision records (ADRs)](docs/decisions/README.md) · [Kangyang example dataset](examples/kangyang/README.md)
- [Benchmark guide](scripts/bench/README.md) · [Public benchmark corpus](scripts/bench/corpora/README.md)
- [Brand and trademark assets](assets/brand/README.md)
- [Security policy](SECURITY.md) · [Contributing](CONTRIBUTING.md)

## Roadmap

- [ ] **Decision reasoning**: constraint computation and replaying a decision after the fact
- [ ] **Business rules**: human-written rules over entity attribute facts (thresholds, category sets) that classify entities as derived facts with the rule and premises as explanation
- [ ] **Execution gate**: checking agent calls against ontology rules and symbolic logic
- [ ] **Lakehouse mappings and querying**: mapping exploration and Ontology2SQL over Iceberg / Delta Lake, Databricks, Snowflake and MaxCompute
- [ ] **More sources**: a Feishu connector
- [ ] **Agent memory over MCP**: episode writes, retrieve endpoint and MCP server
- [ ] **Enterprise**: OIDC SSO, backup and restore commands, benchmarks at 100k documents

## Status

OntoNexus is at **v0.1.1**. The database schema evolves between versions and migrations only roll forward with no rollback. Pin a specific version with `ONTONEXUS_IMAGE` in production, and back up the database along with the `data` directory before upgrading.

Please read [SECURITY.md](SECURITY.md) before exposing it to the public internet.

## Community and contributing

- 🐛 [Issues](https://github.com/CalmBuilder/OntoNexus/issues): bug reports, design questions and feature requests
- 🤝 [Contributing](CONTRIBUTING.md): local setup, pre-push checks and DCO sign-off
- 💬 Discussions, ontology pack requests and practical experience are welcome
