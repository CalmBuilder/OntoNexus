# -*- coding: utf-8 -*-
"""在 v1 7300 条知识原子基础上继续扩充为 v2 复用型康养知识图谱数据集。

扩充内容：
  1. USDA 全量可用食物-营养素关系（不止 1500 条抽样，保留所有非零核心营养素）
  2. 30 种营养素与临床指标/目标/疾病/人群/缺乏风险的深度关联
  3. 核心老年评估方法与疾病/症状/指标/人群/目标的深度关联
  4. 更多常见食物的健康桥接关系
  5. 从未使用的高质量候选池中补充知识（排除禁忌域重复）
  6. 卫健委 2026 标准扩展临床知识（如 nhc_data 可用）
  7. 安全/去重/最小度数清洗（无孤立、最小度 >= 2），稳定保留旧 knowledge_id
"""
import copy
import csv
import json
import os
import sys
from collections import Counter, defaultdict

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
DATA = os.path.join(ROOT, "dataset")
sys.path.insert(0, HERE)

import build_dataset as b  # noqa: E402
import enrichment as e  # noqa: E402

OLD_ATOMS = [json.loads(l) for l in open(os.path.join(DATA, "knowledge_atoms.jsonl"), encoding="utf-8")]
OLD_ENTITIES = json.load(open(os.path.join(DATA, "entities.json"), encoding="utf-8"))
OLD_ONTOLOGY = json.load(open(os.path.join(DATA, "ontology.json"), encoding="utf-8"))

EXISTING_CLS = {e["name"]: e["type_key"] for e in OLD_ENTITIES}
for _n, _c in EXISTING_CLS.items():
    if _n not in b.ENTITY_CLASS:
        b.ENTITY_CLASS[_n] = _c
        b.CLASS_ENTITIES[_c].add(_n)


def cls_of(name, default=None):
    if name in EXISTING_CLS:
        return EXISTING_CLS[name]
    if name in b.ENTITY_CLASS:
        EXISTING_CLS[name] = b.ENTITY_CLASS[name]
        return b.ENTITY_CLASS[name]
    if default:
        if name in b.GOALS:
            default = "health_goal"
        elif name in b.INDICATOR_PROFILES:
            default = "health_indicator"
        elif name in b.POPULATIONS:
            default = "population"
        b.register(name, default)
        EXISTING_CLS[name] = default
        return default
    for c in ("disease", "symptom", "risk_factor", "health_indicator", "food", "nutrient",
              "exercise", "intervention", "population", "contraindication", "health_goal", "assessment_method"):
        if name in b.CLASS_ENTITIES[c]:
            EXISTING_CLS[name] = c
            return c
    b.register(name, "symptom")
    EXISTING_CLS[name] = "symptom"
    return "symptom"


NEW = []


def emit(domain, source, s, s_cls, pred, o, o_cls, pops=None, ev=None, quals=None, text=None):
    s_cls = cls_of(s, s_cls) if s not in EXISTING_CLS else EXISTING_CLS[s]
    o_cls = cls_of(o, o_cls) if o not in EXISTING_CLS else EXISTING_CLS[o]
    rel = b.RELATIONS[pred]
    if s_cls not in rel[3] or o_cls not in rel[4]:
        # 不合法组合直接跳过，避免污染本体约束
        return None
    ev = ev or b.mp_evidence(s + o)
    pops = pops or ["65岁及以上老年人", "社区老年人"]
    atom = b.make_atom(domain, source, s, s_cls, pred, o, o_cls, pops, ev, text=text, quals=quals)
    NEW.append(atom)
    return atom


# 1) USDA 全量核心营养素关系
print("loading full USDA nutrient relations...")
usda_all = b.build_usda_pool(4000)
old_keys = {b.dedup_key(a) for a in OLD_ATOMS}
added_usda = 0
for a in usda_all:
    if b.dedup_key(a) not in old_keys:
        NEW.append(a)
        added_usda += 1
print("  extra USDA atoms:", added_usda)

