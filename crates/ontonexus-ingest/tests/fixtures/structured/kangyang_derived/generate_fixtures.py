#!/usr/bin/env python3
"""Deterministic Phase 0/1 structured-import fixture generator.

Development-time only: tests read the checked-in binaries and never invoke this
script, Python, LibreOffice, or a spreadsheet library.  Re-run from the repository
root when the fixture contract changes:

    python3 crates/ontonexus-ingest/tests/fixtures/structured/kangyang_derived/generate_fixtures.py

Requires only the Python standard library for .xlsx/.ods/.csv/.json files; .xls
conversion uses a locally installed LibreOffice (`soffice`/`libreoffice`) only when
regenerating fixtures.
"""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape

HERE = Path(__file__).resolve().parent
# .../OntoNexus
ROOT = next(p for p in HERE.parents if (p / "examples" / "kangyang" / "dataset").is_dir())
STRUCTURED = HERE.parent
NEGATIVE = STRUCTURED / "negative"
MULTI_FILE = STRUCTURED / "multi_file"
MULTI_FILE_BAD = STRUCTURED / "multi_file_bad_fk"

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
    if isinstance(value, dict) and "formula" in value:
        formula = escape(str(value["formula"]))
        cached = value.get("cached")
        if cached is None:
            return f'<c r="{ref}"><f>{formula}</f></c>'
        if isinstance(cached, str):
            return (
                f'<c r="{ref}" t="str"><f>{formula}</f>'
                f"<v>{escape(cached)}</v></c>"
            )
        if isinstance(cached, bool):
            return (
                f'<c r="{ref}" t="b"><f>{formula}</f>'
                f"<v>{1 if cached else 0}</v></c>"
            )
        return f'<c r="{ref}"><f>{formula}</f><v>{cached}</v></c>'
    if isinstance(value, bool):
        return f'<c r="{ref}" t="b"><v>{1 if value else 0}</v></c>'
    if isinstance(value, (int, float)):
        return f'<c r="{ref}"><v>{value}</v></c>'
    text = escape(str(value))
    preserve = ' xml:space="preserve"' if text != text.strip() else ""
    return f'<c r="{ref}" t="inlineStr"><is><t{preserve}>{text}</t></is></c>'


def sheet_xml(rows, merges=None) -> str:
    body = []
    for r_idx, row in enumerate(rows, start=1):
        cells = []
        for c_idx, value in enumerate(row):
            cells.append(cell_xml(f"{col_name(c_idx)}{r_idx}", value))
        body.append(f'<row r="{r_idx}">{"".join(cells)}</row>')
    merge_xml = ""
    if merges:
        items = "".join(f'<mergeCell ref="{escape(m)}"/>' for m in merges)
        merge_xml = f'<mergeCells count="{len(merges)}">{items}</mergeCells>'
    return (
        f'<worksheet xmlns="{NS_MAIN}"><sheetData>{"".join(body)}</sheetData>'
        f"{merge_xml}</worksheet>"
    )


def write_xlsx(path: Path, sheets) -> None:
    """sheets: list of {name, rows, merges?, hidden?}."""
    path.parent.mkdir(parents=True, exist_ok=True)
    wb_sheets = []
    rels = []
    overrides = []
    common = zipfile.ZipInfo("[Content_Types].xml", (1980, 1, 1, 0, 0, 0))
    overrides.append(
        '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
    )
    for i, sheet in enumerate(sheets, start=1):
        state = ""
        if sheet.get("hidden") == "very_hidden":
            state = ' state="veryHidden"'
        elif sheet.get("hidden") == "hidden" or sheet.get("hidden") is True:
            state = ' state="hidden"'
        wb_sheets.append(
            f'<sheet name="{escape(sheet["name"])}" sheetId="{i}"{state} r:id="rId{i}"/>'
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
    workbook_rels = f'<Relationships xmlns="{NS_PKG_REL}">' + "".join(rels) + "</Relationships>"
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        entries = [
            ("[Content_Types].xml", content_types),
            ("_rels/.rels", root_rels),
            ("xl/workbook.xml", workbook),
            ("xl/_rels/workbook.xml.rels", workbook_rels),
        ]
        for i, sheet in enumerate(sheets, start=1):
            entries.append(
                (f"xl/worksheets/sheet{i}.xml", sheet_xml(sheet["rows"], sheet.get("merges")))
            )
        for name, data in entries:
            info = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, data)


