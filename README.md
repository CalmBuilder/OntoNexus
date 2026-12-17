<div align="center">

<img src="assets/banner.webp" alt="OntoNexus · 元图中枢 — 企业级本体驱动的可信知识图谱平台" width="1000">

# OntoNexus · 元图中枢

**企业级本体驱动的可信知识图谱平台**
Ontology-driven. Evidence-backed.

[![官网](https://img.shields.io/badge/OFFICIAL-CALMBUILDER.GITHUB.IO%2FOntoNexus-4FD1C5?style=flat-square&labelColor=161B22&logo=githubpages&logoColor=FFFFFF)](https://calmbuilder.github.io/OntoNexus/)
[![Rust](https://img.shields.io/badge/Rust-1.85%2B-F74C00?style=flat-square&labelColor=161B22&logo=rust&logoColor=FFFFFF)](https://www.rust-lang.org)
[![Postgres](https://img.shields.io/badge/PostgreSQL-pgvector-4169E1?style=flat-square&labelColor=161B22&logo=postgresql&logoColor=FFFFFF)](https://www.postgresql.org)
[![Version](https://img.shields.io/badge/version-v0.1.1-0B1118?style=flat-square&labelColor=161B22)](#当前状态)
[![English](https://img.shields.io/badge/LANG-ENGLISH-DA3633?style=flat-square&labelColor=161B22)](README.en.md)

[为什么 OntoNexus](#为什么-ontonexus) · [演示](#演示) · [功能亮点](#功能亮点) · [适用场景](#适用场景) · [快速开始](#快速开始) · [架构](#架构) · [评测与基准](#评测与基准) · [路线图](#路线图)

</div>

**OntoNexus（元图中枢）** 是 CalmBuilder Nexus 家族中的本体与知识图谱中枢：把**本体**、**双时态时间感知**与**证据溯源**放在系统底层。知识体系随传入语料持续演进，冲突检测、知识推理与智能决策都围绕同一套可编辑本体运行。

系统由一个 Rust 二进制与 Postgres 组成，支持离线部署——可以在自有硬件上建立企业知识基座、可信决策中枢与合规审计中枢。界面默认中文，可在用户菜单切换 English。

## 为什么 OntoNexus

- **本体驱动** —— 本体不是装饰性的分类表，而是知识抽取、关系约束、规则推理与冲突检测共同遵守的契约。内置 schema.org、W3C Org、PROV-O、FOAF、IOF Core 本体包，并支持在线编辑与版本化。
- **双时态图谱** —— 每条事实同时记录**世界时间**（何时成立）与**认知时间**（系统何时得知）。更正关闭旧版本并链向新版本，而不是覆盖历史；任意时刻的知识状态都可回放。
- **证据可信** —— 事实强制携带出处与证据引句；关系边可节点化并带属性；审核队列、Agent 自动裁决与只增不改的决策台账共同构成可审计的治理链路。
- **完整应用** —— 系统控制台、图谱浏览器、本体工作台、对话与 MCP Server 集成在同一个开箱即用的 Web 应用里，而不是一堆需要自行拼接的库。

## 演示

> 以下演示使用内置示例知识库，**界面默认中文**；右上角用户菜单可切换 English。点击画面可查看对应的 MP4 视频。

### 1. 登录与图谱总览

![登录与图谱总览演示](assets/videos/01-login-and-graph.gif)

[▶ 查看高清 MP4 视频](assets/videos/01-login-and-graph.mp4)

### 2. 实体检索与记录历史

![实体检索与记录历史演示](assets/videos/02-entity-and-history.gif)

[▶ 查看高清 MP4 视频](assets/videos/02-entity-and-history.mp4)

### 3. 本体工作台与治理审阅

![本体工作台与治理审阅演示](assets/videos/03-ontology-and-review.gif)

[▶ 查看高清 MP4 视频](assets/videos/03-ontology-and-review.mp4)

视频源文件位于 [`assets/videos/`](assets/videos/)：每个片段同时提供 `.mp4` 与 `.gif`（GIF 已压缩以保证 GitHub 内联加载）。

## 功能亮点

### 知识与数据接入

- **多格式文档**：上传 PDF、DOCX、PPTX、XLSX、XLS、ODS、CSV、TSV、Markdown、HTML 或纯文本，自动识别历史编码。
- **结构化数据集导入**：通过导入向导上传 JSON、JSONL、CSV、TSV、XLSX、XLS 或 ODS 多文件/多工作表，映射并预览校验后提交，无需模型即可写入本体、实体、关系/属性事实与业务规则；导入页可下载由康养示例生成的模板数据（含可直接上传的 JSON/JSONL 数据包与 CSV/Excel 表头示例），示例数据见 [`examples/kangyang/`](examples/kangyang/)。
- **扫描件、图片与录音**：扫描件与图片可由 MinerU 服务或火山方舟视觉模型识别；录音由支持 `diarized_json` 的转写模型读取并标注说话人（视频文件暂不支持，请先提取音轨）。
- **定时数据源**：网页、RSS、GitHub、Jira、Notion、WebDAV 与 S3 兼容存储按计划同步；其余来源通过 API 接入。
- **混合检索与问答**：Tantivy 全文检索 + pgvector 向量检索，经 RRF 融合；回答流式输出并带可回到原文的引用。

### 本体、图谱与推理

- **在线本体工作台**：类层次、关系、属性、互斥与公理图形化编辑；本体包即选即用，新术语随语料出现并进入确认流程。
- **语义抽取**：实体、关系与时间归一化；事实强制带证据引句；向量召回 + 本体召回 + LLM 裁决自动消歧，可追溯、可撤销。
- **实体消解与审核**：精确名称、向量相似度、模型裁决三级消解；低置信抽取、疑似重复与基数冲突进入人工审核队列，合并可撤销。
- **知识派生与推理**：本体公理编译为时态 Datalog 规则，前向链推导新事实，派生事实带来源、有效区间与置信度，支持完整推导路径回溯。
- **冲突检测**：识别时态冲突、自反/反对称/传递环/基数违规与本体自身缺陷，支持撤回、放宽公理或保留双方并由人确认。
- **决策台账**：确认或驳回事实、合并或回退实体、重建图谱等操作都会记录操作者、时间与对象快照；台账只增不改，记录比对象活得更久。

### 智能体与集成

- **Agent Harness 与 Agentic RAG**：内置智能体可检索文档、按任意日期读取实体事实或时间窗变化、查询挂载数据库，并支持多轮工具调用。
- **MCP Server**：每个知识库都暴露 MCP 接口，Claude Desktop、Cursor、Workbuddy 等框架可按细粒度令牌权限接入；写入请求需经人工确认。
- **Ontology2SQL**：挂载 Postgres、MySQL、ClickHouse、Trino（Iceberg / Delta Lake / Hive）、Databricks、Snowflake 等数据源，智能体提出表到本体的映射方案，由人确认后问数。
- **任意 OpenAI 兼容模型**：支持 DeepSeek、Qwen、GLM、Ollama、vLLM 等端点，支持本地部署与离线运行。

### 企业级与权限

- **多用户多知识库**：以知识库为单位的成员与角色（owner / admin / editor / viewer），公开库或邀请制受限库。
- **完整 Web 应用**：系统控制台、图谱浏览器、本体工作台、审核中心、数据映射与文档工作区一体化。
- **开源技术栈**：一个 Rust 服务 + 一个 Postgres（含 pgvector），全文索引内嵌，任务队列就是一张表，无额外中间件。
- **决策智能（开发中）**：决策记录、认知与决策过程回放、情景叠加推理。

## 适用场景

| 谁、什么问题 | 输入 | 问什么、得到什么 | 比检索 / RAG 多出来的能力 |
|---|---|---|---|
| **合同链**：法务或采购面对多次修订的主协议 | 协议与历次修订（PDF / Word） | *2024-03-15 适用的付款条款是什么，当事方是谁？* 返回当日生效条款、来源修订与原句 | 事实带成立时间与出处；后续修订关闭前一条而非覆盖。[合同语料](scripts/bench/corpora/contracts/README.md) |
| **谁在何时担任什么**：人事、财务、科研记录变更 | 公告、纪要、申报文件（带日期） | *2023 年 Q2 谁负责 X 项目？当时库里知道什么？* 分开给出当时任职者与当时认知 | 两根时间轴：事实何时成立、库何时得知；更正链回旧记录。[时态问答 bench](scripts/bench/README.md) |
| **读库的智能体**：使用 Claude Desktop / Cursor / 自建 Agent 的团队 | 已有知识库，通过限定到库的令牌接入 MCP | *某实体某日的事实；两个实体间的路径；上周变化了什么？* 返回带稳定标识与证据的结构化答案 | 读到的是带类型与日期的事实，不是段落；写入是待人工确认的提议。[MCP 指南](web/src/docs/mcp.md) |
| **系统观测**：机器人、监控、安全工具推送观测值 | 按抽取契约推送观测，带观测时间 | *该物体 08:05 在哪、现在在哪？* 那一刻成立的值及对应观测 | 系统与图之间没有模型；函数型属性在新观测到来时关闭旧值。[走通示例](docs/walkthrough.md) |

## 快速开始

环境要求：Docker（本地开发还需要 Rust 1.85+、Node 20+、pnpm）。

```bash
git clone https://github.com/CalmBuilder/OntoNexus.git
cd OntoNexus
cd docker
docker compose -f docker-compose.yml -f docker-compose.build.yml --profile app up -d --build
```

打开 <http://localhost:1516> 并注册。首个账户自动成为系统管理员，同时创建所有人可读的公共知识库。抽取业务文档前，请先在 **管理 → 模型** 配置 chat 与 embedding 模型端点。

> 数据库口令（`docker/.env` 中的 `ONTONEXUS_DB_PASSWORD`，默认 `ontonexus`）在数据卷首次初始化时写入。已运行的部署如需修改口令，要同步执行：`cd docker && docker compose exec db psql -U ontonexus -c "ALTER USER ontonexus PASSWORD '<新口令>'"`；或执行 `cd docker && docker compose --profile app down -v` 重建（会删除全部数据）。

### 本地开发

根目录的 `./app.sh` 首次启动时会构建 release 后端，并安装到 `.app/bin/ontonexus-server`。更新源码后直接重启即可。脚本在停掉旧服务前检查后端源码、迁移、内置文档和构建配置，有变更才重新构建。`./app.sh build` 也可以单独准备发布程序。Cargo 的 `target/` 可以在没有构建或测试任务使用时清理。数据库通过 `docker/` 下的 Compose 启动，首次启动会从 `docker/.env.example` 生成配置。本机前端由 Vite 开发服务提供。

```bash
./app.sh start       # 启动数据库、后端和前端
./app.sh restart api # 有后端变更时自动构建，只重启后端
./app.sh status      # 查看数据库、进程与健康检查
./app.sh logs api    # 持续查看日志：api、web、db、all
./app.sh restart     # 有后端变更时自动构建，再重启全部组件
./app.sh stop        # 停止后端、前端和数据库容器（数据卷保留）
```

默认监听 `0.0.0.0`：后端 `1516`，前端 `5173`，从宿主机访问 `http://<虚拟机IP>:5173`。后端监听地址可用 `ONTONEXUS_BIND_ADDR` 覆盖，前端可用 `ONTONEXUS_WEB_HOST` / `ONTONEXUS_WEB_PORT` 覆盖；数据库端口与口令在 `docker/.env` 中修改。Docker 组件也可以在 `docker/` 目录单独用 `docker compose up -d db` 管理。

`start` 遇到上次异常退出留下的受管孤儿进程（按工作目录与服务标记识别）会自动清理；后端或前端端口被当前用户的本地进程占用时，会先结束占用进程（先 TERM 后 KILL，拒绝处理系统/其他用户进程）再启动；记录中的进程仍在但健康检查失败时会自动重启该组件。`stop` 也会清理没有 PID 记录的受管遗留进程。

手动启动等价于：

```bash
# 1. 启动 Postgres（含 pgvector）
cd docker && docker compose up -d db && cd ..

# 2. 启动后端（:1516，启动时自动执行迁移）
cargo run -p ontonexus-server

# 3. 启动前端（:5173，/api 代理到后端，监听所有网卡）
cd web && pnpm install && pnpm dev -- --host 0.0.0.0
```

## 架构

```mermaid
flowchart LR
  subgraph Sources["知识来源"]
    Docs["文档 / 表格 / 录音 / 图片"]
    Connectors["网页 / RSS / GitHub / Jira / Notion / WebDAV / S3"]
    API["推送 API / MCP 写入提议"]
  end

  subgraph Server["ontonexus-server · 单一 Rust 二进制"]
    Ingest["解析 · 分块 · 哈希去重"]
    Search["Tantivy 全文 + pgvector 向量 + RRF"]
    Extract["语义抽取 · 实体消解 · 时间归一化"]
    Graph["双时态知识图谱"]
    Ontology["本体工作台 · 公理推理 · 冲突检测"]
    Review["审核队列 · Agent 裁决 · 决策台账"]
    Interface["Web 控制台 · Chat · MCP · Ontology2SQL"]
  end

  DB[("PostgreSQL + pgvector")]
  Files[("数据目录：原文 / 索引")]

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

## 评测与基准

仓库提供离线可复现的公开测评语料与基准脚本：

- **类型图公开测评语料**：OntoNexus 自建的 100 篇合成企业知识文档、668 条标注事实（626 同句 / 42 跨句）、126 个去重实体、20 类本体属性关系；离线校验一键通过。详见 [`scripts/bench/corpora/README.md`](scripts/bench/corpora/README.md)。

  ```bash
  node scripts/bench/validate-corpus.mjs --corpus redocred-100 --sample 2
  node scripts/bench/typed.mjs --corpus redocred-100 --label run1 --judge 200
  ```

- **更多测量台**：时态问答、实体消解、召回、治理、映射与能力问题等基准见 [`scripts/bench/README.md`](scripts/bench/README.md)。

## CalmBuilder Nexus 生态

- **SemaNexus** —— 面向结构化数据的通用语义层引擎，帮助智能体理解业务含义并问数
- **MemoraNexus** —— 企业级统一智能记忆引擎，帮助 AI 沉淀、召回与反思经验
- **TabulaNexus** —— 高保真表格解析与结构化入库引擎
- **Super-SAG** —— 企业级 AI 知识库，汇集资料、查找证据、引用问答并连接 Agent
- **OntoNexus · 元图中枢** —— 本体驱动的双时态可信知识图谱平台，承载事实、时间、证据与可信决策

## 文档

- [MCP 指南](web/src/docs/mcp.md) · [数据接入契约](web/src/docs/ingest.md)
- [设计文档](docs/design/README.md) · [架构决策记录（ADR）](docs/decisions/README.md) · [康养示例数据集](examples/kangyang/README.md)
- [评测与基准说明](scripts/bench/README.md) · [公开测评语料](scripts/bench/corpora/README.md)
- [品牌与商标资产](assets/brand/README.md)
- [安全策略](SECURITY.zh-CN.md) · [贡献指南](CONTRIBUTING.zh-CN.md)

## 路线图

- [ ] **决策推理**：约束计算与决策事后回放
- [ ] **业务规则**：由人编写、作用于实体属性事实的规则（阈值、类别集合），将实体归类为带前提的派生事实并保留规则与前提作为解释
- [ ] **执行校验层**：对 Agent 调用进行本体规则与符号逻辑校验
- [ ] **问数与映射数据湖仓支持**：Iceberg / Delta Lake 及 Databricks、Snowflake、MaxCompute 的映射探索与 Ontology2SQL
- [ ] **更多数据源**：飞书连接器
- [ ] **MCP 上的 Agent 记忆**：episodes 写入、retrieve 端点与 MCP Server
- [ ] **企业化**：OIDC SSO、备份恢复命令、10 万文档级性能基准

## 当前状态

OntoNexus 处于 **v0.1.1** 阶段。数据库 schema 会随版本演进，迁移只前滚、不提供回退。生产环境请使用 `ONTONEXUS_IMAGE` 固定具体版本，并在升级前备份数据库与 `data` 目录。

公网部署前请阅读 [SECURITY.zh-CN.md](SECURITY.zh-CN.md)。

## 社区与贡献

- 🐛 [Issues](https://github.com/CalmBuilder/OntoNexus/issues)：缺陷报告、设计问题与功能需求
- 🤝 [Contributing](CONTRIBUTING.zh-CN.md)：开发环境、提交前检查与 DCO 签名
- 💬 欢迎讨论使用场景、提出本体包需求与分享实践
