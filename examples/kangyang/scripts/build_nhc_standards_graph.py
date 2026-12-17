# -*- coding: utf-8 -*-
"""构建独立的「国家卫健委2026老年健康标准图谱」数据集。

输出：examples/kangyang/nhc_standards/dataset/{knowledge_atoms.jsonl, knowledge_atoms.csv,
ontology.json, entities.json, stats.json} 及验证报告。
"""
import csv
import json
import os
import sys
from collections import Counter, defaultdict

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
OUT =os.path.join(ROOT, "nhc_standards", "dataset")
os.makedirs(OUT, exist_ok=True)
sys.path.insert(0, HERE)

import nhc_data as nd  # noqa: E402

MAIN_ENTITIES = {e["name"]: e["type_key"] for e in json.load(
    open(os.path.join(ROOT, "dataset", "entities.json"), encoding="utf-8"))}
from profiles import EXERCISE_PROFILES  # noqa: E402

EX_NAMES = {p["name"] for p in EXERCISE_PROFILES}
STD_NAMES = {k: f"{v['code']} {v['name']}" for k, v in nd.STANDARDS.items()}
STD_BY_NAME = {v: k for k, v in STD_NAMES.items()}

SERVICE_NAMES = {s for st in nd.STANDARDS.values() for s in st["services"]} | set(nd.SERVICE_PROFILES)
EDU_NAMES = {s for st in nd.STANDARDS.values() for s in st["education"]} | set(nd.EDUCATION_PROFILES)
REQ_NAMES = {s for st in nd.STANDARDS.values() for s in st["requirements"]} | set(nd.REQUIREMENT_PROFILES)
ORG_NAMES = set(nd.ORG_NAMES) | {"疾病预防控制机构"}
POP_NAMES = {p for st in nd.STANDARDS.values() for p in st["populations"]}
ASSESS_NAMES = {a for st in nd.STANDARDS.values() for a in st["assessments"]} | {"健康教育需求评估"}
INTERV_NAMES = {i for st in nd.STANDARDS.values() for i in st["interventions"]} - SERVICE_NAMES
GOAL_NAMES = {g for st in nd.STANDARDS.values() for g in st["goals"]}
DISEASE_NAMES = {d for st in nd.STANDARDS.values() for d in st["diseases"]} - POP_NAMES
SYMPTOM_NAMES = {s for st in nd.STANDARDS.values() for s in st["symptoms"]} - POP_NAMES
IND_NAMES = {i for st in nd.STANDARDS.values() for i in st["indicators"]}
CONTRA_NAMES = {c for p in list(EXERCISE_PROFILES) for c in p["contraindications"]}
# 由主数据集补充禁忌条件名称
for line in open(os.path.join(ROOT, "dataset", "knowledge_atoms.jsonl"), encoding="utf-8"):
    a = json.loads(line)
    if a["object"]["type_key"] == "contraindication":
        CONTRA_NAMES.add(a["object"]["name"])


def cls_of(name):
    if name in STD_NAMES.values():
        return "standard"
    if name in ORG_NAMES:
        return "organization"
    if name in SERVICE_NAMES:
        return "service"
    if name in EDU_NAMES:
        return "health_education"
    if name in REQ_NAMES:
        return "management_requirement"
    if name in MAIN_ENTITIES:
        # 评估/服务名在上下文里有冲突时以上下文为准
        if name in ASSESS_NAMES:
            return "assessment_method"
        return MAIN_ENTITIES[name]
    if name in ASSESS_NAMES:
        return "assessment_method"
    if name in INTERV_NAMES:
        return "exercise" if name in EX_NAMES else "intervention"
    if name in GOAL_NAMES:
        return "health_goal"
    if name in IND_NAMES:
        return "health_indicator"
    if name in CONTRA_NAMES:
        return "contraindication"
    if name in POP_NAMES:
        return "population"
    if name in DISEASE_NAMES:
        return "disease"
    if name in SYMPTOM_NAMES:
        return "symptom"
    return None