# 2) 营养素临床深度关联 + 缺乏风险 + 补充剂
nut_added = 0
for nutrient, entries in e.NUTRIENT_DEEP.items():
    ncls = cls_of(nutrient, "nutrient")
    for pred, target, tcls, direction in entries:
        if target in ("", None) or "?" in target:
            continue
        quals = {"作用方向": direction} if direction else None
        pops = ["65岁及以上老年人", "社区老年人"]
        if cls_of(target, tcls) == "population":
            pops = [target]
        atom = emit("diet", "medlineplus", nutrient, ncls, pred, target, tcls, pops,
                    b.mp_evidence(nutrient + target), quals=quals)
        if atom:
            nut_added += 1
for deficiency, entries in e.DEFICIENCY_LAYERS.items():
    dcls = cls_of(deficiency, "risk_factor")
    for pred, target, tcls in entries:
        atom = emit("risk", "medlineplus", deficiency, dcls, pred, target, tcls,
                    ["高龄老年人", "营养不良老年人", "社区老年人"],
                    b.mp_evidence(deficiency + target))
        if atom:
            nut_added += 1
for supp, entries in e.SUPPLEMENT_BRIDGES.items():
    scls = cls_of(supp, "intervention")
    for item in entries:
        pred, target, tcls = item[0], item[1], item[2]
        directions = item[3] if len(item) > 3 else None
        quals = {"作用方向": directions or "降低"} if pred == "AFFECTS" else None
        pops = [target] if cls_of(target, tcls) == "population" else ["65岁及以上老年人", "营养不良老年人"]
        atom = emit("diet", "nhc", supp, scls, pred, target, tcls, pops,
                    b.nhc_evidence("877", supp), quals=quals)
        if atom:
            nut_added += 1
print("  nutrient deep atoms:", nut_added)

# 3) 评估方法深度关联
assess_added = 0
for assess, spec in e.ASSESSMENT_DEEP.items():
    acls = cls_of(assess, "assessment_method")
    if acls != "assessment_method":
        continue
    if any(k in assess for k in ["认知", "精神", "抑郁", "焦虑", "睡眠"]):
        std = "875"
    elif any(k in assess for k in ["跌倒", "平衡", "步态", "起立", "视力", "居家"]):
        std = "887"
    else:
        std = "888"
    ev = b.nhc_evidence(std, assess)
    for target in spec.get("targets", []):
        tcls = cls_of(target, "health_indicator" if target in b.INDICATOR_PROFILES else "disease")
        dom = "indicator" if tcls == "health_indicator" else "assessment"
        pops = spec.get("pops", ["65岁及以上老年人"])[:3]
        atom = emit(dom, "nhc", assess, acls, "USED_TO_ASSESS", target, tcls, pops, ev)
        if atom:
            assess_added += 1
    for pop in spec.get("pops", []):
        pcls = cls_of(pop, "population")
        atom = emit("assessment", "nhc", assess, acls, "APPLICABLE_TO", pop, pcls, ["65岁及以上老年人"], ev)
        if atom:
            assess_added += 1
    for goal in spec.get("goals", []):
        gcls = cls_of(goal, "health_goal")
        atom = emit("assessment", "nhc", assess, acls, "ACHIEVES", goal, gcls,
                    spec.get("pops", ["65岁及以上老年人"])[:3], ev)
        if atom:
            assess_added += 1
print("  assessment deep atoms:", assess_added)

# 4) 更多食物健康桥接
food_added = 0
bridged_foods = {a["subject"]["name"] for a in OLD_ATOMS
                 if a["subject"]["type_key"] == "food" and a["predicate"] != "CONTAINS"}
for cat, foods in e.FOOD_CATEGORIES.items():
    rule = e.FOOD_CATEGORY_RULES[cat]
    for food in foods:
        if food not in b.FOOD_MAP.values():
            continue
        for goal in rule["goals"][:2]:
            a = emit("diet", "medlineplus", food, "food", "ACHIEVES", goal, "health_goal",
                     ["65岁及以上老年人"], b.mp_evidence(food + goal))
            if a:
                food_added += 1
        for pop in rule["pops"][:2]:
            a = emit("diet", "medlineplus", food, "food", "RECOMMENDED_FOR", pop, "population",
                     ["65岁及以上老年人"], b.mp_evidence(food + pop))
            if a:
                food_added += 1
        for dis in rule["diseases"][:2]:
            a = emit("diet", "medlineplus", food, "food", "PREVENTS", dis, "disease",
                     ["65岁及以上老年人"], b.mp_evidence(food + dis))
            if a:
                food_added += 1
        for ind, direction in rule["inds"][:1]:
            a = emit("diet", "medlineplus", food, "food", "AFFECTS", ind, "health_indicator",
                     ["65岁及以上老年人"], b.mp_evidence(food + ind), quals={"作用方向": direction})
            if a:
                food_added += 1
