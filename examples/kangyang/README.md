# 康养轻量级知识图谱交付物（v2）

本目录位于 `examples/kangyang/`，是面向老年健康风险评估与个性化健康方案生成的康养知识图谱示例数据集，可直接作为 OntoNexus 结构化导入的示例输入。它基于 **OntoNexus** 双时态知识图谱平台构建并已导入运行中的图谱实例；v2 在 v1 基础上继续扩充并完成了无孤儿实体清洗、营养/评估深度关联、国家卫健委标准单独图谱建设与复用性治理。

## 核心结果

### 主图谱：康养轻量级知识图谱

- **14079 条中文康养知识原子**（≥5000 验收要求；v1 为 7300 条）
- **1378 个实体节点**，12 类实体实例，**22 类实际使用关系**（本体声明 14 类 / 24 类关系）
- **1 个连通分量**，**无孤立实体，实体最小度 ≥ 2**，平均度 19.45，中位数 10
- **重复知识率 0.00%**，**来源可追溯率 100%**，**无自环知识**，**无禁忌-推荐矛盾**
- **四类关系区分**：事实 6657、推荐 3547、因果 3679、统计关联 196
- 维生素 B12（57 度）、维生素 C（94 度）、叶酸（103 度）、老年综合评估（80 度）均已形成丰富的临床/功能关联，不再是孤儿实体
- USDA 食物-营养素关系 3971 条（全量核心非零营养素），覆盖 247 种食物、30 种营养素
- **OntoNexus 图谱**：1378 实体、14079 条类型化知识事实（另有 1378 条名称事实，合计 15457 条类型化事实），75 个短语签名全部绑定
- **12 个个性化健康方案测试场景**：209 条推荐，安全约束拦截 617 次候选关系，高危禁忌校验 12/12 通过

### 独立图谱：国家卫健委 2026 老年健康标准图谱

- **3280 条标准知识原子**，以 7 项 WS/T 标准为中心节点
- **541 个实体节点**，独立本体：15 类实体、21 类关系
- **1 个连通分量，最小度 2，0 孤立/单边实体**，平均度 12.00
- 重复知识率 0.00%，证据可追溯率 100%
- 已独立导入 OntoNexus 知识库「国家卫健委2026老年健康标准图谱」

## 数据来源

| 来源 | 版本 | 主图谱贡献 |
|---|---|---:|
| MedlinePlus Health Topics | XML 2026-12-15 | 6624 |
| HPO（Human Phenotype Ontology） | v2026-12-09 `hp.obo` | 1361 |
| USDA FoodData Central — Foundation Foods | 2026-10 CSV（2026-10-29） | 3971 |
| 国家卫健委 2026 老年健康行业标准 | 国卫通〔2026〕2 号，7 项 WS/T 标准 | 1359 |
| ClinicalTrials.gov | API v2 快照 2026-12-15 | 764 |

> 所有知识原子 `review_status = pending`，正式临床/健康管理使用前须经专业人员复核；国家卫健委标准正文下载站点当前网络访问返回 502，标准目录与标准号已核验，条文条目待正式文本逐条复核。详见 `DATASET_CARD.md` 与 `reports/技术方案.md`。

## 目录

