# 数据库与知识图谱存储

OntoNexus 没有使用 Neo4j、NebulaGraph、JanusGraph 这类独立图数据库。知识图谱在**逻辑上是图模型**，物理上保存在一个 **PostgreSQL 数据库**中，并通过 **pgvector** 扩展提供向量检索。全文检索由内嵌的 **Tantivy** 负责，任务队列和审计账本也都在 PostgreSQL 里，不需要额外的 Redis、Kafka 或 Elasticsearch。

在全新的 PostgreSQL 17 数据库上，v0.2.0 执行 **131 个迁移脚本**，最新编号为 0144。public 模式有 **109 张表、309 个索引和 60 个非内部触发器**，统计包含 SQLx 迁移表及其索引。

整套部署只需要：

| 组成部分 | 存放位置 | 作用 |
|---|---|---|
| **PostgreSQL + pgvector** | Docker 容器或生产数据库集群 | 业务主库：账号、本体、实体、事实、证据、规则、文档元数据、任务、审计等 |
| **Tantivy 全文索引** | `data/index/` 本地目录 | 关键词全文检索，随应用启动加载 |
| **原始文件** | `data/files/` 本地目录 | 保存上传文档的原始内容，按哈希去重 |
| **凭据封印钥匙** | `data/secret.key` 或环境变量 | 加密模型密钥、来源令牌等敏感凭据；钥匙不存数据库 |
| **Rust 服务** | 单个 `ontonexus-server` 二进制 | 提供 API、前端静态资源、后台 worker、全文索引和定时任务 |

因此备份恢复的基本对象是 **PostgreSQL 数据库 + `data/` 目录**。

## 先理解几个词

| 专业词 | 通俗解释 |
|---|---|
| 表（Table） | 类似一张 Excel 表，每一行是一条记录 |
| 主键（Primary Key） | 每行记录的唯一编号，例如实体 ID、文档 ID、事实 ID |
| 外键（Foreign Key） | 一张表指向另一张表的编号，用来保证“引用的对象真的存在” |
| 索引（Index） | 类似书的目录，让数据库不用整表扫描就能找到数据 |
| 部分索引（Partial Index） | 只给满足条件的记录建目录，例如只给“当前有效”的事实建索引，体积更小、查询更快 |
| 事务（Transaction） | 一组修改要么全部成功，要么全部失败，避免只写一半 |
| 约束（Constraint） | 数据库自动检查的规则，例如字段不能为空、枚举值必须合法 |
| 触发器（Trigger） | 数据写入或修改时数据库自动执行的检查或动作，例如禁止跨知识库引用证据 |
| 双时态（Bi-temporal） | 同时记录“事情在现实世界什么时候成立”和“系统什么时候知道/修改了它” |
| 开放陈述（Open Statement） | 还没按本体标准化的原始说法，保留原文的用词 |
| 类型化事实（Typed Fact） | 已经按照本体统一关系、类型和方向后的标准事实 |
| 限定信息（Qualifier） | 附加在事实上的说明，例如来源、置信度、角色、适用人群 |
| 证据（Evidence） | 一条事实来自哪篇文档、哪个版本、哪个分块和哪句原文 |
| 物化（Materialize） | 提前把推导结果计算好并保存，查询时直接读取 |
| 向量（Embedding） | 把文字转换成数字坐标，用来按语义相似度检索 |
| HNSW | PostgreSQL pgvector 使用的近似最近邻索引，加速高维向量查找 |
| 全文索引 | 类似搜索引擎的倒排目录，按关键词找文档 |
| 递归 CTE | PostgreSQL 的 `WITH RECURSIVE` 查询，可以沿着关系递归查找多跳路径 |
| 迁移脚本 | 数据库结构升级脚本，按编号只向前执行 |

## 一、账号、组织、知识库和权限

主要表：

`organizations`、`workspaces`、`knowledge_bases`、`users`、`memberships`、`kb_members`、`personal_tokens`、`oidc_identities`、`oidc_flows`、`oidc_exchanges`、`data_source_grants`、`deployment_settings`、`llm_settings`、`model_concurrency`、`alerts`、`alert_reads`、`audit_events`

