# -*- coding: utf-8 -*-
import json, os
from collections import Counter, defaultdict
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
D = os.path.join(ROOT, "nhc_standards", "dataset")
atoms = [json.loads(l) for l in open(os.path.join(D, "knowledge_atoms.jsonl"), encoding="utf-8")]
onto = json.load(open(os.path.join(D, "ontology.json"), encoding="utf-8"))
rel = {r["key"]: r for r in onto["relations"]}
checks = []
def check(name, ok, detail=""):
    checks.append((name, bool(ok), detail))
    print(("PASS " if ok else "FAIL ") + name + (f" — {detail}" if detail else ""))
check("标准图谱知识原子 >= 1000", len(atoms) >= 1000, str(len(atoms)))
check("7 项标准全部成图", len({a["qualifiers"].get("标准编号") for a in atoms}) == 7,
      str(sorted({a["qualifiers"].get("标准编号") for a in atoms})))
check("必填字段完整", all(all(k in a for k in ["knowledge_id","domain","subject","predicate","predicate_label","object","knowledge_text","qualifiers","evidence","review_status"]) for a in atoms))
check("证据可追溯率 100%", all(a["evidence"]["source_url"] and a["evidence"]["source_version"] and a["evidence"]["locator"] for a in atoms))
check("重复知识率 0%", len(atoms) == len({(a["subject"]["type_key"],a["subject"]["name"],a["predicate"],a["object"]["type_key"],a["object"]["name"]) for a in atoms}))
viol = [a["knowledge_id"] for a in atoms if a["subject"]["type_key"] not in rel[a["predicate"]]["domains"] or a["object"]["type_key"] not in rel[a["predicate"]]["ranges"]]
check("定义域/值域一致", not viol, f"违规 {len(viol)}")
adj = defaultdict(set)
for a in atoms:
    s = (a["subject"]["type_key"], a["subject"]["name"]); o = (a["object"]["type_key"], a["object"]["name"])
    adj[s].add(o); adj[o].add(s)
seen=set(); comps=[]
for n in adj:
    if n in seen: continue
    st=[n]; seen.add(n); c=[]
    while st:
        x=st.pop(); c.append(x)
        for y in adj[x]:
            if y not in seen: seen.add(y); st.append(y)
    comps.append(c)
comps.sort(key=len, reverse=True)
deg=[len(v) for v in adj.values()]
check("网络仅 1 个连通分量", len(comps)==1, f"实体 {len(adj)}，最大分量 {len(comps[0])}")
check("无孤立且最小度 >= 2", min(deg)>=2, f"最小度 {min(deg)}，实体 {len(adj)}")
check("关系类型 >= 12", len({a["predicate"] for a in atoms}) >= 12, f"实际 {len({a['predicate'] for a in atoms})}")
check("标准原文复核状态明确", all(a["evidence"]["verification_status"].endswith("pending_fulltext_review") for a in atoms))
failed=[c for c in checks if not c[1]]
report={"total_atoms":len(atoms),"checks":len(checks),"passed":len(checks)-len(failed),"failed":len(failed),
        "details":[{"name":n,"ok":o,"detail":d} for n,o,d in checks]}
json.dump(report, open(os.path.join(ROOT, "reports", "nhc_standards_validation.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2)
print(f"== {report['passed']}/{report['checks']} checks passed ==")