```
examples/kangyang/
├── raw/                            原始数据快照与索引
├── dataset/                        主图谱数据集（v2）
│   ├── knowledge_atoms.jsonl       14079 条知识原子（主交付）
│   ├── knowledge_atoms.csv         验收平面表
│   ├── entities.json               1378 个实体
│   ├── ontology.json               主图谱本体
│   ├── stats.json                  统计与质量指标
│   ├── gnn_nodes.csv / gnn_edges.csv / causal_edges.jsonl
│   ├── ontonexus_export.ttl        主图谱 RDF 导出（21 MB）
│   └── manifest.json               文件 SHA-256 清单
├── nhc_standards/                  国家卫健委 2026 标准独立图谱
│   ├── README.md
│   ├── dataset/                    3280 条标准知识原子 + 独立本体 + manifest
│   └── ontonexus_import_state.json
├── ontology/kangyang-ontology.ttl
├── DATASET_CARD.md                 数据卡与复用说明
├── scripts/
│   ├── catalogs.py / profiles.py / enrichment.py / nhc_data.py
│   ├── build_dataset.py            v1 基础数据集生成
│   ├── expand_dataset.py           v2 深度扩充与无孤儿清洗
│   ├── build_nhc_standards_graph.py 标准独立图谱生成
│   ├── validate_dataset.py         44 项主数据集校验
│   ├── validate_nhc_standards.py   10 项标准图谱校验
│   ├── run_scenarios.py            12 个方案测试场景
│   ├── import_to_ontonexus.py      导入 OntoNexus 并物化类型化事实
│   ├── make_manifests.py           生成 manifest
│   └── start_ontonexus.sh          一键启动/停止/查看 OntoNexus
└── reports/
    ├── 技术方案.md
    ├── 验收报告.md
    ├── 多角色审核报告.md
    ├── 个性化健康方案测试场景.md
    ├── dataset_validation.json
    ├── nhc_standards_validation.json
    ├── scenarios_output.json
    ├── ontonexus_import_report.json
    └── nhc_standards_import_report.json
```

## 复现命令

```bash
# 1. 生成 v1 基础数据集（约几秒）
python3 examples/kangyang/scripts/build_dataset.py
# 2. v2 深度扩充（USDA 全量、营养素/评估/食物/标准扩展、无孤儿清洗）
python3 examples/kangyang/scripts/expand_dataset.py
# 3. 校验（主图谱应 44/44 通过）
python3 examples/kangyang/scripts/validate_dataset.py
# 4. 生成国家卫健委标准独立图谱并校验（10/10）
python3 examples/kangyang/scripts/build_nhc_standards_graph.py
python3 examples/kangyang/scripts/validate_nhc_standards.py
# 5. 生成方案测试场景
python3 examples/kangyang/scripts/run_scenarios.py
# 6. 生成数据清单
python3 examples/kangyang/scripts/make_manifests.py

# 6.5 配置模型后生成/验证页面问答与搜索演示数据集
python3 examples/kangyang/scripts/import_search_corpus.py
python3 examples/kangyang/scripts/validate_qa_search.py
python3 examples/kangyang/scripts/build_demo_cases.py

# 7. 导入 OntoNexus（需服务运行）
python3 examples/kangyang/scripts/import_to_ontonexus.py --batch-size 70
python3 examples/kangyang/scripts/import_to_ontonexus.py \
  --dataset examples/kangyang/nhc_standards/dataset/knowledge_atoms.jsonl \
  --ontology examples/kangyang/nhc_standards/dataset/ontology.json \
  --kb-name "国家卫健委2026老年健康标准图谱" \
  --state examples/kangyang/nhc_standards/ontonexus_import_state.json \
  --report examples/kangyang/reports/nhc_standards_import_report.json --batch-size 70
```

> **结构化导入（UI）**：日常导入数据集无需运行 Python 脚本。打开知识库 → **导入**，上传
> `ontology.json`、`entities.json`、`knowledge_atoms.jsonl`、`entity_attributes.jsonl`、
> `business_rules.json`，按向导校验预览并提交即可；导入页的「下载模板数据」也提供由本目录
> 数据生成的模板包（完整 JSON/JSONL 数据包与 CSV/Excel 表头示例）。脚本仍保留用于数据生成、
> 离线校验与旧版 CLI 参考。

## 构建一个新的图谱（含业务规则）

1. **创建知识库**：页面进入「我的知识库 → 新建知识库」，或直接让 `import_to_ontonexus.py` 按 `--kb-name` 自动创建。
2. **准备数据集**：`knowledge_atoms.jsonl`（知识原子）与 `ontology.json`（类、关系、属性；需要规则推理的属性在此声明 `kind=attribute`、`datatype`、`unit`、`domains`；需要本体公理推理的关系声明 `is_transitive` / `is_symmetric` 等）。可直接复用 `examples/kangyang/dataset/` 的格式。
3. **导入图谱**：

```bash
python3 examples/kangyang/scripts/import_to_ontonexus.py \
  --dataset path/to/knowledge_atoms.jsonl \
  --ontology path/to/ontology.json \
  --kb-name "新图谱名称" \
  --state path/to/new_import_state.json \
  --report path/to/new_import_report.json \
  --batch-size 70
```