用大白话讲：

- `organizations`：组织/公司租户，最外层隔离单位。
- `workspaces`：工作空间，组织下的协作空间。
- `knowledge_bases`：知识库。每个知识图谱对应一个知识库；当前示例库中有「康养轻量级知识图谱」和「国家卫健委2026老年健康标准图谱」两个库。
- `users`：登录账号，包含密码哈希、显示名、管理员标志、停用状态等。
- `memberships`、`kb_members`：用户属于哪个组织，以及在知识库里是只读、编辑还是所有者。
- `personal_tokens`：个人访问令牌（PAT），用于 API、MCP 和自动化脚本；令牌可以限定权限范围和知识库范围。
- `oidc_identities`、`oidc_flows`、`oidc_exchanges`：单点登录（SSO）身份绑定、登录临时流程、一次性身份令牌交换记录。
- `data_source_grants`：外部数据源的访问授权。
- `deployment_settings`、`llm_settings`、`model_concurrency`：全局部署设置、模型端点/密钥配置、每个模型的并发限制。
- `alerts`、`alert_reads`：系统告警和已读状态，例如来源同步失败、模型端点不可达。
- `audit_events`：审计日志，记录谁在什么时候做了什么。审计表设计为只追加、不原地修改，便于事后追责。

这一组决定了“谁能看到什么、谁能修改什么”。

## 二、文档、来源、分块和全文索引

主要表：

`sources`、`source_sync_runs`、`documents`、`document_versions`、`document_deletions`、`chunks`、`data_sources`、`kb_data_sources`、`google_drive_files`、`google_drive_flows`、`rss_full_content_entries`、`mapping_exploration_runs`

把知识带进系统的入口叫来源（Source）。来源可以是手动上传、API 推送、Statements 结构化推送、自定义 HTTP 拉取、RSS、GitHub、GitLab、Jira、Notion、WebDAV、对象存储或 Google Drive。

- `sources`：每个来源的类型、配置、同步周期、最后同步时间/状态、同步检查点和推送令牌。
- `source_sync_runs`：每次同步的历史记录。
- `documents`：文档主表，记录文件名、MIME 类型、大小、SHA-256、状态、文档时间、版本信息等。
- `document_versions`：文档历史版本。同一文档内容更新时，旧版本继续保留，已抽取旧知识仍然能指回当时的版本。
- `document_deletions`：文档删除/墓碑记录，用来正确处理依赖它的证据和事实。
- `chunks`：文档切分后的文本块。每个分块保存正文、标题、字符起止位置、来源（解析器/OCR 等）、锚点以及可选的 `embedding` 向量。当前库约有 1 万个分块。
- `data_sources`、`kb_data_sources`：挂载的外部数据库/数据湖数据源（问数和 Ontology2SQL 使用），以及它们和知识库的关联。
- `google_drive_files`、`google_drive_flows`：Google Drive 文件同步状态和 OAuth 授权流程。
- `rss_full_content_entries`：RSS 全文抓取条目及重试状态。
- `mapping_exploration_runs`：自动探索外部库表并建议本体映射的运行记录。

文档原文文件不放在数据库里，而在 `data/files/` 目录；全文搜索索引在 `data/index/` 目录。

## 三、本体：图谱的“概念字典和规则字典”

主要表：

`entity_types`、`entity_type_parents`、`entity_type_disjoint`、`relation_types`、`relation_type_domains`、`relation_type_ranges`、`relation_type_qualifiers`、`phrase_bindings`、`type_bindings`、`type_refinement_pairs`、`concept_mappings`、`concept_mapping_revisions`、`ontology_imports`、`ontology_misses`、`ontology_proposals`、`ontology_defects`、`ontology_agent_reviews`、`ontology_regression_cases`、`competency_questions`

本体决定了“什么实体、什么关系、什么类型组合是合法的”。

