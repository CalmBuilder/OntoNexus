# 国家卫健委 2026 老年健康标准图谱

本目录是基于国家卫生健康委员会 **国卫通〔2026〕2 号** 公布的 7 项老年健康推荐性卫生行业标准构建的独立知识图谱数据集。

## 标准清单

| 标准编号 | 标准名称 | 知识原子数 |
|---|---|---:|
| WS/T 875-2026 | 老年人认知障碍预防干预技术标准 | 582 |
| WS/T 876-2026 | 医养结合健康管理服务标准 | 773 |
| WS/T 877-2026 | 医养结合健康教育服务标准 | 361 |
| WS/T 878-2026 | 老年人失能预防服务标准 | 597 |
| WS/T 887-2026 | 社区老年人跌倒预防控制技术标准 | 377 |
| WS/T 888-2026 | 医疗机构老年综合评估技术操作标准 | 326 |
| WS/T 889-2026 | 老年医学特色综合医院基本标准 | 264 |
| **合计** | | **3280** |

## 独立本体

- 15 类实体：标准、机构与团队、服务项目、健康教育主题、管理要求、疾病、症状、风险因素、健康指标、人群、评估方法、干预措施、运动方式、健康目标、禁忌条件；
- 21 类关系：标准适用于人群/评估/干预/服务/健康教育/管理要求/目标/机构，以及评估用于疾病/指标、干预降低风险/预防/改善/实现目标、服务由机构提供、健康教育面向人群等；
- 全部知识原子带来源标准编号、标准名称、版本（国卫通〔2026〕2 号）、定位与 `pending_fulltext_review` 状态。

## OntoNexus 知识库

- 知识库名称：`国家卫健委2026老年健康标准图谱`
- 知识库 ID：`01a27c72-d382-7ed3-a2a2-9330a6b91ee9`
- 图谱规模：541 实体 / 3280 条类型化知识事实 / 541 名称事实 / 68 个来源文档 / 55 个短语签名绑定

## 文件

- `dataset/knowledge_atoms.jsonl`：3280 条标准知识原子
- `dataset/knowledge_atoms.csv`：平面验收表
- `dataset/ontology.json`：独立本体
- `dataset/entities.json`：541 个实体
- `dataset/stats.json`：统计与连通性
- `dataset/ontonexus_export.ttl`：导入 OntoNexus 后的 RDF 导出
- `reports/nhc_standards_validation.json`：10 项校验结果
- `reports/nhc_standards_import_report.json`：OntoNexus 导入报告

## 导入 OntoNexus

```bash
python3 examples/kangyang/scripts/import_to_ontonexus.py \
  --dataset examples/kangyang/nhc_standards/dataset/knowledge_atoms.jsonl \
  --ontology examples/kangyang/nhc_standards/dataset/ontology.json \
  --kb-name "国家卫健委2026老年健康标准图谱" \
  --state examples/kangyang/nhc_standards/ontonexus_import_state.json \
  --report examples/kangyang/reports/nhc_standards_import_report.json \
  --batch-size 70
```

> 合规提示：标准目录与标准号已核验，标准正文下载站点当前网络访问受限；本数据集是依据标准适用范围与公开业务框架整理的结构化知识，正式商业交付前需取得标准正文并逐条复核，同时确认标准文本使用授权。
