# -*- coding: utf-8 -*-
"""把 business_rules.json / entity_attributes.jsonl 写入 OntoNexus 图谱并物化规则结论。

旧版 CLI 参考：OntoNexus 的「导入」页已支持直接导入 business_rules.json 与
entity_attributes.jsonl，无需运行本脚本或直接写数据库。

可复用于新知识库：先 import_to_ontonexus.py 创建图谱并导入本体/知识原子，再运行本脚本。
  python3 examples/kangyang/scripts/import_business_rules.py --kb-name "新图谱" --dataset-dir path/to/dataset

- 属性本体通过 REST API 创建（带审计）；
- 属性事实直接写入 OntoNexus PostgreSQL 的 typed 事实通道（幂等去重）；
- 业务规则通过 REST API 创建（带版本历史）；
- 调用 /inference/run 物化全部规则结论，并导出派生结论数据集。
"""
import argparse
import json
import os
import subprocess

import requests

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DATASET = os.path.join(ROOT, "dataset")
BASE = os.environ.get("ONTONEXUS_BASE", "http://127.0.0.1:1516")
EMAIL = "admin@kangyang.local"
PASSWORD = "kangyang12345"
KB_ID = "01a27a6c-ac4c-74d0-b596-b364904a9729"


def sql_lit(s):
    return "'" + str(s).replace("'", "''") + "'"