4. **配置业务规则**（两种方式任选）：
   - **页面配置**：进入知识库 →「本体（Ontology）」→ 左侧底部「业务规则」→「新建规则」→ 选择适用类、条件属性/比较符/阈值、结论（属性/类别/关系）→ 保存后点「立刻跑一遍」。前提是本体里已有对应属性，且实体上有属性事实。
   - **脚本/数据集配置（推荐复用）**：准备 `business_rules.json`（属性定义 + 规则定义）与 `entity_attributes.jsonl`（实体属性事实），运行：

```bash
python3 examples/kangyang/scripts/import_business_rules.py \
  --dataset-dir path/to/dataset \
  --kb-name "新图谱名称" \
  --state path/to/new_business_rules_state.json
```

该脚本会创建属性本体、写入属性事实、创建业务规则、调用 `/inference/run` 物化结论并导出 `business_rule_conclusions.jsonl`。

5. **验证**：打开「本体 → 业务规则」查看规则定义、版本、命中数和每个命中实体的前提；或在问答中询问“知识图谱里配置了哪些业务规则？”，工具 `list_rules` / `rule_matches` / `entity_facts` 会返回规则条件、阈值、结论与触发前提。

## 已导入的 OntoNexus 实例

- 数据库容器：`ontonexus-kangyang-db`（PostgreSQL 17 + pgvector，`127.0.0.1:1517`）
- 监听地址：`0.0.0.0:1516`（宿主机访问 `http://192.168.124.229:1516`，本机 `http://127.0.0.1:1516`）
- 登录账号：`admin@kangyang.local` / `kangyang12345`
- 工作区：Default Workspace
- 知识库 1：**康养轻量级知识图谱**（ID `01a27a6c-ac4c-74d0-b596-b364904a9729`）
  - 1378 实体 / 14079 知识事实 / 1378 名称事实 / 202 个来源文档
- 知识库 2：**国家卫健委2026老年健康标准图谱**（ID `01a27c72-d382-7ed3-a2a2-9330a6b91ee9`）
  - 541 实体 / 3280 知识事实 / 541 名称事实 / 68 个来源文档
- 前端构建产物：`web/dist`（已构建，由后端托管）
- 数据目录：`examples/kangyang/ontonexus-state`
- 模型配置（阿里云百炼 OpenAI 兼容端点，密钥只保存在运行实例设置中，不写入文档）：
  - 对话模型：`deepseek-v4.1-flash-1214`（plain / streaming / tools 测试通过）
  - 向量模型：`text-embedding-v4`，1024 维（连通性测试通过）
  - 并发：`default_model_concurrency=4`，`text-embedding-v4` 专属 `max_concurrent=2`
- 可读检索语料：主图谱 83 篇、标准图谱 23 篇 Markdown（API 来源 `知识检索文档（不抽取图谱）`，不重复抽取图谱），已覆盖 14079 + 3280 条知识原子；两库可读语料文档全部 `ready`，向量索引已生成（主图谱 6815 chunks、标准图谱 3287 chunks 全部带向量；statements 来源按设计仅保留 BM25）。
- 图谱内基于规则的推理（两层）：
  - **本体公理规则**：将 `IS_A`（属于）声明为传递关系（`is_transitive=true` / `owl:TransitiveProperty`）；OntoNexus 规则引擎编译规则 `transitive of is_a` 并物化 **79 条派生事实**，问答工具以 `[rule: transitive of is_a]` 返回推导链（示例：记忆力下降 属于 认知功能障碍，且 认知功能障碍 属于 精神功能异常 ⇒ 记忆力下降 属于 精神功能异常）。
  - **业务规则（5 条，已落地到图谱与数据集）**：从 14079 条知识原子中抽取 5 类食物营养数值属性 **983 条**（覆盖 239 种食物），配置 5 条阈值型业务规则，物化 **280 条规则结论**（高钾食物提示 86、高钠食物提示 16、高蛋白食物标识 89、高膳食纤维食物标识 60、高钙食物标识 29）；数据集见 `examples/kangyang/dataset/entity_attributes.jsonl`、`business_rules.json`、`business_rules.md`、`business_rule_conclusions.jsonl`，离线校验 20/20 通过（`examples/kangyang/reports/business_rules_validation.json`）。
