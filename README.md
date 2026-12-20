<div align="center">

<img src="assets/banner.webp" alt="OntoNexus · 元图中枢 — 通用知识图谱与知识决策平台" width="1000">

# OntoNexus · 元图中枢

**通用知识图谱与知识决策平台**

[![官网](https://img.shields.io/badge/OFFICIAL-CALMBUILDER.GITHUB.IO%2FOntoNexus-4FD1C5?style=flat-square&labelColor=161B22&logo=githubpages&logoColor=FFFFFF)](https://calmbuilder.github.io/OntoNexus/)
[![Rust](https://img.shields.io/badge/Rust-stable-F74C00?style=flat-square&labelColor=161B22&logo=rust&logoColor=FFFFFF)](https://www.rust-lang.org)
[![Postgres](https://img.shields.io/badge/PostgreSQL-pgvector-4169E1?style=flat-square&labelColor=161B22&logo=postgresql&logoColor=FFFFFF)](https://www.postgresql.org)
[![Version](https://img.shields.io/badge/version-v0.2.1-0B1118?style=flat-square&labelColor=161B22)](#当前状态)
[![English](https://img.shields.io/badge/LANG-ENGLISH-DA3633?style=flat-square&labelColor=161B22)](README.en.md)

[快速开始](#快速开始) · [知识决策](#知识决策) · [场景示例](#场景示例) · [演示](#演示) · [功能](#功能亮点) · [架构](#架构) · [文档](#文档) · [升级](#当前状态)

</div>

**OntoNexus（元图中枢）** 把文档、表格和业务系统中的信息组织成有出处、带时间的知识图谱。你可以问「当时哪份条款有效」，也可以逐项检查「这个方案能否采用，还缺什么证据」。每项判断都能追溯到当时使用的知识和规则版本。

一个 Rust 服务加 PostgreSQL 即可部署，支持内网运行。界面默认中文，可在用户菜单切换成英文。

> **[v0.2.1 发布说明](https://github.com/CalmBuilder/OntoNexus/releases/tag/v0.2.1)** · 打开 **文档 → 案例演示**，用康养和风机样例复现规则推理、核对原始记录。本版还修复跨工作区跳转，并改进 `app.sh` 的自动升级。

## 快速开始

### 用 Docker Compose 启动

首次部署需要 Docker 和 Compose v2。在本地运行以下命令。

```bash
git clone https://github.com/CalmBuilder/OntoNexus.git
cd OntoNexus/docker
cp .env.example .env
# 首次启动前在 .env 中设置独立的 ONTONEXUS_DB_PASSWORD
docker compose --profile app up -d
```

打开 <http://localhost:1516> 注册。首位用户会成为系统管理员，系统会创建一个所有人可读的公共知识库。敏感资料请使用受限知识库。已有部署请先阅读[升级说明](#当前状态)，保留原有的 `.env`。

- **想先试试导入**，可以在结构化数据集导入向导下载[示例数据](examples/kangyang/README.md)，预览映射和校验结果后再提交。此流程无需模型。
- **想用自然语言问答**，先在 **管理 → 模型** 中配置对话和嵌入模型，再上传文档并等待处理完成。
- **想核对依据**，在知识库的 **审阅 → 总览 → 按用途审核知识** 中选择已完成的导入批次，或添加已关联到事实的文档，填写用途与适用范围，读取清单。

<details>
<summary>从源码构建 Docker 镜像或在本机开发</summary>

在 `docker/` 目录执行以下命令可从当前源码构建。

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml --profile app up -d --build
```

本机开发需要 Linux、Docker Compose v2、Python 3、Rust stable、Node.js 20+ 和 pnpm。在仓库根目录执行 `./app.sh` 即可启动，更新本地代码后再次执行同一命令。后端端口为 `1516`，开发界面为 <http://localhost:5173>。启动前请确认端口空闲，脚本会尝试结束当前用户占用这些端口的进程。

```bash
./app.sh              # 与 ./app.sh start 等价
./app.sh status       # 核对实际进程、前端、代理、后端和数据库迁移
./app.sh logs api
./app.sh restart api  # 仅重启后端，适用于修改运行配置后
./app.sh restart      # 重启全部组件
./app.sh stop         # 保留数据库卷
```

- **按需升级**。脚本检查本地源码、迁移、内置文档和后端程序。即使旧服务健康，程序有变化也会更新。编译期间旧服务继续运行。再次执行时，若版本和进程都已对齐，会保留运行中的服务。脚本不会拉取 Git 更新。
- **磁盘检查**。编译区预留 3 GiB。空间不足时，在 Linux 内存充足且 `/dev/shm` 可执行的情况下使用临时内存目录。也可用 `CARGO_TARGET_DIR` 指定编译目录。内置数据库复用容器里的 PostgreSQL 客户端，外部数据库需要本机安装匹配的 `psql`、`pg_dump` 和 `pg_restore`。
- **升级前备份**。已有库需要迁移或后端程序发生变化时，脚本先核对已执行的迁移和备份空间，暂停本机后端写入，再将数据库和数据目录保存到 `.app/backups/`。若另有写入进程，请先暂停它们。首次初始化空库无需备份。
- **恢复**。请单独保存 `data/secret.key` 或自定义密钥，以及环境配置。归档不含密钥。进入备份目录执行 `sha256sum -c <归档名>.sha256` 校验，再用 `ontonexus restore --from <归档路径> --target-data-dir <空目录> --dry-run` 在独立目标库试验恢复。若迁移失败，脚本会报错并保留备份，不自动覆盖数据库。

</details>

## 知识决策

| 环节 | 你可以做什么 | 事后可以核对什么 |
|---|---|---|
| 审核来源 | 按用途与适用范围审核原文、事实和规则，登记必查项 | 来源批次、文档版本、证据原句和复核理由 |
| 发布快照 | 检查来源冲突、必查项和批准状态，通过后在库内发布 | 当时采用的依据、后续更正与撤回、当前是否仍有效 |
| 预演规则 | 按日期检查规则版本，为每个候选分别设置支持、禁止和提示条件 | 哪条规则命中、哪项限制生效、还缺哪些读数 |
| 虚拟档案演练 | 按对象、用途和操作授权，分别由提交人和复核人完成演练 | 档案版本、字段换算、复核记录与模拟交付内容 |

### 配置与边界

Docker 部署使用 `docker/.env`，本机后端使用根目录 `.env`。修改后分别执行 `docker compose --profile app up -d` 或 `./app.sh restart api`。

| 配置项 | 默认值 | 作用 |
|---|---|---|
| `ONTONEXUS_DECISION_PREVIEW` | `true` | 启用规则预演与按日期查询 |
| `ONTONEXUS_VIRTUAL_PROFILES` | `false` | 在隔离测试库用合成数据开启「虚拟档案与决策」演练 |
| `ONTONEXUS_VIRTUAL_FIELD_LIMIT` | `64` | 新建模板与组合规则包的字段上限，可设为 1 至 64 |

虚拟档案演练使用模拟签署，交付内容仅包含通过复核的允许项。生产环境的真实个人档案流程保持关闭。详见[知识审核与验收范围](docs/design/knowledge-acceptance.md)。

## 场景示例

**同一台风机，为什么可以点检，却不能润滑？** 在这个合成案例中，风机运行了 5 个周期，每周期 30 分钟，共计 150 分钟。设备处于锁定状态，缺少振动读数。

| 候选操作 | 结果 | 判断依据 |
|---|---|---|
| 点检 | 允许 | 运行时长达到 120 分钟 |
| 润滑 | 排除 | 已达到 150 分钟，但锁定状态禁止润滑。这条限制只作用于润滑 |
| 振动检测 | 资料不足 | 振动读数缺失，系统保留缺失状态，等待补录 |

在已有规则和换算能力范围内，切换行业可以复用决策引擎，按需配置本体、知识、规则、档案字段和业务模板。对照[风机模板](examples/virtual-profiles/equipment.v1.json)和[康养模板](examples/virtual-profiles/care.v1.json)，可以看到字段名称、枚举和单位的差异。模板只定义字段，完整演练还需要审核并发布对应规则。

[风机验证记录与复跑步骤](docs/design/stage3-generic-verification.md)包含真实模型抽取、接口导入、三账号浏览器操作和数据库回读。模型负责提取候选条件，规则引擎负责计算，复核人确认交付范围。

打开站点的 **文档 → 案例演示**（`/docs/demos`），可直接下载[示例文件](examples/README.md)。用[康养数据](examples/kangyang/README.md)从营养标签查到原始含量，用[风机巡检台账](examples/fan-inspection/README.md)从工单查到班组和触发规则的读数。两份图谱分别建库，均可离线复现。

### 更多场景

| 场景 | 可以问什么 | 查阅资料 |
|---|---|---|
| 合同变更 | 指定日期的付款条款是什么，哪次修订使它生效？ | [合同语料](scripts/bench/corpora/contracts/README.md) |
| 人事记录 | 当时谁负责项目？系统何时得知变更？ | [时态问答评测](scripts/bench/README.md) |
| 智能体接入 | 能否按知识库授权查询实体、路径和变化，并由人确认写入提议？ | [MCP 指南](web/src/docs/mcp.zh.md) |
| 持续观测 | 如何从外部系统推送带时间戳的事实并保留历史？ | [推送契约](docs/decisions/0054-a-source-may-push-statements-in-the-open-contract.md) |

## 演示

[![登录与图谱总览，点击播放 MP4](assets/videos/01-login-and-graph.gif)](assets/videos/01-login-and-graph.mp4)

[登录与图谱总览](assets/videos/01-login-and-graph.mp4) · [实体检索与记录历史](assets/videos/02-entity-and-history.mp4) · [本体工作台与治理审阅](assets/videos/03-ontology-and-review.mp4)

## 功能亮点

### 知识与数据接入

- **多格式文档**：上传 PDF、DOCX、PPTX、XLSX、XLS、ODS、CSV、TSV、Markdown、HTML 或纯文本，自动识别历史编码。
- **结构化数据集导入**：通过导入向导上传 JSON、JSONL、CSV、TSV、XLSX、XLS 或 ODS 多文件/多工作表，映射并预览校验后提交，无需模型即可写入本体、实体、关系/属性事实与业务规则；导入页可下载由康养示例生成的模板数据（含可直接上传的 JSON/JSONL 数据包与 CSV/Excel 表头示例），示例数据见 [`examples/kangyang/`](examples/kangyang/)。
- **扫描件、图片与录音**：扫描件与图片可由 MinerU 服务或火山方舟视觉模型识别；录音由支持 `diarized_json` 的转写模型读取并标注说话人（视频文件暂不支持，请先提取音轨）。
- **定时数据源**：网页、RSS、GitHub、Jira、Notion、WebDAV 与 S3 兼容存储按计划同步；其余来源通过 API 接入。
- **混合检索与问答**：Tantivy 全文检索 + pgvector 向量检索，经 RRF 融合；回答流式输出并带可回到原文的引用。

### 本体、图谱与推理

内置 schema.org、W3C Org、PROV-O、FOAF、IOF Core 等本体包。双时态图谱分别记录事实何时成立、系统何时得知，更正时保留旧版本。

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
    Snapshot["按用途审核 · 知识快照"]
    Evaluate["候选规则预演 · 复核"]
    Profile["虚拟档案（可选）"]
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
  Graph --> Snapshot --> Evaluate --> Interface
  Profile --> Evaluate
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

- [结构化导入](docs/design/structured-import.md) · [知识审核与快照](docs/design/knowledge-acceptance.md) · [复核包](docs/design/review-package.md) · [风机演练](docs/design/stage3-generic-verification.md)

- [数据库与图谱存储](web/src/docs/storage.zh.md) · [MCP 指南](web/src/docs/mcp.zh.md) · [数据接入契约](web/src/docs/ingest.zh.md)
- [设计文档](docs/design/README.md) · [架构决策记录（ADR）](docs/decisions/README.md) · [康养示例数据集](examples/kangyang/README.md)
- [评测与基准说明](scripts/bench/README.md) · [公开测评语料](scripts/bench/corpora/README.md)
- [品牌与商标资产](assets/brand/README.md)
- [安全策略](SECURITY.zh-CN.md) · [贡献指南](CONTRIBUTING.zh-CN.md)

## 路线图

- [x] 按用途审核知识、冻结快照、按日期查询与回放
- [x] 分候选规则计算、字段模板和虚拟档案复核演练
- [ ] 用本体与规则检查智能体工具调用
- [ ] 扩展数据源连接器和大规模文档评测

## 当前状态

**v0.2.1** 从 v0.2.0 升级无需新增数据库迁移。从 v0.1.1 升级会执行迁移 `0128–0144`。迁移只向前执行。升级前请备份数据库和 `data/` 目录，保存原部署配置。Docker 用户请检查现有 `docker/.env` 中的 `ONTONEXUS_IMAGE`，旧配置会覆盖新版默认值。

在 `docker/` 目录将镜像固定到 `ghcr.io/calmbuilder/ontonexus:0.2.1` 后运行以下命令。首次启动时后端会自动执行迁移。

```bash
docker compose --profile app pull app
docker compose --profile app up -d
docker compose --profile app logs --tail 80 app
```

数据库口令只在首次初始化数据卷时写入。已有部署修改口令时须同步更新数据库角色。公网部署前请阅读[安全策略](SECURITY.zh-CN.md)。

## 社区与贡献

- 🐛 [Issues](https://github.com/CalmBuilder/OntoNexus/issues)：缺陷报告、设计问题与功能需求
- 🤝 [Contributing](CONTRIBUTING.zh-CN.md)：开发环境、提交前检查与 DCO 签名
- 💬 欢迎讨论使用场景、提出本体包需求与分享实践