- `entity_types`：实体类型/类，例如疾病、症状、食物、营养素、评估方法。
- `entity_type_parents`：类型之间的上下级关系（继承关系，例如“老年慢性病”属于“疾病”）。
- `entity_type_disjoint`：互斥类型声明，一个实体不能同时属于两个互斥类型。
- `relation_types`：允许的关系类型，例如“常见表现”“推荐用于”“存在禁忌”。
- `relation_type_domains`、`relation_type_ranges`：每条关系的主语和宾语分别允许是什么实体类型。
- `relation_type_qualifiers`：关系本身允许携带哪些限定属性及其定义。
- `phrase_bindings`：短语到标准关系的绑定决策，例如把原文的“常见表现”绑定到 `HAS_SYMPTOM`；记录是谁/什么方式做出的决定（人、Agent、本体、结构化导入），导入产生的绑定不会被模型对齐覆盖。
- `type_bindings`：把实体名称、来源或短语绑定到某个实体类型的决策记录。
- `type_refinement_pairs`：类型细分/改判的候选关系记录。
- `concept_mappings`、`concept_mapping_revisions`：外部数据表、字段、SQL 表达式映射到本体概念的记录，以及历史修订。
- `ontology_imports`：导入 OWL/RDFS/TTL 等本体的记录。
- `ontology_misses`：抽取或映射时没有识别出来的本体词条，用于后续扩充本体。
- `ontology_proposals`、`ontology_defects`、`ontology_agent_reviews`：本体扩展建议、缺陷检查结果、Agent 审核记录。
- `ontology_regression_cases`：本体回归测试用例，防止后续修改破坏已有约束。
- `competency_questions`：能力问题，即“这个本体应该能回答哪些业务问题”的验收清单。

## 四、核心图谱：实体、事实、证据和限定信息

主要表：

`entities`、`facts`、`fact_evidence`、`statement_qualifiers`、`fact_qualifiers`、`typed_fact_sources`、`implied_fact_sources`、`time_mentions`、`fact_conflicts`、`fact_adoptions`、`pending_facts`、`rejected_facts`、`extraction_drops`、`entity_merges`、`entity_retypes`、`resolution_reviews`、`resolution_verdicts`、`phrase_readings`、`name_vectors`、`signature_vectors`

这一组就是知识图谱的核心存储。

### `entities`：实体

保存“人、地点、疾病、食物、概念”等节点。

典型字段：

- `id`、`kb_id`：实体 ID 和所属知识库
- `type_id`：实体类型
- `canonical_name`：规范名称
- `attrs`：附加属性
- `merged_into`：如果被合并到另一个实体，指向目标实体
- `profile_embedding`、`profile_n`：实体画像向量和参与向量计算的文本数量
- `disambiguator`：同名实体区分信息
- `proposed_type`、`specific_type`、`type_source`、`type_resolved_at`：类型建议、细分类型和类型判定来源
- `description`：没有专名的事物也可以作为实体存在，用描述表示

当前示例库中约有 1919 个实体。

### `facts`：事实表，也是图谱里的“边”

一条断言、一个关系、一条属性值都保存在 `facts` 中。它既保存实体到实体的边，也保存实体到数字/文本/日期等字面值的属性。

关键字段：

- `subject_id`：主语实体（谁/什么）
- `predicate_id`：关系或属性类型（是什么关系）
- `object_id`：宾语实体（指向哪个实体）
- `object_value`：当宾语不是实体而是值（数字、文本、日期、JSON）时保存值
- `layer`：事实层级
  - `open`：开放陈述，保留原文的说法和短语，尚未完全按本体标准化
  - `typed`：类型化事实，已经对齐到本体关系和类型
- `phrase`：开放陈述里原文使用的短语
- `from_statement_id`：类型化事实来自哪条原始陈述
- `valid_from`、`valid_to`：**世界时间**，即这件事在现实世界中何时成立
- `valid_from_precision`、`valid_to_precision`：世界时间的精度（例如只知道年份、月份或具体时刻）
- `recorded_at`：**记录时间**，系统什么时候知道这件事
- `invalidated_at`：记录时间轴上什么时候被标记为失效
- `supersedes`：这条事实取代了哪条旧事实，形成修正链
- `confidence`：置信度
- `derived_by_rule`：是否由规则推导
- `implied`：是否属于隐含/推导事实
- `attested_from`、`attested_to`、`attested_by`：证据支持的时间范围及来源
- `end_after_period`：原文说“某时段之后结束”时使用的特殊结束语义
- `corrected_ends`：修正过的结束时间记录

