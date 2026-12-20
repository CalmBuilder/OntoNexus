#!/usr/bin/env python3
"""Build the downloadable structured-import template zip and demo workbook from examples/kangyang.

The archive is checked in under web/public/import-templates/ so the running
application can serve it as a static download.  Re-run from the repository root
when the Kangyang example or the template layout changes:

    python3 scripts/build_kangyang_import_template.py

The full JSON/JSONL bundle files are copied byte-for-byte from examples/kangyang/dataset.
The CSV/XLSX table templates are a small, self-consistent subset derived from the same
Kangyang rows; they exist to show canonical table headers and JSON cell shapes without
duplicating the full 59 MiB dataset in table form.
"""
from __future__ import annotations

import csv
import io
import json
import os
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape

ROOT = Path(__file__).resolve().parents[1]
DATASET = ROOT / "examples" / "kangyang" / "dataset"
OUT = ROOT / "web" / "public" / "import-templates" / "kangyang-import-template.zip"
ZIP_DATE = (2026, 12, 17, 0, 0, 0)

NS_MAIN = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
NS_REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
NS_PKG_REL = "http://schemas.openxmlformats.org/package/2006/relationships"


def col_name(idx: int) -> str:
    out = ""
    n = idx + 1
    while n:
        n, r = divmod(n - 1, 26)
        out = chr(65 + r) + out
    return out


def cell_xml(ref: str, value) -> str:
    if value is None or value == "":
        return ""
    if isinstance(value, bool):
        return f'<c r="{ref}" t="b"><v>{1 if value else 0}</v></c>'
    if isinstance(value, (int, float)):
        return f'<c r="{ref}"><v>{value}</v></c>'
    text = escape(str(value))
    preserve = ' xml:space="preserve"' if text != text.strip() else ""
    return f'<c r="{ref}" t="inlineStr"><is><t{preserve}>{text}</t></is></c>'


def sheet_xml(rows) -> str:
    body = []
    for r_idx, row in enumerate(rows, start=1):
        cells = "".join(
            cell_xml(f"{col_name(c_idx)}{r_idx}", value)
            for c_idx, value in enumerate(row)
        )
        body.append(f'<row r="{r_idx}">{cells}</row>')
    return f'<worksheet xmlns="{NS_MAIN}"><sheetData>{"".join(body)}</sheetData></worksheet>'


def xlsx_bytes(sheets: list[tuple[str, list[list]]]) -> bytes:
    wb_sheets = []
    rels = []
    overrides = [
        '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
    ]
    for i, (name, rows) in enumerate(sheets, start=1):
        wb_sheets.append(
            f'<sheet name="{escape(name)}" sheetId="{i}" r:id="rId{i}"/>'
        )
        rels.append(
            f'<Relationship Id="rId{i}" Type="{NS_REL}/worksheet" Target="worksheets/sheet{i}.xml"/>'
        )
        overrides.append(
            f'<Override PartName="/xl/worksheets/sheet{i}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
        )
    content_types = (
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        + "".join(overrides)
        + "</Types>"
    )
    root_rels = (
        f'<Relationships xmlns="{NS_PKG_REL}">'
        f'<Relationship Id="rId1" Type="{NS_REL}/officeDocument" Target="xl/workbook.xml"/>'
        "</Relationships>"
    )
    workbook = (
        f'<workbook xmlns="{NS_MAIN}" xmlns:r="{NS_REL}"><sheets>'
        + "".join(wb_sheets)
        + "</sheets></workbook>"
    )
    workbook_rels = (
        f'<Relationships xmlns="{NS_PKG_REL}">'
        + "".join(rels)
        + "</Relationships>"
    )

    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        entries = [
            ("[Content_Types].xml", content_types),
            ("_rels/.rels", root_rels),
            ("xl/workbook.xml", workbook),
            ("xl/_rels/workbook.xml.rels", workbook_rels),
        ]
        for i, (_, rows) in enumerate(sheets, start=1):
            entries.append((f"xl/worksheets/sheet{i}.xml", sheet_xml(rows)))
        for name, data in entries:
            info = zipfile.ZipInfo(name, ZIP_DATE)
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, data)
    return buf.getvalue()


def load_json(name: str):
    return json.loads((DATASET / name).read_text(encoding="utf-8"))


def load_jsonl(name: str):
    with (DATASET / name).open(encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]