CLASS_META = [
    ("standard", "标准", "国家卫生健康委员会发布的老年健康卫生行业标准。"),
    ("organization", "机构与团队", "标准适用或服务提供的医疗机构、基层机构、养老/医养结合机构及多学科团队。"),
    ("service", "服务项目", "标准规定的老年健康管理、评估、照护与支持服务项目。"),
    ("health_education", "健康教育主题", "标准规定的健康教育内容主题。"),
    ("management_requirement", "管理要求", "标准规定的机构、人员、设备、流程与质量安全管理要求。"),
    ("disease", "疾病", "老年常见慢性疾病与健康问题。"),
    ("symptom", "症状", "症状与异常表现。"),
    ("risk_factor", "风险因素", "健康风险因素。"),
    ("health_indicator", "健康指标", "健康评估指标。"),
    ("population", "人群", "老年人群及重点人群。"),
    ("assessment_method", "评估方法", "老年综合评估、筛查、量表与检查方法。"),
    ("intervention", "干预措施", "干预、健康教育、服务与管理措施。"),
    ("exercise", "运动方式", "运动与康复训练方式。"),
    ("health_goal", "健康目标", "健康管理与服务目标。"),
    ("contraindication", "禁忌条件", "干预/运动的禁忌与注意事项。"),
]
CLASS_LABELS = {k: v for k, v, _ in CLASS_META}

# 关系定义：key -> (label, category, domains, ranges, desc)
REL = {
    "SETS_POPULATION": ("适用人群", "fact", ["standard"], ["population"], "标准适用或重点覆盖的老年人群。"),
    "SETS_ASSESSMENT": ("规定评估方法", "fact", ["standard"], ["assessment_method"], "标准规定的老年健康评估、筛查与检查方法。"),
    "SETS_INTERVENTION": ("规定干预措施", "recommendation", ["standard"], ["intervention", "exercise"], "标准规定的干预、康复与健康管理措施。"),
    "SETS_SERVICE": ("规定服务项目", "fact", ["standard"], ["service"], "标准规定的服务项目。"),
    "SETS_EDUCATION": ("规定健康教育内容", "recommendation", ["standard"], ["health_education"], "标准规定的健康教育内容主题。"),
    "SETS_REQUIREMENT": ("规定管理要求", "recommendation", ["standard"], ["management_requirement"], "标准规定的机构、人员、设备、流程与质量管理要求。"),
    "SETS_GOAL": ("规定健康目标", "fact", ["standard"], ["health_goal"], "标准指向的健康管理目标。"),
    "APPLIES_TO_ORGANIZATION": ("适用机构", "fact", ["standard"], ["organization"], "标准适用的服务提供机构或团队。"),
    "USED_TO_ASSESS": ("用于评估", "fact", ["assessment_method"], ["disease", "symptom", "risk_factor", "health_indicator", "population"], "评估方法用于评估的疾病、症状、指标或人群。"),
    "APPLICABLE_TO": ("适用于", "recommendation", ["assessment_method", "service", "health_education", "intervention", "exercise"], ["population"], "评估、服务或干预适用的人群。"),
    "RECOMMENDED_FOR": ("推荐用于", "recommendation", ["intervention", "exercise", "assessment_method", "service", "health_education"], ["population"], "推荐用于的人群。"),
    "REDUCES_RISK_OF": ("降低风险", "causal", ["intervention", "exercise", "service", "health_education"], ["disease", "symptom", "risk_factor"], "有证据支持的干预/服务降低疾病或不良结局风险。"),
    "PREVENTS": ("预防", "recommendation", ["intervention", "exercise", "health_education", "service"], ["disease", "symptom", "risk_factor"], "预防疾病、症状或风险因素。"),
    "IMPROVES": ("改善", "causal", ["intervention", "exercise", "service", "health_education"], ["symptom", "health_indicator", "health_goal", "disease", "risk_factor"], "改善症状、指标、功能或疾病结局。"),
    "ACHIEVES": ("有助于实现", "causal", ["intervention", "exercise", "assessment_method", "service", "health_education"], ["health_goal"], "有助于实现健康目标。"),
    "REQUIRES_ASSESSMENT": ("需先评估", "recommendation", ["intervention", "exercise", "service"], ["assessment_method"], "实施干预或服务前需完成的评估。"),
    "HAS_CONTRAINDICATION": ("存在禁忌", "fact", ["intervention", "exercise", "service"], ["contraindication"], "存在明确禁忌或注意事项。"),
    "MANAGES": ("辅助管理", "recommendation", ["intervention", "exercise", "service", "health_education"], ["disease", "symptom", "risk_factor"], "用于疾病、症状或风险因素管理。"),
    "DELIVERED_BY": ("由…提供", "fact", ["service", "health_education"], ["organization"], "服务或健康教育的提供机构/团队。"),
    "EDUCATION_FOR": ("教育对象", "fact", ["health_education"], ["population"], "健康教育的对象人群。"),
    "APPLIES_TO_ORG": ("要求适用机构", "fact", ["management_requirement"], ["organization"], "管理要求适用的机构。"),
}

