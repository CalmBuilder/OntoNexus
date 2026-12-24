# 康养知识图谱数据集卡（DATASET CARD）

- **数据集名称**：康养轻量级知识图谱数据集（Kangyang Lightweight Knowledge Graph）
- **版本**：v2.0（2026-12-16）
- **主要语言**：中文（实体/关系/知识陈述），来源证据保留英文原始定位
- **用途**：老年健康风险评估、个性化康养方案生成、知识图谱检索、图神经网络/因果推理研究、标准合规支撑
- **审核状态**：`pending`（规则生成与机器校验通过，待医学/营养/康复专业人员复核）

> **导入方式**：推荐使用 OntoNexus 知识库的「导入」页（结构化数据集导入）上传本目录 5 个
> JSON/JSONL 文件，先预览校验再提交；`examples/kangyang/scripts/` 下的导入脚本保留为旧版 CLI/数据
> 生成与离线校验参考，不再是从界面导入数据的必要条件。

## 1. 数据规模与结构

### 1.1 主图谱（`examples/kangyang/dataset/`）

| 指标 | 数值 |
|---|---:|
| 知识原子 | **14079 条** |
| 实体节点 | **1378 个** |
| 实体类型（实例） | 12 类：食物 247、症状 230、评估方法 207、干预措施 164、健康目标 120、风险因素 74、禁忌条件 71、人群 64、疾病 67、健康指标 54、运动方式 50、营养素 30 |
| 语义关系类型 | 22 类实际使用（本体声明 24 类） |
| 关系类别 | 事实 6657、推荐 3547、因果 3679、统计关联 196 |
| 连通性 | 1 个连通分量，0 孤立，最小度 2，平均度 19.45，中位数 10 |
| 来源 | MedlinePlus 6624、USDA FDC 3971、HPO 1361、国家卫健委标准 1359、ClinicalTrials.gov 764 |
| 重复知识率 | 0.00%（三元组/知识文本均唯一） |
| 证据可追溯率 | 100%（来源名称、URL、版本、定位、证据等级） |

v2 相比 v1（7300 条 / 1540 实体）的主要增量：

- USDA 食物-营养素关系由 1500 条扩展到 **3971 条**（全量核心非零营养素值）；
- 增加 **30 种营养素**的临床功能、缺乏风险与补充剂关联（维生素 B12 57 度、维生素 C 94 度、叶酸 103 度）；
- 增加核心老年评估深度关联（老年综合评估 80 度），并清理所有低度叶子实体；
- 纳入国家卫健委 2026 标准扩展临床知识（NHC 来源 1359 条）；
- 保留 v1 已存在的 knowledge_id（6774 条原编号不变），新增条目按域递增；
- 所有实体最小度 ≥ 2，**无孤儿实体**。
- 本体规则：`ontology.json` 中 `IS_A`（属于）声明 `is_transitive=true`；数据集保留 113 条显式 IS_A 事实，导入 OntoNexus 后由规则引擎物化 79 条传递闭包派生事实（`derived_facts`，带 `[rule: transitive of is_a]` 标记，可解释、可撤销）。

### 1.2 业务属性与业务规则数据集

`examples/kangyang/dataset/` 新增可复用业务规则沉淀文件：

| 文件 | 内容 |
|---|---|
| `entity_attributes.jsonl` | 983 条食物营养数值属性事实（239 种食物）：钾含量、钠含量、蛋白质含量、膳食纤维含量、钙含量；均保留 `knowledge_id`、USDA 来源链接与定位，`review_status=pending` |
| `business_rules.json` / `business_rules.md` | 7 个业务属性定义 + 5 条阈值型业务规则定义、阈值依据与预期命中数 |
| `business_rule_conclusions.jsonl` | 已导入 OntoNexus 后物化的 280 条规则结论及前提（可解释，含 `rule_id` / `derived_id`） |

业务规则（均为演示规则，阈值需营养/临床专业人员复核）：