def csv_bytes(headers: list[str], rows: list[list]) -> bytes:
    out = io.StringIO(newline="")
    writer = csv.writer(out, lineterminator="\n")
    writer.writerow(headers)
    for row in rows:
        writer.writerow(row)
    return out.getvalue().encode("utf-8")


def selected_kangyang_tables():
    ontology = load_json("ontology.json")
    entities = load_json("entities.json")
    atoms = load_jsonl("knowledge_atoms.jsonl")
    attributes = load_jsonl("entity_attributes.jsonl")
    rules = load_json("business_rules.json")

    entity_by_pair = {(e["name"], e["type_key"]): e for e in entities}
    selected_atoms = []
    chosen_pairs = set()
    for row in atoms:
        obj = row.get("object")
        if row.get("value") is not None or not obj:
            continue
        sp = (row["subject"]["name"], row["subject"]["type_key"])
        op = (obj["name"], obj.get("type_key"))
        if sp in entity_by_pair and op in entity_by_pair:
            selected_atoms.append(row)
            chosen_pairs.update([sp, op])
            if len(selected_atoms) >= 12:
                break
    for row in attributes:
        name = row.get("subject_graph") or row.get("subject")
        if row["subject_type"] == "food" and any(
            e["name"] == name and e["type_key"] == "food" for e in entities
        ):
            chosen_pairs.add((name, "food"))
            if sum(1 for p in chosen_pairs if p[1] == "food") >= 3:
                break
    selected_entities = [entity_by_pair[p] for p in sorted(chosen_pairs)]
    selected_names = {e["name"] for e in selected_entities}

    selected_attrs = []
    for row in attributes:
        name = row.get("subject_graph") or row.get("subject")
        if name in selected_names and row["subject_type"] == "food":
            if len(selected_attrs) < 24:
                selected_attrs.append(row)
    used_rel_keys = {str(r["predicate"]).lower() for r in selected_atoms}
    selected_rules = [
        r
        for r in rules["rule_defs"]
        if r["rule_key"] in ("high_potassium_advice", "high_protein_tag")
    ]
    used_attr_keys = {r["attribute_key"].lower() for r in selected_attrs}
    used_attr_keys.update(
        c["attribute_key"].lower()
        for r in selected_rules
        for c in r["conditions"]
        if "attribute_key" in c
    )
    used_attr_keys.update(
        r["conclusion"]["attribute_key"].lower()
        for r in selected_rules
        if r["conclusion"].get("kind") == "attribute"
        and "attribute_key" in r["conclusion"]
    )
    selected_relations = [
        r for r in ontology["relations"] if r["key"].lower() in used_rel_keys
    ]
    selected_attributes = [
        a for a in ontology["attributes"] if a["key"].lower() in used_attr_keys
    ]
    needed_classes = {e["type_key"] for e in selected_entities}
    for r in selected_relations:
        needed_classes.update(r.get("domains", []))
        needed_classes.update(r.get("ranges", []))
    for a in selected_attributes:
        needed_classes.update(a.get("domains", []))
    parents_by_key = {c["key"]: c.get("parents", []) or [] for c in ontology["classes"]}
    stack = list(needed_classes)
    while stack:
        key = stack.pop()
        for parent in parents_by_key.get(key, []):
            if parent not in needed_classes:
                needed_classes.add(parent)
                stack.append(parent)
    selected_classes = [c for c in ontology["classes"] if c["key"] in needed_classes]

    class_rows = [
        [c["key"], c.get("label", ""), c.get("description", "")]
        for c in selected_classes
    ]
    relation_rows = [
        [
            str(r["key"]).lower(),
            r.get("label", ""),
            r.get("kind", "relation"),
            r.get("temporal", "state"),
            json.dumps(r.get("domains", []), ensure_ascii=False),
            json.dumps(r.get("ranges", []), ensure_ascii=False),
        ]
        for r in selected_relations
    ]
    attribute_rows = [
        [
            a["key"].lower(),
            a.get("label", ""),
            a.get("datatype", "text"),
            a.get("unit", "") or "",
            json.dumps(a.get("domains", []), ensure_ascii=False),
        ]
        for a in selected_attributes
    ]
    entity_rows = [
        [f"E{i + 1}", e["name"], e["type_key"], ""]
        for i, e in enumerate(selected_entities)
    ]
    relation_fact_rows = []
    for i, r in enumerate(selected_atoms):
        predicate = str(r["predicate"]).lower()
        qualifiers = r.get("qualifiers") or {}
        evidence = dict(r.get("evidence") or {})
        quote = r.get("knowledge_text") or ""
        if quote and "quote" not in evidence:
            evidence["quote"] = quote
        relation_fact_rows.append(
            [
                f"F{i + 1}",
                r["subject"]["name"],
                r["subject"]["type_key"],
                predicate,
                r.get("predicate_label") or predicate,
                r["object"]["name"],
                r["object"].get("type_key") or "",
                r.get("value") or "",
                json.dumps(qualifiers, ensure_ascii=False) if qualifiers else "",
                json.dumps(evidence, ensure_ascii=False) if evidence else "",
            ]
        )
    attribute_fact_rows = []
    for i, r in enumerate(selected_attrs):
        subject = r.get("subject_graph") or r.get("subject")
        attribute = r["attribute_key"].lower()
        phrase = r.get("attribute_label") or attribute
        unit = r.get("unit") or ""
        evidence = {
            key: value
            for key, value in {
                "quote": r.get("raw_value") or f"{phrase}: {r.get('value')}{unit}",
                "source_name": r.get("source_name"),
                "source_url": r.get("source_url"),
                "source_version": r.get("source_version"),
                "locator": r.get("source_locator"),
                "knowledge_id": r.get("knowledge_id"),
            }.items()
            if value not in (None, "")
        }
        attribute_fact_rows.append(
            [
                f"A{i + 1}",
                subject,
                r["subject_type"],
                attribute,
                phrase,
                r["value"],
                unit,
                json.dumps(evidence, ensure_ascii=False),
            ]
        )
    rule_rows = [
        [
            r["rule_key"],
            r["name"],
            r.get("description", ""),
            r["subject_type_key"],
            json.dumps(r["conditions"], ensure_ascii=False),
            json.dumps(r["conclusion"], ensure_ascii=False),
        ]
        for r in selected_rules
    ]

    headers = {
        "ontology_classes": ["key", "label", "description"],
        "ontology_relations": [
            "key",
            "label",
            "kind",
            "temporal",
            "domains",
            "ranges",
        ],
        "ontology_attributes": ["key", "label", "datatype", "unit", "domains"],
        "entities": ["record_id", "name", "type_key", "aliases"],
        "relation_facts": [
            "record_id",
            "subject",
            "subject_type",
            "predicate",
            "phrase",
            "object",
            "object_type",
            "value",
            "qualifiers",
            "evidence",
        ],
        "attribute_facts": [
            "record_id",
            "subject",
            "subject_type",
            "attribute",
            "phrase",
            "value",
            "unit",
            "evidence",
        ],
        "business_rules": [
            "rule_key",
            "name",
            "description",
            "subject_type_key",
            "conditions",
            "conclusion",
        ],
    }
    rows = {
        "ontology_classes": class_rows,
        "ontology_relations": relation_rows,
        "ontology_attributes": attribute_rows,
        "entities": entity_rows,
        "relation_facts": relation_fact_rows,
        "attribute_facts": attribute_fact_rows,
        "business_rules": rule_rows,
    }
    return headers, rows