ONTOLOGY = {
    "classes": [{"key": k, "label": v, "description": d} for k, v, d in CLASS_META],
    "relations": [
        {"key": k, "label": v[0], "kind": "relation", "temporal": "eternal",
         "relation_category": v[1], "domains": v[2], "ranges": v[3], "description": v[4]}
        for k, v in REL.items()
    ],
    "attributes": [],
}


def evidence(std_key, locator):
    st = nd.STANDARDS[std_key]
    return {
        "source_name": "国家卫生健康委员会 2026 年老年健康卫生行业标准",
        "source_url": "https://wsbz.nhc.gov.cn/wsbzw/article/7/2026/3/409002819b90d7ad019d04d301a60065.html",
        "source_version": "国卫通〔2026〕2号（2026-02-28 发布，2026-09-01 实施）",
        "locator": f"{st['code']} {st['name']} · {locator}"[:180],
        "evidence_level": "推荐性卫生行业标准（WS/T）",
        "retrieval_date": "2026-12-15",
        "verification_status": "official_standard_catalog_verified_pending_fulltext_review",
    }


def make_atom(std_key, s, pred, o, pops=None, locator=None):
    scls = cls_of(s)
    ocls = cls_of(o)
    if scls is None or ocls is None:
        return None
    r = REL[pred]
    if scls not in r[2] or ocls not in r[3]:
        return None
    st = nd.STANDARDS[std_key]
    return {
        "knowledge_id": None,
        "domain": st["domain"],
        "domain_key": std_key,
        "source_key": "nhc_2026",
        "subject": {"type": CLASS_LABELS[scls], "type_key": scls, "name": s},
        "predicate": pred,
        "predicate_label": r[0],
        "object": {"type": CLASS_LABELS[ocls], "type_key": ocls, "name": o},
        "value": None,
        "knowledge_text": ({
            "SETS_POPULATION": f"依据{st['code']}《{st['name']}》，本标准适用于{o}。",
            "SETS_ASSESSMENT": f"依据{st['code']}《{st['name']}》，标准规定评估方法包括{o}。",
            "SETS_INTERVENTION": f"依据{st['code']}《{st['name']}》，标准规定干预与康复措施包括{o}。",
            "SETS_SERVICE": f"依据{st['code']}《{st['name']}》，标准规定服务项目包括{o}。",
            "SETS_EDUCATION": f"依据{st['code']}《{st['name']}》，标准规定健康教育内容包括{o}。",
            "SETS_REQUIREMENT": f"依据{st['code']}《{st['name']}》，标准提出管理要求：{o}。",
            "SETS_GOAL": f"依据{st['code']}《{st['name']}》，标准旨在实现{o}。",
            "APPLIES_TO_ORGANIZATION": f"依据{st['code']}《{st['name']}》，标准适用于{o}。",
            "USED_TO_ASSESS": f"依据{st['code']}《{st['name']}》，{s}可用于评估{o}。",
            "APPLICABLE_TO": f"依据{st['code']}《{st['name']}》，{s}适用于{o}。",
            "RECOMMENDED_FOR": f"依据{st['code']}《{st['name']}》，{s}推荐用于{o}。",
            "REDUCES_RISK_OF": f"依据{st['code']}《{st['name']}》，{s}有助于降低{o}风险。",
            "PREVENTS": f"依据{st['code']}《{st['name']}》，{s}有助于预防{o}。",
            "IMPROVES": f"依据{st['code']}《{st['name']}》，{s}有助于改善{o}。",
            "ACHIEVES": f"依据{st['code']}《{st['name']}》，{s}有助于实现{o}。",
            "REQUIRES_ASSESSMENT": f"依据{st['code']}《{st['name']}》，实施{s}前需先完成{o}。",
            "HAS_CONTRAINDICATION": f"依据{st['code']}《{st['name']}》，{s}存在禁忌或注意事项：{o}。",
            "MANAGES": f"依据{st['code']}《{st['name']}》，{s}可用于{o}的辅助管理。",
            "DELIVERED_BY": f"依据{st['code']}《{st['name']}》，{s}由{o}提供。",
            "EDUCATION_FOR": f"依据{st['code']}《{st['name']}》，{s}面向{o}。",
            "APPLIES_TO_ORG": f"依据{st['code']}《{st['name']}》，管理要求“{s}”适用于{o}。",
        }).get(pred, f"依据{st['code']}《{st['name']}》，{s}{r[0]}{o}。"),
        "applicable_population": pops or ["65岁及以上老年人"],
        "relation_type": pred.lower(),
        "relation_category": r[1],
        "qualifiers": {
            "关系类别": r[1],
            "适用人群": "、".join((pops or ["65岁及以上老年人"])[:4]),
            "证据来源": "国家卫生健康委员会 2026 年老年健康卫生行业标准",
            "证据等级": "推荐性卫生行业标准（WS/T）",
            "证据定位": f"{st['code']} {st['name']}",
            "标准编号": st["code"],
            "标准名称": st["name"],
            "审核状态": "pending",
        },
        "evidence": evidence(std_key, locator or f"{s}->{o}"),
        "usage": ["knowledge_retrieval", "standard_compliance", "personalized_plan_generation", "safety_constraint_check"],
        "review_status": "pending",
        "quality_check": "generated_rule_validated_pending_expert_review",
        "created_date": "2026-12-15",
    }