- 页面问答与搜索验证（`examples/kangyang/scripts/validate_qa_search.py`）：
  - 基于图谱问数问答 **21/21 通过**（主图谱 17 条 + 标准图谱 4 条），覆盖营养、风险评估、老年综合评估、运动康复、慢病管理、护理、WS/T 标准合规、本体规则推理与业务规则推理；每轮均调用图谱/检索工具并返回引用来源；
  - 搜索 **18/18 通过**（主图谱 14 条 + 标准图谱 4 条），全部 `vector_used=true`，返回可读知识段落及 BM25/向量排名；
  - 可直接照抄的截图数据集：`examples/kangyang/demo/qa_cases.md` + `qa_cases.json`、`examples/kangyang/demo/search_cases.md` + `search_cases.json`（每条的 `conversation_url` / `search_url` 可直达已验证结果页面）。

## 项目启动方式

### 方式一：一键脚本（推荐）

```bash
# 在项目根目录执行
./examples/kangyang/scripts/start_ontonexus.sh status   # 查看状态
./examples/kangyang/scripts/start_ontonexus.sh start    # 启动数据库容器 + OntoNexus 服务
# 宿主机访问 http://192.168.124.229:1516（本机 http://127.0.0.1:1516）
./examples/kangyang/scripts/start_ontonexus.sh stop     # 只停服务，数据库容器保留
```

脚本行为：
- 自动检查 `http://127.0.0.1:1516/api/v1/health`，已在运行则直接提示；默认监听 `0.0.0.0:1516`；
- 数据库容器 `ontonexus-kangyang-db` 不存在时尝试用本地镜像 `pgvector/pgvector:pg17` 创建；不存在时再 `docker pull`；
- 优先运行已编译二进制 `target/debug/ontonexus-server`，没有则执行 `cargo run -p ontonexus-server`；
- 启动日志写入 `examples/kangyang/logs/ontonexus-server.log`。

### 方式二：手动启动

```bash
# 1. 启动/创建数据库（127.0.0.1:1517）
docker start ontonexus-kangyang-db
# 首次没有容器时：
# docker run -d --name ontonexus-kangyang-db \
#   -e POSTGRES_USER=ontonexus -e POSTGRES_PASSWORD=ontonexus -e POSTGRES_DB=ontonexus \
#   -p 127.0.0.1:1517:5432 pgvector/pgvector:pg17

# 2. 启动后端（0.0.0.0:1516，自动跑迁移）
cd /path/to/OntoNexus
ONTONEXUS_DATABASE_URL=postgres://ontonexus:ontonexus@127.0.0.1:1517/ontonexus \
ONTONEXUS_DATA_DIR="$PWD/examples/kangyang/ontonexus-state" \
ONTONEXUS_WEB_DIST="$PWD/web/dist" \
ONTONEXUS_BIND_ADDR=0.0.0.0:1516 \
cargo run -p ontonexus-server

# 3. 如 web/dist 不存在，先构建前端：
cd web && corepack pnpm install --frozen-lockfile && corepack pnpm build && cd ..
# 前端开发模式（可选）：cd web && corepack pnpm dev
```

> 登录账号 `admin@kangyang.local / kangyang12345` 仅用于本地演示，公网部署前请修改密码、启用 HTTPS，并妥善备份 `examples/kangyang/ontonexus-state/`（不要提交其中 `secret.key`）。

常用 API：

- `GET /api/v1/kbs/{kb_id}/graph/overview`
- `GET /api/v1/kbs/{kb_id}/entities?q=高血压&exact=true`
- `GET /api/v1/kbs/{kb_id}/entities/{entity_id}`
- `POST /api/v1/kbs/{kb_id}/search`（body：`{"q":"高盐饮食会增加高血压"}`）
- `GET /api/v1/kbs/{kb_id}/export?format=turtle`
- MCP：`POST /api/v1/kbs/{kb_id}/mcp`