def psql(container, sql, *, user="ontonexus", db="ontonexus", tuples=True):
    cmd = ["docker", "exec", "-i", container, "psql", "-U", user, "-d", db,
           "-v", "ON_ERROR_STOP=1"]
    if tuples:
        cmd.append("-tA")
    r = subprocess.run(cmd, input=sql, capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(r.stderr[:2000])
    return r.stdout.strip()


def login(base):
    s = requests.Session()
    r = s.post(base + "/api/v1/auth/login", json={"email": EMAIL, "password": PASSWORD}, timeout=30)
    r.raise_for_status()
    return s


def norm_name(name):
    return (name.replace("（", "(").replace("）", ")")
            .replace("，", ",").replace(" ", "").strip())


def ensure_attributes(s, base, kb_id, types, attr_defs):
    onto = s.get(base + f"/api/v1/kbs/{kb_id}/ontology", timeout=30).json()
    existing = {r["key"]: r["id"] for r in onto.get("relation_types", [])}
    out = {}
    for a in attr_defs:
        key = a["key"]
        if key in existing:
            out[key] = existing[key]
            continue
        domain = a.get("subject_type", "food")
        if domain not in types:
            raise RuntimeError(f"subject type {domain!r} not in ontology of kb {kb_id}")
        body = {
            "key": key,
            "label": a["label"],
            "kind": "attribute",
            "temporal": "state",
            "datatype": a["datatype"],
            "description": a.get("description", ""),
            "domains": [types[domain]],
        }
        if a.get("unit"):
            body["unit"] = a["unit"]
        r = s.post(base + f"/api/v1/kbs/{kb_id}/ontology/relation-types", json=body, timeout=60)
        if not r.ok:
            raise RuntimeError(f"create attribute {key}: {r.status_code} {r.text[:500]}")
        out[key] = r.json()["id"]
        print(f"  created attribute {key} ({a['label']})")
    return out


def food_name_map(container, kb_id, type_id):
    out = psql(container, f"""
        SELECT canonical_name FROM entities
        WHERE kb_id = {sql_lit(kb_id)}::uuid AND merged_into IS NULL
          AND type_id = {sql_lit(type_id)}::uuid;
    """)
    names = [x.strip() for x in out.splitlines() if x.strip()]
    return names, {norm_name(n): n for n in names}


def insert_attribute_facts(container, kb_id, rows, entity_map):
    values = []
    missing = []
    entity_names = set(entity_map.values())
    for row in rows:
        subject = row.get("subject_graph") or entity_map.get(norm_name(row["subject"]))
        subject = entity_map.get(norm_name(subject), subject)
        if subject not in entity_names:
            missing.append(row["subject"])
            continue
        val = row["value"]
        if isinstance(val, bool):
            expr = "to_jsonb(" + ("true" if val else "false") + ")"
        elif isinstance(val, (int, float)):
            expr = "jsonb_build_object('value', " + str(val) + "::numeric)"
        else:
            expr = "jsonb_build_object('value', " + sql_lit(val) + ")"
        values.append((subject, row["attribute_key"], expr))
    if missing:
        print(f"  WARN unmatched subjects: {len(missing)} e.g. {missing[:5]}")
    inserted = 0
    chunk = 200
    for i in range(0, len(values), chunk):
        part = values[i:i + chunk]
        value_rows = ",\n  ".join(
            f"({sql_lit(subj)}, {sql_lit(attr)}, {expr})" for subj, attr, expr in part
        )
        sql = f"""
WITH data(subject, predicate, obj) AS (VALUES
  {value_rows}
)
INSERT INTO facts (id, kb_id, subject_id, predicate_id, object_value, layer, confidence)
SELECT gen_random_uuid(), {sql_lit(kb_id)}::uuid, e.id, rt.id, d.obj::jsonb, 'typed', 1.0
FROM data d
JOIN entities e ON e.kb_id = {sql_lit(kb_id)}::uuid
                AND e.canonical_name = d.subject AND e.merged_into IS NULL
JOIN relation_types rt ON rt.kb_id = {sql_lit(kb_id)}::uuid AND rt.key = d.predicate
WHERE NOT EXISTS (
  SELECT 1 FROM facts f
  WHERE f.kb_id = {sql_lit(kb_id)}::uuid
    AND f.subject_id = e.id AND f.predicate_id = rt.id
    AND f.object_value = d.obj::jsonb
    AND f.invalidated_at IS NULL
);
"""
        out = psql(container, "BEGIN;\n" + sql + "\nCOMMIT;")
        for line in out.splitlines():
            if line.startswith("INSERT 0 "):
                inserted += int(line.split()[-1])
    return inserted


def resolve_kb(s, base, kb_id, kb_name):
    if kb_id:
        return kb_id
    ws = s.get(base + "/api/v1/workspaces", timeout=30).json()[0]["id"]
    kbs = s.get(base + f"/api/v1/workspaces/{ws}/kbs", timeout=30).json()
    hit = next((k for k in kbs if k.get("name") == kb_name), None)
    if not hit:
        raise RuntimeError(f"knowledge base {kb_name!r} not found; create/import it first")
    return hit["id"]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default=BASE)
    ap.add_argument("--db-container", default="ontonexus-kangyang-db")
    ap.add_argument("--dataset-dir", default=DATASET)
    ap.add_argument("--kb-id", default=None, help="目标知识库 ID；缺省按 --kb-name 查找")
    ap.add_argument("--kb-name", default="康养轻量级知识图谱")
    ap.add_argument("--state", default=os.path.join(ROOT, "business_rules_import_state.json"))
    ap.add_argument("--skip-insert", action="store_true")
    args = ap.parse_args()
    base = args.base.rstrip("/")
    ds = args.dataset_dir

    meta = json.load(open(os.path.join(ds, "business_rules.json"), encoding="utf-8"))
    rows = [json.loads(l) for l in open(os.path.join(ds, "entity_attributes.jsonl"), encoding="utf-8")]

    s = login(base)
    kb_id = resolve_kb(s, base, args.kb_id, args.kb_name)
    onto = s.get(base + f"/api/v1/kbs/{kb_id}/ontology", timeout=30).json()
    types = {t["key"]: t["id"] for t in onto.get("entity_types", [])}

    print("ensuring attributes...")
    attr_ids = ensure_attributes(s, base, kb_id, types, meta["attribute_defs"])
    # 确保物化推理开关开启
    s.patch(base + f"/api/v1/kbs/{kb_id}", json={"materialize_inferences": True}, timeout=30)

    if not args.skip_insert:
        print("inserting attribute facts...")
        subj_types = {a.get("subject_type", "food") for a in meta["attribute_defs"]}
        entity_map = {}
        for st in subj_types:
            if st not in types:
                raise RuntimeError(f"subject type {st!r} not in ontology of kb {kb_id}")
            _, m = food_name_map(args.db_container, kb_id, types[st])
            entity_map.update(m)
        n = insert_attribute_facts(args.db_container, kb_id, rows, entity_map)
        print(f"  inserted {n} attribute facts")
    numeric_keys = [a["key"] for a in meta["attribute_defs"] if a["datatype"] == "number"]
    total = int(psql(args.db_container, f"""
        select count(*) from facts f join relation_types rt on rt.id=f.predicate_id
        where f.kb_id={sql_lit(kb_id)} and f.invalidated_at is null
          and rt.key in ({','.join(sql_lit(k) for k in numeric_keys)});"""))
    print(f"  numeric attribute facts live: {total}")

    print("ensuring business rules...")
    existing = {r["name"]: r["id"] for r in s.get(base + f"/api/v1/kbs/{kb_id}/rules", timeout=30).json().get("rules", [])}
    rule_ids = {}
    for rule in meta["rule_defs"]:
        name = rule["name"]
        if name in existing:
            rule_ids[rule["rule_key"]] = existing[name]
            continue
        subject_type = rule.get("subject_type_key", "food")
        if subject_type not in types:
            raise RuntimeError(f"subject type {subject_type!r} not in ontology of kb {kb_id}")
        body = {
            "name": name,
            "description": rule["description"],
            "subject_type_id": types[subject_type],
            "conclusion": rule["conclusion"]["kind"],
            "conclude_predicate_id": attr_ids[rule["conclusion"]["attribute_key"]],
            "conclude_value": rule["conclusion"]["value"],
            "conditions": [
                {"group": c.get("group", 0), "predicate_id": attr_ids[c["attribute_key"]],
                 "op": c["op"], "operand": c["operand"]}
                for c in rule["conditions"]
            ],
        }
        r = s.post(base + f"/api/v1/kbs/{kb_id}/rules", json=body, timeout=60)
        if not r.ok:
            raise RuntimeError(f"create rule {name}: {r.status_code} {r.text[:500]}")
        rule_ids[rule["rule_key"]] = r.json()["id"]
        print(f"  created rule {name}")

    print("running inference...")
    r = s.post(base + f"/api/v1/kbs/{kb_id}/inference/run", timeout=180)
    if not r.ok:
        raise RuntimeError(f"inference: {r.status_code} {r.text[:500]}")
    report = r.json()
    print("  inference report:", json.dumps(report, ensure_ascii=False))

    print("exporting derived conclusions...")
    derived_rows = []
    for rule in meta["rule_defs"]:
        rid = rule_ids[rule["rule_key"]]
        page = s.get(base + f"/api/v1/kbs/{kb_id}/rules/{rid}/matches", params={"per": 100}, timeout=60).json()
        matches = page.get("matches", [])
        total_m = page.get("total", len(matches))
        print(f"  {rule['name']}: {total_m} matches (expected {rule.get('expected_matches', '?')})")
        for m in matches:
            derived_rows.append({
                "rule_key": rule["rule_key"],
                "rule_name": rule["name"],
                "rule_id": rid,
                "entity": m["entity"],
                "entity_id": m["entity_id"],
                "concluded_attribute": m["relation_predicate"],
                "concluded_value": m["concluded"],
                "premises": m.get("premises", []),
                "derived_id": m["derived_id"],
                "review_status": "pending",
            })
    out_path = os.path.join(ds, "business_rule_conclusions.jsonl")
    with open(out_path, "w", encoding="utf-8") as f:
        for row in derived_rows:
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
    state = {
        "kb_id": kb_id,
        "attribute_ids": attr_ids,
        "rule_ids": rule_ids,
        "inference_report": report,
        "exported_conclusions": len(derived_rows),
    }
    json.dump(state, open(args.state, "w", encoding="utf-8"), ensure_ascii=False, indent=2)
    print(f"wrote {out_path} ({len(derived_rows)} rows)")


if __name__ == "__main__":
    main()
