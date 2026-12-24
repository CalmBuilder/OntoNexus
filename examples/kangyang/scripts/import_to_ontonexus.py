# -*- coding: utf-8 -*-
"""把康养知识图谱数据集导入 OntoNexus。

旧版 CLI 参考：OntoNexus 的「导入」页已支持结构化数据集导入，无需运行本脚本。

流程：
  1. 注册/登录首个管理员，创建工作区/知识库（幂等）
  2. 通过 API 创建 14 个实体类与 23 个语义关系（本体）
  3. 创建 statements 来源，把知识原子按批次推送为开放陈述（无需 LLM）
  4. 等待抽取完成，人工规则绑定类别词 -> 实体类（等价于审核队列中确认）
  5. 触发图谱重建，使每条“谓词=已声明关系标签”的陈述按本体自动绑定并物化为类型化事实
  6. 校验节点/边/类型化事实/证据与来源，输出导入报告

用法：
  python3 import_to_ontonexus.py --base http://127.0.0.1:1516 \
      --dataset ../dataset/knowledge_atoms.jsonl --kb-name "康养轻量级知识图谱"
"""
import argparse
import json
import os
import sys
import time
import urllib.parse
from collections import Counter, defaultdict

import requests

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)

DEFAULT_EMAIL = "admin@kangyang.local"
DEFAULT_PASSWORD = "kangyang12345"

# 与 dataset/ontology.json 一致的类别顺序与中文类别词
CLASS_LABELS = {
    "disease": "疾病",
    "symptom": "症状",
    "risk_factor": "风险因素",
    "health_indicator": "健康指标",
    "food": "食物",
    "nutrient": "营养素",
    "exercise": "运动方式",
    "intervention": "干预措施",
    "population": "人群",
    "contraindication": "禁忌条件",
    "health_goal": "健康目标",
    "assessment_method": "评估方法",
}
CLASS_BY_LABEL = {v: k for k, v in CLASS_LABELS.items()}


class Client:
    def __init__(self, base):
        self.base = base.rstrip("/")
        self.s = requests.Session()
        self.s.headers.update({"Accept": "application/json"})

    def req(self, method, path, **kw):
        url = self.base + path
        timeout = kw.pop("timeout", 120)
        for attempt in range(5):
            try:
                r = self.s.request(method, url, timeout=timeout, **kw)
                break
            except requests.RequestException as e:
                if attempt == 4:
                    raise
                print(f"  retry {method} {path}: {e}")
                time.sleep(2)
        try:
            data = r.json() if r.content else None
        except Exception:
            data = r.text
        if not r.ok:
            raise RuntimeError(f"{method} {path} -> {r.status_code}: {str(data)[:500]}")
        return data


def db_query(container, sql):
    import subprocess
    p = subprocess.run(
        ["docker", "exec", container, "psql", "-U", "ontonexus", "-d", "ontonexus", "-tAc", sql],
        capture_output=True, text=True,
    )
    if p.returncode != 0:
        raise RuntimeError(p.stderr[:500])
    return p.stdout.strip()


def wait_until(desc, fn, timeout=900, interval=5):
    t0 = time.time()
    last = None
    while time.time() - t0 < timeout:
        v = fn()
        if v != last:
            print(f"  [{int(time.time()-t0):4d}s] {desc}: {v}", flush=True)
            last = v
        if v is True:
            return True
        time.sleep(interval)
    print(f"  TIMEOUT waiting for {desc}; last={last}", flush=True)
    return False


def login_or_register(c, email, password, state):
    try:
        res = c.req("POST", "/api/v1/auth/login", json={"email": email, "password": password})
        print("logged in as", res.get("user", {}).get("email"))
        return res.get("workspace")
    except RuntimeError:
        res = c.req("POST", "/api/v1/auth/register", json={
            "email": email, "password": password,
            "display_name": "康养知识图谱管理员", "org_name": "康养知识工程",
        })
        print("registered admin", res.get("user", {}).get("email"),
              "workspace", res.get("workspace", {}).get("id"))
        return res.get("workspace")