README = """# OntoNexus 结构化导入模板数据（康养示例）

本模板由仓库中的 `examples/kangyang/dataset/` 生成，用于：
1. 直接上传体验“无需模型”的结构化导入并构建图谱；
2. 参考 JSON / JSONL / CSV / Excel 的数据组织与字段格式，生成自己的数据集。

## 目录

- `bundle/ontology.json`、`bundle/entities.json`、`bundle/knowledge_atoms.jsonl`、
  `bundle/entity_attributes.jsonl`、`bundle/business_rules.json`
  - 完整的康养轻量级知识图谱示例数据包（与 examples/kangyang/dataset 一致）。
  - 在“结构化导入”页一次选中这 5 个文件上传，预览后提交即可构建完整图谱（无需配置模型）。
- `tables/csv/` 与 `tables/kangyang_tables.xlsx`
  - 从同一份康养数据中截取的小型自洽子集（16 个实体、12 条关系事实、13 条属性事实、2 条业务规则），
    用于演示 CSV 和 Excel 的表头与 JSON 单元格格式。
  - 可以上传全部 7 个 CSV 文件（每个文件对应一个角色），也可以只上传 `kangyang_tables.xlsx`
    （一个工作簿按工作表分别识别角色）。

## 表格表头规则（CSV / TSV / XLSX / XLS / ODS）

- 默认第 1 行为表头；表头前有标题行时，可在“映射资源”中把“表头起始行”改为对应物理行号。
- 当前版本只支持 **1 行表头**，不支持多行堆叠表头。
- 表头名称允许任意非空文本（中英文、空格、下划线等，默认去除首尾空白），但同一张表内不能重复；
  空白、重复或缺失表头会阻断预览。
- 自动识别只会匹配规范字段名及部分中英文别名（例如 `key`/`label`/`description`、
  `name`/`type_key`、`subject`/`predicate`/`object`、`attribute`/`value`）。
  表头使用自定义名称也可以导入，但需要在“映射资源”里选择角色并为每列填写目标字段（或应用映射模板）；
  未映射的列会被忽略。
- 模板按表头名称匹配列；表头改名后会产生“结构漂移”，确认漂移并重新预览后才可提交。
- JSON/JSONL 字段按对象/数组组织；CSV/Excel 中 `domains`、`ranges`、`qualifiers`、`evidence`、
  `conditions`、`conclusion` 等复合列填写 JSON 文本（示例文件可直接参考）。

## 各角色常用目标字段

- `ontology.classes`：`key`、`label`、`description`、`parents`
- `ontology.relations`：`key`、`label`、`kind`、`temporal`、`domains`、`ranges`、`description`、关系公理标志
- `ontology.attributes`：`key`、`label`、`datatype`、`unit`、`domains`、`description`
- `entities`：`record_id`、`name`、`type_key`、`aliases`
- `relation_facts`：`record_id`、`subject`、`subject_type`、`predicate`、`phrase`、`object`、`object_type`、`value`、`qualifiers`、`evidence`
- `attribute_facts`：`record_id`、`subject`、`subject_type`、`attribute`、`phrase`、`value`、`unit`、`qualifiers`、`evidence`
- `business_rules`：`rule_key`、`name`、`subject_type`、`conditions`、`conclusion`

更完整的字段、类型、转换、限制和错误码说明请查看导入页面的“格式与字段说明”。
本模板由 `scripts/build_kangyang_import_template.py` 确定性生成。
"""