def write_ods(path: Path, rows) -> None:
    """Minimal ODS with one sheet, merged A2:A3, and a cached formula on C2."""
    path.parent.mkdir(parents=True, exist_ok=True)
    ns_office = "urn:oasis:names:tc:opendocument:xmlns:office:1.0"
    ns_table = "urn:oasis:names:tc:opendocument:xmlns:table:1.0"
    ns_text = "urn:oasis:names:tc:opendocument:xmlns:text:1.0"

    def ods_cell(ref, value, extra=""):
        if value is None or value == "":
            return f'<table:table-cell{extra}/>'
        if isinstance(value, dict) and "formula" in value:
            cached = value.get("cached", 0)
            return (
                f'<table:table-cell table:formula="of:={escape(str(value["formula"]))}" '
                f'office:value-type="float" office:value="{cached}"{extra}>'
                f"<text:p>{cached}</text:p></table:table-cell>"
            )
        if isinstance(value, (int, float)):
            return (
                f'<table:table-cell office:value-type="float" office:value="{value}"{extra}>'
                f"<text:p>{value}</text:p></table:table-cell>"
            )
        return (
            f'<table:table-cell office:value-type="string"{extra}>'
            f"<text:p>{escape(str(value))}</text:p></table:table-cell>"
        )

    # Sheet-specific: Data rows with A2 spanning rows 2-3 and A3 covered.
    table_rows = []
    header = rows[0]
    table_rows.append(
        "<table:table-row>" + "".join(ods_cell(f"A{i}", v) for i, v in enumerate(header, 1)) + "</table:table-row>"
    )
    r2 = rows[1]
    table_rows.append(
        "<table:table-row>"
        + ods_cell("A2", r2[0], ' table:number-rows-spanned="2"')
        + "".join(ods_cell(f"{col_name(i)}{2}", v) for i, v in enumerate(r2[1:], 1))
        + "</table:table-row>"
    )
    r3 = rows[2]
    table_rows.append(
        "<table:table-row>"
        + '<table:covered-table-cell table:number-columns-spanned="1"/>'
        + "".join(ods_cell(f"{col_name(i)}{3}", v) for i, v in enumerate(r3[1:], 1))
        + "</table:table-row>"
    )
    content = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        f'<office:document-content xmlns:office="{ns_office}" xmlns:table="{ns_table}" '
        f'xmlns:text="{ns_text}" office:version="1.3"><office:body><office:spreadsheet>'
        '<table:table table:name="Data">' + "".join(table_rows) + "</table:table>"
        "</office:spreadsheet></office:body></office:document-content>"
    )
    manifest = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" '
        'manifest:version="1.3"><manifest:file-entry manifest:full-path="/" '
        'manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>'
        '<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>'
        "</manifest:manifest>"
    )
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        stored = zipfile.ZipInfo("mimetype", (1980, 1, 1, 0, 0, 0))
        stored.compress_type = zipfile.ZIP_STORED
        z.writestr(stored, "application/vnd.oasis.opendocument.spreadsheet")
        for name, data in [("META-INF/manifest.xml", manifest), ("content.xml", content)]:
            info = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, data)


def write_ods_unverified(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    content = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0">'
        "<office:body/></office:document-content>"
    )
    manifest = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" '
        'manifest:version="1.3"><manifest:file-entry manifest:full-path="/" '
        'manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/></manifest:manifest>'
    )
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        stored = zipfile.ZipInfo("mimetype", (1980, 1, 1, 0, 0, 0))
        stored.compress_type = zipfile.ZIP_STORED
        z.writestr(stored, "application/vnd.oasis.opendocument.spreadsheet")
        for name, data in [("META-INF/manifest.xml", manifest), ("content.xml", content)]:
            info = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, data)


def libreoffice_bin() -> str | None:
    for candidate in ("soffice", "libreoffice"):
        found = shutil.which(candidate)
        if found:
            return found
    return None


def convert_xlsx_to_xls(src: Path, dst: Path) -> None:
    lo = libreoffice_bin()
    if not lo:
        raise SystemExit("LibreOffice is required to regenerate merged.xls")
    with tempfile.TemporaryDirectory(prefix="ontonexus-fixture-lo-") as tmp:
        profile = Path(tmp) / "profile"
        outdir = Path(tmp) / "out"
        outdir.mkdir()
        cmd = [
            lo,
            "--headless",
            f"-env:UserInstallation=file://{profile}",
            "--convert-to",
            "xls",
            "--outdir",
            str(outdir),
            str(src),
        ]
        subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        produced = outdir / (src.stem + ".xls")
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(produced, dst)