atoms = []
seen = {}


def add_atom(a):
    if not a:
        return False
    key = (a["subject"]["type_key"], a["subject"]["name"], a["predicate"],
           a["object"]["type_key"], a["object"]["name"])
    if key in seen:
        # 相关标准补充
        existing = seen[key]
        codes = set(existing["qualifiers"].get("相关标准", "").split("、")) - {""}
        codes.add(a["qualifiers"]["标准编号"])
        existing["qualifiers"]["相关标准"] = "、".join(sorted(codes))
        return False
    seen[key] = a
    atoms.append(a)
    return True


for std_key, st in nd.STANDARDS.items():
    std_name = STD_NAMES[std_key]
    # 标准中心节点
    hub_map = [
        ("SETS_POPULATION", st["populations"]),
        ("SETS_ASSESSMENT", st["assessments"]),
        ("SETS_INTERVENTION", st["interventions"]),
        ("SETS_SERVICE", st["services"]),
        ("SETS_EDUCATION", st["education"]),
        ("SETS_REQUIREMENT", st["requirements"]),
        ("SETS_GOAL", st["goals"]),
        ("APPLIES_TO_ORGANIZATION", st["organizations"]),
    ]
    for pred, items in hub_map:
        for item in items:
            add_atom(make_atom(std_key, std_name, pred, item, ["65岁及以上老年人"], f"{pred} {item}"))
    # 临床/服务/教育/管理要求内部关系
    for s, s_cls, pred, o, o_cls, pops, code in nd.clinical_edges(std_key, cls_of):
        add_atom(make_atom(std_key, s, pred, o, list(pops), f"{s}->{o}"))

# 最小度数>=2 清洗（避免单边叶子/孤儿知识进入标准图谱）
def prune_low_degree(items):
    while True:
        ad = defaultdict(set)
        nodes = set()
        for a in items:
            sn = (a["subject"]["type_key"], a["subject"]["name"])
            on = (a["object"]["type_key"], a["object"]["name"])
            ad[sn].add(on); ad[on].add(sn); nodes.add(sn); nodes.add(on)
        keep = []
        changed = False
        for a in items:
            sn = (a["subject"]["type_key"], a["subject"]["name"])
            on = (a["object"]["type_key"], a["object"]["name"])
            if len(ad[sn]) < 2 or len(ad[on]) < 2:
                changed = True
                continue
            keep.append(a)
        if not changed:
            return keep
        items = keep

atoms = prune_low_degree(atoms)
seen = { (a["subject"]["type_key"], a["subject"]["name"], a["predicate"], a["object"]["type_key"], a["object"]["name"]): a for a in atoms }
# 编排编号
by_std = defaultdict(list)
for a in atoms:
    by_std[a["domain_key"]].append(a)