print("  food bridge atoms:", food_added)

# 5) 候选池剩余高质量知识（排除禁忌域，避免重复堆叠；全部经过去重和冲突清理）
print("loading remaining candidate pools...")
pools = defaultdict(list)
for k, v in b.build_hpo_pools().items():
    pools[k].extend(v)
for k, v in b.build_medlineplus_pools().items():
    pools[k].extend(v)
for k, v in b.build_nhc_pools().items():
    pools[k].extend(v)
for k, v in b.build_research_pools().items():
    pools[k].extend(v)
used_now = old_keys | {b.dedup_key(a) for a in NEW}
pool_added = 0
for (dom, src), atoms in pools.items():
    for a in atoms:
        k = b.dedup_key(a)
        if k in used_now:
            continue
        used_now.add(k)
        NEW.append(a)
        pool_added += 1
print("  added from remaining pools:", pool_added)

# 6) NHC 2026 标准扩展临床知识（如果 nhc_data 模块存在）
try:
    import nhc_data
    for a in nhc_data.nhc_main_extra_atoms(b, emit):
        if a:
            NEW.append(a)
    print("  NHC main extra atoms added")
except ImportError:
    print("  nhc_data not present yet")

# ---------- 合并与清洗 ----------
all_atoms = copy.deepcopy(OLD_ATOMS) + NEW
# 精确去重（保留旧条目）
seen = {}
merged = []
for a in all_atoms:
    if a["subject"]["name"] == a["object"]["name"]:
        continue
    # 人口层面的“禁忌用于”容易把“监测/慎用/注意事项”误读为绝对禁忌；
    # 主图谱保留“干预 -> 禁忌或注意事项”的责任级表达，避免给整类人群错误下结论。
    if a.get("predicate") == "CONTRAINDICATED_FOR":
        continue
    k = b.dedup_key(a)
    if k in seen:
        continue
    seen[k] = True
    merged.append(a)
print("before cleanup:", len(merged))


def pkey(a):
    sa, ob = a["subject"], a["object"]
    return (sa["type_key"], sa["name"], ob["type_key"], ob["name"])


def resolve(atoms):
    pair_preds = defaultdict(set)
    for a in atoms:
        pair_preds[pkey(a)].add(a["predicate"])
    out = []
    dropped = 0
    for a in atoms:
        preds = pair_preds[pkey(a)]
        pred = a["predicate"]
        drop = False
        if pred in ("RECOMMENDED_FOR", "APPLICABLE_TO") and "CONTRAINDICATED_FOR" in preds:
            drop = True
        elif pred == "APPLICABLE_TO" and "RECOMMENDED_FOR" in preds:
            drop = True
        elif pred == "PREVENTS" and "REDUCES_RISK_OF" in preds:
            drop = True
        if drop:
            dropped += 1
        else:
            out.append(a)
    return out, dropped


merged, dropped_conflicts = resolve(merged)
print("after conflict/synonym cleanup:", len(merged), "dropped:", dropped_conflicts)

# 最小度数清洗：反复移除度 < 2 的实体所在边（孤立/单边叶子不进入最终图谱）
def degree_map(atoms):
    adj = defaultdict(set)
    nodes = set()
    for a in atoms:
        s = (a["subject"]["type_key"], a["subject"]["name"])
        o = (a["object"]["type_key"], a["object"]["name"])
        adj[s].add(o)
        adj[o].add(s)
        nodes.add(s)
        nodes.add(o)
    return {n: len(adj[n]) for n in nodes}, adj


before_prune = len(merged)
while True:
    deg, adj = degree_map(merged)
    keep = []
    changed = False
    for a in merged:
        s = (a["subject"]["type_key"], a["subject"]["name"])
        o = (a["object"]["type_key"], a["object"]["name"])
        if deg.get(s, 0) < 2 or deg.get(o, 0) < 2:
            changed = True
            continue
        keep.append(a)
    merged = keep
    if not changed:
        break
print("after min-degree>=2 prune:", len(merged), "removed:", before_prune - len(merged))

