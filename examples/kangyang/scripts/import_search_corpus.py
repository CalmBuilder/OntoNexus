# -*- coding: utf-8 -*-
"""从知识原子数据集生成可读知识文档语料，并作为不抽取图谱的 API 来源导入 OntoNexus，
供页面「搜索」与问答检索使用（带向量索引）。"""
import json
import os
import time
from collections import defaultdict

import requests

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASE = "http://127.0.0.1:1516"
EMAIL = "admin@kangyang.local"
PASSWORD = "kangyang12345"


def safe_name(x):
    return x.replace("/", "_").replace(" ", "_")


def group_docs(atoms, title_prefix, key_field, group_name_fn, max_atoms=180):
    groups = defaultdict(list)
    for a in atoms:
        groups[group_name_fn(a)].append(a)
    docs = []
    for gname, items in sorted(groups.items()):
        items.sort(key=lambda a: (a["subject"]["type_key"], a["subject"]["name"], a["predicate"], a["object"]["name"]))
        for part, start in enumerate(range(0, len(items), max_atoms), 1):
            chunk = items[start:start + max_atoms]
            lines = [f"# {title_prefix} · {gname}（第{part}部分）", ""]
            by_subj = defaultdict(list)
            for a in chunk:
                by_subj[(a["subject"]["type"], a["subject"]["name"])].append(a)
            for (stype, sname), arr in sorted(by_subj.items()):
                lines.append(f"## {sname}（{stype}）")
                for a in arr:
                    pop = "、".join(a.get("applicable_population", [])[:3])
                    ev = a.get("evidence", {})
                    src = ev.get("source_name", "").split("（")[0]
                    loc = ev.get("locator", "")
                    lines.append(
                        f"- {a['knowledge_text']} [{a['knowledge_id']}；{a['predicate_label']}；"
                        f"适用人群：{pop}；证据：{src}（{loc}）]"
                    )
                lines.append("")
            docs.append({
                "group": gname, "safe_group": safe_name(gname), "part": part,
                "filename": f"{title_prefix}-{safe_name(gname)}-{part:02d}.md",
                "content": "\n".join(lines).strip() + "\n",
                "atoms": len(chunk),
            })
    return docs


def api_login(s):
    r = s.post(BASE + "/api/v1/auth/login", json={"email": EMAIL, "password": PASSWORD})
    r.raise_for_status()
    ws = s.get(BASE + "/api/v1/workspaces").json()[0]
    return ws


def ensure_api_source(s, kb_id):
    srcs = s.get(BASE + f"/api/v1/kbs/{kb_id}/sources").json().get("sources", [])
    hit = next((x for x in srcs if x.get("name") == "知识检索文档（不抽取图谱）"), None)
    if hit:
        source_id = hit["id"]
    else:
        r = s.post(BASE + f"/api/v1/kbs/{kb_id}/sources", json={
            "kind": "api", "name": "知识检索文档（不抽取图谱）", "config": {"extract": False},
        })
        r.raise_for_status()
        source_id = r.json()["source"]["id"]
    tok = s.get(BASE + f"/api/v1/kbs/{kb_id}/sources/{source_id}/token").json()["ingest_token"]
    return source_id, tok


def push_docs(source_id, token, docs, prefix):
    ok = 0
    for i, d in enumerate(docs, 1):
        body = {
            "filename": d["filename"],
            "content": d["content"],
            "external_id": f"{prefix}-{d.get('safe_group', d['group'])}-{d['part']:02d}",
            "doc_time": "2026-12-15T00:00:00Z",
        }
        r = requests.post(BASE + f"/api/v1/sources/{source_id}/ingest",
                          headers={"Authorization": f"Bearer {token}"},
                          json=body, timeout=120)
        if not r.ok:
            print("push failed", d["filename"], r.status_code, r.text[:200])
            raise SystemExit(1)
        ok += 1
        if i % 10 == 0 or i == len(docs):
            print(f"  pushed {i}/{len(docs)} docs", flush=True)
    return ok


def main():
    s = requests.Session()
    ws = api_login(s)
    kbs = {k["name"]: k["id"] for k in s.get(BASE + f"/api/v1/workspaces/{ws['id']}/kbs").json()}
    main_kb = kbs["康养轻量级知识图谱"]
    nhc_kb = kbs["国家卫健委2026老年健康标准图谱"]

    # 主图谱可读语料
    main_atoms = [json.loads(l) for l in open(os.path.join(ROOT, "dataset", "knowledge_atoms.jsonl"), encoding="utf-8")]
    main_docs_dir = os.path.join(ROOT, "search_corpus", "main")
    os.makedirs(main_docs_dir, exist_ok=True)
    main_docs = group_docs(main_atoms, "康养知识文档", "domain_key",
                           lambda a: a["domain"].replace("/", "_"))
    for d in main_docs:
        open(os.path.join(main_docs_dir, d["filename"]), "w", encoding="utf-8").write(d["content"])
    print("main corpus docs:", len(main_docs), "atoms:", sum(d["atoms"] for d in main_docs))

    # 标准图谱可读语料
    nhc_atoms = [json.loads(l) for l in open(os.path.join(ROOT, "nhc_standards", "dataset", "knowledge_atoms.jsonl"), encoding="utf-8")]
    nhc_docs_dir = os.path.join(ROOT, "search_corpus", "nhc_standards")
    os.makedirs(nhc_docs_dir, exist_ok=True)
    nhc_docs = group_docs(nhc_atoms, "卫健委标准文档", "domain_key",
                          lambda a: f"WS-T-{a['qualifiers'].get('标准编号','')}-{a['domain']}")
    for d in nhc_docs:
        open(os.path.join(nhc_docs_dir, d["filename"]), "w", encoding="utf-8").write(d["content"])
    print("nhc corpus docs:", len(nhc_docs), "atoms:", sum(d["atoms"] for d in nhc_docs))

    for kb_id, docs, prefix, label in [
        (main_kb, main_docs, "search-main", "main"),
        (nhc_kb, nhc_docs, "search-nhc", "nhc"),
    ]:
        source_id, token = ensure_api_source(s, kb_id)
        print(f"pushing {label} docs to source {source_id} ...")
        n = push_docs(source_id, token, docs, prefix)
        print(f"  {label}: pushed {n} docs")
    print("corpus generated and pushed; waiting for processing/embedding...")


if __name__ == "__main__":
    main()
