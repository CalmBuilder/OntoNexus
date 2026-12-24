# -*- coding: utf-8 -*-
"""从食物营养知识原子生成可沉淀、可复用的业务属性与业务规则数据集。"""
import json
import os
import re
from decimal import Decimal

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DATASET = os.path.join(ROOT, "dataset")
ATOMS_PATH = os.path.join(DATASET, "knowledge_atoms.jsonl")

ATTRIBUTES = [
    {"key": "potassium_mg", "label": "钾含量（mg/100g）", "datatype": "number", "unit": "mg/100g",
     "subject_type": "food", "description": "每100克食物钾含量（mg/100g），源自 USDA 食物营养知识原子。"},
    {"key": "sodium_mg", "label": "钠含量（mg/100g）", "datatype": "number", "unit": "mg/100g",
     "subject_type": "food", "description": "每100克食物钠含量（mg/100g），源自 USDA 食物营养知识原子。"},
    {"key": "protein_g", "label": "蛋白质含量（g/100g）", "datatype": "number", "unit": "g/100g",
     "subject_type": "food", "description": "每100克食物蛋白质含量（g/100g），源自 USDA 食物营养知识原子。"},
    {"key": "fiber_g", "label": "膳食纤维含量（g/100g）", "datatype": "number", "unit": "g/100g",
     "subject_type": "food", "description": "每100克食物膳食纤维含量（g/100g），源自 USDA 食物营养知识原子。"},
    {"key": "calcium_mg", "label": "钙含量（mg/100g）", "datatype": "number", "unit": "mg/100g",
     "subject_type": "food", "description": "每100克食物钙含量（mg/100g），源自 USDA 食物营养知识原子。"},
    {"key": "dietary_caution", "label": "基于规则的饮食提示", "datatype": "text", "unit": None,
     "subject_type": "food", "description": "由业务规则根据食物营养属性推导出的饮食注意事项（待专业复核）。"},
    {"key": "nutrition_tag", "label": "基于规则的营养标签", "datatype": "text", "unit": None,
     "subject_type": "food", "description": "由业务规则根据食物营养属性推导出的营养标签（待专业复核）。"},
]

NUTRIENT_ATTR = {
    "钾": ("potassium_mg", "mg"),
    "钠": ("sodium_mg", "mg"),
    "蛋白质": ("protein_g", "g"),
    "膳食纤维": ("fiber_g", "g"),
    "钙": ("calcium_mg", "mg"),
}