当前示例库中约有 37620 条事实。

### 双时态是什么

系统同时记录两条时间线：

1. **世界时间**：事情在现实世界中什么时候成立。例如“2020 年担任 CEO”。
2. **记录时间**：系统什么时候知道、记录或修改这件事。例如“2026-12-16 录入，2026-12-17 修正”。

因此可以分别回答：

- “2022 年他是 CEO 吗？”（按世界时间回放）
- “上个月系统里怎么记录这件事的？”（按记录时间回放）
- “哪些事实在上周被修正、撤回或合并了？”（查看记录时间窗口内的变化）

### `fact_evidence`：事实证据

它回答“为什么相信这条事实”。

每条证据把事实关联到：

- `fact_id`：被支持的事实
- `document_id`、`doc_version`：来自哪篇文档的哪个版本
- `chunk_id`：来自哪个文本分块
- `quote`：原文引用
- `quote_start`、`quote_end`：引用在分块中的字符起止位置
- `attested_at`、`attested_by`：证据被采信的时间和来源
- `proposed_predicate`：抽取时建议的谓词，便于追溯

当前示例库中约有 4.8 万条证据记录。

### `statement_qualifiers` 与 `fact_qualifiers`

这两张表都保存附加说明，但服务对象不同：

- `statement_qualifiers`：挂在陈述/事实上的角色词和说明，例如来源、审核状态、适用人群、关系类别等；每条还可以关联到具体 `chunk_id` 和 `entity_id`。当前约有 40.8 万行，是数据量最大的表之一，说明证据和附加上下文往往比“边”本身膨胀得更多。
- `fact_qualifiers`：挂在类型化事实上的、由本体声明允许的限定属性（类似关系自带属性），按 `qualifier_type_id` 定义。当前示例数据中为空，但结构已支持。

### 来源对应与候选记录

- `typed_fact_sources`：一条类型化事实可能由多条原始陈述共同支持；这张表记录事实与来源陈述/文档的对应关系。
- `implied_fact_sources`：规则推导出来的事实，记录来自哪条规则、哪条陈述、哪个实体。
- `time_mentions`：原文中出现的时间词（“去年”“2020 年”“上个月”等）及其在文本中的位置和解析结果。
- `fact_conflicts`：时态或内容冲突、需要人工裁决的事实对。
- `fact_adoptions`：事实被采纳、改写或拒绝的审计记录。
- `pending_facts`：等待人工确认的候选事实，不会自动进入正式图谱。
- `rejected_facts`：被人拒绝过的事实，避免系统反复建议同一内容。
- `extraction_drops`：抽取阶段被丢弃的候选项及原因，用于诊断。
- `entity_merges`：实体合并历史，记录合并前后移动了多少条主语/宾语事实以及能否回滚。
- `entity_retypes`：批量类型改判记录。
- `resolution_reviews`、`resolution_verdicts`：实体消歧和合并的审核队列、模型裁决缓存。
- `phrase_readings`：短语解释缓存，供蕴含规则物化使用。
- `name_vectors`、`signature_vectors`：名称和短语签名的向量索引数据，用于相似名称召回。

## 五、业务规则、本体公理和推理

主要表：

`rules`、`attribute_rules`、`attribute_rule_conditions`、`attribute_rule_versions`、`implication_rules`、`derived_facts`、`fact_derivations`、`axiom_violations`

- `rules`：由本体公理编译出来的规则，例如传递关系、对称关系、逆关系、子属性规则。
- `attribute_rules`：用户在界面里创建的业务规则，例如“钾含量 ≥ 300 的食物标记为高钾食物”。
- `attribute_rule_conditions`：业务规则的条件列表（字段、比较符、阈值、分组）。
- `attribute_rule_versions`：规则定义的历史版本，保证旧结论还能说明当时依据的规则版本。
- `implication_rules`：从短语模式或本体模式中归纳出来的蕴含规则。
- `derived_facts`：规则推导出来的结论。它和普通断言事实分开存放，避免把“人说的”和“算出来的”混在一起。
- `fact_derivations`：推导证明树，记录每条推导事实由哪些前提事实和规则得出，支持解释“为什么得出这个结论”。
- `axiom_violations`：本体公理检查发现的矛盾或违规记录。