def main() -> None:
    headers, rows = selected_kangyang_tables()
    entries: list[tuple[str, bytes]] = [("README.md", README.encode("utf-8"))]

    for name in (
        "ontology.json",
        "entities.json",
        "knowledge_atoms.jsonl",
        "entity_attributes.jsonl",
        "business_rules.json",
    ):
        entries.append((f"bundle/{name}", (DATASET / name).read_bytes()))

    for role in (
        "ontology_classes",
        "ontology_relations",
        "ontology_attributes",
        "entities",
        "relation_facts",
        "attribute_facts",
        "business_rules",
    ):
        entries.append(
            (
                f"tables/csv/{role}.csv",
                csv_bytes(headers[role], rows[role]),
            )
        )

    sheet_roles = (
        ("classes", "ontology_classes"),
        ("relations", "ontology_relations"),
        ("attributes", "ontology_attributes"),
        ("entities", "entities"),
        ("relation_facts", "relation_facts"),
        ("attribute_facts", "attribute_facts"),
        ("business_rules", "business_rules"),
    )
    sheets = [
        (sheet_name, [headers[role], *rows[role]])
        for sheet_name, role in sheet_roles
    ]
    workbook = xlsx_bytes(sheets)
    entries.append(("tables/kangyang_tables.xlsx", workbook))

    OUT.parent.mkdir(parents=True, exist_ok=True)
    # The case studies page offers the same small example as a single download.
    OUT.with_name("kangyang_tables.xlsx").write_bytes(workbook)
    with zipfile.ZipFile(
        OUT, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9
    ) as z:
        for name, data in entries:
            info = zipfile.ZipInfo(name, ZIP_DATE)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            z.writestr(info, data)
    print(f"wrote {OUT.relative_to(ROOT)} ({OUT.stat().st_size} bytes, {len(entries)} entries)")
    print(f"sha256 {__import__('hashlib').sha256(OUT.read_bytes()).hexdigest()}")


if __name__ == "__main__":
    main()