| 规则 | 触发条件（食物属性） | 规则结论 | 命中食物数 |
|---|---|---|---:|
| 高钾食物提示 | 钾含量（mg/100g）≥ 300 | 基于规则的饮食提示 = 高钾食物：高钾血症或慢性肾脏病老年人应限制钾摄入并遵医嘱 | 86 |
| 高钠食物提示 | 钠含量（mg/100g）≥ 400 | 基于规则的饮食提示 = 高钠食物：高血压老年人应限制钠摄入 | 16 |
| 高蛋白食物标识 | 蛋白质含量（g/100g）≥ 10 | 基于规则的营养标签 = 高蛋白食物：适合需增加蛋白质摄入的老年人，肾功能异常者需个体化评估 | 89 |
| 高膳食纤维食物标识 | 膳食纤维含量（g/100g）≥ 3 | 基于规则的营养标签 = 高膳食纤维食物：有助于改善排便功能 | 60 |
| 高钙食物标识 | 钙含量（mg/100g）≥ 120 | 基于规则的营养标签 = 高钙食物：有助于骨骼健康，骨质疏松老年人可优先选择 | 29 |

导入后由 OntoNexus 规则引擎物化 280 条 `derived_facts`，问答工具 `list_rules` / `rule_matches` / `entity_facts` 可解释展示规则条件、命中结论和触发前提；`validate_business_rules.py` 离线校验 20/20 通过。

### 1.3 国家卫健委 2026 老年健康标准图谱（`examples/kangyang/nhc_standards/dataset/`）

独立知识库/图谱，以 7 项 WS/T 标准为中心节点，独立本体包含 15 类实体、21 类关系：

| 指标 | 数值 |
|---|---:|
| 知识原子 | **3280 条** |
| 实体节点 | **541 个** |
| 标准实体 | 7 项：WS/T 875/876/877/878/887/888/889-2026 |
| 特有类别 | 标准、机构与团队、服务项目、健康教育主题、管理要求 |
| 连通性 | 1 个连通分量，0 孤立，最小度 2，平均度 12.00 |
| 重复知识率 | 0.00% |

7 项标准分布：WS/T 875（582）、WS/T 876（773）、WS/T 877（361）、WS/T 878（597）、WS/T 887（377）、WS/T 888（326）、WS/T 889（264）。

## 2. 字段规范（知识原子）

```json
{
  "knowledge_id": "KY-DIET-000001",
  "domain": "膳食与食物营养知识",
  "subject": {"type": "食物", "type_key": "food", "name": "猕猴桃"},
  "predicate": "CONTAINS",
  "predicate_label": "含有",
  "object": {"type": "营养素", "type_key": "nutrient", "name": "钙"},
  "value": null,
  "knowledge_text": "猕猴桃每100克约含钙35.0 mg。",
  "applicable_population": ["65岁及以上老年人", "社区老年人"],
  "relation_type": "contains",
  "relation_category": "fact",
  "qualifiers": {"每100克含量": "35.0 mg", "单位": "mg", "食物编号": "FDC 327046", "证据来源": "...", "证据定位": "..."},
  "evidence": {
    "source_name": "USDA FoodData Central - Foundation Foods",
    "source_url": "https://fdc.nal.usda.gov/food-details/327046/nutrients",
    "source_version": "USDA FoodData Central Foundation Foods 2026-10 (CSV 2026-10-29)",
    "locator": "FDC 327046 Kiwifruit, green, raw",
    "evidence_level": "实验室分析/官方食物成分数据",
    "retrieval_date": "2026-12-15",
    "verification_status": "source_downloaded_and_indexed"
  },
  "usage": ["gnn_link_prediction", "knowledge_retrieval"],
  "review_status": "pending",
  "quality_check": "generated_rule_validated_pending_expert_review",
  "created_date": "2026-12-15"
}
```

核心约束：

- **四类关系**：`fact` / `statistical_association` / `causal` / `recommendation`，统计关联不得当作因果使用；
- **限定属性**：适用人群、作用方向、食物含量/单位、证据限定等可机读；
- **稳定 ID**：同一 (subject, predicate, object) 在 v2 中尽量保留 v1 的 `knowledge_id`；
- **本体约束**：所有关系均满足 `ontology.json` 中声明 domain/range；`validate_dataset.py` 43/43 项通过，`validate_nhc_standards.py` 10/10 项通过。

## 3. 文件清单