当前示例库中有约 359 条推导事实和 486 条证明关系记录。

## 六、结构化数据集导入

主要表：

`dataset_imports`、`dataset_import_files`、`dataset_import_resources`、`dataset_import_issues`、`dataset_import_templates`、`dataset_import_record_map`

- `dataset_imports`：一次导入运行的主记录，保存状态、当前阶段、映射哈希、校验结果、选项和提交任务 ID。
- `dataset_import_files`：这次运行上传了哪些文件，文件大小、格式、哈希和状态。
- `dataset_import_resources`：每个工作簿工作表或 CSV/JSON 资源被指派成什么角色（本体类、关系、属性、实体、关系事实、属性事实、业务规则），以及对应的列映射、转换和检查点。
- `dataset_import_issues`：预览和校验发现的问题，包含文件、工作表、行号、列名、级别、错误码和原始值。
- `dataset_import_templates`：保存的列映射模板，供表头相同的后续文件复用。
- `dataset_import_record_map`：导入过的记录键与目标对象之间的对应关系，用于重复导入时跳过相同记录、检测内容冲突，并支持失败后从批次边界继续。

### 知识审核与虚拟档案

- `dataset_import_fact_inputs` 逐条保留导入事实的来源。`knowledge_reviews` 记录按用途和范围作出的审核决定。
- `knowledge_snapshots` 冻结发布时采用的依据。`knowledge_rule_traces` 保存规则检查结果，供事后回放。
- `virtual_profile_versions` 与 `virtual_profile_grants` 分开保存档案版本和授权。演练报告、复核结果和模拟交付分别存入 `virtual_decision_reports`、`virtual_decision_reviews` 与 `virtual_decision_publications`。虚拟档案默认关闭。

## 七、后台任务、审核、对话和治理

主要表：

`jobs`、`_sqlx_migrations`、`conversations`、`conversation_messages`、`agent_decisions`、`errata_runs`、`errata_actions`

- `jobs`：后台任务队列。文档抽取、对齐、向量化、规则推理、导入提交、来源同步等任务都以一行记录在这里，由 worker 通过数据库锁领取执行。**没有额外的消息队列中间件**；任务状态、重试次数、错误信息都在表里。
- `_sqlx_migrations`：已经执行过哪些数据库迁移脚本，防止重复执行或遗漏。
- `conversations`、`conversation_messages`：问答会话和消息历史。
- `agent_decisions`：治理 Agent 的自动裁决记录。
- `errata_runs`、`errata_actions`：事实勘误/纠错运行及每个操作的动作、理由、原文引用和处理状态。

## 八、数据库层如何保证一致性

数据库不只是被动存数据，它有一套内置的“门卫”：

- **309 个索引**：加速按知识库、实体、关系、时间、状态等常用条件查找。例如 `facts` 上有只针对当前有效事实的部分索引（`WHERE invalidated_at IS NULL`），索引更小、查询更快。
- **60 个触发器**：在写入时自动检查跨知识库引用、保护审计账本不被修改、维护证据和时间约束等。例如禁止一条事实引用另一个知识库的实体或分块。
- **外键（Foreign Key）**：例如事实的主语、宾语必须指向 `entities` 中的真实实体；规则条件必须引用真实属性。
- **CHECK 约束**：例如时间起止顺序必须合法、双时态精度必须是允许的枚举、来源类型必须是合法值。
- **唯一约束**：例如同一次导入内记录键唯一、同一知识库中实体类型/关系键不能重复。
- **事务（Transaction）**：一次导入提交、一次实体合并、一次裁决通常会同时修改本体、实体、事实、证据、规则、审计和任务状态，全部在一个事务或受控的批次事务中完成；要么都成功，要么回滚，避免半截数据。

## 九、图遍历、向量检索和全文检索分别怎么实现