RULES = [
    {
        "rule_key": "high_potassium_advice",
        "name": "高钾食物提示",
        "description": "每100克钾含量 ≥ 300 mg 的食物标记为高钾食物，提示高钾血症或慢性肾脏病老年人限制钾摄入并遵医嘱。",
        "subject_type_key": "food",
        "conditions": [{"group": 0, "attribute_key": "potassium_mg", "op": "gte", "operand": 300}],
        "conclusion": {"kind": "attribute", "attribute_key": "dietary_caution",
                       "value": "高钾食物：高钾血症或慢性肾脏病老年人应限制钾摄入并遵医嘱"},
        "threshold_basis": "演示规则阈值；用于知识图谱规则推理展示，需营养/临床专业人员复核",
    },
    {
        "rule_key": "high_sodium_advice",
        "name": "高钠食物提示",
        "description": "每100克钠含量 ≥ 400 mg 的食物标记为高钠食物，提示高血压老年人限制钠摄入。",
        "subject_type_key": "food",
        "conditions": [{"group": 0, "attribute_key": "sodium_mg", "op": "gte", "operand": 400}],
        "conclusion": {"kind": "attribute", "attribute_key": "dietary_caution",
                       "value": "高钠食物：高血压老年人应限制钠摄入"},
        "threshold_basis": "演示规则阈值；用于知识图谱规则推理展示，需营养/临床专业人员复核",
    },
    {
        "rule_key": "high_protein_tag",
        "name": "高蛋白食物标识",
        "description": "每100克蛋白质含量 ≥ 10 g 的食物标记为高蛋白食物；肾功能异常老年人需个体化评估。",
        "subject_type_key": "food",
        "conditions": [{"group": 0, "attribute_key": "protein_g", "op": "gte", "operand": 10}],
        "conclusion": {"kind": "attribute", "attribute_key": "nutrition_tag",
                       "value": "高蛋白食物：适合需增加蛋白质摄入的老年人，肾功能异常者需个体化评估"},
        "threshold_basis": "演示规则阈值；用于知识图谱规则推理展示，需营养/临床专业人员复核",
    },
    {
        "rule_key": "high_fiber_tag",
        "name": "高膳食纤维食物标识",
        "description": "每100克膳食纤维含量 ≥ 3 g 的食物标记为高膳食纤维食物，有助于改善排便功能。",
        "subject_type_key": "food",
        "conditions": [{"group": 0, "attribute_key": "fiber_g", "op": "gte", "operand": 3}],
        "conclusion": {"kind": "attribute", "attribute_key": "nutrition_tag",
                       "value": "高膳食纤维食物：有助于改善排便功能"},
        "threshold_basis": "演示规则阈值；用于知识图谱规则推理展示，需营养/临床专业人员复核",
    },
    {
        "rule_key": "high_calcium_tag",
        "name": "高钙食物标识",
        "description": "每100克钙含量 ≥ 120 mg 的食物标记为高钙食物；骨质疏松老年人可优先选择并注意个体化膳食。",
        "subject_type_key": "food",
        "conditions": [{"group": 0, "attribute_key": "calcium_mg", "op": "gte", "operand": 120}],
        "conclusion": {"kind": "attribute", "attribute_key": "nutrition_tag",
                       "value": "高钙食物：有助于骨骼健康，骨质疏松老年人可优先选择"},
        "threshold_basis": "演示规则阈值；用于知识图谱规则推理展示，需营养/临床专业人员复核",
    },
]


def graph_name(name):
    return (name.replace("（", "(").replace("）", ")")
            .replace("，", ",").replace(" ", "").strip())


def number_value(s):
    d = Decimal(s)
    return int(d) if d == d.to_integral_value() else float(d)