def build_payload(atoms_batch, batch_idx):
    entities = {}
    s = []
    for a in atoms_batch:
        st = a["subject"]
        ot = a["object"]
        for ent in (st, ot):
            key = ent["name"].strip()
            kind = CLASS_LABELS[ent["type_key"]]
            if key in entities and entities[key][1] != kind:
                raise RuntimeError(f"conflicting kind word for {key}: {entities[key]} vs {kind}")
            entities[key] = [key, kind, True]
        quals = {str(k): str(v) for k, v in a.get("qualifiers", {}).items()}
        quals["知识陈述"] = a["knowledge_text"]
        quals["证据链接"] = a["evidence"]["source_url"]
        s.append([
            None,
            st["name"].strip(),
            a["predicate_label"],
            ot["name"].strip(),
            None,
            quals,
            None,
            None,
        ])
    return {
        "external_id": f"kangyang-atoms-{batch_idx:04d}",
        "doc_time": "2026-12-15T00:00:00Z",
        "e": list(entities.values()),
        "s": s,
        "n": [],
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default=os.environ.get("ONTONEXUS_BASE", "http://127.0.0.1:1516"))
    ap.add_argument("--dataset", default=os.path.join(ROOT, "dataset", "knowledge_atoms.jsonl"))
    ap.add_argument("--ontology", default=os.path.join(ROOT, "dataset", "ontology.json"))
    ap.add_argument("--kb-name", default="康养轻量级知识图谱")
    ap.add_argument("--state", default=os.path.join(ROOT, "ontonexus_import_state.json"))
    ap.add_argument("--email", default=DEFAULT_EMAIL)
    ap.add_argument("--password", default=DEFAULT_PASSWORD)
    ap.add_argument("--limit", type=int, default=0, help="仅导入前 N 条（测试用）")
    ap.add_argument("--db-container", default=os.environ.get("ONTONEXUS_DB_CONTAINER", "ontonexus-kangyang-db"))
    ap.add_argument("--batch-size", type=int, default=30)
    ap.add_argument("--skip-push", action="store_true")
    ap.add_argument("--wait-timeout", type=int, default=1200)
    ap.add_argument("--report", default=os.path.join(ROOT, "reports", "ontonexus_import_report.json"))
    args = ap.parse_args()

    atoms = []
    with open(args.dataset, encoding="utf-8") as f:
        for line in f:
            if line.strip():
                atoms.append(json.loads(line))
    if args.limit:
        atoms = atoms[:args.limit]
    print(f"loaded {len(atoms)} knowledge atoms from {args.dataset}")
    ontology = json.load(open(args.ontology, encoding="utf-8"))
    CLASS_LABELS.update({c["key"]: c["label"] for c in ontology.get("classes", [])})
    CLASS_BY_LABEL.clear()
    CLASS_BY_LABEL.update({v: k for k, v in CLASS_LABELS.items()})

    state = {}
    if os.path.exists(args.state):
        try:
            state = json.load(open(args.state, encoding="utf-8"))
        except Exception:
            state = {}
    state.pop("ingest_token", None)
    c = Client(args.base)
    c.req("GET", "/api/v1/health")
    ws = login_or_register(c, args.email, args.password, state)
    ws_id = state.get("workspace_id") or (ws or {}).get("id")
    if not ws_id:
        wss = c.req("GET", "/api/v1/workspaces")
        ws_id = wss[0]["id"]
    state["workspace_id"] = ws_id

    # --- KB ---
    kb_id = state.get("kb_id")
    if not kb_id:
        existing = c.req("GET", f"/api/v1/workspaces/{ws_id}/kbs")
        hit = next((k for k in existing if k.get("name") == args.kb_name), None)
        if hit:
            kb_id = hit["id"]
        else:
            kb = c.req("POST", f"/api/v1/workspaces/{ws_id}/kbs", json={
                "name": args.kb_name, "kind": "knowledge", "visibility": "open",
                "description": "面向老年健康风险评估与个性化康养方案生成的轻量级领域知识图谱；7300 条可追溯知识原子，由 MedlinePlus、HPO、USDA FoodData Central、2026 老年健康行业标准与 ClinicalTrials.gov 构建。",
            })
            kb_id = kb["id"]
        state["kb_id"] = kb_id
    print("kb:", kb_id)
    # 关闭自动扩展/自动类型消解，避免无模型环境下产生无意义任务
    try:
        c.req("PATCH", f"/api/v1/kbs/{kb_id}", json={
            "auto_extend_ontology": False, "auto_type_resolution": False,
            "ontology_lang": "zh", "governance": False,
        })
    except Exception as e:
        print("patch kb warning:", str(e)[:200])

    # --- ontology ---
    classes = c.req("GET", f"/api/v1/kbs/{kb_id}/ontology")
    class_by_key = {x["key"]: x["id"] for x in classes.get("entity_types", [])}
    rel_by_key = {x["key"]: x["id"] for x in classes.get("relation_types", [])}
    for cl in ontology["classes"]:
        if cl["key"] not in class_by_key:
            res = c.req("POST", f"/api/v1/kbs/{kb_id}/ontology/entity-types", json={
                "key": cl["key"], "label": cl["label"], "description": cl.get("description", ""),
            })
            class_by_key[cl["key"]] = res["id"]
    print("classes:", len(class_by_key))
    for rel in ontology["relations"]:
        rkey = rel["key"].lower()
        if rkey not in rel_by_key:
            body = {
                "key": rkey, "label": rel["label"], "temporal": rel.get("temporal", "eternal"),
                "description": rel.get("description", ""), "kind": "relation",
                "is_transitive": bool(rel.get("is_transitive", False)),
                "is_symmetric": bool(rel.get("is_symmetric", False)),
                "is_asymmetric": bool(rel.get("is_asymmetric", False)),
                "is_irreflexive": bool(rel.get("is_irreflexive", False)),
                "domains": [class_by_key[k] for k in rel["domains"] if k in class_by_key],
                "ranges": [class_by_key[k] for k in rel["ranges"] if k in class_by_key],
            }
            res = c.req("POST", f"/api/v1/kbs/{kb_id}/ontology/relation-types", json=body)
            rel_by_key[rkey] = res["id"]
    # 属性类关系（kind=attribute）也随本体一起导入，供业务规则读取
    for attr in ontology.get("attributes", []):
        akey = attr["key"].lower()
        if akey not in rel_by_key:
            body = {
                "key": akey, "label": attr["label"], "temporal": "state",
                "description": attr.get("description", ""), "kind": "attribute",
                "datatype": attr.get("datatype", "text"),
                "domains": [class_by_key[k] for k in attr.get("domains", []) if k in class_by_key],
            }
            if attr.get("unit"):
                body["unit"] = attr["unit"]
            res = c.req("POST", f"/api/v1/kbs/{kb_id}/ontology/relation-types", json=body)
            rel_by_key[akey] = res["id"]
    print("relations:", len(rel_by_key))
    state["ontology"] = {"class_by_key": class_by_key, "rel_by_key": rel_by_key}
    json.dump(state, open(args.state, "w", encoding="utf-8"), ensure_ascii=False, indent=2)

    # --- statements source ---
    source_id = state.get("source_id")
    ingest_token = state.get("ingest_token")
    if not source_id:
        sources = c.req("GET", f"/api/v1/kbs/{kb_id}/sources").get("sources", [])
        hit = next((s for s in sources if s.get("kind") == "statements"), None)
        if hit:
            source_id = hit["id"]
        else:
            res = c.req("POST", f"/api/v1/kbs/{kb_id}/sources", json={
                "kind": "statements", "name": f"康养知识原子（{len(atoms)}条）", "config": {},
            })
            source_id = res["source"]["id"]
            ingest_token = res.get("ingest_token")
        state["source_id"] = source_id
        json.dump(state, open(args.state, "w", encoding="utf-8"), ensure_ascii=False, indent=2)
    if not ingest_token:
        tok = c.req("GET", f"/api/v1/kbs/{kb_id}/sources/{source_id}/token")
        ingest_token = tok.get("ingest_token")
        if not ingest_token:
            raise RuntimeError("could not obtain statements source ingest token")
    print("statements source:", source_id)

    # --- push batches ---
    pushed_file = os.path.join(ROOT, f"ontonexus_push_state_{source_id[:8]}.json")
    pushed = set()
    if os.path.exists(pushed_file):
        pushed = set(json.load(open(pushed_file, encoding="utf-8")))
    if not args.skip_push:
        batches = []
        cur, cur_len = [], 0
        for a in atoms:
            cur.append(a)
            if len(cur) >= args.batch_size:
                batches.append(cur)
                cur = []
        if cur:
            batches.append(cur)
        print(f"pushing {len(batches)} batches...")
        for idx, batch in enumerate(batches, 1):
            ext = f"kangyang-atoms-{idx:04d}"
            if ext in pushed:
                continue
            payload = build_payload(batch, idx)
            body = json.dumps(payload, ensure_ascii=False)
            if len(body.encode("utf-8")) > 64000:
                # 再切小
                for j in range(0, len(batch), max(1, len(batch) // 2)):
                    sub = batch[j:j + max(1, len(batch) // 2)]
                    payload = build_payload(sub, idx * 100 + j)
                    body = json.dumps(payload, ensure_ascii=False)
                    r = requests.post(f"{args.base.rstrip('/')}/api/v1/sources/{source_id}/statements",
                                      headers={"Authorization": f"Bearer {ingest_token}",
                                               "Content-Type": "application/json"},
                                      data=body.encode("utf-8"), timeout=120)
                    if not r.ok:
                        raise RuntimeError(f"push {ext}/{j} -> {r.status_code} {r.text[:300]}")
            else:
                r = requests.post(f"{args.base.rstrip('/')}/api/v1/sources/{source_id}/statements",
                                  headers={"Authorization": f"Bearer {ingest_token}",
                                           "Content-Type": "application/json"},
                                  data=body.encode("utf-8"), timeout=120)
                if not r.ok:
                    raise RuntimeError(f"push {ext} -> {r.status_code} {r.text[:300]}")
            pushed.add(ext)
            if idx % 20 == 0 or idx == len(batches):
                print(f"  pushed batch {idx}/{len(batches)}", flush=True)
                json.dump(sorted(pushed), open(pushed_file, "w", encoding="utf-8"))
        json.dump(sorted(pushed), open(pushed_file, "w", encoding="utf-8"))
        print("push complete")

    # --- wait ingestion + extraction ---
    use_db = True
    try:
        db_query(args.db_container, "select 1;")
    except Exception as e:
        print("db container unavailable; will use time-based wait:", str(e)[:120])
        use_db = False
    if use_db:
        kb_sql = kb_id.replace("'", "''")
        def docs_done():
            out = db_query(args.db_container, f"""
                select status || '/' || coalesce(graph_status,'none') || '=' || count(*)
                from documents where kb_id='{kb_sql}' and deleted_at is null
                group by status, graph_status order by 1;""")
            print("    docs:", out.replace("\n", " | "), flush=True)
            done = db_query(args.db_container, f"""
                select count(*) from documents where kb_id='{kb_sql}' and deleted_at is null
                  and status='ready' and coalesce(graph_status,'') not in ('queued','extracting');""")
            total = db_query(args.db_container, f"select count(*) from documents where kb_id='{kb_sql}' and deleted_at is null;")
            return int(total or 0) > 0 and int(done or 0) == int(total)
        print("waiting for statements documents extraction...")
        wait_until("documents extracted", docs_done, timeout=args.wait_timeout, interval=5)
    else:
        time.sleep(30)

    # --- bind kind words ---
    kind_words = sorted({CLASS_LABELS[x["subject"]["type_key"]] for x in atoms} |
                        {CLASS_LABELS[x["object"]["type_key"]] for x in atoms})
    for kw in kind_words:
        key = CLASS_BY_LABEL[kw]
        try:
            c.req("POST", f"/api/v1/kbs/{kb_id}/review/alignment/kind-words/{urllib.parse.quote(kw)}",
                  json={"class": key})
            print("bound kind word:", kw, "->", key)
        except Exception as e:
            print("bind kind word failed:", kw, str(e)[:300])
    state["kind_words_bound"] = kind_words
    json.dump(state, open(args.state, "w", encoding="utf-8"), ensure_ascii=False, indent=2)

    # --- rebuild graph to apply typings + declared phrase bindings + materialize ---
    print("rebuilding graph (purge + re-extract with bound types)...")
    res = c.req("POST", f"/api/v1/kbs/{kb_id}/graph/rebuild")
    print("rebuild:", res)
    if use_db:
        kb_sql = kb_id.replace("'", "''")
        def graph_materialized():
            out = db_query(args.db_container, f"""
                select coalesce(graph_status,'none') || '=' || count(*)
                from documents where kb_id='{kb_sql}' and deleted_at is null
                group by graph_status order by 1;""")
            typed = db_query(args.db_container, f"""
                select count(*) from facts where kb_id='{kb_sql}' and layer='typed' and invalidated_at is null;""")
            typed_k = db_query(args.db_container, f"""
                select count(*) from facts f join relation_types rt on rt.id=f.predicate_id
                where f.kb_id='{kb_sql}' and f.layer='typed' and f.invalidated_at is null
                  and rt.key <> 'known_as';""")
            openf = db_query(args.db_container, f"""
                select count(*) from facts where kb_id='{kb_sql}' and layer='open' and invalidated_at is null;""")
            ent = db_query(args.db_container, f"""
                select count(*), count(type_id) from entities where kb_id='{kb_sql}' and merged_into is null;""")
            print(f"    graph_status: {out.replace(chr(10),' | ')} | open={openf} typed={typed} typed_knowledge={typed_k} entities={ent}", flush=True)
            return int(openf or 0) >= len(atoms) and int(typed_k or 0) >= len(atoms)
        wait_until("typed facts materialized", graph_materialized, timeout=args.wait_timeout, interval=5)

    # --- verification ---
    ov = c.req("GET", f"/api/v1/kbs/{kb_id}/graph/overview?limit=10")
    print("graph overview:", {k: ov.get(k) for k in ("total_nodes", "total_edges")})
    report = {"kb_id": kb_id, "workspace_id": ws_id, "source_id": source_id,
              "atoms": len(atoms), "kind_words": kind_words, "push_batches": len(pushed)}
    if use_db:
        kb_sql = kb_id.replace("'", "''")
        report["db"] = {
            "documents": db_query(args.db_container, f"select count(*) from documents where kb_id='{kb_sql}' and deleted_at is null;"),
            "entities_total": db_query(args.db_container, f"select count(*) from entities where kb_id='{kb_sql}' and merged_into is null;"),
            "entities_typed": db_query(args.db_container, f"select count(*) from entities where kb_id='{kb_sql}' and merged_into is null and type_id is not null;"),
            "open_facts": db_query(args.db_container, f"select count(*) from facts where kb_id='{kb_sql}' and layer='open' and invalidated_at is null;"),
            "typed_facts": db_query(args.db_container, f"select count(*) from facts where kb_id='{kb_sql}' and layer='typed' and invalidated_at is null;"),
            "typed_knowledge_facts": db_query(args.db_container, f"select count(*) from facts f join relation_types rt on rt.id=f.predicate_id where f.kb_id='{kb_sql}' and f.layer='typed' and f.invalidated_at is null and rt.key <> 'known_as';"),
            "type_bindings": db_query(args.db_container, f"select string_agg(kind_word||'->'||status, ', ' order by kind_word) from type_bindings where kb_id='{kb_sql}';"),
            "phrase_bindings": db_query(args.db_container, f"select status||'='||count(*) from phrase_bindings where kb_id='{kb_sql}' group by status order by 1;"),
            "entity_types": db_query(args.db_container, f"select t.label||'='||count(*) from entities e join entity_types t on t.id=e.type_id where e.kb_id='{kb_sql}' and e.merged_into is null group by t.label order by count(*) desc;"),
            "typed_predicates": db_query(args.db_container, f"select rt.label||'='||count(*) from facts f join relation_types rt on rt.id=f.predicate_id where f.kb_id='{kb_sql}' and f.layer='typed' and f.invalidated_at is null group by rt.label order by count(*) desc;"),
        }
        for k, v in report["db"].items():
            print(f"  {k}: {v}")
    report["graph_overview"] = ov
    os.makedirs(os.path.dirname(args.report), exist_ok=True)
    json.dump(report, open(args.report, "w", encoding="utf-8"),
              ensure_ascii=False, indent=2)
    print("import done; report saved.")


if __name__ == "__main__":
    main()