- **图遍历与本体推理**：通过 PostgreSQL 的递归 CTE（`WITH RECURSIVE`）查询，沿 `facts` 表中的关系和 `entity_type_parents` 等本体层级查找多跳路径、祖先/后代、时间线和关联实体。因为边、历史版本、证据和权限都在同一个事务库里，可以保证查询结果和权限/双时态语义一致。
- **向量检索**：`chunks.embedding` 和名称向量等列使用 pgvector 存储向量，并建立 HNSW 近似最近邻索引；用于语义相似的文档片段召回和实体名称召回。
- **全文检索**：Tantivy 在 `data/index/` 建立独立的全文倒排索引，支持中文分词和 BM25 排序；与向量检索结果通过 RRF（倒数排名融合）合并成混合检索结果。
- **后台任务队列**：`jobs` 表记录任务类型、参数、状态、尝试次数、下次运行时间和错误；worker 轮询并领取任务，支持重试和取消。

## 十、一次知识进入系统后的完整流转

以在页面导入一份结构化数据集为例：

1. **上传**：文件保存到 `data/files/`（或内部对象存储抽象），元信息放进 `dataset_import_files` 和 `dataset_imports`。
2. **发现资源**：每个 JSON/CSV 文件或 Excel 工作表写入 `dataset_import_resources`；校验问题写入 `dataset_import_issues`。
3. **映射与预览**：用户指定角色和列映射，服务端以只读方式校验、生成差异和问题报告；预览不会写图谱，映射哈希保存在 `dataset_imports.mapping_sha`。
4. **提交**：创建后台 `dataset_import_run` 任务（`jobs` 表），按固定阶段执行：检查计划 → 写入本体 → 写入类型/短语绑定 → 写入证据文档/分块/开放陈述 → 物化类型化事实 → 创建业务规则 → 运行推理。
5. **证据保存**：一次导入创建一个普通 `statements` 来源，每个记录生成文档/分块，事实证据写入 `fact_evidence`，附加信息写入 `statement_qualifiers`，记录映射写入 `dataset_import_record_map`。
6. **查询与推理**：图谱查询读取 `entities`/`facts`/本表；规则和公理推导写入 `derived_facts` 与 `fact_derivations`；全文和向量检索分别由 Tantivy 和 pgvector/HNSW 提供。
7. **审计**：关键操作写入 `audit_events`，后台任务历史保留在 `jobs`。

## 十一、为什么没有使用独立图数据库

这种“PostgreSQL 承担核心存储”的设计有明确取舍：

- **优势**：部署简单（一个 Rust 服务 + 一个 PostgreSQL）；事务一致性强，图谱、证据、权限、任务和审计在同一个事务边界内；备份恢复只需要数据库和 `data/`；不需要维护额外中间件。
- **代价**：复杂多跳图遍历和高并发图查询依赖 PostgreSQL 的执行计划、索引和硬件配置，不像专用图数据库那样有原生图存储引擎。双时态版本、证据和限定信息会让实际数据量比“边数”增长更多。
- **演进路线**：生产环境可以使用高可用的 PostgreSQL 主从集群提升可用性和承载能力；如果未来复杂遍历确实成为瓶颈，可以增加 Neo4j 或 NebulaGraph 作为**只读图遍历投影**，由 PostgreSQL 通过任务/outbox 同步当前有效关系，证据、历史、规则和审计仍保留在 PostgreSQL，避免整体迁移的高成本。

## 十二、如何查看当前数据库中的表和大小

有数据库访问权限时，可以直接查询 PostgreSQL 系统目录：

```sql
-- 所有业务表
SELECT tablename
FROM pg_tables
WHERE schemaname = 'public'
ORDER BY tablename;

-- 各表占用空间与估算行数
SELECT relname,
       pg_size_pretty(pg_total_relation_size(relid)) AS total_size,
       n_live_tup AS estimated_rows
FROM pg_stat_user_tables
ORDER BY pg_total_relation_size(relid) DESC;
```

当前表结构由 `migrations/` 目录中的迁移脚本定义；应用启动时会自动把数据库前滚到最新版本。