```
examples/kangyang/
├── dataset/
│   ├── knowledge_atoms.jsonl   # 主图谱 14079 条知识原子
│   ├── knowledge_atoms.csv     # 验收/表格工具用平面表
│   ├── entities.json           # 1378 个实体及类别
│   ├── ontology.json           # 14 类 + 24 关系本体定义
│   ├── stats.json              # v2 统计与质量指标
│   ├── gnn_nodes.csv / gnn_edges.csv / causal_edges.jsonl  # GNN/因果数据
│   ├── ontonexus_export.ttl    # OntoNexus RDF 导出（导入后更新）
│   └── manifest.json           # 版本/文件校验清单
├── nhc_standards/dataset/
│   ├── knowledge_atoms.jsonl   # 国家卫健委标准图谱 3280 条
│   ├── knowledge_atoms.csv
│   ├── entities.json
│   ├── ontology.json
│   ├── stats.json
│   ├── manifest.json
│   └── ontonexus_export.ttl
├── DATASET_CARD.md             # 本数据卡
├── reports/                    # 技术方案/验收报告/多角色审核报告
└── scripts/                    # 可复现构建、校验、导入脚本
```

## 4. 复用方式

### 4.1 下游项目读取

```python
import json
atoms = [json.loads(line) for line in open("examples/kangyang/dataset/knowledge_atoms.jsonl", encoding="utf-8")]
# 按关系类别筛选因果证据
causal = [a for a in atoms if a["relation_category"] == "causal"]
# 按实体名索引
from collections import defaultdict
index = defaultdict(list)
for a in atoms:
    index[(a["subject"]["type_key"], a["subject"]["name"])].append(a)
```

- **图神经网络**：直接使用 `gnn_nodes.csv` / `gnn_edges.csv`；关系类别可作为边特征；建议按实体切分 train/val/test 防止泄漏。
- **知识图谱数据库**：使用 `ontology.json` 定义 schema，按 JSONL 导入；或直接使用 `ontonexus_export.ttl`（已含证据、时间与限定属性）。
- **因果推理**：只读取 `relation_category = causal` 或 `causal_edges.jsonl`，保留 `evidence` 与限定条件；不要把 `statistical_association` 与 `recommendation` 自动转换为因果。
- **个性化方案生成**：按疾病/症状/风险因素/目标匹配 `RECOMMENDED_FOR`、`REDUCES_RISK_OF`、`PREVENTS`、`ACHIEVES`、`IMPROVES`、`MANAGES`，并用 `CONTRAINDICATED_FOR`、`HAS_CONTRAINDICATION` 过滤安全约束。
- **标准合规**：使用 `nhc_standards/dataset/` 查询具体标准的要求、评估、服务项目、健康教育内容、管理要求与适用机构。

### 4.2 建议的数据切分与评估

- 实体级切分（同一实体不同时出现在训练和测试）用于链接预测/关系预测；
- 留出部分因果边做证据可追溯测试，避免把 GNN 预测直接当成因果结论；
- 版本化保存 `manifest.json` 的 SHA-256 与来源版本；更新时保持 `knowledge_id` 稳定或提供映射表。

## 5. 来源许可与合规提示

| 来源 | 使用与许可注意 |
|---|---|
| MedlinePlus | 健康主题摘要属公共领域；不纳入受第三方版权保护的医学百科、药品专论和图片 |
| HPO | 遵循 HPO 官方许可（https://hpo.jax.org/license），保留出处与版本 |
| USDA FoodData Central | 美国政府公开数据，CC0/公共领域，可商用 |
| 国家卫健委 2026 标准 | 标准版权归发布机构；本次已核验标准号/名称/目录，正文下载站点当前受限，条目已标注待正式文本逐条复核；商业交付前确认标准文本使用授权 |
| ClinicalTrials.gov | 遵循 ClinicalTrials.gov 数据使用条款，保留 NCT 编号与检索日期 |

## 6. 已知局限

1. `review_status = pending`，未完成执业医师/营养师/康复治疗师逐条审核，不能作为临床诊疗规范；
2. 国家卫健委标准正文未在本次环境完整下载，标准条目按标准目录与适用范围结构化整理，交付前需对正式文本复核；
3. 食物营养值来自 USDA Foundation Foods 2026-10，用于中国老年人膳食前建议与《中国食物成分表》交叉核对；
4. 风险分层/场景测试为规则演示，不代表临床风险概率预测或真实世界有效性；
5. 领域知识存在科普级证据（MedlinePlus 专题）与间接证据（临床试验推断），已在证据字段中区分并保留复核状态。