def write_text(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def load_json(name: str):
    with (ROOT / "examples" / "kangyang" / "dataset" / name).open(encoding="utf-8") as f:
        return json.load(f)


def load_jsonl(name: str):
    with (ROOT / "examples" / "kangyang" / "dataset" / name).open(encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]


def make_kangyang_derived() -> dict:
    ontology = load_json("ontology.json")
    entities = load_json("entities.json")
    atoms = load_jsonl("knowledge_atoms.jsonl")
    attributes = load_jsonl("entity_attributes.jsonl")
    rules = load_json("business_rules.json")

    # Small self-consistent subset: start from the first few real relation atoms so
    # the workbook exercises endpoints, domains/ranges, evidence and rules together.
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
    # Add one food entity with potassium/protein readings so rules fire on the subset.
    foods_with_attrs = []
    for row in attributes:
        name = row.get("subject_graph") or row.get("subject")
        if row["subject_type"] == "food" and any(
            e["name"] == name and e["type_key"] == "food" for e in entities
        ):
            pair = (name, "food")
            if pair not in chosen_pairs:
                chosen_pairs.add(pair)
            if name not in foods_with_attrs:
                foods_with_attrs.append(name)
            if len(foods_with_attrs) >= 3:
                break
    selected_entities = [entity_by_pair[p] for p in sorted(chosen_pairs)]
    selected_names = {e["name"] for e in selected_entities}

    # selected attribute facts for selected food entities (all five nutrient keys up to 24)
    selected_attrs = []
    for row in attributes:
        name = row.get("subject_graph") or row.get("subject")
        if name in selected_names and row["subject_type"] == "food":
            if len(selected_attrs) < 24:
                selected_attrs.append(row)
    # Include the ontology rows referenced by the selected data, plus the rule attrs.
    used_rel_keys = {str(r["predicate"]).lower() for r in selected_atoms}
    selected_rules = [
        r for r in rules["rule_defs"] if r["rule_key"] in ("high_potassium_advice", "high_protein_tag")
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
        if r["conclusion"].get("kind") == "attribute" and "attribute_key" in r["conclusion"]
    )
    selected_relations = [
        r for r in ontology["relations"] if r["key"].lower() in used_rel_keys
    ]
    selected_attributes = [
        a for a in ontology["attributes"] if a["key"].lower() in used_attr_keys
    ]
    # Keep only class definitions referenced by selected entities/relations/attributes
    # (plus any parent classes).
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

    # compute expected rule matches from selected attribute facts (threshold semantics)
    vals = {}
    for row in selected_attrs:
        vals.setdefault(row["subject_graph"], {}).setdefault(row["attribute_key"], []).append(row["value"])
    expected_rule_matches = {}
    for rule in selected_rules:
        attr_key = rule["conditions"][0]["attribute_key"]
        threshold = rule["conditions"][0]["operand"]
        count = 0
        for ent, amap in vals.items():
            for v in amap.get(attr_key, []):
                try:
                    n = float(v)
                except (TypeError, ValueError):
                    continue
                if n >= float(threshold):
                    count += 1
        expected_rule_matches[rule["rule_key"]] = count

    sheets = []
    by_name = {}
    for e in entities:
        by_name.setdefault(e["name"], e)

    def relation_row(r):
        return [
            str(r["key"]).lower(),
            r.get("label", ""),
            r.get("kind", "relation"),
            r.get("temporal", "state"),
            json.dumps(r.get("domains", []), ensure_ascii=False),
            json.dumps(r.get("ranges", []), ensure_ascii=False),
        ]

    def attr_row(a):
        return [
            a["key"].lower(),
            a.get("label", ""),
            a.get("datatype", "text"),
            a.get("unit", "") or "",
            json.dumps(a.get("domains", []), ensure_ascii=False),
        ]

    sheets.append(
        {
            "name": "classes",
            "rows": [["key", "label", "description"]]
            + [[c["key"], c.get("label", ""), c.get("description", "")] for c in selected_classes],
        }
    )
    sheets.append(
        {
            "name": "relations",
            "rows": [["key", "label", "kind", "temporal", "domains", "ranges"]]
            + [relation_row(r) for r in selected_relations],
        }
    )
    sheets.append(
        {
            "name": "attributes",
            "rows": [["key", "label", "datatype", "unit", "domains"]]
            + [attr_row(a) for a in selected_attributes],
        }
    )
    sheets.append(
        {
            "name": "entities",
            "rows": [["record_id", "name", "type_key", "aliases"]]
            + [[f"E{i+1}", e["name"], e["type_key"], ""] for i, e in enumerate(selected_entities)],
        }
    )
    sheets.append(
        {
            "name": "facts",
            "rows": [
                [
                    "record_id",
                    "subject",
                    "subject_type",
                    "predicate",
                    "phrase",
                    "object",
                    "object_type",
                    "when",
                    "ended",
                    "marks",
                    "qualifiers_note",
                    "formula_note",
                ]
            ]
            + [
                [
                    f"F{i+1}",
                    r["subject"]["name"],
                    r["subject"]["type_key"],
                    str(r["predicate"]).lower(),
                    r.get("predicate_label") or str(r["predicate"]).lower(),
                    r["object"]["name"],
                    r["object"]["type_key"],
                    "",
                    "",
                    "",
                    "",
                    "",
                ]
                for i, r in enumerate(selected_atoms)
            ],
        }
    )
    sheets.append(
        {
            "name": "attribute_facts",
            "rows": [["record_id", "subject", "subject_type", "attribute", "phrase", "value", "unit"]]
            + [
                [
                    f"A{i+1}",
                    r["subject_graph"],
                    r["subject_type"],
                    r["attribute_key"].lower(),
                    r.get("attribute_label") or r["attribute_key"].lower(),
                    r["value"],
                    r.get("unit", "") or "",
                ]
                for i, r in enumerate(selected_attrs)
            ],
        }
    )
    sheets.append(
        {
            "name": "rules",
            "rows": [
                [
                    "rule_key",
                    "name",
                    "description",
                    "subject_type_key",
                    "conditions",
                    "conclusion",
                ]
            ]
            + [
                [
                    r["rule_key"],
                    r["name"],
                    r.get("description", ""),
                    r["subject_type_key"],
                    json.dumps(r["conditions"], ensure_ascii=False),
                    json.dumps(r["conclusion"], ensure_ascii=False),
                ]
                for r in selected_rules
            ],
        }
    )
    sheets.append(
        {
            "name": "hidden_extra",
            "hidden": "hidden",
            "rows": [["key", "label"], ["extra", "额外"]],
        }
    )
    write_xlsx(HERE / "kangyang_bundle.xlsx", sheets)
    return {
        "classes": len(selected_classes),
        "relations": len(selected_relations),
        "attributes": len(selected_attributes),
        "entities": len(selected_entities),
        "relation_facts": len(selected_atoms),
        "attribute_facts": len(selected_attrs),
        "rules": len(selected_rules),
        "expected_rule_matches": expected_rule_matches,
        "expected_rule_matches_total": sum(expected_rule_matches.values()),
        "hidden_sheets": ["hidden_extra"],
        "selected_entities": sorted([f"{e['name']}|{e['type_key']}" for e in selected_entities]),
        "selected_relations": sorted([r["key"].lower() for r in selected_relations]),
        "selected_attributes": sorted([a["key"].lower() for a in selected_attributes]),
        "selected_rules": sorted([r["rule_key"] for r in selected_rules]),
    }


def main() -> None:
    STRUCTURED.mkdir(parents=True, exist_ok=True)
    NEGATIVE.mkdir(parents=True, exist_ok=True)
    MULTI_FILE.mkdir(parents=True, exist_ok=True)
    MULTI_FILE_BAD.mkdir(parents=True, exist_ok=True)

    # sheet_visibility.xlsx
    write_xlsx(
        STRUCTURED / "sheet_visibility.xlsx",
        [
            {"name": "First", "rows": [["key", "label"], ["a", "A"]]},
            {"name": "Hidden", "hidden": "hidden", "rows": [["key", "label"], ["b", "B"]]},
            {"name": "VeryHidden", "hidden": "very_hidden", "rows": [["key", "label"], ["c", "C"]]},
        ],
    )

    # formula_cache.xlsx
    write_xlsx(
        STRUCTURED / "formula_cache.xlsx",
        [
            {
                "name": "Data",
                "rows": [
                    ["amount"],
                    [{"formula": "1+1", "cached": 2}],
                    [{"formula": "2+2"}],
                ],
            }
        ],
    )

    # merged.xlsx / merged.xls / merged.ods
    merged_rows = [["label", "value"], ["anchor", "v2"], [None, "v3"]]
    write_xlsx(
        STRUCTURED / "merged.xlsx",
        [{"name": "Data", "rows": merged_rows, "merges": ["A2:A3"]}],
    )
    convert_xlsx_to_xls(STRUCTURED / "merged.xlsx", STRUCTURED / "merged.xls")
    write_ods(
        STRUCTURED / "merged.ods",
        [
            ["label", "value", "num"],
            ["anchor", "v2", {"formula": "1+1", "cached": 2}],
            [None, "v3", 3],
        ],
    )
    write_ods_unverified(STRUCTURED / "merged_unverified.ods")

    # many_sheets.xlsx
    write_xlsx(
        STRUCTURED / "many_sheets.xlsx",
        [
            {"name": f"s{i:03d}", "rows": [["key", "label"], [f"k{i:03d}", f"L{i:03d}"]]}
            for i in range(1, 106)
        ],
    )

    # multi_sheet.xlsx (contract §8.2)
    multi_sheets = [
        {
            "name": "classes",
            "rows": [
                ["key", "label", "description"],
                ["food", "食物", "可食用物品"],
                ["symptom", "症状", "身体表现"],
            ],
        },
        {
            "name": "relations",
            "rows": [
                ["key", "label", "kind", "temporal", "domains", "ranges"],
                ["treats", "治疗", "relation", "state", '["food"]', '["symptom"]'],
                ["associated_with", "关联", "relation", "eternal", '["food"]', '["symptom"]'],
            ],
        },
        {
            "name": "attributes",
            "rows": [
                ["key", "label", "datatype", "unit", "domains"],
                ["potassium_mg", "钾含量", "number", "mg/100g", '["food"]'],
                ["dietary_caution", "饮食提示", "text", "", '["food"]'],
            ],
        },
        {
            "name": "entities",
            "rows": [
                ["record_key", "name", "type_key", "aliases"],
                ["E1", "苹果", "food", '["红苹果"]'],
                ["E2", "米饭", "food", ""],
                ["E3", "头痛", "symptom", ""],
            ],
        },
        {
            "name": "facts",
            "rows": [
                [
                    "record_id",
                    "subject",
                    "subject_type",
                    "predicate",
                    "phrase",
                    "object",
                    "object_type",
                    "when",
                    "ended",
                    "marks",
                    "qualifiers_note",
                    "formula_note",
                ],
                [
                    "F1",
                    "苹果",
                    "food",
                    "treats",
                    "治疗",
                    "头痛",
                    "symptom",
                    "2024-01-01",
                    "",
                    "start",
                    "merged-note",
                    {"formula": '"cached-note"', "cached": "cached-note"},
                ],
                [
                    "F2",
                    "米饭",
                    "food",
                    "associated_with",
                    "关联",
                    "头痛",
                    "symptom",
                    "",
                    "",
                    "",
                    None,
                    {"formula": "1+1"},
                ],
            ],
            "merges": ["K2:K3"],
        },
        {
            "name": "attribute_facts",
            "rows": [
                [
                    "record_id",
                    "subject",
                    "subject_type",
                    "attribute",
                    "phrase",
                    "value",
                    "unit",
                ],
                ["A1", "苹果", "food", "potassium_mg", "钾含量", "350", "mg/100g"],
                ["A2", "米饭", "food", "potassium_mg", "钾含量", "100", "mg/100g"],
            ],
        },
        {
            "name": "rules",
            "rows": [
                [
                    "rule_key",
                    "name",
                    "description",
                    "subject_type_key",
                    "conditions",
                    "conclusion",
                ],
                [
                    "R1",
                    "高钾食物提示",
                    "",
                    "food",
                    '[{"group":0,"predicate":"potassium_mg","op":"gte","operand":300}]',
                    '{"kind":"attribute","predicate":"dietary_caution","value":"高钾食物：限制摄入"}',
                ],
            ],
        },
        {
            "name": "hidden_extra",
            "hidden": "hidden",
            "rows": [["key", "label"], ["extra", "额外"]],
        },
    ]
    write_xlsx(STRUCTURED / "multi_sheet.xlsx", multi_sheets)

    # same-role multi-sheet fixtures
    write_xlsx(
        STRUCTURED / "multi_sheet_same_role.xlsx",
        [
            {
                "name": "entities_a",
                "rows": [["record_key", "name", "type_key"], ["EA1", "苹果", "food"], ["EA2", "米饭", "food"]],
            },
            {
                "name": "entities_b",
                "rows": [["record_key", "name", "type_key"], ["EB1", "头痛", "symptom"]],
            },
        ],
    )
    write_xlsx(
        STRUCTURED / "multi_sheet_same_role_bad.xlsx",
        [
            {
                "name": "entities_a",
                "rows": [["record_key", "name", "type_key"], ["EA1", "苹果", "food"]],
            },
            {
                "name": "entities_bad",
                "rows": [["record_key", "name"], ["EB1", "头痛"]],
            },
        ],
    )

    # multi-file fixtures
    write_text(
        MULTI_FILE / "ontology.json",
        json.dumps(
            {
                "classes": [
                    {"key": "food", "label": "食物"},
                    {"key": "symptom", "label": "症状"},
                ],
                "relations": [
                    {
                        "key": "has_symptom",
                        "label": "常见表现",
                        "kind": "relation",
                        "temporal": "eternal",
                        "domains": ["food"],
                        "ranges": ["symptom"],
                    }
                ],
                "attributes": [],
            },
            ensure_ascii=False,
            indent=2,
        )
        + "\n",
    )
    write_text(MULTI_FILE / "entities.csv", "record_key,name,type_key\nE1,苹果,food\nE2,头痛,symptom\n")
    write_text(
        MULTI_FILE / "facts.csv",
        "record_id,subject_ref,subject,subject_type,predicate,phrase,object,object_type\n"
        "F1,E1,苹果,food,has_symptom,常见表现,头痛,symptom\n",
    )
    write_text(
        MULTI_FILE_BAD / "facts.csv",
        "record_id,subject_ref,subject,subject_type,predicate,phrase,object,object_type\n"
        "F1,missing,苹果,food,has_symptom,常见表现,头痛,symptom\n",
    )

    # negative fixtures
    write_text(NEGATIVE / "duplicate_headers.csv", "name,name\nA,B\n")
    write_text(NEGATIVE / "blank_header.csv", "name,\nA,B\n")
    write_text(NEGATIVE / "bad_types.csv", "name,amount\nA,abc\n")
    write_text(
        NEGATIVE / "duplicate_pk.csv",
        "record_id,name,type_key\nE1,苹果,food\nE1,米饭,food\n",
    )
    write_text(
        NEGATIVE / "record_conflict_a.csv",
        "record_id,name,type_key\nE1,苹果,food\n",
    )
    write_text(
        NEGATIVE / "record_conflict_b.csv",
        "record_id,name,type_key\nE1,香蕉,food\n",
    )
    write_text(
        NEGATIVE / "state_missing_marks.json",
        json.dumps(
            {
                "classes": [
                    {"key": "food", "label": "食物"},
                    {"key": "symptom", "label": "症状"},
                ],
                "relations": [
                    {
                        "key": "treats",
                        "label": "治疗",
                        "kind": "relation",
                        "temporal": "state",
                        "domains": ["food"],
                        "ranges": ["symptom"],
                    }
                ],
                "attributes": [],
                "relation_facts": [
                    {
                        "record_id": "F1",
                        "subject": "苹果",
                        "subject_type": "food",
                        "predicate": "treats",
                        "phrase": "治疗",
                        "object": "头痛",
                        "object_type": "symptom",
                    }
                ],
            },
            ensure_ascii=False,
            indent=2,
        )
        + "\n",
    )
    write_text(
        NEGATIVE / "parent_cycle.json",
        json.dumps(
            {
                "classes": [
                    {"key": "a", "label": "A", "parents": ["b"]},
                    {"key": "b", "label": "B", "parents": ["a"]},
                ],
                "relations": [],
                "attributes": [],
            },
            ensure_ascii=False,
            indent=2,
        )
        + "\n",
    )
    write_text(
        NEGATIVE / "bad_rule.csv",
        "rule_key,name,subject_type_key,conditions,conclusion\n"
        'R1,坏规则,unknown,"[{""op"":""betweenish""}]","{}"\n',
    )
    write_text(
        NEGATIVE / "unknown_keys.json",
        json.dumps(
            {
                "relation_facts": [
                    {
                        "record_id": "F1",
                        "subject": "苹果",
                        "subject_type": "food",
                        "predicate": "missing_relation",
                        "object": "头痛",
                        "object_type": "symptom",
                    }
                ],
                "attribute_facts": [
                    {
                        "record_id": "A1",
                        "subject": "苹果",
                        "subject_type": "food",
                        "attribute": "missing_attribute",
                        "value": "1",
                    }
                ],
            },
            ensure_ascii=False,
            indent=2,
        )
        + "\n",
    )
    write_text(
        NEGATIVE / "conflict_ontology.json",
        json.dumps(
            {
                "classes": [{"key": "food", "label": "食物"}],
                "relations": [],
                "attributes": [],
            },
            ensure_ascii=False,
            indent=2,
        )
        + "\n",
    )
    write_text(
        NEGATIVE / "preview_over_limit.csv",
        "name,type_key\n" + "".join(f"食物{i},food\n" for i in range(1, 7)),
    )
    (NEGATIVE / "gb18030.csv").write_bytes(
        "名称,类型键\n苹果,food\n米饭,food\n".encode("gb18030")
    )
    (NEGATIVE / "binary_as.xlsx").write_bytes(b"\x00\x01not a workbook at all\xff")
    # truncated: keep only the first few bytes of a valid workbook
    valid = (STRUCTURED / "merged.xlsx").read_bytes()
    (NEGATIVE / "truncated.xlsx").write_bytes(valid[: len(valid) // 3])
    # macro_inside.xlsx: valid workbook plus xl/vbaProject.bin
    with zipfile.ZipFile(STRUCTURED / "merged.xlsx") as src, zipfile.ZipFile(
        NEGATIVE / "macro_inside.xlsx", "w", zipfile.ZIP_DEFLATED
    ) as dst:
        for item in src.infolist():
            dst.writestr(item, src.read(item.filename))
        dst.writestr("xl/vbaProject.bin", b"fake macro payload")

    # kangyang_derived
    manifest_data = make_kangyang_derived()
    write_text(
        HERE / "manifest.json",
        json.dumps(
            {
                "schema_version": "structured-import-fixture/v1",
                "source_files": [
                    "examples/kangyang/dataset/ontology.json",
                    "examples/kangyang/dataset/entities.json",
                    "examples/kangyang/dataset/knowledge_atoms.jsonl",
                    "examples/kangyang/dataset/entity_attributes.jsonl",
                    "examples/kangyang/dataset/business_rules.json",
                ],
                "generator": "crates/ontonexus-ingest/tests/fixtures/structured/kangyang_derived/generate_fixtures.py",
                "selection": "deterministic subset: endpoints of the first 12 real relation atoms plus 3 food entities with nutrient attribute facts; up to 24 selected food attribute facts; high_potassium_advice and high_protein_tag rule_defs; ontology rows referenced by selected data",
                "workbook": "kangyang_bundle.xlsx",
                "expected": manifest_data,
            },
            ensure_ascii=False,
            indent=2,
        )
        + "\n",
    )
    write_text(
        HERE / "README.md",
        """# Kangyang-derived Office fixtures

These `.xlsx`/`.xls`/`.ods` fixtures are generated **offline** from rows in
`examples/kangyang/dataset/` (read-only source, never copied in bulk). Tests and CI read the
checked-in binaries only; they never run Python, LibreOffice, Excel, or openpyxl.

Regenerate from the repository root with standard-library Python plus LibreOffice
used only for the `.xls` conversion:

```bash
python3 crates/ontonexus-ingest/tests/fixtures/structured/kangyang_derived/generate_fixtures.py
```

The generator writes every fixture under `tests/fixtures/structured/` (including
`negative/` and `multi_file/`) plus `kangyang_bundle.xlsx` and `manifest.json` here.
The manifest records the source files, deterministic selection/filter, row counts,
roles and expected issue/rule-match counts for the subset; do not substitute the
full Kangyang counts (14079/983/280) for subset assertions.  SHA-256 sums for all
generated files live in `SHA256SUMS` (regenerated by the same script).
""",
    )
    write_text(
        HERE / "SHA256SUMS",
        "".join(
            f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.relative_to(STRUCTURED)}\n"
            for p in sorted(STRUCTURED.rglob("*"))
            if p.is_file() and p.name != "SHA256SUMS" and p.suffix.lower() in {".xlsx", ".xls", ".ods", ".json", ".jsonl", ".csv", ".tsv"}
            and "schemas" not in p.parts
        ),
    )


if __name__ == "__main__":
    main()
