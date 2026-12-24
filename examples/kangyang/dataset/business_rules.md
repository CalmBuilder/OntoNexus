# 康养知识图谱业务属性与业务规则数据集

- 生成时间：2026-12-16
- 适用知识库：康养轻量级知识图谱（`01a27a6c-ac4c-74d0-b596-b364904a9729`）
- 审核状态：`pending`（演示规则，阈值需营养/临床专业人员复核）
- 属性事实：`entity_attributes.jsonl`，共 **983** 条，覆盖 **239** 种食物
- 业务规则：`business_rules.json`，共 **5** 条；离线预期命中合计 **280** 条

## 属性定义

| key | 中文标签 | 类型 | 单位 | 说明 |
|---|---|---|---|---|
| `potassium_mg` | 钾含量（mg/100g） | number | mg/100g | 每100克食物钾含量（mg/100g），源自 USDA 食物营养知识原子。 |
| `sodium_mg` | 钠含量（mg/100g） | number | mg/100g | 每100克食物钠含量（mg/100g），源自 USDA 食物营养知识原子。 |
| `protein_g` | 蛋白质含量（g/100g） | number | g/100g | 每100克食物蛋白质含量（g/100g），源自 USDA 食物营养知识原子。 |
| `fiber_g` | 膳食纤维含量（g/100g） | number | g/100g | 每100克食物膳食纤维含量（g/100g），源自 USDA 食物营养知识原子。 |
| `calcium_mg` | 钙含量（mg/100g） | number | mg/100g | 每100克食物钙含量（mg/100g），源自 USDA 食物营养知识原子。 |
| `dietary_caution` | 基于规则的饮食提示 | text | - | 由业务规则根据食物营养属性推导出的饮食注意事项（待专业复核）。 |
| `nutrition_tag` | 基于规则的营养标签 | text | - | 由业务规则根据食物营养属性推导出的营养标签（待专业复核）。 |

## 业务规则

| 规则 | 条件 | 结论 | 离线预期命中 |
|---|---|---|---:|
| 高钾食物提示 | `potassium_mg ≥ 300` | `dietary_caution` = 高钾食物：高钾血症或慢性肾脏病老年人应限制钾摄入并遵医嘱 | 86 |
| 高钠食物提示 | `sodium_mg ≥ 400` | `dietary_caution` = 高钠食物：高血压老年人应限制钠摄入 | 16 |
| 高蛋白食物标识 | `protein_g ≥ 10` | `nutrition_tag` = 高蛋白食物：适合需增加蛋白质摄入的老年人，肾功能异常者需个体化评估 | 89 |
| 高膳食纤维食物标识 | `fiber_g ≥ 3` | `nutrition_tag` = 高膳食纤维食物：有助于改善排便功能 | 60 |
| 高钙食物标识 | `calcium_mg ≥ 120` | `nutrition_tag` = 高钙食物：有助于骨骼健康，骨质疏松老年人可优先选择 | 29 |

## 导入与验证

```bash
python3 examples/kangyang/scripts/build_business_rules_dataset.py      # 重新生成属性/规则数据集
python3 examples/kangyang/scripts/validate_business_rules.py            # 离线校验
python3 examples/kangyang/scripts/import_business_rules.py              # 写入 OntoNexus 并物化规则结论
```

> 所有规则与结论均为知识图谱能力演示，不构成临床或营养处方；`review_status=pending`。