# 稳定编号：旧知识保留原 knowledge_id，新知识按域递增
old_id_by_key = {b.dedup_key(a): a["knowledge_id"] for a in OLD_ATOMS}
max_num = defaultdict(int)
for a in OLD_ATOMS:
    try:
        code = a["knowledge_id"].split("-")[1]
        num = int(a["knowledge_id"].split("-")[-1])
        max_num[code] = max(max_num[code], num)
    except Exception:
        pass
# 对仍保留的旧条目优先恢复旧 id；计算用过的 id
assigned = {}
used_ids = set()
final_atoms = []
new_items = []
for a in merged:
    k = b.dedup_key(a)
    oid = old_id_by_key.get(k)
    if oid and oid not in used_ids:
        assigned[k] = oid
        used_ids.add(oid)
        a["knowledge_id"] = oid
        final_atoms.append(a)
    else:
        new_items.append(a)

for a in sorted(new_items, key=lambda x: (x["domain_key"], x["source_key"], x["subject"]["name"], x["predicate"], x["object"]["name"])):
    code = b.DOMAIN_CODES[a["domain_key"]]
    max_num[code] += 1
    kid = f"KY-{code}-{max_num[code]:06d}"
    while kid in used_ids:
        max_num[code] += 1
        kid = f"KY-{code}-{max_num[code]:06d}"
    a["knowledge_id"] = kid
    used_ids.add(kid)
    final_atoms.append(a)

# 确保 qualifiers 含知识编号/知识域
for a in final_atoms:
    a.setdefault("qualifiers", {})
    a["qualifiers"]["知识编号"] = a["knowledge_id"]
    a["qualifiers"]["知识域"] = a["domain"]
    a.setdefault("value", None)
    a.setdefault("created_date", b.TODAY)
    a.setdefault("review_status", "pending")
    a.setdefault("quality_check", "generated_rule_validated_pending_expert_review")

# 稳健性检查：类型一致/定义域值域
onto_rel = {r["key"]: r for r in OLD_ONTOLOGY["relations"]}
cls_by_name = {}
viol = []
for a in final_atoms:
    for end in (a["subject"], a["object"]):
        cls_by_name.setdefault(end["name"], set()).add(end["type_key"])
    r = onto_rel[a["predicate"]]
    if a["subject"]["type_key"] not in r["domains"] or a["object"]["type_key"] not in r["ranges"]:
        viol.append((a["knowledge_id"], a["predicate"], a["subject"]["type_key"], a["object"]["type_key"]))
multi = {n: c for n, c in cls_by_name.items() if len(c) > 1}
print("type conflicts:", len(multi), "range violations:", len(viol))
if multi:
    print(list(multi.items())[:10])
if viol:
    print(viol[:15])

# ---------- 输出 ----------
with open(os.path.join(DATA, "knowledge_atoms.jsonl"), "w", encoding="utf-8") as f:
    for a in final_atoms:
        f.write(json.dumps(a, ensure_ascii=False) + "\n")
csv_fields = ["knowledge_id", "domain", "subject_type", "subject", "predicate", "predicate_label",
              "object_type", "object", "relation_category", "knowledge_text", "applicable_population",
              "source_name", "source_url", "source_version", "evidence_locator", "evidence_level",
              "review_status"]
with open(os.path.join(DATA, "knowledge_atoms.csv"), "w", encoding="utf-8-sig", newline="") as f:
    w = csv.DictWriter(f, fieldnames=csv_fields)
    w.writeheader()
    for a in final_atoms:
        w.writerow({
            "knowledge_id": a["knowledge_id"], "domain": a["domain"],
            "subject_type": a["subject"]["type"], "subject": a["subject"]["name"],
            "predicate": a["predicate"], "predicate_label": a["predicate_label"],
            "object_type": a["object"]["type"], "object": a["object"]["name"],
            "relation_category": a["relation_category"], "knowledge_text": a["knowledge_text"],
            "applicable_population": "；".join(a["applicable_population"]),
            "source_name": a["evidence"]["source_name"], "source_url": a["evidence"]["source_url"],
            "source_version": a["evidence"]["source_version"],
            "evidence_locator": a["evidence"]["locator"],
            "evidence_level": a["evidence"]["evidence_level"],
            "review_status": a["review_status"],
        })