def main():
    atoms = [json.loads(line) for line in open(ATOMS_PATH, encoding="utf-8")]
    rows = []
    for atom in atoms:
        if atom.get("predicate") != "CONTAINS":
            continue
        if atom.get("subject", {}).get("type_key") != "food":
            continue
        nutrient = atom.get("object", {}).get("name")
        if nutrient not in NUTRIENT_ATTR:
            continue
        attr_key, unit_short = NUTRIENT_ATTR[nutrient]
        raw = str(atom.get("qualifiers", {}).get("每100克含量", "")).strip()
        m = re.fullmatch(r"([0-9]+(?:\.[0-9]+)?)\s*" + re.escape(unit_short), raw)
        if not m:
            continue
        attr = next(a for a in ATTRIBUTES if a["key"] == attr_key)
        rows.append({
            "subject": atom["subject"]["name"],
            "subject_graph": graph_name(atom["subject"]["name"]),
            "subject_type": "food",
            "attribute_key": attr_key,
            "attribute_label": attr["label"],
            "datatype": "number",
            "value": number_value(m.group(1)),
            "unit": attr["unit"],
            "raw_value": raw,
            "knowledge_id": atom["knowledge_id"],
            "source_name": atom["evidence"]["source_name"],
            "source_url": atom["evidence"]["source_url"],
            "source_version": atom["evidence"]["source_version"],
            "source_locator": atom["evidence"]["locator"],
            "review_status": "pending",
            "created_date": "2026-12-16",
        })
    rows.sort(key=lambda r: (r["subject"], r["attribute_key"]))
    for i, row in enumerate(rows, 1):
        row["attribute_id"] = f"ATTR-FOOD-{i:05d}"

    # 离线计算每条规则的预期命中，作为导入后的核对基准
    by_subject = {}
    for row in rows:
        by_subject.setdefault(row["subject"], {})[row["attribute_key"]] = row["value"]
    for rule in RULES:
        cond = rule["conditions"][0]
        expr = cond["operand"]
        op = cond["op"]
        assert op == "gte"
        rule["expected_matches"] = sum(
            1 for vals in by_subject.values()
            if cond["attribute_key"] in vals and vals[cond["attribute_key"]] >= expr
        )
        rule["review_status"] = "pending"

    with open(os.path.join(DATASET, "entity_attributes.jsonl"), "w", encoding="utf-8") as f:
        for row in rows:
            f.write(json.dumps(row, ensure_ascii=False) + "\n")

    attr_defs = {a["key"]: a for a in ATTRIBUTES}
    meta = {
        "name": "康养轻量级知识图谱业务属性与业务规则",
        "version": "v1.0",
        "generated_at": "2026-12-16",
        "kb_name": "康养轻量级知识图谱",
        "kb_id": "01a27a6c-ac4c-74d0-b596-b364904a9729",
        "review_status": "pending",
        "note": "属性值源自 USDA 食物营养知识原子；规则为演示用业务规则，阈值需营养/临床专业人员复核。",
        "attribute_defs": [attr_defs[a["key"]] for a in ATTRIBUTES],
        "rule_defs": RULES,
        "counts": {
            "entity_attributes": len(rows),
            "foods_with_attributes": len(by_subject),
            "attributes": len(ATTRIBUTES),
            "business_rules": len(RULES),
            "expected_rule_matches_total": sum(r["expected_matches"] for r in RULES),
        },
    }
    json.dump(meta, open(os.path.join(DATASET, "business_rules.json"), "w", encoding="utf-8"),
              ensure_ascii=False, indent=2)

    # 人类可读说明
    lines = [
        "# 康养知识图谱业务属性与业务规则数据集",
        "",
        "- 生成时间：2026-12-16",
        "- 适用知识库：康养轻量级知识图谱（`01a27a6c-ac4c-74d0-b596-b364904a9729`）",
        "- 审核状态：`pending`（演示规则，阈值需营养/临床专业人员复核）",
        "- 属性事实：`entity_attributes.jsonl`，共 **%d** 条，覆盖 **%d** 种食物" % (len(rows), len(by_subject)),
        "- 业务规则：`business_rules.json`，共 **%d** 条；离线预期命中合计 **%d** 条" % (len(RULES), sum(r["expected_matches"] for r in RULES)),
        "",
        "## 属性定义",
        "",
        "| key | 中文标签 | 类型 | 单位 | 说明 |",
        "|---|---|---|---|---|",
    ]
    for a in ATTRIBUTES:
        lines.append(f"| `{a['key']}` | {a['label']} | {a['datatype']} | {a['unit'] or '-'} | {a['description']} |")
    lines += [
        "",
        "## 业务规则",
        "",
        "| 规则 | 条件 | 结论 | 离线预期命中 |",
        "|---|---|---|---:|",
    ]
    for r in RULES:
        c = r["conditions"][0]
        op_label = "≥" if c["op"] == "gte" else c["op"]
        lines.append(
            f"| {r['name']} | `{c['attribute_key']} {op_label} {c['operand']}` | "
            f"`{r['conclusion']['attribute_key']}` = {r['conclusion']['value']} | {r['expected_matches']} |"
        )
    lines += [
        "",
        "## 导入与验证",
        "",
        "```bash",
        "python3 examples/kangyang/scripts/build_business_rules_dataset.py      # 重新生成属性/规则数据集",
        "python3 examples/kangyang/scripts/validate_business_rules.py            # 离线校验",
        "python3 examples/kangyang/scripts/import_business_rules.py              # 写入 OntoNexus 并物化规则结论",
        "```",
        "",
        "> 所有规则与结论均为知识图谱能力演示，不构成临床或营养处方；`review_status=pending`。",
    ]
    open(os.path.join(DATASET, "business_rules.md"), "w", encoding="utf-8").write("\n".join(lines))
    print(json.dumps(meta["counts"], ensure_ascii=False))


if __name__ == "__main__":
    main()