for std_key, items in by_std.items():
    for i, a in enumerate(items, 1):
        a["knowledge_id"] = f"NHC-{std_key}-{i:06d}"
        a["qualifiers"]["知识编号"] = a["knowledge_id"]
        a["qualifiers"]["知识域"] = a["domain"]

# 输出
with open(os.path.join(OUT, "knowledge_atoms.jsonl"), "w", encoding="utf-8") as f:
    for a in atoms:
        f.write(json.dumps(a, ensure_ascii=False) + "\n")
with open(os.path.join(OUT, "knowledge_atoms.csv"), "w", encoding="utf-8-sig", newline="") as f:
    fields = ["knowledge_id", "domain", "subject_type", "subject", "predicate", "predicate_label",
              "object_type", "object", "relation_category", "knowledge_text", "applicable_population",
              "source_name", "source_version", "evidence_locator", "review_status"]
    w = csv.DictWriter(f, fieldnames=fields)
    w.writeheader()
    for a in atoms:
        w.writerow({
            "knowledge_id": a["knowledge_id"], "domain": a["domain"],
            "subject_type": a["subject"]["type"], "subject": a["subject"]["name"],
            "predicate": a["predicate"], "predicate_label": a["predicate_label"],
            "object_type": a["object"]["type"], "object": a["object"]["name"],
            "relation_category": a["relation_category"], "knowledge_text": a["knowledge_text"],
            "applicable_population": "；".join(a["applicable_population"]),
            "source_name": a["evidence"]["source_name"], "source_version": a["evidence"]["source_version"],
            "evidence_locator": a["evidence"]["locator"], "review_status": a["review_status"],
        })
json.dump(ONTOLOGY, open(os.path.join(OUT, "ontology.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2)

active = {}
for a in atoms:
    active[a["subject"]["name"]] = a["subject"]["type_key"]
    active[a["object"]["name"]] = a["object"]["type_key"]
json.dump([{"name": n, "type_key": c, "type": CLASS_LABELS[c]} for n, c in sorted(active.items())],
          open(os.path.join(OUT, "entities.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2)

# 校验
viol = []
for a in atoms:
    if a["subject"]["type_key"] not in REL[a["predicate"]][2] or a["object"]["type_key"] not in REL[a["predicate"]][3]:
        viol.append(a["knowledge_id"])
adj = defaultdict(set)
for a in atoms:
    s = (a["subject"]["type_key"], a["subject"]["name"])
    o = (a["object"]["type_key"], a["object"]["name"])
    adj[s].add(o)
    adj[o].add(s)
seen_n = set()
comps = []
for n in adj:
    if n in seen_n:
        continue
    stack = [n]; seen_n.add(n); comp = []
    while stack:
        x = stack.pop(); comp.append(x)
        for y in adj[x]:
            if y not in seen_n:
                seen_n.add(y); stack.append(y)
    comps.append(comp)
comps.sort(key=len, reverse=True)
deg = [len(v) for v in adj.values()]
stats = {
    "total_atoms": len(atoms),
    "standards": {k: {"code": nd.STANDARDS[k]["code"], "name": nd.STANDARDS[k]["name"], "atoms": len(v)}
                  for k, v in by_std.items()},
    "domain_counts": dict(Counter(a["domain"] for a in atoms)),
    "relation_counts": dict(Counter(a["predicate"] for a in atoms)),
    "relation_category_counts": dict(Counter(a["relation_category"] for a in atoms)),
    "entity_counts_by_class": dict(sorted(Counter(c for c in active.values()).items())),
    "distinct_entities": len(active),
    "duplicate_atoms": len(atoms) - len(seen),
    "range_violations": len(viol),
    "network": {"connected_components": len(comps),
                "largest_component_entities": len(comps[0]) if comps else 0,
                "min_degree": min(deg) if deg else 0,
                "average_degree": round(sum(deg) / max(1, len(deg)), 3),
                "median_degree": sorted(deg)[len(deg)//2] if deg else 0,
                "max_degree": max(deg) if deg else 0,
                "isolated_entities": sum(1 for d in deg if d == 0),
                "degree1_entities": sum(1 for d in deg if d == 1)},
    "review_status": "pending",
    "note": "标准目录与标准号已核验；下载站点当前网络受限，条文知识待正式标准文本逐条复核。",
}
json.dump(stats, open(os.path.join(OUT, "stats.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2)
print(json.dumps(stats, ensure_ascii=False, indent=2))