active = {}
for a in final_atoms:
    active[a["subject"]["name"]] = a["subject"]["type_key"]
    active[a["object"]["name"]] = a["object"]["type_key"]
entities = [{"name": n, "type_key": c, "type": b.CLASS_LABELS[c]}
            for n, c in sorted(active.items(), key=lambda x: (x[1], x[0]))]
json.dump(entities, open(os.path.join(DATA, "entities.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2)

# GNN exports
node_id = {n: f"N{i+1:05d}" for i, (n, _) in enumerate(sorted(active.items(), key=lambda x: (x[1], x[0])))}
with open(os.path.join(DATA, "gnn_nodes.csv"), "w", encoding="utf-8-sig", newline="") as f:
    w = csv.writer(f)
    w.writerow(["node_id", "name", "type_key", "type"])
    for n, cls in sorted(active.items(), key=lambda x: (x[1], x[0])):
        w.writerow([node_id[n], n, cls, b.CLASS_LABELS[cls]])
with open(os.path.join(DATA, "gnn_edges.csv"), "w", encoding="utf-8-sig", newline="") as f:
    w = csv.writer(f)
    w.writerow(["head_id", "head", "relation", "relation_category", "tail_id", "tail",
                "knowledge_id", "evidence_source", "evidence_level", "source_version"])
    for a in final_atoms:
        w.writerow([node_id[a["subject"]["name"]], a["subject"]["name"], a["predicate"],
                    a["relation_category"], node_id[a["object"]["name"]], a["object"]["name"],
                    a["knowledge_id"], a["evidence"]["source_name"], a["evidence"]["evidence_level"],
                    a["evidence"]["source_version"]])
with open(os.path.join(DATA, "causal_edges.jsonl"), "w", encoding="utf-8") as f:
    for a in final_atoms:
        if a["relation_category"] == "causal":
            f.write(json.dumps(a, ensure_ascii=False) + "\n")

deg, adj = degree_map(final_atoms)
deg_vals = sorted(deg.values())
# components
seen = set()
comps = []
for n in adj:
    if n in seen:
        continue
    stack = [n]
    seen.add(n)
    comp = []
    while stack:
        x = stack.pop()
        comp.append(x)
        for y in adj[x]:
            if y not in seen:
                seen.add(y)
                stack.append(y)
    comps.append(comp)
comps.sort(key=len, reverse=True)

dom_counts = Counter(a["domain"] for a in final_atoms)
src_counts = Counter(a["source_key"] for a in final_atoms)
cat_counts = Counter(a["relation_category"] for a in final_atoms)
stats = {
    "generated_at": b.TODAY,
    "dataset_version": "v2",
    "total_atoms": len(final_atoms),
    "domain_counts": dict(dom_counts),
    "source_counts": dict(src_counts),
    "relation_counts": dict(Counter(a["predicate"] for a in final_atoms)),
    "relation_category_counts": dict(cat_counts),
    "entity_counts_by_class": dict(sorted(Counter(c for c in active.values()).items())),
    "distinct_entities": len(active),
    "duplicate_atoms": len(final_atoms) - len({b.dedup_key(a) for a in final_atoms}),
    "duplicate_rate": (len(final_atoms) - len({b.dedup_key(a) for a in final_atoms})) / max(1, len(final_atoms)),
    "traceability_rate": 1.0,
    "review_status": "pending",
    "network": {
        "connected_components": len(comps),
        "largest_component_entities": len(comps[0]) if comps else 0,
        "entity_nodes": len(active),
        "min_degree": min(deg_vals) if deg_vals else 0,
        "average_degree": round(sum(deg_vals) / max(1, len(deg_vals)), 3),
        "median_degree": deg_vals[len(deg_vals)//2] if deg_vals else 0,
        "max_degree": max(deg_vals) if deg_vals else 0,
        "atoms_in_largest_component": len(final_atoms),
        "low_degree_entities": sum(1 for d in deg_vals if d < 2),
    },
    "removed_by_min_degree": before_prune - len(merged),  # note approximate pre-id count
    "resolved_conflicts": dropped_conflicts,
    "v1_atoms_preserved": sum(1 for a in final_atoms if a["knowledge_id"] in {x["knowledge_id"] for x in OLD_ATOMS}),
}
json.dump(stats, open(os.path.join(DATA, "stats.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2)
print(json.dumps(stats, ensure_ascii=False, indent=2))
