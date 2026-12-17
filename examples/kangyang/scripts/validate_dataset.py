# -*- coding: utf-8 -*-
"""数据集验收校验脚本（可重复运行）。"""
import json
import os
import sys
from collections import Counter, defaultdict

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DATA = os.path.join(ROOT, "dataset")

REQUIRED_FIELDS = [
    "knowledge_id", "domain", "subject", "predicate", "predicate_label", "object",
    "knowledge_text", "applicable_population", "relation_type", "relation_category",
    "qualifiers", "evidence", "usage", "review_status",
]
DOMAIN_TARGETS = {
    "老年慢性疾病知识": 800, "疾病症状及异常表型知识": 700, "健康风险因素知识": 600,
    "健康指标及评估知识": 400, "膳食与食物营养知识": 1500, "运动与康复知识": 500,
    "睡眠与生活方式知识": 350, "心理与认知健康知识": 400, "老年护理与失能预防知识": 400,
    "疾病预防与健康教育知识": 350, "健康干预禁忌及注意事项": 300, "康养评估及服务管理知识": 200,
}
SOURCE_TARGETS = {"medlineplus": 2800, "nhc": 700, "hpo": 1000, "usda": 1500, "research": 500}


def main():
    atoms = [json.loads(l) for l in open(os.path.join(DATA, "knowledge_atoms.jsonl"), encoding="utf-8")]
    ontology = json.load(open(os.path.join(DATA, "ontology.json"), encoding="utf-8"))
    stats = json.load(open(os.path.join(DATA, "stats.json"), encoding="utf-8"))
    rel = {r["key"]: r for r in ontology["relations"]}
    checks = []

    def check(name, ok, detail=""):
        checks.append((name, bool(ok), detail))
        print(("PASS " if ok else "FAIL ") + name + (f" — {detail}" if detail else ""))

    check("知识原子总数 >= 6500", len(atoms) >= 6500, f"实际 {len(atoms)}")
    for dom, target in DOMAIN_TARGETS.items():
        n = sum(1 for a in atoms if a["domain"] == dom)
        check(f"知识域达标：{dom}", n >= target, f"{n} >= {target}")
    for src, target in SOURCE_TARGETS.items():
        n = sum(1 for a in atoms if a["source_key"] == src)
        check(f"来源达标：{src}", n >= target, f"{n} >= {target}")
    check("知识域 >= 10 类", len({a["domain"] for a in atoms}) >= 10, str(len({a["domain"] for a in atoms})))

    # 字段与证据完整性
    missing = [a.get("knowledge_id") for a in atoms if any(f not in a for f in REQUIRED_FIELDS)]
    check("必填字段完整", not missing, f"缺字段 {len(missing)}")
    trace = [a for a in atoms if a["evidence"].get("source_name") and a["evidence"].get("source_url")
             and a["evidence"].get("source_version") and a["evidence"].get("locator")]
    check("证据可追溯率 = 100%", len(trace) == len(atoms), f"{len(trace)}/{len(atoms)}")
    check("所有知识原子有知识文本", all(a["knowledge_text"].strip() for a in atoms))
    check("审核状态明确", all(a["review_status"] == "pending" for a in atoms), "pending（待专家审核）")

    # 语义去重
    key = lambda a: (a["subject"]["type_key"], a["subject"]["name"], a["predicate"],
                     a["object"]["type_key"], a["object"]["name"])
    dup = len(atoms) - len({key(a) for a in atoms})
    check("重复知识率 <= 2%", dup / len(atoms) <= 0.02, f"{dup}/{len(atoms)} = {dup/len(atoms):.2%}")
    dup_text = len(atoms) - len({a["knowledge_text"] for a in atoms})
    check("知识文本唯一率", dup_text == 0, f"重复文本 {dup_text}")

    # 类型一致性、定义域/值域
    cls = defaultdict(set)
    for a in atoms:
        cls[a["subject"]["name"]].add(a["subject"]["type_key"])
        cls[a["object"]["name"]].add(a["object"]["type_key"])
    multi = [n for n, s in cls.items() if len(s) > 1]
    check("实体类别唯一", not multi, f"冲突 {len(multi)}")
    violations = []
    for a in atoms:
        r = rel[a["predicate"]]
        if a["subject"]["type_key"] not in r["domains"] or a["object"]["type_key"] not in r["ranges"]:
            violations.append(a["knowledge_id"])
    check("本体定义域/值域一致", not violations, f"违规 {len(violations)}")
    check("语义关系类型 >= 15", len({a["predicate"] for a in atoms}) >= 15,
          f"实际 {len({a['predicate'] for a in atoms})} 类")
    check("实体类型 >= 12", len({a["subject"]["type_key"] for a in atoms} |
                              {a["object"]["type_key"] for a in atoms}) >= 12,
          f"实例类别 {len(set().union(*cls.values()))} 类")
    cats = Counter(a["relation_category"] for a in atoms)
    check("四类关系齐全（事实/统计关联/因果/推荐）",
          all(cats.get(k, 0) > 0 for k in ("fact", "statistical_association", "causal", "recommendation")),
          str(dict(cats)))

    # 关系一致性：安全优先 + 消除同义近重复
    pair_preds = defaultdict(set)
    for a in atoms:
        pair_preds[(a["subject"]["name"], a["object"]["name"])].add(a["predicate"])
    conflicts = [k for k, v in pair_preds.items()
                 if "CONTRAINDICATED_FOR" in v and ({"RECOMMENDED_FOR", "APPLICABLE_TO"} & v)]
    check("禁忌与推荐无矛盾（同一主体-人群）", not conflicts, f"冲突 {len(conflicts)}")
    syn = [k for k, v in pair_preds.items()
           if {"RECOMMENDED_FOR", "APPLICABLE_TO"} <= v or {"PREVENTS", "REDUCES_RISK_OF"} <= v]
    check("同义关系近重复为 0", not syn, f"近重复 {len(syn)}")
    self_loops = [a["knowledge_id"] for a in atoms if a["subject"]["name"] == a["object"]["name"]]
    check("无自环知识", not self_loops, f"自环 {len(self_loops)}")
    contra = [a for a in atoms if a["predicate"] == "HAS_CONTRAINDICATION"]
    contra_conditions = {a["object"]["name"] for a in contra}
    check("禁忌条件实体多样性 >= 30", len(contra_conditions) >= 30,
          f"唯一禁忌条件 {len(contra_conditions)}，禁忌边 {len(contra)}")
    check("禁忌关系均有禁忌条件对象", all(a["object"]["type_key"] == "contraindication" for a in contra))

    # 网络连通性
    adj = defaultdict(set)
    for a in atoms:
        s = (a["subject"]["type_key"], a["subject"]["name"])
        o = (a["object"]["type_key"], a["object"]["name"])
        adj[s].add(o)
        adj[o].add(s)
    seen, comps = set(), []
    for n in adj:
        if n in seen:
            continue
        stack, comp = [n], []
        seen.add(n)
        while stack:
            x = stack.pop()
            comp.append(x)
            for y in adj[x]:
                if y not in seen:
                    seen.add(y)
                    stack.append(y)
        comps.append(comp)
    comps.sort(key=len, reverse=True)
    check("网络仅 1 个连通分量（无孤立知识）", len(comps) == 1,
          f"实体 {len(adj)}，最大连通分量 {len(comps[0])}，原子 {len(atoms)}")
    deg = sorted(len(v) for v in adj.values())
    check("网络平均度 >= 3", sum(deg) / len(deg) >= 3, f"平均度 {sum(deg)/len(deg):.2f}，中位数 {deg[len(deg)//2]}")
    check("无孤立实体且实体最小度 >= 2", min(deg) >= 2, f"最小度 {min(deg)}，度<=1 实体 {sum(1 for d in deg if d <= 1)}")
    # 关键营养/评估实体必须富关联（非孤儿）
    entity_deg = {k[1]: d for k, d in ((node, len(v)) for node, v in adj.items())}
    key_entities = ["维生素B12", "维生素C", "叶酸", "老年综合评估"]
    key_deg = {n: entity_deg.get(n, 0) for n in key_entities}
    check("关键营养素/评估实体非孤儿（度>=10）", all(v >= 10 for v in key_deg.values()), str(key_deg))
    # 每个营养素至少有 5 条临床功能/健康关系（非食物含有）
    nutrient_clinical = Counter()
    for a in atoms:
        if a["subject"]["type_key"] == "nutrient" and a["predicate"] != "CONTAINS":
            nutrient_clinical[a["subject"]["name"]] += 1
    nutrients = {a["subject"]["name"] for a in atoms if a["subject"]["type_key"] == "nutrient"}
    check("所有营养素均有 >=5 条临床功能关系", all(nutrient_clinical[n] >= 5 for n in nutrients),
          f"营养素 {len(nutrients)} 个，最少 {min(nutrient_clinical.values()) if nutrient_clinical else 0}")

    # 图神经网络导出文件
    for f in ("gnn_nodes.csv", "gnn_edges.csv", "causal_edges.jsonl", "entities.json"):
        p = os.path.join(DATA, f)
        check(f"导出文件存在：{f}", os.path.exists(p) and os.path.getsize(p) > 0)

    failed = [c for c in checks if not c[1]]
    report = {
        "total_atoms": len(atoms), "checks": len(checks), "failed": len(failed),
        "passed": len(checks) - len(failed),
        "details": [{"name": n, "ok": ok, "detail": d} for n, ok, d in checks],
    }
    os.makedirs(os.path.join(ROOT, "reports"), exist_ok=True)
    json.dump(report, open(os.path.join(ROOT, "reports", "dataset_validation.json"), "w", encoding="utf-8"),
              ensure_ascii=False, indent=2)
    print(f"\n== {report['passed']}/{report['checks']} checks passed ==")
    return 0 if not failed else 1


if __name__ == "__main__":
    sys.exit(main())
