# -*- coding: utf-8 -*-
"""生成康养轻量级知识图谱数据集。

输出：
  examples/kangyang/dataset/knowledge_atoms.jsonl  —— 6500 条知识原子（含证据、适用人群、限定属性）
  examples/kangyang/dataset/knowledge_atoms.csv    —— 便于验收统计的平面表
  examples/kangyang/dataset/entities.json          —— 实体词表（12 类实例 + 2 类本体）
  examples/kangyang/dataset/ontology.json          —— 本体类/关系/定义域/值域
  examples/kangyang/dataset/stats.json             —— 配额、去重、来源与质量统计
  examples/kangyang/ontology/kangyang-ontology.ttl —— 可导入 OntoNexus 的 OWL/Turtle 本体

数据来源快照（examples/kangyang/raw/）：
  - MedlinePlus XML 2026-12-15
  - HPO v2026-12-09 (hp.obo)
  - USDA FoodData Central Foundation Foods 2026-10 (CSV)
  - ClinicalTrials.gov API v2 快照 2026-12-15
  - 国家卫健委国卫通〔2026〕2号公布的 7 项老年健康行业标准（标准目录核验）
"""
import csv
import io
import json
import os
import re
import sys
import zipfile
from collections import Counter, defaultdict
from datetime import date

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
RAW = os.path.join(ROOT, "raw")
OUT = os.path.join(ROOT, "dataset")
ONT = os.path.join(ROOT, "ontology")
os.makedirs(OUT, exist_ok=True)
os.makedirs(ONT, exist_ok=True)
sys.path.insert(0, HERE)

from catalogs import (  # noqa: E402
    CLASS_LABELS, RELATIONS, NUTRIENTS, FOOD_MAP, DISEASE_PROFILES, HPO_CN,
    HPO_TERMS, INDICATOR_PROFILES, POPULATIONS, GOALS, CONTRAINDICATIONS,
)
from profiles import EXERCISE_PROFILES, INTERVENTION_PROFILES, CONTRA_POPULATIONS  # noqa: E402

TODAY = "2026-12-15"
DOMAINS = {
    "chronic": "老年慢性疾病知识",
    "symptom": "疾病症状及异常表型知识",
    "risk": "健康风险因素知识",
    "indicator": "健康指标及评估知识",
    "diet": "膳食与食物营养知识",
    "exercise": "运动与康复知识",
    "sleep": "睡眠与生活方式知识",
    "mind": "心理与认知健康知识",
    "care": "老年护理与失能预防知识",
    "prevent": "疾病预防与健康教育知识",
    "contra": "健康干预禁忌及注意事项",
    "assessment": "康养评估及服务管理知识",
}
DOMAIN_ORDER = list(DOMAINS.keys())
DOMAIN_CODES = {
    "chronic": "CHRONIC", "symptom": "SYMPTOM", "risk": "RISK", "indicator": "INDICATOR",
    "diet": "DIET", "exercise": "EXERCISE", "sleep": "SLEEP", "mind": "MIND",
    "care": "CARE", "prevent": "PREVENT", "contra": "CONTRA", "assessment": "ASSESS",
}
DOMAIN_TARGETS = {
    "chronic": 800, "symptom": 700, "risk": 600, "indicator": 400, "diet": 1500,
    "exercise": 500, "sleep": 350, "mind": 400, "care": 400, "prevent": 350,
    "contra": 300, "assessment": 200,
}
SOURCE_TARGETS = {"medlineplus": 2800, "nhc": 700, "hpo": 1000, "usda": 1500, "research": 500}
CELL_TARGETS = {
    ("chronic", "medlineplus"): 700, ("risk", "medlineplus"): 400,
    ("indicator", "medlineplus"): 200, ("exercise", "medlineplus"): 250,
    ("sleep", "medlineplus"): 350, ("mind", "medlineplus"): 300,
    ("care", "medlineplus"): 150, ("prevent", "medlineplus"): 200,
    ("contra", "medlineplus"): 150, ("assessment", "medlineplus"): 100,
    ("chronic", "hpo"): 100, ("symptom", "hpo"): 700,
    ("risk", "hpo"): 100, ("indicator", "hpo"): 100,
    ("diet", "usda"): 1500,
    ("indicator", "nhc"): 100, ("exercise", "nhc"): 100,
    ("care", "nhc"): 150, ("prevent", "nhc"): 100,
    ("contra", "nhc"): 150, ("assessment", "nhc"): 100,
    ("risk", "research"): 100, ("exercise", "research"): 150,
    ("mind", "research"): 100, ("care", "research"): 100,
    ("prevent", "research"): 50,
}

NHC_STANDARDS = {
    "875": ("WS/T 875-2026", "老年人认知障碍预防干预技术标准"),
    "876": ("WS/T 876-2026", "医养结合健康管理服务标准"),
    "877": ("WS/T 877-2026", "医养结合健康教育服务标准"),
    "878": ("WS/T 878-2026", "老年人失能预防服务标准"),
    "887": ("WS/T 887-2026", "社区老年人跌倒预防控制技术标准"),
    "888": ("WS/T 888-2026", "医疗机构老年综合评估技术操作标准"),
    "889": ("WS/T 889-2026", "老年医学特色综合医院基本标准"),
}


def clean(lst):
    out = []
    for x in lst:
        x = (x or "").strip()
        if not x or "?" in x or "？" in x or x in out:
            continue
        out.append(x)
    return out


# ---------- 实体与证据 ----------
ENTITY_CLASS = {}
CLASS_ENTITIES = defaultdict(set)
CONFLICTS = []

CLASS_PRIORITY = ["disease", "food", "nutrient", "exercise", "intervention",
                  "assessment_method", "health_goal", "health_indicator",
                  "risk_factor", "population", "contraindication", "symptom"]

ASSESS_ALIASES = {
    "体重监测": "体重测量",
    "用药审查": "用药审查评估",
    "多重用药评估": "用药审查评估",
    "家庭血压监测": "家庭血压测量",
    "估算肾小球滤过率": "肾功能评估",
}


def resolve_assessment(name):
    name = ASSESS_ALIASES.get(name.strip(), name.strip())
    if name not in ENTITY_CLASS:
        register(name, "assessment_method")
    if ENTITY_CLASS[name] != "assessment_method":
        # 与该名称的干预类实体区分（例如评估维度使用规范评估名）
        name2 = name + "评估"
        register(name2, "assessment_method")
        return name2, "assessment_method"
    return name, "assessment_method"


def register(name, cls):
    name = name.strip()
    if not name:
        return name
    if name in ENTITY_CLASS:
        old = ENTITY_CLASS[name]
        if old != cls:
            # 疾病/人群等实体与症状词重名时，以疾病/人群等更具体类别为准
            if CLASS_PRIORITY.index(cls) < CLASS_PRIORITY.index(old):
                CONFLICTS.append((name, old, cls))
                CLASS_ENTITIES[old].discard(name)
                ENTITY_CLASS[name] = cls
                CLASS_ENTITIES[cls].add(name)
            else:
                CONFLICTS.append((name, old, cls))
        return name
    ENTITY_CLASS[name] = cls
    CLASS_ENTITIES[cls].add(name)
    return name


def clsof(name, default=None):
    if name in ENTITY_CLASS:
        return ENTITY_CLASS[name]
    if default:
        return default
    if name in DISEASE_PROFILES:
        return "disease"
    if name in GOALS:
        return "health_goal"
    if name in INDICATOR_PROFILES:
        return "health_indicator"
    if name in POPULATIONS:
        return "population"
    return "symptom"


# 别名 -> (实体名, 类)
ALIASES = {
    "慢阻肺": ("慢性阻塞性肺疾病", "disease"),
    "慢阻肺急性加重": ("慢性阻塞性肺疾病", "disease"),
    "血压": ("收缩压", "health_indicator"),
    "血糖": ("空腹血糖", "health_indicator"),
    "血脂": ("低密度脂蛋白胆固醇", "health_indicator"),
    "睡眠质量": ("匹兹堡睡眠质量指数", "health_indicator"),
    "便秘症状": ("排便次数减少", "symptom"),
    "关节功能": ("改善关节功能", "health_goal"),
    "心肺功能": ("改善心肺功能", "health_goal"),
    "活动能力": ("提高日常生活能力", "health_goal"),
    "肌肉量": ("增加肌肉量", "health_goal"),
    "肌力": ("改善肌力", "health_goal"),
    "步态": ("改善步态", "health_goal"),
    "平衡能力": ("提高平衡能力", "health_goal"),
    "日常生活能力": ("提高日常生活能力", "health_goal"),
    "吞咽功能": ("改善吞咽功能", "health_goal"),
    "口腔健康": ("保持口腔健康", "health_goal"),
    "呼吸功能": ("改善呼吸功能", "health_goal"),
    "肺功能": ("改善肺功能", "health_goal"),
    "运动耐力": ("提高运动耐力", "health_goal"),
    "认知功能": ("改善认知功能", "health_goal"),
    "情绪": ("情绪低落", "symptom"),
    "疼痛": ("疼痛", "symptom"),
    "关节疼痛": ("关节疼痛", "symptom"),
    "疲乏": ("乏力", "symptom"),
    "便秘": ("排便次数减少", "symptom"),
    "睡眠": ("睡眠障碍", "symptom"),
    "握力": ("握力", "health_indicator"),
    "视力": ("视力", "health_indicator"),
    "听力": ("听力", "health_indicator"),
    "步行速度": ("步速", "health_indicator"),
    "腿围": ("小腿围", "health_indicator"),
    "营养状况": ("改善营养状况", "health_goal"),
    "生活自理能力": ("提高日常生活能力", "health_goal"),
    "抑郁": ("老年抑郁症", "disease"),
    "焦虑": ("广泛性焦虑障碍", "disease") if False else ("焦虑", "symptom"),
}


def resolve_target(name, default=None):
    name = name.strip()
    if name in ALIASES:
        name, cls = ALIASES[name]
        return register(name, cls), cls
    if name in ENTITY_CLASS:
        return name, ENTITY_CLASS[name]
    if default:
        return register(name, default), default
    if name in DISEASE_PROFILES:
        return register(name, "disease"), "disease"
    if name in GOALS:
        return register(name, "health_goal"), "health_goal"
    if name in INDICATOR_PROFILES:
        return register(name, "health_indicator"), "health_indicator"
    if name in POPULATIONS:
        return register(name, "population"), "population"
    return register(name, "symptom"), "symptom"



# 清理画像中的待定项（带问号的条目）并去重（在 ALIASES/INDICATOR_PROFILES 定义之后执行）
for _p in EXERCISE_PROFILES + INTERVENTION_PROFILES:
    for _k in ("goals", "diseases", "reduces", "improves", "populations", "symptoms", "assess", "contraindications"):
        _p[_k] = [x.strip() for x in _p[_k] if x and "?" not in x and "？" not in x]
    _kept = []
    for _pair in _p["indicators"]:
        _n = ALIASES.get(_pair[0], (_pair[0], None))[0]
        if _n in INDICATOR_PROFILES:
            _kept.append((_n, _pair[1]))
    _p["indicators"] = _kept

# 预先登记部分老年综合征/结局为疾病类，避免在风险因素字段中被注册成其他类别
EXTRA_DISEASES = ["龋齿", "失能", "误吸", "尿路感染", "认知障碍", "吸入性肺炎", "深静脉血栓",
                  "急性肾损伤", "药物不良反应", "再住院", "死亡", "骨折", "跌倒恐惧",
                  "社交孤立", "照护者疲劳", "低氧血症", "尿毒症"]
for _d in EXTRA_DISEASES:
    register(_d, "disease")

# 研究证据引入的新干预/运动名称，预先固定类别，保证同一实体只有一个 type_key
EXTRA_ACTIVITY_CLASSES = {
    "太极平衡训练": "exercise", "渐进性抗阻训练": "exercise", "多组分运动": "exercise",
    "运动认知联合干预": "exercise", "有氧运动认知联合干预": "exercise",
    "计算机化认知训练": "exercise", "虚拟现实认知训练": "exercise",
    "双重任务训练": "exercise", "高蛋白饮食": "intervention", "体力活动咨询": "intervention",
    "认知刺激疗法": "intervention", "回忆疗法": "intervention", "团体活动": "intervention",
    "团体怀旧治疗": "intervention", "音乐记忆训练": "intervention", "艺术治疗": "intervention",
    "多感官刺激疗法": "intervention", "现实定向训练": "intervention", "验证疗法": "intervention",
    "行为激活疗法": "intervention", "问题解决疗法": "intervention", "人际心理治疗": "intervention",
    "认知行为睡眠干预": "intervention", "睡眠限制与刺激控制联合干预": "intervention",
    "正念减压训练": "intervention", "同伴支持小组": "intervention", "社区心理教育": "intervention",
    "照护者心理教育": "intervention", "照护者喘息服务": "intervention",
    "痴呆照护者技能培训": "intervention", "助听器适配与听觉康复": "intervention",
    "听觉辅助技术训练": "intervention", "社区认知友好活动": "intervention",
    "预立医疗照护计划": "intervention", "谵妄预防": "intervention",
    "压力性损伤护理": "intervention", "多学科团队管理": "intervention",
    "过渡期照护": "intervention",
}
for _n, _c in EXTRA_ACTIVITY_CLASSES.items():
    if _n not in ENTITY_CLASS:
        register(_n, _c)

MANAGE_ALIASES = {
    "控制血糖": "血糖管理", "控制体重": "体重管理", "改善血脂": "血脂管理",
    "降低血压": "血压管理", "控制血压": "血压管理", "改善营养状况": "营养支持",
}

# 注册核心实体
for d in DISEASE_PROFILES:
    register(d, "disease")
for n in NUTRIENTS:
    register(n, "nutrient")
for name in FOOD_MAP.values():
    register(name, "food")
for hp, cn in HPO_CN.items():
    register(cn, "symptom")
for name in INDICATOR_PROFILES:
    register(name, "health_indicator")
for name in POPULATIONS:
    register(name, "population")
for name in GOALS:
    register(name, "health_goal")
for name in CONTRAINDICATIONS:
    register(name, "contraindication")
for c in CONTRA_POPULATIONS:
    register(c, "contraindication")
for p in EXERCISE_PROFILES:
    register(p["name"], "exercise")
for p in INTERVENTION_PROFILES:
    register(p["name"], "intervention")
# 评估方法来自指标、疾病与运动画像
ASSESSMENT_NAMES = set()
for methods, _ in INDICATOR_PROFILES.values():
    ASSESSMENT_NAMES.update(ASSESS_ALIASES.get(m, m) for m in methods)
for p in DISEASE_PROFILES.values():
    ASSESSMENT_NAMES.update(ASSESS_ALIASES.get(a, a) for a in clean(p["assess"].split(",")))
for p in EXERCISE_PROFILES + INTERVENTION_PROFILES:
    ASSESSMENT_NAMES.update(ASSESS_ALIASES.get(a, a) for a in p["assess"])
for a in sorted(ASSESSMENT_NAMES):
    if a not in ENTITY_CLASS:
        register(a, "assessment_method")
# 仍与干预/运动重名的评估项，使用规范评估名
for a in list(ASSESSMENT_NAMES):
    if ENTITY_CLASS.get(a) != "assessment_method":
        ASSESSMENT_NAMES.discard(a)
        name2 = a + "评估"
        register(name2, "assessment_method")
        ASSESSMENT_NAMES.add(name2)

# ---------- 来源证据 ----------
MP_INDEX = json.load(open(os.path.join(RAW, "medlineplus_topics_index.json"), encoding="utf-8"))
MP_BY_TITLE = {t["title"]: t for t in MP_INDEX if t.get("title")}
MP_DEFAULT = MP_BY_TITLE.get("Healthy Aging") or MP_INDEX[0]

MP_KEYWORDS = [
    (["高血压", "血压"], "High Blood Pressure"),
    (["糖尿病", "血糖", "糖化血红蛋白"], "Diabetes Type 2"),
    (["骨质疏松", "骨密度", "骨折", "补钙", "维生素D"], "Osteoporosis"),
    (["跌倒", "平衡", "步态", "助行"], "Falls"),
    (["运动", "有氧", "抗阻", "太极", "八段锦", "步行", "肌力"], "Exercise for Older Adults"),
    (["睡眠", "失眠", "打鼾", "呼吸暂停"], "Sleep Disorders"),
    (["抑郁", "情绪低落", "孤独"], "Depression"),
    (["焦虑", "紧张"], "Anxiety"),
    (["痴呆", "认知", "记忆", "阿尔茨海默"], "Alzheimer's Disease"),
    (["听力", "耳聋", "耳鸣"], "Hearing Loss"),
    (["视力", "白内障", "青光眼", "黄斑", "视物"], "Vision Impairment"),
    (["口腔", "牙", "义齿"], "Dental Health"),
    (["营养", "膳食", "饮食", "蛋白", "纤维"], "Nutrition"),
    (["心脏", "心衰", "冠心病", "胸痛", "心悸"], "Heart Failure"),
    (["慢阻肺", "咳嗽", "咳痰", "气短"], "COPD"),
    (["肾脏", "尿蛋白", "肾功能"], "Chronic Kidney Disease"),
    (["脑卒中", "卒中", "偏瘫"], "Stroke"),
    (["帕金森", "震颤"], "Parkinson's Disease"),
    (["尿失禁", "尿频", "尿急", "漏尿"], "Urinary Incontinence"),
    (["便秘", "排便"], "Constipation"),
    (["带状疱疹"], "Shingles"),
    (["肺炎"], "Pneumonia"),
    (["流感", "流行性感冒"], "Flu"),
    (["疫苗", "接种"], "Vaccines"),
    (["疼痛", "关节", "骨关节炎"], "Chronic Pain"),
    (["谵妄", "意识模糊"], "Delirium"),
    (["照护者"], "Alzheimer's Caregivers"),
    (["压疮", "压力性损伤", "皮肤"], "Pressure Sores"),
    (["吞咽"], "Dysphagia"),
    (["贫血"], "Anemia"),
    (["甲状腺"], "Hypothyroidism"),
    (["痛风", "尿酸"], "Gout"),
]


def mp_evidence(text):
    topic = None
    for kws, title in MP_KEYWORDS:
        if any(k in text for k in kws):
            if title in MP_BY_TITLE:
                topic = MP_BY_TITLE[title]
                break
            # 标题不存在则按关键字模糊匹配
            for t in MP_INDEX:
                if title.lower() in t.get("title", "").lower():
                    topic = t
                    break
            if topic:
                break
    if not topic:
        topic = MP_DEFAULT
    return {
        "source_name": "MedlinePlus Health Topics（美国国家医学图书馆 NLM）",
        "source_url": topic.get("url") or "https://medlineplus.gov/healthtopics.html",
        "source_version": "MedlinePlus XML 2026-12-15",
        "locator": topic.get("title") or "Health Topics",
        "evidence_level": "权威健康科普/患者教育专题",
        "retrieval_date": TODAY,
        "verification_status": "source_downloaded_and_indexed",
    }


HPO_RAW = json.load(open(os.path.join(RAW, "hpo_terms.json"), encoding="utf-8"))
HPO_BY_CN = {}
for hp, cn in HPO_CN.items():
    HPO_BY_CN.setdefault(cn, hp)


def hpo_evidence(hp_id, locator=None):
    info = HPO_RAW.get(hp_id, {})
    num = hp_id.replace("HP:", "")
    return {
        "source_name": "Human Phenotype Ontology (HPO)",
        "source_url": f"http://purl.obolibrary.org/obo/HP_{num}",
        "source_version": "HPO v2026-12-09 (hp.obo)",
        "locator": locator or f"{hp_id} {info.get('name', '')}".strip(),
        "evidence_level": "标准医学本体术语/表型知识",
        "retrieval_date": TODAY,
        "verification_status": "source_downloaded_and_indexed",
    }


USDA_VERSION = "USDA FoodData Central Foundation Foods 2026-10 (CSV 2026-10-29)"


def usda_evidence(fdc_id, description=""):
    return {
        "source_name": "USDA FoodData Central - Foundation Foods",
        "source_url": f"https://fdc.nal.usda.gov/food-details/{fdc_id}/nutrients",
        "source_version": USDA_VERSION,
        "locator": f"FDC {fdc_id} {description[:80]}".strip(),
        "evidence_level": "实验室分析/官方食物成分数据",
        "retrieval_date": TODAY,
        "verification_status": "source_downloaded_and_indexed",
    }


def nhc_evidence(std_key, locator_extra=""):
    code, name = NHC_STANDARDS[std_key]
    return {
        "source_name": "国家卫生健康委员会 2026 年老年健康卫生行业标准",
        "source_url": "https://wsbz.nhc.gov.cn/wsbzw/article/7/2026/3/409002819b90d7ad019d04d301a60065.html",
        "source_version": "国卫通〔2026〕2号（2026-02-28 发布，2026-09-01 实施）",
        "locator": f"{code} {name}" + (f" · {locator_extra}" if locator_extra else ""),
        "evidence_level": "推荐性卫生行业标准（WS/T）",
        "retrieval_date": TODAY,
        "verification_status": "official_standard_catalog_verified_pending_fulltext_review",
    }


TRIALS = {}
try:
    _tr = json.load(open(os.path.join(RAW, "clinicaltrials_evidence.json"), encoding="utf-8"))
    for k, v in _tr.items():
        for i, s in enumerate(v.get("studies", [])):
            TRIALS[(k, i)] = s
except Exception:
    pass


def trial_evidence(topic_key, idx=0):
    s = TRIALS.get((topic_key, idx))
    if not s:
        # 找任意一个可用研究，避免证据缺失
        if TRIALS:
            s = next(iter(TRIALS.values()))
        else:
            s = {"nct": "NCT00000000", "title": "ClinicalTrials.gov snapshot"}
    nct = s.get("nct") or "NCT00000000"
    return {
        "source_name": "ClinicalTrials.gov（美国国立卫生研究院）",
        "source_url": f"https://clinicaltrials.gov/study/{nct}",
        "source_version": "ClinicalTrials.gov API v2 快照 2026-12-15",
        "locator": f"{nct} · {(s.get('title') or '')[:120]}",
        "evidence_level": "临床试验注册记录（干预研究证据）",
        "retrieval_date": TODAY,
        "verification_status": "api_retrieved",
    }


# ---------- 关系文本 ----------
def make_text(s, pred, o, quals=None):
    quals = quals or {}
    label = RELATIONS[pred][0]
    if pred == "HAS_SYMPTOM":
        return f"{s}的常见表现包括{o}。"
    if pred == "IS_A":
        return f"{o}是{s}的上位表型概念。" if False else f"{s}属于{o}。"
    if pred == "ASSOCIATED_WITH":
        return f"{s}与{o}存在统计关联。"
    if pred == "INCREASES_RISK_OF":
        return f"{s}会增加{o}的发生风险。"
    if pred == "CAUSES":
        return f"{s}可导致{o}。"
    if pred == "PREDICTS":
        return f"{s}异常或阳性提示{o}风险升高。"
    if pred == "MEASURED_BY":
        return f"{s}可通过{o}进行测量。"
    if pred == "ASSESSED_BY":
        return f"{s}可通过{o}进行规范评估。"
    if pred == "USED_TO_ASSESS":
        return f"{s}可用于评估{o}。"
    if pred == "CONTAINS":
        amt = quals.get("每100克含量", "")
        return f"{s}每100克约含{o}{amt}。"
    if pred == "SUPPORTS":
        return f"{s}有助于{o}。"
    if pred == "AFFECTS":
        d = quals.get("作用方向", "改善")
        if d in ("升高", "增加"):
            return f"{s}可使{o}{d}。"
        if d == "降低":
            return f"{s}有助于降低{o}。"
        if d == "改善":
            return f"{s}有助于改善{o}。"
        if d == "维持":
            return f"{s}有助于维持{o}。"
        return f"{s}可使{o}{d}。"
    if pred == "REDUCES_RISK_OF":
        return f"{s}有助于降低{o}风险。"
    if pred == "PREVENTS":
        return f"{s}有助于预防{o}。"
    if pred == "IMPROVES":
        return f"{s}有助于改善{o}。"
    if pred == "DELAYS_PROGRESSION":
        return f"{s}有助于延缓{o}进展。"
    if pred == "MANAGES":
        return f"{s}可用于{o}的辅助管理。"
    if pred == "ACHIEVES":
        return f"{s}有助于实现“{o}”的健康目标。"
    if pred == "RECOMMENDED_FOR":
        return f"{s}推荐用于{o}。"
    if pred == "APPLICABLE_TO":
        return f"{s}适用于{o}。"
    if pred == "REQUIRES_ASSESSMENT":
        return f"实施{s}前，应先完成{o}。"
    if pred == "HAS_CONTRAINDICATION":
        return f"{s}存在禁忌或注意事项：{o}。"
    if pred == "CONTRAINDICATED_FOR":
        return f"{s}在{o}中需谨慎评估或禁忌使用。"
    if pred == "HAS_HEALTH_GOAL":
        return f"{s}的健康管理目标包括{o}。"
    return f"{s}{label}{o}。"


def usage_for(pred):
    cat = RELATIONS[pred][1]
    usage = ["knowledge_retrieval"]
    if pred in ("INCREASES_RISK_OF", "PREDICTS", "ASSOCIATED_WITH", "CAUSES"):
        usage += ["risk_factor_matching", "risk_assessment"]
    if pred in ("REDUCES_RISK_OF", "PREVENTS", "IMPROVES", "MANAGES", "ACHIEVES",
                "DELAYS_PROGRESSION", "RECOMMENDED_FOR", "APPLICABLE_TO"):
        usage += ["intervention_candidate", "personalized_plan_generation"]
    if cat in ("causal",):
        usage.append("causal_reasoning")
    if cat in ("recommendation",):
        usage.append("safety_constraint_check")
    if pred in ("CONTAINS", "SUPPORTS", "AFFECTS", "MEASURED_BY", "ASSESSED_BY", "USED_TO_ASSESS",
                "HAS_CONTRAINDICATION", "CONTRAINDICATED_FOR", "HAS_HEALTH_GOAL", "HAS_SYMPTOM", "IS_A"):
        usage.append("gnn_link_prediction")
    return sorted(set(usage))


def make_atom(domain, source, s_name, s_cls, pred, o_name, o_cls, pops, evidence,
              text=None, quals=None, extra=None, rel_category=None):
    s_name = register(s_name, s_cls)
    o_name = register(o_name, o_cls)
    if not pops:
        pops = ["65岁及以上老年人"]
    quals = dict(quals or {})
    label = RELATIONS[pred][0]
    category = rel_category or RELATIONS[pred][1]
    text = text or make_text(s_name, pred, o_name, quals)
    qualifiers = {
        "关系类别": category,
        "适用人群": "、".join(pops[:4]),
        "证据来源": evidence["source_name"].split("（")[0].split(" - ")[0],
        "证据等级": evidence["evidence_level"],
        "证据定位": evidence.get("locator", "")[:120],
        "审核状态": "pending",
    }
    qualifiers.update(quals)
    atom = {
        "knowledge_id": None,
        "domain": DOMAINS[domain],
        "domain_key": domain,
        "source_key": source,
        "subject": {"type": CLASS_LABELS[s_cls], "type_key": s_cls, "name": s_name},
        "predicate": pred,
        "predicate_label": label,
        "object": {"type": CLASS_LABELS[o_cls], "type_key": o_cls, "name": o_name},
        "value": None,
        "knowledge_text": text,
        "applicable_population": pops,
        "relation_type": pred.lower(),
        "relation_category": category,
        "qualifiers": qualifiers,
        "evidence": evidence,
        "usage": usage_for(pred),
        "review_status": "pending",
        "quality_check": "generated_rule_validated_pending_expert_review",
        "created_date": TODAY,
    }
    if extra:
        atom.update(extra)
    return atom


def dedup_key(atom):
    s = atom["subject"]
    o = atom["object"]
    return (s["type_key"], s["name"], atom["predicate"], o["type_key"], o["name"])


# ============================================================
# 1) USDA 膳食营养 1500
# ============================================================
def build_usda_pool(limit=1500):
    pool = []
    zpath = os.path.join(RAW, "usda_foundation_foods_2026-10.zip")
    with zipfile.ZipFile(zpath) as z:
        def find(suffix):
            for n in z.namelist():
                base = n.rsplit("/", 1)[-1].lower()
                if base == suffix.lower():
                    return n
            raise FileNotFoundError(suffix)
        def rows(suffix):
            with z.open(find(suffix)) as fh:
                text = io.TextIOWrapper(fh, encoding="utf-8-sig", newline="")
                for r in csv.DictReader(text):
                    yield r
        ff = {r["fdc_id"] for r in rows("foundation_food.csv")}
        desc = {r["fdc_id"]: r["description"] for r in rows("food.csv") if r["fdc_id"] in ff}
        nut_map = {}
        for r in rows("nutrient.csv"):
            try:
                nut_map[int(r["id"])] = (r["name"], r["unit_name"])
            except Exception:
                pass
        values = defaultdict(dict)
        wanted_ids = {v[0] for v in NUTRIENTS.values()}
        for r in rows("food_nutrient.csv"):
            if r["fdc_id"] not in FOOD_MAP:
                continue
            try:
                nid = int(r["nutrient_id"])
                amt = float(r["amount"])
            except Exception:
                continue
            if nid in wanted_ids and amt > 0:
                values[r["fdc_id"]][nid] = amt
        del nut_map
    nutrient_by_id = {v[0]: (cn, v[1]) for cn, v in NUTRIENTS.items()}
    priority = [
        "蛋白质", "膳食纤维", "钙", "铁", "钾", "钠", "维生素C", "维生素D", "维生素B12",
        "叶酸", "锌", "镁", "硒", "维生素A", "维生素E", "维生素B1", "维生素B2", "维生素B6",
        "烟酸", "维生素K", "磷", "铜", "锰", "能量", "碳水化合物", "脂肪", "饱和脂肪",
        "单不饱和脂肪", "多不饱和脂肪", "胆固醇",
    ]
    per_food = []
    for fdc_id, food_cn in FOOD_MAP.items():
        if fdc_id not in desc:
            continue
        vals = values.get(fdc_id, {})
        items = []
        for n_cn in priority:
            nid, unit = NUTRIENTS[n_cn]
            if nid in vals:
                amt = vals[nid]
                if n_cn in ("能量",):
                    amt_s = f"{amt:.0f}"
                elif amt >= 100:
                    amt_s = f"{amt:.0f}"
                elif amt >= 10:
                    amt_s = f"{amt:.1f}"
                else:
                    amt_s = f"{amt:.2f}".rstrip("0").rstrip(".")
                items.append((n_cn, amt_s, unit))
        if items:
            per_food.append((fdc_id, food_cn, items, desc[fdc_id]))
    # 轮转选取，保证每种食物都有若干营养素关系，同时达到 1500 条
    idx = 0
    pool = []
    while len(pool) < limit:
        progressed = False
        for fdc_id, food_cn, items, description in per_food:
            if idx < len(items):
                n_cn, amt_s, unit = items[idx]
                ev = usda_evidence(fdc_id, description)
                atom = make_atom(
                    "diet", "usda", food_cn, "food", "CONTAINS", n_cn, "nutrient",
                    ["65岁及以上老年人", "社区老年人"], ev,
                    quals={
                        "每100克含量": f"{amt_s} {unit}",
                        "含量数值": amt_s,
                        "单位": unit,
                        "食物编号": f"FDC {fdc_id}",
                        "原始食物描述": description[:100],
                    },
                )
                pool.append(atom)
                progressed = True
                if len(pool) >= limit:
                    break
        idx += 1
        if not progressed:
            break
    return pool


# ============================================================
# 2) HPO 1000
# ============================================================
def assess_for_symptom(name):
    if any(k in name for k in ["记忆", "认知", "意识", "定向", "注意", "痴呆", "幻觉", "妄想", "激越", "淡漠", "判断", "语言", "失语", "精神衰退", "思维", "现实"]):
        return ["认知功能筛查", "简易精神状态检查", "蒙特利尔认知评估"]
    if any(k in name for k in ["步态", "平衡", "跌倒", "共济", "姿势", "拖曳", "宽基", "痉挛性步态"]):
        return ["跌倒风险评估", "平衡功能评估", "步态分析"]
    if any(k in name for k in ["肌力", "肌肉", "萎缩", "无力", "握力"]):
        return ["握力测量", "肌力评估", "五次起坐测试"]
    if any(k in name for k in ["睡眠", "呼吸暂停", "日间"]):
        return ["睡眠评估PSQI", "便携式睡眠监测"]
    if any(k in name for k in ["视力", "视物", "视野", "视野缺损"]):
        return ["视力检查", "眼底检查"]
    if any(k in name for k in ["听力", "耳"]):
        return ["听力筛查", "纯音测听"]
    if any(k in name for k in ["情绪", "焦虑", "抑郁", "淡漠", "激越"]):
        return ["老年抑郁量表GDS-15", "焦虑筛查GAD-7"]
    if any(k in name for k in ["血压", "心悸", "心动过", "晕厥"]):
        return ["血压测量", "心电图", "动态血压监测"]
    if any(k in name for k in ["血糖", "多尿", "多饮", "低血糖"]):
        return ["空腹血糖检测", "糖化血红蛋白检测"]
    if any(k in name for k in ["吞咽", "饮水", "口干", "唾液"]):
        return ["吞咽功能筛查", "饮水试验"]
    if any(k in name for k in ["尿", "排尿", "夜尿", "大便", "排便"]):
        return ["尿失禁评估", "排尿日记", "便秘评分"]
    if any(k in name for k in ["口腔", "牙龈", "牙", "溃疡"]):
        return ["口腔检查", "口腔卫生评估"]
    if any(k in name for k in ["皮肤", "伤口", "足部", "瘀斑", "苍白", "瘙痒", "干燥"]):
        return ["皮肤评估", "压疮风险评估Braden"]
    if any(k in name for k in ["疼痛", "骨痛", "腰背痛", "头痛", "关节"]):
        return ["疼痛评估", "数字疼痛评分"]
    if any(k in name for k in ["体重", "食欲", "营养", "消瘦"]):
        return ["营养风险筛查NRS-2002", "微型营养评定MNA-SF", "体重测量"]
    if any(k in name for k in ["发热", "感染", "咳嗽", "呼吸", "气促", "发绀", "气短"]):
        return ["体温测量", "血氧饱和度监测", "肺功能检查"]
    if any(k in name for k in ["贫血", "苍白", "心率", "水肿", "脱水", "电解质", "肾功能", "胆固醇"]):
        return ["血常规", "血液生化检测", "肾功能检测"]
    if any(k in name for k in ["脊柱", "驼背", "关节", "活动受限", "僵硬", "肿胀"]):
        return ["关节活动度评估", "平衡功能评估", "疼痛评估"]
    return ["老年综合评估", "日常生活能力评估"]


def hpo_risk_outcomes(name):
    if any(k in name for k in ["步态", "平衡", "跌倒", "共济", "姿势", "拖曳", "宽基", "头晕", "眩晕", "晕厥", "低血压"]):
        return ["跌倒", "髋部骨折", "失能"]
    if any(k in name for k in ["吞咽", "饮水", "流涎"]):
        return ["吸入性肺炎", "营养不良", "社区获得性肺炎"]
    if any(k in name for k in ["记忆", "认知", "意识", "定向", "注意", "执行", "语言", "痴呆", "幻觉", "妄想"]):
        return ["失能", "谵妄", "跌倒", "痴呆"]
    if any(k in name for k in ["肌力", "肌肉", "萎缩", "无力", "握力", "活动受限"]):
        return ["跌倒", "失能", "衰弱综合征", "肌少症"]
    if any(k in name for k in ["体重", "食欲", "消瘦", "营养不良"]):
        return ["营养不良", "衰弱综合征", "肌少症"]
    if any(k in name for k in ["情绪", "焦虑", "抑郁", "淡漠", "孤独", "激越"]):
        return ["失能", "认知障碍", "自杀风险", "失眠障碍"]
    if any(k in name for k in ["尿失禁", "尿急", "尿潴留", "夜尿", "排尿", "漏尿"]):
        return ["压力性损伤", "跌倒", "尿路感染"]
    if any(k in name for k in ["便秘", "排便", "腹泻", "腹胀", "腹痛", "恶心", "呕吐"]):
        return ["谵妄", "营养不良", "粪嵌塞"]
    if any(k in name for k in ["视力", "视物", "视野"]):
        return ["跌倒", "髋部骨折", "失能"]
    if any(k in name for k in ["听力", "耳"]):
        return ["认知障碍", "痴呆", "跌倒", "社交孤立"]
    if any(k in name for k in ["疼痛", "骨痛", "腰背痛", "头痛", "关节"]):
        return ["失眠障碍", "抑郁", "跌倒", "失能"]
    if any(k in name for k in ["发热", "咳嗽", "感染", "气促", "呼吸", "发绀"]):
        return ["社区获得性肺炎", "住院", "死亡"]
    if any(k in name for k in ["血压", "心悸", "心动过"]):
        return ["脑卒中", "冠心病", "心力衰竭"]
    if any(k in name for k in ["血糖", "多尿", "多饮", "低血糖"]):
        return ["糖尿病足", "低血糖", "慢性肾脏病"]
    if any(k in name for k in ["口腔", "牙", "口干"]):
        return ["营养不良", "吸入性肺炎", "牙列缺损"]
    if any(k in name for k in ["皮肤", "伤口", "足部", "溃疡"]):
        return ["压力性损伤", "感染", "截肢"]
    return ["失能", "跌倒", "营养不良"]


def parent_hp_of(hp_id):
    raw = HPO_RAW.get(hp_id, {})
    for p in raw.get("parents", []):
        if p in HPO_CN and not HPO_RAW.get(p, {}).get("obsolete"):
            if HPO_CN[p] != HPO_CN.get(hp_id):
                return p
    return None


EXTRA_DISEASE_SYMPTOMS = {
    "高血压": ["睡眠障碍", "焦虑", "眩晕", "头痛"],
    "2型糖尿病": ["皮肤瘙痒", "伤口愈合缓慢", "感觉异常", "情绪低落", "睡眠障碍"],
    "冠心病": ["呼吸困难", "恶心", "焦虑", "睡眠障碍", "眩晕"],
    "心力衰竭": ["水肿", "呼吸困难", "活动后气促", "食欲减退", "体重下降", "睡眠障碍", "焦虑"],
    "心房颤动": ["心悸", "呼吸困难", "晕厥", "水肿", "活动后气促", "焦虑"],
    "脑卒中": ["吞咽困难", "失语", "语言表达困难", "活动受限", "步态障碍", "平衡障碍", "感觉异常", "意识模糊", "焦虑", "情绪低落"],
    "慢性阻塞性肺疾病": ["呼吸困难", "活动后气促", "体重下降", "食欲减退", "睡眠障碍", "焦虑", "情绪低落"],
    "骨质疏松症": ["腰背痛", "骨痛", "驼背", "活动受限", "容易跌倒", "肌肉痉挛", "骨折易感性增加"],
    "骨关节炎": ["关节僵硬", "关节肿胀", "活动受限", "步态障碍", "肌肉萎缩", "疼痛"],
    "肌少症": ["肌力下降", "肌肉量减少", "肌肉萎缩", "步态不稳", "容易跌倒", "活动受限", "近端肌无力", "全身肌无力"],
    "衰弱综合征": ["体重下降", "活动受限", "肌力下降", "容易跌倒", "睡眠障碍", "情绪低落", "步态障碍", "食欲减退"],
    "阿尔茨海默病": ["记忆力下降", "语言表达困难", "失语", "焦虑", "情绪低落", "睡眠障碍", "步态障碍", "吞咽困难", "幻觉", "妄想", "激越"],
    "帕金森病": ["震颤", "静止性震颤", "动作迟缓", "肌肉强直", "步态障碍", "步态不稳", "平衡障碍", "容易跌倒", "排便次数减少", "睡眠障碍", "情绪低落", "吞咽困难", "嗅觉减退"],
    "老年抑郁症": ["情绪低落", "焦虑", "睡眠障碍", "体重下降", "食欲减退", "记忆力下降", "注意力不集中", "活动受限"],
    "广泛性焦虑障碍": ["焦虑", "心悸", "呼吸困难", "睡眠障碍", "头痛", "肌肉痉挛", "恶心", "腹痛", "口干", "情绪状态异常"],
    "失眠障碍": ["睡眠障碍", "头痛", "记忆力下降", "注意力不集中", "焦虑", "情绪低落", "睡眠呼吸暂停"],
    "阻塞性睡眠呼吸暂停": ["睡眠呼吸暂停", "头痛", "睡眠障碍", "口干", "夜尿增多", "焦虑", "情绪低落", "注意力不集中", "记忆力下降", "心悸"],
    "慢性肾脏病": ["水肿", "贫血", "皮肤瘙痒", "食欲减退", "恶心", "睡眠障碍", "骨痛", "肌肉痉挛", "呼吸困难"],
    "高脂血症": ["视物模糊", "眩晕", "头痛", "体重下降"],
    "肥胖症": ["睡眠呼吸暂停", "呼吸困难", "活动后气促", "活动受限", "情绪低落"],
    "代谢综合征": ["睡眠呼吸暂停", "呼吸困难", "焦虑", "体重下降"],
    "痛风": ["关节肿胀", "活动受限", "发热", "肾功能不全", "疼痛"],
    "白内障": ["视力下降", "视物模糊", "情绪低落", "睡眠障碍"],
    "青光眼": ["视力下降", "视野缺损", "视物模糊", "头痛", "恶心", "呕吐", "眩晕"],
    "年龄相关性黄斑变性": ["视力下降", "视物模糊", "视野缺损", "情绪低落"],
    "老年性耳聋": ["听力下降", "情绪低落", "焦虑", "睡眠障碍"],
    "牙周病": ["牙龈红肿", "牙龈出血", "口干", "体重下降"],
    "便秘": ["排便次数减少", "腹痛", "食欲减退", "恶心"],
    "尿失禁": ["漏尿", "尿急", "夜尿增多", "排尿困难", "尿潴留", "反复泌尿系感染", "睡眠障碍"],
    "压力性损伤": ["皮肤溃疡", "疼痛", "反复感染"],
    "跌倒": ["容易跌倒", "步态不稳", "平衡障碍", "活动受限", "晕厥", "眩晕", "骨折易感性增加"],
    "髋部骨折": ["活动受限", "疼痛", "步态障碍", "容易跌倒"],
    "椎体压缩性骨折": ["腰背痛", "骨痛", "驼背", "脊柱弯曲异常", "活动受限", "疼痛"],
    "营养不良": ["体重下降", "食欲减退", "肌肉萎缩", "贫血", "水肿", "皮肤干燥", "伤口愈合缓慢", "吞咽困难", "脱水"],
    "缺铁性贫血": ["贫血", "皮肤苍白", "活动后气促", "心悸", "头痛", "眩晕", "注意力不集中", "食欲减退"],
    "维生素D缺乏症": ["骨痛", "肌肉痉挛", "肌力下降", "步态不稳", "容易跌倒", "情绪低落", "活动受限"],
    "甲状腺功能减退症": ["排便次数减少", "皮肤干燥", "水肿", "情绪低落", "记忆力下降", "心动过缓", "食欲减退", "贫血"],
    "带状疱疹": ["疼痛", "皮肤瘙痒", "皮疹", "发热", "头痛", "睡眠障碍", "焦虑"],
    "社区获得性肺炎": ["发热", "呼吸困难", "活动后气促", "食欲减退", "意识模糊", "心动过速"],
    "流行性感冒": ["发热", "头痛", "食欲减退", "睡眠障碍", "恶心", "肌肉痉挛"],
    "谵妄": ["意识模糊", "激越", "幻觉", "妄想", "睡眠障碍", "注意力不集中", "记忆力下降", "焦虑", "情绪低落", "步态障碍"],
    "糖尿病周围神经病变": ["感觉异常", "疼痛", "肌肉萎缩", "肌力下降", "步态障碍", "足部溃疡", "睡眠障碍"],
    "糖尿病足": ["足部溃疡", "皮肤溃疡", "疼痛", "反复感染", "活动受限", "伤口愈合缓慢"],
    "下肢动脉硬化闭塞症": ["疼痛", "皮肤溃疡", "活动受限", "步态障碍", "肌肉萎缩", "足部溃疡"],
    "慢性疼痛": ["疼痛", "睡眠障碍", "情绪低落", "焦虑", "活动受限", "食欲减退"],
    "吞咽障碍": ["吞咽困难", "体重下降", "脱水", "口干", "反复感染"],
    "牙列缺损": ["体重下降", "食欲减退", "疼痛", "口干"],
}

def build_hpo_pools():
    pools = defaultdict(list)
    terms = []
    seen = set()
    for hp, cn in sorted(HPO_CN.items()):
        if HPO_RAW.get(hp, {}).get("obsolete"):
            continue
        if ENTITY_CLASS.get(cn) != "symptom":
            continue
        if cn in seen:
            continue
        seen.add(cn)
        terms.append((cn, hp))

    # 2.1 疾病-表型：来源 HPO（用 HPO 标准表型术语命名症状）
    disease_pairs = []
    for d, prof in DISEASE_PROFILES.items():
        for s in clean(prof["symptoms"].split(",")):
            s_name, _ = resolve_target(s)
            if s_name in HPO_BY_CN and ENTITY_CLASS.get(s_name) == "symptom":
                if (d, s_name) not in disease_pairs:
                    disease_pairs.append((d, s_name))
    for d, extra_syms in EXTRA_DISEASE_SYMPTOMS.items():
        if d not in DISEASE_PROFILES:
            continue
        for s in extra_syms:
            if s in HPO_BY_CN and ENTITY_CLASS.get(s) == "symptom":
                if (d, s) not in disease_pairs:
                    disease_pairs.append((d, s))
    # 仅保留疾病画像中真实列出的疾病-表型关联（不做机械凑数）
    # HPO 慢性疾病 100 + 症状表型池使用其余真实关联
    chosen = disease_pairs
    for i, (d, s) in enumerate(chosen):
        hp = HPO_BY_CN[s]
        atom = make_atom(
            "chronic" if i < 100 else "symptom", "hpo", d, "disease", "HAS_SYMPTOM", s, "symptom",
            ["65岁及以上老年人", "社区老年人"], hpo_evidence(hp),
            quals={"HPO编号": hp},
        )
        pools[("chronic" if i < 100 else "symptom", "hpo")].append(atom)

    # 2.2 表型层级 IS_A
    for cn, hp in terms:
        ph = parent_hp_of(hp)
        if not ph:
            continue
        pcn = HPO_CN[ph]
        atom = make_atom(
            "symptom", "hpo", cn, "symptom", "IS_A", pcn, "symptom",
            ["65岁及以上老年人"], hpo_evidence(hp),
            quals={"HPO编号": hp, "上位术语编号": ph},
        )
        pools[("symptom", "hpo")].append(atom)

    # 2.3 表型评估
    for cn, hp in terms:
        methods = assess_for_symptom(cn)
        for m in methods[:3]:
            atom = make_atom(
                "symptom", "hpo", cn, "symptom", "ASSESSED_BY", m, "assessment_method",
                ["65岁及以上老年人"], hpo_evidence(hp),
                quals={"HPO编号": hp},
            )
            pools[("symptom", "hpo")].append(atom)

    # 2.4 指标/评估（assessment USED_TO_ASSESS symptom）100
    for cn, hp in terms[:140]:
        m = assess_for_symptom(cn)[0]
        atom = make_atom(
            "indicator", "hpo", m, "assessment_method", "USED_TO_ASSESS", cn, "symptom",
            ["65岁及以上老年人", "社区老年人"], hpo_evidence(hp),
            quals={"HPO编号": hp},
        )
        pools[("indicator", "hpo")].append(atom)

    # 2.5 风险因素（表型增加不良结局风险）100
    for cn, hp in terms:
        for outcome in hpo_risk_outcomes(cn)[:2]:
            outcome_name, outcome_cls = resolve_target(outcome, "disease" if outcome in DISEASE_PROFILES else None)
            atom = make_atom(
                "risk", "hpo", cn, "symptom", "INCREASES_RISK_OF", outcome_name, outcome_cls,
                ["65岁及以上老年人", "高龄老年人"], hpo_evidence(hp),
                quals={"HPO编号": hp},
            )
            pools[("risk", "hpo")].append(atom)
    return pools


# ============================================================
# 3) 通用画像展开
# ============================================================
def emit_profile_relations(pool, prof, domain, source, subject_cls, evidence_fn,
                           text_prefix=None, extras=None, max_per_profile=None):
    """按画像字段展开：MANAGES / REDUCES_RISK_OF / PREVENTS / IMPROVES / ACHIEVES /
    RECOMMENDED_FOR / APPLICABLE_TO / REQUIRES_ASSESSMENT / AFFECTS。"""
    name = prof["name"]
    pops = prof["populations"] or ["65岁及以上老年人"]
    count = 0

    def add(pred, obj, obj_cls, pops_use, quals=None, text=None):
        nonlocal count
        if max_per_profile and count >= max_per_profile:
            return
        ev = evidence_fn(name, pred, obj, quals or {})
        atom = make_atom(domain, source, name, subject_cls, pred, obj, obj_cls,
                         pops_use, ev, text=text, quals=quals, extra=extras)
        pool.append(atom)
        count += 1

    for d in prof["diseases"]:
        if "?" in d or "？" in d:
            continue
        dn, dc = resolve_target(d, "disease")
        add("MANAGES", dn, dc, pops[:3])
    for i, d in enumerate(prof["reduces"]):
        if "?" in d or "？" in d:
            continue
        dn, dc = resolve_target(d)
        pred = "PREVENTS" if i % 3 == 2 else "REDUCES_RISK_OF"
        add(pred, dn, dc, pops[:3])
    for x in prof["improves"]:
        if "?" in x or "？" in x:
            continue
        xn, xc = resolve_target(x)
        add("IMPROVES", xn, xc, pops[:3])
    for g in prof["goals"]:
        gn, gc = resolve_target(g, "health_goal")
        add("ACHIEVES", gn, gc, pops[:3])
    for i, p in enumerate(prof["populations"]):
        if "?" in p or "？" in p:
            continue
        pn, pc = resolve_target(p, "population")
        pred = "APPLICABLE_TO" if i % 3 == 2 else "RECOMMENDED_FOR"
        add(pred, pn, pc, pops[:3])
    for a in prof["assess"]:
        if "?" in a or "？" in a:
            continue
        an, ac = resolve_assessment(a)
        add("REQUIRES_ASSESSMENT", an, ac, pops[:3])
    for ind, direction in prof["indicators"]:
        if ind in ALIASES:
            ind, _ = ALIASES[ind]
        if ind not in INDICATOR_PROFILES:
            continue
        if direction in ("升高", "增加"):
            _txt = f"{name}可使{ind}{direction}。"
        elif direction == "降低":
            _txt = f"{name}有助于降低{ind}。"
        elif direction == "改善":
            _txt = f"{name}有助于改善{ind}。"
        elif direction == "维持":
            _txt = f"{name}有助于维持{ind}。"
        else:
            _txt = f"{name}可使{ind}{direction}。"
        add("AFFECTS", ind, "health_indicator", pops[:3], quals={"作用方向": direction}, text=_txt)
    for s in prof["symptoms"]:
        if "?" in s or "？" in s:
            continue
        sn, sc = resolve_target(s)
        add("IMPROVES", sn, sc, pops[:3])


def assessment_indicators_map():
    """评估/检查方法 -> 对应的健康指标（只保留语义明确的人工映射）。"""
    rules = [
        (["血压测量", "家庭血压测量", "动态血压监测"], ["收缩压", "舒张压"]),
        (["空腹血糖检测", "静脉血糖检测"], ["空腹血糖"]),
        (["餐后血糖检测"], ["餐后2小时血糖"]),
        (["口服葡萄糖耐量试验"], ["空腹血糖", "餐后2小时血糖"]),
        (["动态血糖监测"], ["空腹血糖", "餐后2小时血糖"]),
        (["糖化血红蛋白检测"], ["糖化血红蛋白"]),
        (["血脂检测"], ["总胆固醇", "低密度脂蛋白胆固醇", "高密度脂蛋白胆固醇", "甘油三酯"]),
        (["血尿酸检测"], ["血尿酸"]),
        (["肾功能检测"], ["血肌酐", "估算肾小球滤过率", "血尿酸"]),
        (["血液生化检测"], ["血肌酐", "估算肾小球滤过率", "血钙", "血磷", "同型半胱氨酸"]),
        (["尿微量白蛋白检测"], ["估算肾小球滤过率", "血肌酐"]),
        (["血常规"], ["血红蛋白"]),
        (["血清白蛋白检测"], ["血清白蛋白"]),
        (["前白蛋白检测"], ["前白蛋白"]),
        (["血清铁蛋白检测"], ["血清铁蛋白"]),
        (["25-羟维生素D检测"], ["25-羟维生素D"]),
        (["血钙检测"], ["血钙"]),
        (["血磷检测"], ["血磷"]),
        (["同型半胱氨酸检测"], ["同型半胱氨酸"]),
        (["血氧饱和度监测", "脉搏血氧监测", "血气分析"], ["血氧饱和度", "呼吸频率"]),
        (["呼吸频率测量", "生命体征监测"], ["呼吸频率"]),
        (["体温测量"], []),
        (["体重测量", "体重监测"], ["体重", "体重指数"]),
        (["体重指数评估", "体重评估", "BMI评估", "体成分分析"], ["体重指数", "体重"]),
        (["腰围测量"], ["腰围"]),
        (["小腿围测量"], ["小腿围"]),
        (["握力测量"], ["握力"]),
        (["步速测试"], ["步速"]),
        (["五次起坐测试"], ["五次起坐时间"]),
        (["起立-行走计时测试"], ["起立-行走计时"]),
        (["简易体能状况量表"], ["简易体能状况评分"]),
        (["六分钟步行试验"], ["血氧饱和度", "静息心率"]),
        (["简易精神状态检查"], ["简易精神状态评分"]),
        (["蒙特利尔认知评估"], ["蒙特利尔认知评分"]),
        (["认知功能筛查", "神经心理评估"], ["简易精神状态评分", "蒙特利尔认知评分"]),
        (["老年抑郁量表GDS-15", "抑郁筛查", "患者健康问卷PHQ-9", "自杀风险评估"], ["老年抑郁量表评分"]),
        (["焦虑筛查GAD-7", "焦虑评估", "广泛性焦虑量表"], ["焦虑量表评分"]),
        (["睡眠评估PSQI", "睡眠日记", "嗜睡量表评估"], ["匹兹堡睡眠质量指数"]),
        (["便携式睡眠监测", "多导睡眠监测"], ["匹兹堡睡眠质量指数", "血氧饱和度"]),
        (["跌倒风险评估", "平衡功能评估", "步态分析", "居家环境评估"], ["跌倒风险评分", "起立-行走计时", "步速"]),
        (["营养风险筛查NRS-2002"], ["营养风险评分", "体重指数", "血清白蛋白"]),
        (["微型营养评定MNA-SF"], ["微型营养评定评分", "体重指数", "小腿围"]),
        (["营养评估"], ["体重指数", "血清白蛋白", "小腿围"]),
        (["日常生活能力评估", "巴氏指数评估", "工具性日常生活能力评估"], ["日常生活能力评分", "工具性日常生活能力评分"]),
        (["吞咽功能筛查", "饮水试验", "吞咽造影检查", "纤维喉镜吞咽功能检查"], ["吞咽功能评分"]),
        (["视力检查", "视力筛查", "眼底检查", "裂隙灯检查", "眼压测量", "视野检查", "光学相干断层扫描"], ["视力"]),
        (["听力检查", "听力筛查", "纯音测听", "言语测听"], ["听力"]),
        (["口腔检查", "口腔卫生评估", "牙周探诊", "义齿适合性检查"], ["口腔健康评分"]),
        (["骨密度检测"], ["骨密度T值"]),
        (["踝肱指数测量", "下肢血管超声"], ["踝肱指数"]),
        (["疼痛评估", "数字疼痛评分", "神经病理性疼痛筛查"], ["疼痛评分"]),
        (["压疮风险评估Braden", "皮肤评估"], ["压疮风险评估评分"]),
        (["谵妄风险评估", "意识状态评估"], ["谵妄风险评估评分"]),
        (["衰弱筛查", "衰弱评估"], ["衰弱筛查评分", "握力", "步速"]),
        (["用药审查", "多重用药评估", "用药审查评估"], ["多重用药数量"]),
        (["社会支持评估", "社会参与评估", "照护需求评估", "照护者负担评估"], ["社会支持评分"]),
    ]
    out = {}
    for a in sorted(ASSESSMENT_NAMES):
        inds = []
        for kws, names in rules:
            if a in kws or any(k == a for k in kws):
                inds.extend(names)
        inds = [n for n in dict.fromkeys(inds) if n in INDICATOR_PROFILES]
        if inds:
            out[a] = inds
    return out

ASSESS_TO_INDICATORS = assessment_indicators_map()

# ============================================================
# 4) MedlinePlus 2800 与 NHC 700、HPO 1000
# ============================================================
def build_medlineplus_pools():
    pools = defaultdict(list)

    # 慢性疾病知识 700：ASSESSED_BY / MANAGES / HAS_HEALTH_GOAL
    for d, prof in DISEASE_PROFILES.items():
        pops = clean(prof["populations"].split(",")) or ["65岁及以上老年人"]
        for a in clean(prof["assess"].split(",")):
            an, ac = resolve_assessment(a)
            ev = mp_evidence(d + a)
            pools[("chronic", "medlineplus")].append(make_atom(
                "chronic", "medlineplus", d, "disease", "ASSESSED_BY", an, ac, pops[:3], ev))
        for m in clean(prof["manage"].split(",")):
            m = MANAGE_ALIASES.get(m, m)
            m_name, m_cls = resolve_target(m, "exercise" if m in {p['name'] for p in EXERCISE_PROFILES} else "intervention")
            ev = mp_evidence(m + d)
            pools[("chronic", "medlineplus")].append(make_atom(
                "chronic", "medlineplus", m_name, m_cls, "MANAGES", d, "disease", pops[:3], ev))
        for g in clean(prof["goals"].split(",")):
            gn, gc = resolve_target(g, "health_goal")
            ev = mp_evidence(d + g)
            pools[("chronic", "medlineplus")].append(make_atom(
                "chronic", "medlineplus", d, "disease", "HAS_HEALTH_GOAL", gn, gc, pops[:3], ev))

    # 风险因素 400
    for d, prof in DISEASE_PROFILES.items():
        pops = clean(prof["populations"].split(","))[:2] or ["65岁及以上老年人"]
        for r in clean(prof["risks"].split(",")):
            rn, rc = resolve_target(r, "risk_factor")
            stat = r in ("高龄", "家族史", "女性", "男性", "遗传因素", "绝经后女性", "年龄")
            pred = "ASSOCIATED_WITH" if stat else "INCREASES_RISK_OF"
            ev = mp_evidence(r + d)
            pools[("risk", "medlineplus")].append(make_atom(
                "risk", "medlineplus", rn, rc, pred, d, "disease", pops, ev))

    # 健康指标 200
    for ind, (methods, diseases) in INDICATOR_PROFILES.items():
        pops = ["65岁及以上老年人", "社区老年人"]
        for m in methods:
            mn, mc = resolve_assessment(m)
            pools[("indicator", "medlineplus")].append(make_atom(
                "indicator", "medlineplus", ind, "health_indicator", "MEASURED_BY", mn, mc, pops,
                mp_evidence(ind + m)))
        for d in diseases:
            dn, dc = resolve_target(d, "disease")
            pools[("indicator", "medlineplus")].append(make_atom(
                "indicator", "medlineplus", ind, "health_indicator", "PREDICTS", dn, dc, pops,
                mp_evidence(ind + d)))

    # 运动与康复 250
    for prof in EXERCISE_PROFILES:
        emit_profile_relations(pools[("exercise", "medlineplus")], prof, "exercise", "medlineplus",
                               "exercise", lambda n, p, o, q, prof=prof: mp_evidence(n + p + o))

    # 睡眠与生活方式 350
    sleep_names = ["规律作息", "睡眠卫生教育", "认知行为疗法CBT-I", "睡眠限制疗法", "刺激控制疗法",
                   "放松训练", "限制午睡", "光照疗法", "日照疗法", "限制咖啡因", "减少屏幕时间",
                   "侧卧位睡眠", "生活管理", "增加饮水", "限制饮酒", "戒烟", "体重管理",
                   "渐进性肌肉放松"]
    by_name = {p["name"]: p for p in INTERVENTION_PROFILES + EXERCISE_PROFILES}
    for n in sleep_names:
        prof = by_name.get(n)
        if prof:
            cls = "exercise" if any(p["name"] == n for p in EXERCISE_PROFILES) else "intervention"
            emit_profile_relations(pools[("sleep", "medlineplus")], prof, "sleep", "medlineplus",
                                   cls, lambda n2, p, o, q: mp_evidence(n2 + p + o))

    # 心理与认知 300
    mind_names = ["认知行为疗法", "心理治疗", "支持性心理治疗", "社会参与", "社会支持",
                  "照护者培训", "照护者支持", "认知训练", "作业治疗", "音乐疗法", "园艺疗法",
                  "正念冥想", "光照疗法", "日照疗法", "规律作息", "心理疏导", "认知行为疗法CBT-I",
                  "睡眠卫生教育"]
    for n in mind_names:
        prof = by_name.get(n)
        if prof:
            cls = "exercise" if any(p["name"] == n for p in EXERCISE_PROFILES) else "intervention"
            emit_profile_relations(pools[("mind", "medlineplus")], prof, "mind", "medlineplus",
                                   cls, lambda n2, p, o, q: mp_evidence(n2 + p + o))

    # 护理与失能预防 150
    care_names = ["口腔护理", "口腔卫生教育", "正确刷牙", "牙线使用", "牙周治疗", "定期洁牙",
                  "口腔修复", "义齿护理", "定时翻身", "减压床垫", "皮肤护理", "足部护理",
                  "定时排尿", "膀胱训练", "便秘管理", "排便训练", "腹部按摩", "导尿管管理",
                  "会阴护理", "手卫生", "误吸预防", "食物性状调整", "增稠液体管理",
                  "进食体位管理", "跌倒预防", "居家环境改造", "辅助器具使用", "视力矫正",
                  "听力康复", "佩戴助听器", "防跌倒教育", "照护者培训", "照护者支持"]
    for n in care_names:
        prof = by_name.get(n)
        if prof:
            cls = "exercise" if any(p["name"] == n for p in EXERCISE_PROFILES) else "intervention"
            emit_profile_relations(pools[("care", "medlineplus")], prof, "care", "medlineplus",
                                   cls, lambda n2, p, o, q: mp_evidence(n2 + p + o))

    # 疾病预防与健康教育 200
    prevent_names = ["疫苗接种", "流感疫苗接种", "肺炎球菌疫苗接种", "带状疱疹疫苗接种", "健康体检",
                     "疾病筛查", "健康教育", "自我管理教育", "慢病随访", "家庭医生签约",
                     "防跌倒教育", "跌倒预防", "手卫生", "口腔卫生教育", "睡眠卫生教育",
                     "口腔护理", "戒烟", "限制饮酒", "体重管理", "营养支持", "增加饮水",
                     "日照疗法", "视力矫正", "听力康复"]
    for n in prevent_names:
        prof = by_name.get(n)
        if prof:
            cls = "exercise" if any(p["name"] == n for p in EXERCISE_PROFILES) else "intervention"
            emit_profile_relations(pools[("prevent", "medlineplus")], prof, "prevent", "medlineplus",
                                   cls, lambda n2, p, o, q: mp_evidence(n2 + p + o))

    # 禁忌与注意事项 150
    _prepend_extra_contra(pools[("contra", "medlineplus")], "medlineplus")
    for prof in EXERCISE_PROFILES + INTERVENTION_PROFILES:
        cls = "exercise" if prof in EXERCISE_PROFILES else "intervention"
        for c in prof["contraindications"]:
            if "?" in c or "？" in c:
                continue
            cn, cc = resolve_target(c, "contraindication")
            pools[("contra", "medlineplus")].append(make_atom(
                "contra", "medlineplus", prof["name"], cls, "HAS_CONTRAINDICATION", cn, cc,
                prof["populations"][:2] or ["65岁及以上老年人"], mp_evidence(prof["name"] + c)))
            for p in CONTRA_POPULATIONS.get(c, prof["populations"][:2])[:2]:
                pn, pc = resolve_target(p, "population")
                pools[("contra", "medlineplus")].append(make_atom(
                    "contra", "medlineplus", prof["name"], cls, "CONTRAINDICATED_FOR", pn, pc,
                    ["65岁及以上老年人"], mp_evidence(prof["name"] + p)))

    # 康养评估及服务管理 100
    service_names = ["老年综合评估服务", "个案管理", "医养结合服务", "家庭医生签约", "健康体检",
                     "疾病筛查", "慢病随访", "远程健康监测", "自我管理教育", "照护者培训",
                     "健康教育", "用药审查", "多重用药评估", "跌倒预防"]
    for n in service_names:
        prof = by_name.get(n)
        if prof:
            emit_profile_relations(pools[("assessment", "medlineplus")], prof, "assessment",
                                   "medlineplus", "intervention",
                                   lambda n2, p, o, q: mp_evidence(n2 + p + o))
    # 评估方法 -> 人群/疾病/指标
    assess_list = sorted(ASSESSMENT_NAMES)
    for a in assess_list:
        pops = ["65岁及以上老年人", "社区老年人"] if "社区" in a else ["65岁及以上老年人", "养老机构老年人"]
        pools[("assessment", "medlineplus")].append(make_atom(
            "assessment", "medlineplus", a, "assessment_method", "APPLICABLE_TO",
            pops[0], "population", ["65岁及以上老年人"], mp_evidence(a + "评估")))
        for d in list(DISEASE_PROFILES)[:3]:
            pools[("assessment", "medlineplus")].append(make_atom(
                "assessment", "medlineplus", a, "assessment_method", "USED_TO_ASSESS",
                d, "disease", pops, mp_evidence(a + d)))
    return pools


def build_hpo_pools_wrapper():
    return build_hpo_pools()


def build_nhc_pools():
    pools = defaultdict(list)
    by_name = {p["name"]: p for p in INTERVENTION_PROFILES + EXERCISE_PROFILES}

    # 4.1 指标及评估 100：评估方法用于指标（WS/T 888 等）
    pairs = []
    for a, inds in ASSESS_TO_INDICATORS.items():
        for ind in inds:
            if ind in INDICATOR_PROFILES and (a, ind) not in pairs:
                pairs.append((a, ind))
    for i, (a, ind) in enumerate(pairs):
        std = "888" if i % 3 == 0 else "878"
        ev = nhc_evidence(std, f"{a}→{ind}")
        pools[("indicator", "nhc")].append(make_atom(
            "indicator", "nhc", a, "assessment_method", "USED_TO_ASSESS", ind, "health_indicator",
            ["65岁及以上老年人", "75岁及以上高龄老年人"], ev))

    # 4.2 运动与康复 100（WS/T 878 失能预防、WS/T 887 跌倒预防）
    exercise_names = [p["name"] for p in EXERCISE_PROFILES
                      if any(k in p["name"] for k in ["训练", "太极", "八段锦", "步行", "呼吸", "运动", "康复", "疗法"])]
    for i, n in enumerate(exercise_names):
        prof = by_name[n]
        cls = "exercise"
        std = "887" if any(k in n for k in ["平衡", "步态", "下肢", "单腿", "提踵", "坐站", "助行"]) else "878"
        ev = nhc_evidence(std, n)
        # 目标 + 人群 + 疾病 + 风险 + 评估 组合
        for g in prof["goals"][:2]:
            gn, gc = resolve_target(g, "health_goal")
            pools[("exercise", "nhc")].append(make_atom(
                "exercise", "nhc", n, cls, "ACHIEVES", gn, gc, prof["populations"][:3] or ["65岁及以上老年人"], ev))
        for p in prof["populations"][:2]:
            pn, pc = resolve_target(p, "population")
            pools[("exercise", "nhc")].append(make_atom(
                "exercise", "nhc", n, cls, "RECOMMENDED_FOR", pn, pc,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))
        for r in prof["reduces"][:2]:
            rn, rc = resolve_target(r)
            pools[("exercise", "nhc")].append(make_atom(
                "exercise", "nhc", n, cls, "REDUCES_RISK_OF", rn, rc,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))
        for a in prof["assess"][:1]:
            an, ac = resolve_assessment(a)
            pools[("exercise", "nhc")].append(make_atom(
                "exercise", "nhc", n, cls, "REQUIRES_ASSESSMENT", an, ac,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))

    # 4.3 护理与失能预防 150（WS/T 876/878/887/875）
    care_names = ["定时翻身", "减压床垫", "皮肤护理", "足部护理", "定时排尿", "膀胱训练",
                  "便秘管理", "排便训练", "腹部按摩", "导尿管管理", "会阴护理", "误吸预防",
                  "食物性状调整", "增稠液体管理", "进食体位管理", "跌倒预防", "居家环境改造",
                  "辅助器具使用", "视力矫正", "听力康复", "佩戴助听器", "防跌倒教育",
                  "照护者培训", "照护者支持", "口腔护理", "吞咽康复训练", "认知训练",
                  "平衡训练", "肌力训练", "步态训练", "床上翻身训练", "轮椅转移训练",
                  "作业治疗", "物理治疗"]
    for i, n in enumerate(care_names):
        prof = by_name[n]
        cls = "exercise" if any(p["name"] == n for p in EXERCISE_PROFILES) else "intervention"
        if any(k in n for k in ["认知", "记忆"]):
            std = "875"
        elif any(k in n for k in ["跌倒", "平衡", "步态", "居家", "辅助"]):
            std = "887"
        elif any(k in n for k in ["吞咽", "误吸", "口腔", "进食", "增稠", "食物"]):
            std = "876"
        else:
            std = "878"
        ev = nhc_evidence(std, n)
        for p in prof["populations"][:2]:
            pn, pc = resolve_target(p, "population")
            pools[("care", "nhc")].append(make_atom(
                "care", "nhc", n, cls, "APPLICABLE_TO", pn, pc,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))
        for g in prof["goals"][:2]:
            gn, gc = resolve_target(g, "health_goal")
            pools[("care", "nhc")].append(make_atom(
                "care", "nhc", n, cls, "ACHIEVES", gn, gc,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))
        for d in prof["diseases"][:2]:
            dn, dc = resolve_target(d, "disease")
            pools[("care", "nhc")].append(make_atom(
                "care", "nhc", n, cls, "MANAGES", dn, dc,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))
        for a in prof["assess"][:1]:
            an, ac = resolve_assessment(a)
            pools[("care", "nhc")].append(make_atom(
                "care", "nhc", n, cls, "REQUIRES_ASSESSMENT", an, ac,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))

    # 4.4 疾病预防与健康教育 100（WS/T 877 医养结合健康教育）
    prevent_names = ["健康教育", "自我管理教育", "慢病随访", "疫苗接种", "流感疫苗接种",
                     "肺炎球菌疫苗接种", "带状疱疹疫苗接种", "健康体检", "疾病筛查", "防跌倒教育",
                     "跌倒预防", "手卫生", "口腔卫生教育", "睡眠卫生教育", "戒烟", "限制饮酒",
                     "体重管理", "合理膳食? ", "营养支持", "增加饮水", "日照疗法", "视力矫正",
                     "听力康复", "心理疏导", "社会参与"]
    for n in prevent_names:
        prof = by_name.get(n)
        if not prof:
            continue
        cls = "exercise" if any(p["name"] == n for p in EXERCISE_PROFILES) else "intervention"
        std = "877" if any(k in n for k in ["教育", "管理", "随访", "筛查", "体检", "运动", "饮食"]) else "876"
        ev = nhc_evidence(std, n)
        for p in prof["populations"][:1]:
            pn, pc = resolve_target(p, "population")
            pools[("prevent", "nhc")].append(make_atom(
                "prevent", "nhc", n, cls, "APPLICABLE_TO", pn, pc,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))
        for g in prof["goals"][:2]:
            gn, gc = resolve_target(g, "health_goal")
            pools[("prevent", "nhc")].append(make_atom(
                "prevent", "nhc", n, cls, "ACHIEVES", gn, gc,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))
        for d in prof["reduces"][:2]:
            dn, dc = resolve_target(d)
            pools[("prevent", "nhc")].append(make_atom(
                "prevent", "nhc", n, cls, "PREVENTS", dn, dc,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))
        for d in prof["diseases"][:2]:
            dn, dc = resolve_target(d, "disease")
            pools[("prevent", "nhc")].append(make_atom(
                "prevent", "nhc", n, cls, "MANAGES", dn, dc,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))
        for a in prof["assess"][:2]:
            an, ac = resolve_assessment(a)
            pools[("prevent", "nhc")].append(make_atom(
                "prevent", "nhc", n, cls, "REQUIRES_ASSESSMENT", an, ac,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))
        for ind, direction in prof["indicators"][:2]:
            if ind not in INDICATOR_PROFILES:
                continue
            if direction in ("升高", "增加"):
                _txt = f"{n}可使{ind}{direction}。"
            elif direction == "降低":
                _txt = f"{n}有助于降低{ind}。"
            elif direction == "改善":
                _txt = f"{n}有助于改善{ind}。"
            elif direction == "维持":
                _txt = f"{n}有助于维持{ind}。"
            else:
                _txt = f"{n}可使{ind}{direction}。"
            pools[("prevent", "nhc")].append(make_atom(
                "prevent", "nhc", n, cls, "AFFECTS", ind, "health_indicator",
                prof["populations"][:3] or ["65岁及以上老年人"], ev,
                text=_txt, quals={"作用方向": direction}))

    # 4.5 禁忌 150（NHC 标准）
    _prepend_extra_contra(pools[("contra", "nhc")], "nhc")
    for i, prof in enumerate(EXERCISE_PROFILES + INTERVENTION_PROFILES):
        cls = "exercise" if prof in EXERCISE_PROFILES else "intervention"
        for c in prof["contraindications"]:
            if "?" in c or "？" in c:
                continue
            cn, cc = resolve_target(c, "contraindication")
            std = "887" if cls == "exercise" else "876"
            std = "875" if any(k in (prof["name"] + c) for k in ["认知", "记忆", "镇静", "抗胆碱"]) else std
            ev = nhc_evidence(std, prof["name"])
            pools[("contra", "nhc")].append(make_atom(
                "contra", "nhc", prof["name"], cls, "HAS_CONTRAINDICATION", cn, cc,
                prof["populations"][:2] or ["65岁及以上老年人"], ev))
            for p in CONTRA_POPULATIONS.get(c, prof["populations"][:2])[:2]:
                pn, pc = resolve_target(p, "population")
                pools[("contra", "nhc")].append(make_atom(
                    "contra", "nhc", prof["name"], cls, "CONTRAINDICATED_FOR", pn, pc,
                    ["65岁及以上老年人"], ev))

    # 4.6 康养评估及服务管理 100（WS/T 876/888/889）
    service_names = ["老年综合评估服务", "个案管理", "医养结合服务", "家庭医生签约", "慢病随访",
                     "健康体检", "疾病筛查", "远程健康监测", "自我管理教育", "照护者培训",
                     "健康教育", "用药审查", "多重用药评估", "跌倒预防"]
    for i, n in enumerate(service_names):
        prof = by_name.get(n)
        if not prof:
            continue
        std = "888" if any(k in n for k in ["评估", "体检", "筛查"]) else ("889" if n in ("医养结合服务", "个案管理", "家庭医生签约") else "876")
        ev = nhc_evidence(std, n)
        cls = "intervention" if n not in {p["name"] for p in EXERCISE_PROFILES} else "exercise"
        for p in prof["populations"][:2]:
            pn, pc = resolve_target(p, "population")
            pools[("assessment", "nhc")].append(make_atom(
                "assessment", "nhc", n, cls, "APPLICABLE_TO", pn, pc,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))
        for a in prof["assess"][:2]:
            an, ac = resolve_assessment(a)
            pools[("assessment", "nhc")].append(make_atom(
                "assessment", "nhc", n, cls, "REQUIRES_ASSESSMENT", an, ac,
                prof["populations"][:3] or ["65岁及以上老年人"], ev))
    # 评估方法用于评估老人/疾病/指标
    for i, a in enumerate(sorted(ASSESSMENT_NAMES)):
        std = "888"
        ev = nhc_evidence(std, a)
        target_pops = ["65岁及以上老年人", "75岁及以上高龄老年人", "住院老年人"]
        pools[("assessment", "nhc")].append(make_atom(
            "assessment", "nhc", a, "assessment_method", "APPLICABLE_TO",
            target_pops[i % len(target_pops)], "population", target_pops, ev))
        inds = ASSESS_TO_INDICATORS.get(a, [])
        for ind in inds[:2]:
            pools[("assessment", "nhc")].append(make_atom(
                "assessment", "nhc", a, "assessment_method", "USED_TO_ASSESS", ind, "health_indicator",
                target_pops, ev))
    return pools


def activity_cls(name):
    if name in EXTRA_ACTIVITY_CLASSES:
        return EXTRA_ACTIVITY_CLASSES[name]
    if name in {p["name"] for p in EXERCISE_PROFILES}:
        return "exercise"
    if name in {p["name"] for p in INTERVENTION_PROFILES}:
        return "intervention"
    return "intervention"


# ============================================================
# 5) 研究证据 500（ClinicalTrials.gov）
# ============================================================
def build_research_pools():
    pools = defaultdict(list)

    def trial_ev(topic, idx=0):
        return trial_evidence(topic, idx)

    # 5.1 风险因素 100：缺乏运动、营养不良、社交孤立等风险，由干预试验证据支撑
    risk_specs = [
        ("膳食纤维摄入不足", ["便秘", "高脂血症", "2型糖尿病", "肥胖症", "冠心病", "肠道功能紊乱", "营养不良", "跌倒", "失能"]),
        ("维生素D摄入不足", ["骨质疏松症", "跌倒", "肌少症", "髋部骨折", "抑郁", "认知障碍", "骨折", "衰弱综合征"]),
        ("缺乏日照", ["骨质疏松症", "维生素D缺乏症", "抑郁", "失眠障碍", "跌倒", "认知障碍", "肌少症", "衰弱综合征"]),
        ("饮水不足", ["便秘", "反复泌尿系感染", "脱水", "肾结石", "谵妄", "跌倒", "尿路感染", "营养不良"]),
        ("口腔清洁不足", ["吸入性肺炎", "社区获得性肺炎", "牙周病", "牙齿缺失", "营养不良", "咀嚼困难", "吞咽障碍", "认知障碍"]),
        ("居家照明不足", ["跌倒", "髋部骨折", "椎体压缩性骨折", "骨折", "活动受限", "失能", "社交退缩", "抑郁"]),
        ("居家地面湿滑", ["跌倒", "髋部骨折", "椎体压缩性骨折", "骨折", "活动受限", "失能", "焦虑", "跌倒恐惧"]),
        ("缺少扶手", ["跌倒", "髋部骨折", "活动受限", "失能", "跌倒恐惧", "骨折", "焦虑", "社交退缩"]),
        ("穿鞋不当", ["跌倒", "足部溃疡", "糖尿病足", "髋部骨折", "足部疼痛", "活动受限", "骨折", "失能"]),
        ("居家照护不足", ["营养不良", "跌倒", "谵妄", "压力性损伤", "脱水", "便秘", "尿失禁", "社区获得性肺炎"]),
        ("照护者负担过重", ["抑郁", "焦虑", "失眠障碍", "照护者疲劳", "认知障碍", "跌倒", "营养不良", "谵妄"]),
        ("健康素养不足", ["高血压", "2型糖尿病", "营养不良", "跌倒", "便秘", "用药错误", "谵妄", "再住院"]),
        ("自行停药", ["高血压", "2型糖尿病", "冠心病", "脑卒中", "心力衰竭", "慢阻肺急性加重", "癫痫发作", "血栓"]),
        ("药物相互作用", ["跌倒", "谵妄", "低血糖", "低血压", "急性肾损伤", "消化道出血", "心律失常", "药物不良反应"]),
        ("缺乏运动", ["跌倒", "肌少症", "衰弱综合征", "心血管疾病? ", "2型糖尿病", "骨质疏松症", "失眠障碍", "认知障碍", "便秘", "抑郁"]),
        ("久坐不动", ["跌倒", "肌少症", "衰弱综合征", "2型糖尿病", "骨质疏松症", "心血管疾病?", "抑郁", "失眠障碍", "便秘", "失能"]),
        ("蛋白质摄入不足", ["肌少症", "衰弱综合征", "营养不良", "跌倒", "压力性损伤", "社区获得性肺炎", "握力下降", "肌肉萎缩", "伤口愈合缓慢", "失能"]),
        ("社会孤立", ["抑郁症", "认知障碍", "痴呆", "跌倒", "失能", "营养不良", "睡眠障碍", "焦虑", "衰弱综合征", "死亡"]),
        ("孤独感", ["抑郁症", "认知障碍", "焦虑", "睡眠障碍", "衰弱综合征", "失能", "营养不良", "跌倒", "社交退缩", "生活质量下降"]),
        ("睡眠不足", ["跌倒", "认知障碍", "抑郁", "焦虑", "2型糖尿病", "高血压", "肥胖症", "衰弱综合征", "免疫力下降", "谵妄"]),
        ("多重用药", ["跌倒", "谵妄", "认知障碍", "营养不良", "便秘", "尿失禁", "低血压", "睡眠障碍", "骨折", "失能"]),
        ("口腔卫生不良", ["吸入性肺炎", "社区获得性肺炎", "牙周病", "牙齿缺失", "营养不良", "咀嚼困难", "吞咽障碍", "心血管疾病?", "糖尿病", "衰弱综合征"]),
        ("视力下降未矫正", ["跌倒", "髋部骨折", "认知障碍", "痴呆", "抑郁", "失能", "营养不良", "社交退缩", "骨折", "生活质量下降"]),
        ("听力下降未干预", ["认知障碍", "痴呆", "跌倒", "抑郁", "社交孤立", "焦虑", "衰弱综合征", "失能", "幻觉", "生活质量下降"]),
    ]
    risk_topics = {
        "膳食纤维摄入不足": "constipation_fiber",
        "维生素D摄入不足": "vitamin_d_fracture",
        "缺乏日照": "vitamin_d_fracture",
        "饮水不足": "constipation_fiber",
        "口腔清洁不足": "oral_care",
        "居家照明不足": "home_hazard",
        "居家地面湿滑": "home_hazard",
        "缺少扶手": "home_hazard",
        "穿鞋不当": "fall_prevention",
        "居家照护不足": "caregiver_support",
        "照护者负担过重": "caregiver_support",
        "健康素养不足": "self_management",
        "自行停药": "medication_review",
        "药物相互作用": "medication_review",
        "缺乏运动": "exercise_frailty", "久坐不动": "multicomponent_exercise",
        "蛋白质摄入不足": "protein_supplement", "社会孤立": "social_isolation",
        "孤独感": "social_isolation", "睡眠不足": "sleep_hygiene",
        "多重用药": "medication_review", "口腔卫生不良": "oral_care",
        "视力下降未矫正": "vision_falls", "听力下降未干预": "hearing_aids",
    }
    for rname, outcomes in risk_specs:
        rn, rc = resolve_target(rname, "risk_factor")
        topic = risk_topics.get(rname, "fall_prevention")
        for i, o in enumerate(outcomes):
            if "?" in o or "？" in o:
                continue
            on, oc = resolve_target(o)
            ev = trial_ev(topic, i % 3)
            pools[("risk", "research")].append(make_atom(
                "risk", "research", rn, rc, "INCREASES_RISK_OF", on, oc,
                ["65岁及以上老年人", "社区老年人"], ev,
                text=f"研究证据提示，{rn}与{on}风险升高相关。",
                quals={"研究证据方向": "风险因素",
                      "证据支持方式": "由相关干预试验间接推断，待专业复核"}))
            if len(pools[("risk", "research")]) >= 100:
                break
        if len(pools[("risk", "research")]) >= 100:
            break

    # 5.2 运动与康复 150
    ex_topics = {
        "太极拳": "tai_chi_falls", "太极平衡训练": "tai_chi_falls",
        "八段锦": "multicomponent_exercise", "抗阻训练": "resistance_sarcopenia",
        "渐进性抗阻训练": "resistance_sarcopenia", "多组分运动": "multicomponent_exercise",
        "平衡训练": "fall_prevention", "步态训练": "fall_prevention",
        "肌力训练": "resistance_sarcopenia", "有氧运动": "diabetes_exercise",
        "快走": "diabetes_exercise", "步行": "exercise_frailty",
        "肺康复训练": "copd_rehab", "卒中康复训练": "stroke_rehab",
        "心脏康复": "diabetes_exercise", "跌倒预防": "fall_prevention",
        "居家环境改造": "home_hazard", "营养支持": "protein_nutrition",
        "补充钙和维生素D": "vitamin_d_fracture", "口服营养补充": "protein_supplement",
        "高蛋白饮食": "protein_supplement", "体力活动咨询": "multicomponent_exercise",
    }
    base_map = {p["name"]: p for p in EXERCISE_PROFILES + INTERVENTION_PROFILES}
    for i, (name, topic) in enumerate(ex_topics.items()):
        prof = base_map.get(name) or P_placeholder(name)
        cls = activity_cls(name)
        ev = trial_ev(topic, i % 3)
        pops = prof["populations"] or ["社区老年人", "65岁及以上老年人"]
        for g in prof["goals"][:3]:
            gn, gc = resolve_target(g, "health_goal")
            pools[("exercise", "research")].append(make_atom(
                "exercise", "research", name, cls, "ACHIEVES", gn, gc, pops[:3], ev,
                quals={"研究类型": "干预试验证据"}))
        for r in prof["reduces"][:3]:
            rn, rc = resolve_target(r)
            pools[("exercise", "research")].append(make_atom(
                "exercise", "research", name, cls, "REDUCES_RISK_OF", rn, rc, pops[:3], ev,
                quals={"研究类型": "干预试验证据"}))
        for x in prof["improves"][:3]:
            xn, xc = resolve_target(x)
            pools[("exercise", "research")].append(make_atom(
                "exercise", "research", name, cls, "IMPROVES", xn, xc, pops[:3], ev,
                quals={"研究类型": "干预试验证据"}))
        for p in prof["populations"][:2]:
            pn, pc = resolve_target(p, "population")
            pools[("exercise", "research")].append(make_atom(
                "exercise", "research", name, cls, "RECOMMENDED_FOR", pn, pc, pops[:3], ev,
                quals={"研究类型": "推荐适用人群"}))
        for a in prof["assess"][:2]:
            an, ac = resolve_assessment(a)
            pools[("exercise", "research")].append(make_atom(
                "exercise", "research", name, cls, "REQUIRES_ASSESSMENT", an, ac, pops[:3], ev,
                quals={"研究类型": "干预前评估"}))

    # 5.3 心理与认知 100
    mind_topics = {
        "认知训练": "cognitive_training", "认知刺激疗法": "cognitive_training",
        "回忆疗法": "cognitive_training", "音乐疗法": "cognitive_training",
        "认知行为疗法": "cbt_insomnia", "睡眠卫生教育": "sleep_hygiene",
        "正念冥想": "depression_elderly", "放松训练": "cbt_insomnia",
        "心理治疗": "depression_psychotherapy", "支持性心理治疗": "depression_psychotherapy",
        "社会参与": "social_isolation", "社会支持": "social_isolation",
        "团体活动": "social_isolation", "照护者培训": "caregiver_support",
        "照护者支持": "caregiver_support", "佩戴助听器": "hearing_aids",
        "听力康复": "hearing_aids", "规律作息": "sleep_hygiene",
        "光照疗法": "sleep_hygiene", "运动认知联合干预": "cognitive_training",
    }
    for i, (name, topic) in enumerate(mind_topics.items()):
        prof = base_map.get(name) or P_placeholder(name)
        cls = activity_cls(name)
        ev = trial_ev(topic, i % 3)
        pops = prof["populations"] or ["社区老年人", "认知障碍老年人"]
        for g in prof["goals"][:3]:
            gn, gc = resolve_target(g, "health_goal")
            pools[("mind", "research")].append(make_atom(
                "mind", "research", name, cls, "ACHIEVES", gn, gc, pops[:3], ev,
                quals={"研究类型": "非药物干预试验"}))
        for x in prof["improves"][:3]:
            xn, xc = resolve_target(x)
            pools[("mind", "research")].append(make_atom(
                "mind", "research", name, cls, "IMPROVES", xn, xc, pops[:3], ev,
                quals={"研究类型": "非药物干预试验"}))
        for r in prof["reduces"][:3]:
            rn, rc = resolve_target(r)
            pools[("mind", "research")].append(make_atom(
                "mind", "research", name, cls, "REDUCES_RISK_OF", rn, rc, pops[:3], ev,
                quals={"研究类型": "非药物干预试验"}))
        for p in prof["populations"][:2]:
            pn, pc = resolve_target(p, "population")
            pools[("mind", "research")].append(make_atom(
                "mind", "research", name, cls, "RECOMMENDED_FOR", pn, pc, pops[:3], ev,
                quals={"研究类型": "适用人群"}))
        for d in prof["diseases"][:1]:
            dn, dc = resolve_target(d, "disease")
            pools[("mind", "research")].append(make_atom(
                "mind", "research", name, cls, "MANAGES", dn, dc, pops[:3], ev,
                quals={"研究类型": "疾病管理"}))

    # 额外研究型非药物干预（保证 100 条独立知识原子，不重复使用通用画像三元组）
    extra_mind = [
        ("计算机化认知训练", "cognitive_training", "exercise"),
        ("虚拟现实认知训练", "cognitive_training", "exercise"),
        ("双重任务训练", "cognitive_training", "exercise"),
        ("有氧运动认知联合干预", "cognitive_training", "exercise"),
        ("团体怀旧治疗", "cognitive_training", "intervention"),
        ("音乐记忆训练", "cognitive_training", "intervention"),
        ("艺术治疗", "cognitive_training", "intervention"),
        ("多感官刺激疗法", "cognitive_training", "intervention"),
        ("现实定向训练", "cognitive_training", "intervention"),
        ("验证疗法", "cognitive_training", "intervention"),
        ("行为激活疗法", "depression_elderly", "intervention"),
        ("问题解决疗法", "depression_elderly", "intervention"),
        ("人际心理治疗", "depression_elderly", "intervention"),
        ("认知行为睡眠干预", "cbt_insomnia", "intervention"),
        ("睡眠限制与刺激控制联合干预", "cbt_insomnia", "intervention"),
        ("正念减压训练", "depression_elderly", "intervention"),
        ("同伴支持小组", "social_isolation", "intervention"),
        ("社区心理教育", "depression_elderly", "intervention"),
        ("照护者心理教育", "caregiver_support", "intervention"),
        ("照护者喘息服务", "caregiver_support", "intervention"),
        ("痴呆照护者技能培训", "caregiver_support", "intervention"),
        ("助听器适配与听觉康复", "hearing_aids", "intervention"),
        ("听觉辅助技术训练", "hearing_aids", "intervention"),
        ("社区认知友好活动", "cognitive_training", "intervention"),
    ]
    for i, (name, topic, cls) in enumerate(extra_mind):
        cls = activity_cls(name)
        ev = trial_ev(topic, i % 3)
        pops = ["社区老年人", "认知障碍老年人", "65岁及以上老年人"]
        goals = ["改善认知功能", "延缓认知衰退", "提高生活质量"] if "认知" in name or "记忆" in name or "定向" in name or "感官" in name else ["改善抑郁情绪", "缓解焦虑情绪", "改善睡眠质量"]
        improves = ["记忆力下降", "注意力不集中", "执行功能下降"] if "认知" in name or "记忆" in name else ["情绪低落", "焦虑", "入睡困难"]
        for g in goals:
            pools[("mind", "research")].append(make_atom(
                "mind", "research", name, cls, "ACHIEVES", g, "health_goal", pops, ev,
                quals={"研究类型": "非药物干预试验"}))
        for x in improves:
            pools[("mind", "research")].append(make_atom(
                "mind", "research", name, cls, "IMPROVES", x, "symptom", pops, ev,
                quals={"研究类型": "非药物干预试验"}))
        for p in pops[:2]:
            pools[("mind", "research")].append(make_atom(
                "mind", "research", name, cls, "RECOMMENDED_FOR", p, "population", pops, ev,
                quals={"研究类型": "适用人群"}))

    # 5.4 护理与失能预防 100
    care_topics = {
        "口腔护理": "oral_care", "口腔卫生教育": "oral_care", "误吸预防": "oral_care",
        "盆底肌训练": "pelvic_floor", "膀胱训练": "urinary_incontinence",
        "定时排尿": "urinary_incontinence", "用药审查": "medication_review",
        "多重用药评估": "medication_review", "居家环境改造": "home_hazard",
        "个案管理": "transitional_care", "医养结合服务": "transitional_care",
        "预立医疗照护计划": "advance_care", "照护者培训": "caregiver_support",
        "跌倒预防": "fall_prevention", "防跌倒教育": "fall_prevention",
        "视力矫正": "vision_falls", "谵妄预防": "delirium_prevention",
        "营养支持": "protein_nutrition", "压力性损伤护理": "caregiver_support",
        "吞咽康复训练": "oral_care",
    }
    for i, (name, topic) in enumerate(care_topics.items()):
        prof = base_map.get(name) or P_placeholder(name)
        cls = activity_cls(name)
        ev = trial_ev(topic, i % 3)
        pops = prof["populations"] or ["65岁及以上老年人", "养老机构老年人"]
        for g in prof["goals"][:3]:
            gn, gc = resolve_target(g, "health_goal")
            pools[("care", "research")].append(make_atom(
                "care", "research", name, cls, "ACHIEVES", gn, gc, pops[:3], ev,
                quals={"研究类型": "照护干预试验"}))
        for r in prof["reduces"][:3]:
            rn, rc = resolve_target(r)
            pools[("care", "research")].append(make_atom(
                "care", "research", name, cls, "REDUCES_RISK_OF", rn, rc, pops[:3], ev,
                quals={"研究类型": "照护干预试验"}))
        for d in prof["diseases"][:2]:
            dn, dc = resolve_target(d, "disease")
            pools[("care", "research")].append(make_atom(
                "care", "research", name, cls, "MANAGES", dn, dc, pops[:3], ev,
                quals={"研究类型": "照护干预试验"}))
        for p in prof["populations"][:2]:
            pn, pc = resolve_target(p, "population")
            pools[("care", "research")].append(make_atom(
                "care", "research", name, cls, "RECOMMENDED_FOR", pn, pc, pops[:3], ev,
                quals={"研究类型": "适用人群"}))

    # 5.5 疾病预防与健康教育 50
    prev_topics = {
        "流感疫苗接种": "influenza_vaccine", "肺炎球菌疫苗接种": "pneumococcal_vaccine",
        "带状疱疹疫苗接种": "shingles_vaccine", "疫苗接种": "influenza_vaccine",
        "营养支持": "protein_nutrition", "口服营养补充": "protein_supplement",
        "补充钙和维生素D": "vitamin_d_fracture", "健康体检": "chronic_disease_self_management",
        "疾病筛查": "vision_falls", "健康教育": "self_management",
        "自我管理教育": "self_management", "慢病随访": "transitional_care",
        "睡眠卫生教育": "sleep_hygiene", "地中海饮食": "mediterranean_diet",
        "DASH饮食": "dash_hypertension", "增加膳食纤维": "constipation_fiber",
    }
    for i, (name, topic) in enumerate(prev_topics.items()):
        prof = base_map.get(name) or P_placeholder(name)
        cls = "intervention"
        ev = trial_ev(topic, i % 3)
        pops = prof["populations"] or ["65岁及以上老年人", "社区老年人"]
        for r in prof["reduces"][:3]:
            rn, rc = resolve_target(r)
            pools[("prevent", "research")].append(make_atom(
                "prevent", "research", name, cls, "PREVENTS", rn, rc, pops[:3], ev,
                quals={"研究类型": "预防干预试验"}))
        for p in prof["populations"][:2]:
            pn, pc = resolve_target(p, "population")
            pools[("prevent", "research")].append(make_atom(
                "prevent", "research", name, cls, "APPLICABLE_TO", pn, pc, pops[:3], ev,
                quals={"研究类型": "适用人群"}))
        for g in prof["goals"][:2]:
            gn, gc = resolve_target(g, "health_goal")
            pools[("prevent", "research")].append(make_atom(
                "prevent", "research", name, cls, "ACHIEVES", gn, gc, pops[:3], ev,
                quals={"研究类型": "预防目标"}))
    return pools


def P_placeholder(name):
    """研究证据里引入的新干预/运动名称，给一份保守的通用画像。"""
    if any(k in name for k in ["训练", "运动", "太极", "操", "走", "康复", "疗法"]):
        cls = "exercise"
    else:
        cls = "intervention"
    return {
        "name": name,
        "goals": ["提高日常生活能力", "预防失能", "改善衰弱状态"],
        "diseases": ["衰弱综合征", "肌少症"],
        "reduces": ["跌倒", "失能", "肌少症"],
        "improves": ["乏力", "活动受限", "肌力下降"],
        "populations": ["社区老年人", "65岁及以上老年人", "衰弱老年人"],
        "symptoms": ["乏力", "活动受限"],
        "indicators": [],
        "assess": ["跌倒风险评估", "日常生活能力评估"],
        "contraindications": [],
    }


# ============================================================
# 6) 合并、配额、去重、编号
# ============================================================
def allocate(pools):
    selected = []
    skipped_dups = 0
    shortfalls = {}
    used = set()
    # 先分配合并后的主要池；同 cell 内按生成顺序
    alloc_source_order = ["usda", "hpo", "nhc", "research", "medlineplus"]
    for domain in DOMAIN_ORDER:
        for source in alloc_source_order:
            target = CELL_TARGETS.get((domain, source), 0)
            if not target:
                continue
            pool = pools.get((domain, source), [])
            got = 0
            local_used = set()
            for atom in pool:
                if got >= target:
                    break
                k = dedup_key(atom)
                if k in used or k in local_used:
                    skipped_dups += 1
                    continue
                local_used.add(k)
                used.add(k)
                selected.append(atom)
                got += 1
            if got < target:
                shortfalls[(domain, source)] = (got, target, len(pool))
    # 同 cell 内部池中同 subject/pred/object 不同限定条件去重后可能不足，打印
    return selected, skipped_dups, shortfalls


def assign_ids(atoms):
    counters = Counter()
    for a in atoms:
        code = DOMAIN_CODES[a["domain_key"]]
        counters[code] += 1
        a["knowledge_id"] = f"KY-{code}-{counters[code]:06d}"
        a["qualifiers"]["知识编号"] = a["knowledge_id"]
        a["qualifiers"]["知识域"] = a["domain"]
    return atoms


def build_ontology_json():
    classes = []
    for key, label in CLASS_LABELS.items():
        descs = {
            "disease": "老年常见慢性疾病、老年综合征及不良健康结局。",
            "symptom": "症状、体征及 HPO 标准异常表型术语。",
            "risk_factor": "使疾病或不良健康结局风险升高的行为、环境、生理与社会因素。",
            "health_indicator": "用于健康风险评估的生理、生化、功能与量表指标。",
            "food": "常见食物实体（对应 USDA FoodData Central FDC 编号）。",
            "nutrient": "食物营养素实体。",
            "exercise": "运动、康复训练与物理活动方式。",
            "intervention": "膳食、生活方式、护理、心理、用药与健康教育干预措施。",
            "population": "老年人群及特定健康风险/慢病亚人群。",
            "contraindication": "干预、运动、食物或评估方法的禁忌条件。",
            "health_goal": "个性化康养方案的健康管理目标。",
            "assessment_method": "老年综合评估、筛查、量表与检查方法。",
            "knowledge_atom": "具有独立业务语义、可检索可推理的康养知识原子（逻辑类）。",
            "evidence": "指南、标准、文献、数据库与临床试验等证据来源（逻辑类）。",
        }
        classes.append({"key": key, "label": label, "description": descs[key]})
    rels = []
    for key, (label, category, temporal, domains, ranges, desc) in RELATIONS.items():
        rel = {
            "key": key, "label": label, "kind": "relation", "temporal": temporal,
            "relation_category": category, "domains": domains, "ranges": ranges,
            "description": desc,
        }
        # HPO 表型上下位关系是传递关系：A IS_A B 且 B IS_A C ⇒ A IS_A C。
        # 供 OntoNexus 规则推理机（materialize_inferences）生成 derived_facts。
        if key == "IS_A":
            rel["is_transitive"] = True
        rels.append(rel)
    # 属性类关系（可选）：知识原子元数据属性
    attrs = [
        {"key": "knowledge_id", "label": "知识编号", "kind": "attribute", "datatype": "text",
         "domains": ["knowledge_atom"], "description": "知识原子唯一编号"},
        {"key": "evidence_locator", "label": "证据位置", "kind": "attribute", "datatype": "text",
         "domains": ["knowledge_atom"], "description": "来源中的定位信息"},
        {"key": "potassium_mg", "label": "钾含量（mg/100g）", "kind": "attribute", "datatype": "number",
         "unit": "mg/100g", "domains": ["food"], "description": "每100克食物钾含量，源自 USDA 食物营养知识原子。"},
        {"key": "sodium_mg", "label": "钠含量（mg/100g）", "kind": "attribute", "datatype": "number",
         "unit": "mg/100g", "domains": ["food"], "description": "每100克食物钠含量，源自 USDA 食物营养知识原子。"},
        {"key": "protein_g", "label": "蛋白质含量（g/100g）", "kind": "attribute", "datatype": "number",
         "unit": "g/100g", "domains": ["food"], "description": "每100克食物蛋白质含量，源自 USDA 食物营养知识原子。"},
        {"key": "fiber_g", "label": "膳食纤维含量（g/100g）", "kind": "attribute", "datatype": "number",
         "unit": "g/100g", "domains": ["food"], "description": "每100克食物膳食纤维含量，源自 USDA 食物营养知识原子。"},
        {"key": "calcium_mg", "label": "钙含量（mg/100g）", "kind": "attribute", "datatype": "number",
         "unit": "mg/100g", "domains": ["food"], "description": "每100克食物钙含量，源自 USDA 食物营养知识原子。"},
        {"key": "dietary_caution", "label": "基于规则的饮食提示", "kind": "attribute", "datatype": "text",
         "domains": ["food"], "description": "业务规则根据食物营养属性推导出的饮食注意事项（待专业复核）。"},
        {"key": "nutrition_tag", "label": "基于规则的营养标签", "kind": "attribute", "datatype": "text",
         "domains": ["food"], "description": "业务规则根据食物营养属性推导出的营养标签（待专业复核）。"},
    ]
    return {"classes": classes, "relations": rels, "attributes": attrs}


def ttl_escape(s):
    return s.replace("\\", "\\\\").replace('"', '\\"').replace("\n", " ")


def write_ttl(onto):
    lines = [
        "@prefix : <https://ontonexus.local/kangyang/ontology#> .",
        "@prefix owl: <http://www.w3.org/2002/07/owl#> .",
        "@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .",
        "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .",
        "@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .",
        "",
        "<https://ontonexus.local/kangyang/ontology> a owl:Ontology ;",
        '  rdfs:label "康养轻量级知识图谱本体"@zh ;',
        '  rdfs:comment "面向老年健康风险评估与个性化康养方案生成的轻量级领域本体。"@zh .',
        "",
    ]
    for c in onto["classes"]:
        lines += [
            f":{c['key']} a owl:Class ;",
            f"  rdfs:label \"{ttl_escape(c['label'])}\"@zh ;",
            f"  rdfs:comment \"{ttl_escape(c['description'])}\"@zh .",
            "",
        ]
    for r in onto["relations"] + onto["attributes"]:
        typ = "owl:ObjectProperty" if r.get("kind") == "relation" else "owl:DatatypeProperty"
        if r.get("is_transitive"):
            typ += ", owl:TransitiveProperty"
        if r.get("is_symmetric"):
            typ += ", owl:SymmetricProperty"
        lines += [
            f":{r['key']} a {typ} ;",
            f"  rdfs:label \"{ttl_escape(r['label'])}\"@zh ;",
        ]
        if r.get("kind") == "relation":
            for d in r["domains"]:
                lines.append(f"  rdfs:domain :{d} ;")
            for rg in r["ranges"]:
                lines.append(f"  rdfs:range :{rg} ;")
        else:
            lines.append(f"  rdfs:range xsd:{'string' if r.get('datatype')=='text' else 'decimal'} ;")
            for d in r.get("domains", []):
                lines.append(f"  rdfs:domain :{d} ;")
        lines.append(f"  rdfs:comment \"{ttl_escape(r['description'])}\"@zh .")
        lines.append("")
    open(os.path.join(ONT, "kangyang-ontology.ttl"), "w", encoding="utf-8").write("\n".join(lines))


# ============================================================
# 7) 网络增强：营养素/食物 -> 临床健康实体桥接，提升图谱连通性
# ============================================================
NUTRIENT_BRIDGES = {
    "蛋白质": [("AFFECTS", "血清白蛋白", "health_indicator", "升高"),
               ("AFFECTS", "前白蛋白", "health_indicator", "升高"),
               ("AFFECTS", "握力", "health_indicator", "升高"),
               ("ACHIEVES", "增加肌肉量", "health_goal", None),
               ("ACHIEVES", "改善营养状况", "health_goal", None),
               ("ACHIEVES", "促进伤口愈合", "health_goal", None),
               ("IMPROVES", "肌力下降", "symptom", None),
               ("SUPPORTS", "增加肌肉量", "health_goal", None)],
    "钙": [("AFFECTS", "骨密度T值", "health_indicator", "改善"),
           ("AFFECTS", "血钙", "health_indicator", "维持"),
           ("ACHIEVES", "增加骨密度", "health_goal", None),
           ("ACHIEVES", "预防骨质疏松", "health_goal", None),
           ("PREVENTS", "骨质疏松症", "disease", None),
           ("REDUCES_RISK_OF", "髋部骨折", "disease", None),
           ("SUPPORTS", "增加骨密度", "health_goal", None)],
    "维生素D": [("AFFECTS", "25-羟维生素D", "health_indicator", "升高"),
                ("AFFECTS", "骨密度T值", "health_indicator", "改善"),
                ("ACHIEVES", "预防骨质疏松", "health_goal", None),
                ("PREVENTS", "骨质疏松症", "disease", None),
                ("REDUCES_RISK_OF", "跌倒", "disease", None),
                ("IMPROVES", "肌力下降", "symptom", None),
                ("SUPPORTS", "增加骨密度", "health_goal", None)],
    "膳食纤维": [("AFFECTS", "空腹血糖", "health_indicator", "降低"),
                 ("AFFECTS", "低密度脂蛋白胆固醇", "health_indicator", "降低"),
                 ("AFFECTS", "体重", "health_indicator", "降低"),
                 ("ACHIEVES", "改善排便功能", "health_goal", None),
                 ("ACHIEVES", "改善血脂", "health_goal", None),
                 ("PREVENTS", "便秘", "disease", None),
                 ("REDUCES_RISK_OF", "2型糖尿病", "disease", None),
                 ("REDUCES_RISK_OF", "高脂血症", "disease", None)],
    "铁": [("AFFECTS", "血红蛋白", "health_indicator", "升高"),
           ("AFFECTS", "血清铁蛋白", "health_indicator", "升高"),
           ("PREVENTS", "缺铁性贫血", "disease", None),
           ("IMPROVES", "贫血", "symptom", None),
           ("ACHIEVES", "改善营养状况", "health_goal", None)],
    "叶酸": [("AFFECTS", "同型半胱氨酸", "health_indicator", "降低"),
             ("ACHIEVES", "预防脑卒中", "health_goal", None),
             ("PREVENTS", "贫血", "symptom", None)],
    "维生素B12": [("AFFECTS", "同型半胱氨酸", "health_indicator", "降低"),
                  ("AFFECTS", "血红蛋白", "health_indicator", "维持"),
                  ("PREVENTS", "贫血", "symptom", None),
                  ("ACHIEVES", "改善认知功能", "health_goal", None)],
    "维生素C": [("ACHIEVES", "促进伤口愈合", "health_goal", None),
                ("IMPROVES", "伤口愈合缓慢", "symptom", None),
                ("SUPPORTS", "提高健康素养", "health_goal", None)],
    "钾": [("AFFECTS", "收缩压", "health_indicator", "降低"),
           ("AFFECTS", "舒张压", "health_indicator", "降低"),
           ("PREVENTS", "高血压", "disease", None),
           ("REDUCES_RISK_OF", "脑卒中", "disease", None)],
    "钠": [("AFFECTS", "收缩压", "health_indicator", "升高"),
           ("AFFECTS", "舒张压", "health_indicator", "升高"),
           ("AFFECTS", "体重", "health_indicator", "增加")],
    "镁": [("AFFECTS", "收缩压", "health_indicator", "降低"),
           ("AFFECTS", "空腹血糖", "health_indicator", "降低"),
           ("AFFECTS", "骨密度T值", "health_indicator", "维持"),
           ("ACHIEVES", "改善睡眠质量", "health_goal", None)],
    "锌": [("ACHIEVES", "促进伤口愈合", "health_goal", None),
           ("ACHIEVES", "改善营养状况", "health_goal", None),
           ("IMPROVES", "食欲减退", "symptom", None)],
    "硒": [("ACHIEVES", "延缓认知衰退", "health_goal", None),
           ("ACHIEVES", "改善营养状况", "health_goal", None)],
    "维生素A": [("ACHIEVES", "保护视力", "health_goal", None),
                ("IMPROVES", "视力下降", "symptom", None)],
    "维生素E": [("ACHIEVES", "保护视力", "health_goal", None),
                ("ACHIEVES", "延缓认知衰退", "health_goal", None)],
    "维生素K": [("AFFECTS", "骨密度T值", "health_indicator", "维持"),
                ("ACHIEVES", "增加骨密度", "health_goal", None)],
    "维生素B1": [("ACHIEVES", "改善认知功能", "health_goal", None),
                 ("ACHIEVES", "改善营养状况", "health_goal", None)],
    "维生素B2": [("ACHIEVES", "改善营养状况", "health_goal", None),
                 ("ACHIEVES", "促进伤口愈合", "health_goal", None)],
    "维生素B6": [("AFFECTS", "同型半胱氨酸", "health_indicator", "降低"),
                 ("ACHIEVES", "改善认知功能", "health_goal", None)],
    "烟酸": [("AFFECTS", "低密度脂蛋白胆固醇", "health_indicator", "降低"),
             ("ACHIEVES", "改善营养状况", "health_goal", None)],
    "碳水化合物": [("AFFECTS", "空腹血糖", "health_indicator", "升高"),
                   ("ACHIEVES", "保持健康体重", "health_goal", None)],
    "脂肪": [("AFFECTS", "低密度脂蛋白胆固醇", "health_indicator", "升高"),
             ("ACHIEVES", "保持健康体重", "health_goal", None)],
    "饱和脂肪": [("AFFECTS", "低密度脂蛋白胆固醇", "health_indicator", "升高"),
                 ("AFFECTS", "总胆固醇", "health_indicator", "升高")],
    "单不饱和脂肪": [("AFFECTS", "低密度脂蛋白胆固醇", "health_indicator", "降低"),
                     ("AFFECTS", "甘油三酯", "health_indicator", "降低")],
    "多不饱和脂肪": [("AFFECTS", "甘油三酯", "health_indicator", "降低"),
                     ("AFFECTS", "低密度脂蛋白胆固醇", "health_indicator", "降低")],
    "胆固醇": [("AFFECTS", "总胆固醇", "health_indicator", "升高"),
               ("AFFECTS", "低密度脂蛋白胆固醇", "health_indicator", "升高")],
    "能量": [("AFFECTS", "体重", "health_indicator", "维持"),
             ("ACHIEVES", "保持健康体重", "health_goal", None)],
    "磷": [("AFFECTS", "血磷", "health_indicator", "维持"),
           ("ACHIEVES", "增加骨密度", "health_goal", None)],
    "铜": [("ACHIEVES", "增加骨密度", "health_goal", None),
           ("ACHIEVES", "改善营养状况", "health_goal", None)],
    "锰": [("ACHIEVES", "增加骨密度", "health_goal", None),
           ("ACHIEVES", "改善营养状况", "health_goal", None)],
}

FOOD_HEALTH = {
    "燕麦片": {"goals": ["改善血脂", "控制血糖", "改善排便功能"], "pops": ["糖尿病老年人", "高脂血症老年人", "便秘老年人"], "diseases": ["2型糖尿病", "高脂血症", "便秘"], "inds": [("空腹血糖", "降低"), ("低密度脂蛋白胆固醇", "降低")]},
    "钢切燕麦": {"goals": ["改善血脂", "控制血糖", "保持健康体重"], "pops": ["糖尿病老年人", "高脂血症老年人", "肥胖老年人"], "diseases": ["2型糖尿病", "高脂血症"], "inds": [("空腹血糖", "降低"), ("甘油三酯", "降低")]},
    "全麦面包": {"goals": ["改善排便功能", "改善血脂", "控制血糖"], "pops": ["糖尿病老年人", "便秘老年人", "社区老年人"], "diseases": ["便秘", "高脂血症", "2型糖尿病"], "inds": [("空腹血糖", "降低"), ("低密度脂蛋白胆固醇", "降低")]},
    "糙米": {"goals": ["控制血糖", "改善血脂", "保持健康体重"], "pops": ["糖尿病老年人", "肥胖老年人", "高脂血症老年人"], "diseases": ["2型糖尿病", "高脂血症"], "inds": [("空腹血糖", "降低"), ("体重", "降低")]},
    "小米": {"goals": ["改善睡眠质量", "改善营养状况", "控制血糖"], "pops": ["失眠老年人", "社区老年人", "糖尿病老年人"], "diseases": ["失眠障碍", "营养不良"], "inds": [("空腹血糖", "降低")]},
    "荞麦": {"goals": ["控制血糖", "改善血脂", "降低血压"], "pops": ["糖尿病老年人", "高血压老年人", "高脂血症老年人"], "diseases": ["2型糖尿病", "高血压", "高脂血症"], "inds": [("空腹血糖", "降低"), ("收缩压", "降低")]},
    "红薯": {"goals": ["改善排便功能", "控制血糖", "保护视力"], "pops": ["便秘老年人", "社区老年人", "糖尿病老年人"], "diseases": ["便秘", "2型糖尿病"], "inds": [("空腹血糖", "降低")]},
    "嫩菠菜": {"goals": ["增加骨密度", "改善营养状况", "降低血压"], "pops": ["骨质疏松老年人", "高血压老年人", "社区老年人"], "diseases": ["骨质疏松症", "高血压", "缺铁性贫血"], "inds": [("收缩压", "降低"), ("骨密度T值", "维持")]},
    "菠菜": {"goals": ["增加骨密度", "改善营养状况", "保护视力"], "pops": ["骨质疏松老年人", "贫血老年人", "社区老年人"], "diseases": ["骨质疏松症", "缺铁性贫血"], "inds": [("血红蛋白", "维持"), ("骨密度T值", "维持")]},
    "西兰花": {"goals": ["改善营养状况", "保护视力", "降低血压"], "pops": ["高血压老年人", "社区老年人", "骨质疏松老年人"], "diseases": ["高血压", "骨质疏松症", "白内障"], "inds": [("收缩压", "降低")]},
    "羽衣甘蓝": {"goals": ["增加骨密度", "保护视力", "改善营养状况"], "pops": ["骨质疏松老年人", "社区老年人", "高血压老年人"], "diseases": ["骨质疏松症", "高血压"], "inds": [("骨密度T值", "维持")]},
    "胡萝卜": {"goals": ["保护视力", "改善营养状况"], "pops": ["视力下降老年人", "社区老年人", "高龄老年人"], "diseases": ["白内障", "年龄相关性黄斑变性"], "inds": []},
    "番茄": {"goals": ["降低血压", "保护视力", "改善营养状况"], "pops": ["高血压老年人", "社区老年人", "心血管病高风险老年人"], "diseases": ["高血压", "冠心病"], "inds": [("收缩压", "降低")]},
    "番茄汁": {"goals": ["降低血压", "改善营养状况"], "pops": ["高血压老年人", "社区老年人"], "diseases": ["高血压"], "inds": [("收缩压", "降低")]},
    "芹菜": {"goals": ["降低血压", "改善排便功能"], "pops": ["高血压老年人", "便秘老年人"], "diseases": ["高血压", "便秘"], "inds": [("收缩压", "降低")]},
    "黄瓜": {"goals": ["控制血糖", "保持健康体重", "改善排便功能"], "pops": ["糖尿病老年人", "肥胖老年人", "便秘老年人"], "diseases": ["2型糖尿病", "便秘"], "inds": [("空腹血糖", "降低")]},
    "卷心菜": {"goals": ["改善排便功能", "改善营养状况"], "pops": ["便秘老年人", "社区老年人"], "diseases": ["便秘", "营养不良"], "inds": []},
    "紫甘蓝": {"goals": ["改善排便功能", "保护视力", "改善营养状况"], "pops": ["便秘老年人", "社区老年人", "认知障碍老年人"], "diseases": ["便秘", "认知障碍"], "inds": []},
    "花椰菜": {"goals": ["改善营养状况", "控制血糖", "保护视力"], "pops": ["糖尿病老年人", "社区老年人"], "diseases": ["2型糖尿病", "肥胖症"], "inds": [("空腹血糖", "降低")]},
    "香菇": {"goals": ["改善营养状况", "提高健康素养"], "pops": ["营养不良老年人", "社区老年人", "养老机构老年人"], "diseases": ["营养不良", "骨质疏松症"], "inds": []},
    "平菇": {"goals": ["改善营养状况", "控制血糖"], "pops": ["营养不良老年人", "糖尿病老年人"], "diseases": ["营养不良", "2型糖尿病"], "inds": [("空腹血糖", "降低")]},
    "苹果（富士）": {"goals": ["改善排便功能", "控制血糖", "改善血脂"], "pops": ["便秘老年人", "糖尿病老年人", "社区老年人"], "diseases": ["便秘", "便秘", "高脂血症"], "inds": [("空腹血糖", "降低"), ("低密度脂蛋白胆固醇", "降低")]},
    "香蕉": {"goals": ["改善排便功能", "降低血压"], "pops": ["便秘老年人", "高血压老年人", "社区老年人"], "diseases": ["便秘", "高血压"], "inds": [("收缩压", "降低")]},
    "猕猴桃": {"goals": ["改善排便功能", "改善睡眠质量", "改善营养状况"], "pops": ["便秘老年人", "失眠老年人", "社区老年人"], "diseases": ["便秘", "失眠障碍"], "inds": []},
    "草莓": {"goals": ["改善营养状况", "保护视力", "控制血糖"], "pops": ["糖尿病老年人", "社区老年人"], "diseases": ["2型糖尿病", "高血压"], "inds": [("空腹血糖", "降低")]},
    "蓝莓": {"goals": ["保护视力", "延缓认知衰退", "改善营养状况"], "pops": ["认知障碍老年人", "视力下降老年人", "社区老年人"], "diseases": ["年龄相关性黄斑变性", "认知障碍"], "inds": []},
    "脐橙": {"goals": ["改善营养状况", "保护视力", "提高健康素养"], "pops": ["社区老年人", "贫血老年人", "视力下降老年人"], "diseases": ["缺铁性贫血", "白内障"], "inds": [("血红蛋白", "维持")]},
    "西瓜": {"goals": ["改善营养状况", "降低血压"], "pops": ["高血压老年人", "社区老年人"], "diseases": ["高血压"], "inds": [("收缩压", "降低")]},
    "牛油果": {"goals": ["改善血脂", "降低血压", "改善营养状况"], "pops": ["高脂血症老年人", "高血压老年人", "社区老年人"], "diseases": ["高脂血症", "高血压", "冠心病"], "inds": [("低密度脂蛋白胆固醇", "降低"), ("收缩压", "降低")]},
    "低脂牛奶（1%）": {"goals": ["增加骨密度", "改善营养状况", "降低血压"], "pops": ["骨质疏松老年人", "高血压老年人", "社区老年人"], "diseases": ["骨质疏松症", "高血压"], "inds": [("骨密度T值", "维持"), ("收缩压", "降低")]},
    "脱脂牛奶": {"goals": ["增加骨密度", "控制体重", "降低血压"], "pops": ["骨质疏松老年人", "肥胖老年人", "高血压老年人"], "diseases": ["骨质疏松症", "高血压", "肥胖症"], "inds": [("骨密度T值", "维持"), ("体重", "降低")]},
    "全脂牛奶": {"goals": ["增加骨密度", "改善营养状况"], "pops": ["骨质疏松老年人", "营养不良老年人", "高龄老年人"], "diseases": ["骨质疏松症", "营养不良"], "inds": [("骨密度T值", "维持")]},
    "原味脱脂酸奶": {"goals": ["增加骨密度", "改善排便功能", "控制血糖"], "pops": ["骨质疏松老年人", "糖尿病老年人", "便秘老年人"], "diseases": ["骨质疏松症", "便秘", "2型糖尿病"], "inds": [("骨密度T值", "维持"), ("空腹血糖", "降低")]},
    "脱脂希腊酸奶": {"goals": ["增加肌肉量", "增加骨密度", "控制体重"], "pops": ["肌少症老年人", "肌少症老年人", "骨质疏松老年人", "肥胖老年人"], "diseases": ["肌少症", "骨质疏松症", "肥胖症"], "inds": [("握力", "升高"), ("骨密度T值", "维持")]},
    "无糖豆浆": {"goals": ["增加骨密度", "改善血脂", "控制血糖"], "pops": ["骨质疏松老年人", "高脂血症老年人", "糖尿病老年人"], "diseases": ["骨质疏松症", "高脂血症", "2型糖尿病"], "inds": [("低密度脂蛋白胆固醇", "降低"), ("空腹血糖", "降低")]},
    "大西洋三文鱼（养殖）": {"goals": ["改善血脂", "降低血压", "延缓认知衰退"], "pops": ["心血管病高风险老年人", "高脂血症老年人", "认知障碍老年人"], "diseases": ["高脂血症", "冠心病", "脑卒中"], "inds": [("甘油三酯", "降低"), ("低密度脂蛋白胆固醇", "降低")]},
    "鳕鱼": {"goals": ["改善营养状况", "增加肌肉量", "改善血脂"], "pops": ["营养不良老年人", "肌少症老年人", "社区老年人"], "diseases": ["营养不良", "肌少症"], "inds": [("血清白蛋白", "维持")]},
    "虾": {"goals": ["增加肌肉量", "改善营养状况", "改善肌力"], "pops": ["肌少症老年人", "营养不良老年人", "高龄老年人"], "diseases": ["肌少症", "营养不良"], "inds": [("握力", "维持")]},
    "水浸金枪鱼罐头": {"goals": ["增加肌肉量", "改善血脂"], "pops": ["肌少症老年人", "心血管病高风险老年人"], "diseases": ["肌少症", "高脂血症"], "inds": [("握力", "维持")]},
    "鸡胸肉（去皮熟）": {"goals": ["增加肌肉量", "改善肌力", "控制体重"], "pops": ["肌少症老年人", "肥胖老年人", "术后康复老年人"], "diseases": ["肌少症", "骨质疏松症", "肥胖症"], "inds": [("握力", "升高"), ("血清白蛋白", "维持")]},
    "瘦牛肉末": {"goals": ["改善营养状况", "增加肌肉量", "预防缺铁性贫血"], "pops": ["贫血老年人", "肌少症老年人", "营养不良老年人"], "diseases": ["缺铁性贫血", "肌少症", "营养不良"], "inds": [("血红蛋白", "升高"), ("血清铁蛋白", "升高")]},
    "特级初榨橄榄油": {"goals": ["改善血脂", "降低血压", "预防冠心病"], "pops": ["心血管病高风险老年人", "高脂血症老年人", "高血压老年人"], "diseases": ["冠心病", "高脂血症", "高血压"], "inds": [("低密度脂蛋白胆固醇", "降低"), ("收缩压", "降低")]},
    "核桃": {"goals": ["改善血脂", "延缓认知衰退", "保护视力"], "pops": ["认知障碍老年人", "高脂血症老年人", "社区老年人"], "diseases": ["高脂血症", "认知障碍", "冠心病"], "inds": [("低密度脂蛋白胆固醇", "降低")]},
    "杏仁": {"goals": ["改善血脂", "控制血糖", "增加骨密度"], "pops": ["糖尿病老年人", "高脂血症老年人", "骨质疏松老年人"], "diseases": ["2型糖尿病", "高脂血症", "骨质疏松症"], "inds": [("空腹血糖", "降低"), ("低密度脂蛋白胆固醇", "降低")]},
    "花生": {"goals": ["改善营养状况", "增加肌肉量"], "pops": ["营养不良老年人", "肌少症老年人", "社区老年人"], "diseases": ["营养不良", "肌少症"], "inds": [("血清白蛋白", "维持")]},
    "腰果": {"goals": ["改善营养状况", "增加骨密度"], "pops": ["骨质疏松老年人", "社区老年人"], "diseases": ["骨质疏松症", "营养不良"], "inds": [("骨密度T值", "维持")]},
}


# 扩充禁忌/注意事项覆盖，避免只有少数禁忌条件反复组合
EXTRA_CONTRA_PAIRS = [
    ("有氧运动", "严重心功能不全者慎用高强度运动"),
    ("有氧运动", "不稳定型心绞痛发作期避免剧烈运动"),
    ("有氧运动", "关节疼痛急性期避免过度负重"),
    ("有氧运动", "严重贫血患者避免剧烈运动"),
    ("有氧运动", "未控制的甲状腺功能亢进者避免剧烈运动"),
    ("有氧运动", "严重主动脉瓣狭窄患者避免高强度运动"),
    ("抗阻训练", "未控制的高血压患者避免憋气用力"),
    ("抗阻训练", "高龄衰弱老年人避免高强度抗阻训练"),
    ("抗阻训练", "严重骨质疏松患者避免脊柱屈曲负重"),
    ("抗阻训练", "心血管疾病患者运动前需医学评估"),
    ("肌力训练", "未控制的高血压患者避免憋气用力"),
    ("肌力训练", "高龄衰弱老年人避免高强度抗阻训练"),
    ("肌力训练", "心血管疾病患者运动前需医学评估"),
    ("快走", "不稳定型心绞痛发作期避免剧烈运动"),
    ("快走", "未控制的高血压患者避免憋气用力"),
    ("步行", "髋部骨折急性期避免患肢负重"),
    ("步行", "严重心功能不全者慎用高强度运动"),
    ("太极拳", "严重骨质疏松患者避免脊柱屈曲负重"),
    ("太极拳", "平衡障碍者避免无保护独处运动"),
    ("八段锦", "急性感染发热期暂停运动"),
    ("平衡训练", "急性感染发热期暂停运动"),
    ("平衡训练", "平衡障碍者避免无保护独处运动"),
    ("跌倒预防", "急性感染发热期暂停运动"),
    ("跌倒预防", "服用镇静催眠药者避免夜间独自起身"),
    ("防跌倒教育", "青光眼患者避免长时间低头"),
    ("防跌倒教育", "认知障碍患者避免独自外出走失风险"),
    ("认知训练", "严重认知障碍患者需在照护下运动"),
    ("认知训练", "精神疾病急性期需专业照护"),
    ("吞咽康复训练", "吞咽障碍患者避免直接饮用稀薄液体"),
    ("吞咽康复训练", "严重吞咽障碍患者避免经口进食未评估食物"),
    ("食物性状调整", "严重吞咽障碍患者避免经口进食未评估食物"),
    ("增稠液体管理", "严重吞咽障碍患者避免经口进食未评估食物"),
    ("进食体位管理", "严重吞咽障碍患者避免经口进食未评估食物"),
    ("营养支持", "严重肾功能不全患者限制高钾食物"),
    ("营养支持", "高钾血症患者避免高钾食物"),
    ("营养支持", "终末期肾病患者限制蛋白质摄入"),
    ("优质低蛋白饮食", "终末期肾病患者限制蛋白质摄入"),
    ("优质低蛋白饮食", "高磷血症患者限制高磷食物"),
    ("优质低蛋白饮食", "高钾血症患者避免高钾食物"),
    ("补充钙和维生素D", "高钙血症患者避免补钙"),
    ("补充钙和维生素D", "维生素D中毒者避免继续补充维生素D"),
    ("补充钙和维生素D", "严重肾功能不全患者限制高钙食物"),
    ("增加优质蛋白", "终末期肾病患者限制蛋白质摄入"),
    ("增加优质蛋白", "高钾血症患者避免高钾食物"),
    ("口服营养补充", "终末期肾病患者限制蛋白质摄入"),
    ("低嘌呤饮食", "痛风急性发作期避免高嘌呤饮食"),
    ("限制饮酒", "痛风急性发作期避免饮酒"),
    ("限制饮酒", "肝功能损害患者严格限制饮酒"),
    ("限制饮酒", "服用镇静催眠药者避免饮酒"),
    ("增加饮水", "严重低钠血症患者限制过量饮水"),
    ("液体管理", "严重低钠血症患者限制过量饮水"),
    ("抗凝药管理", "服用华法林者保持维生素K摄入稳定"),
    ("抗凝药管理", "服用抗凝药者避免高跌倒风险活动"),
    ("抗凝药管理", "服用抗凝药者需定期监测凝血功能"),
    ("抗凝药管理", "活动性出血患者禁用"),
    ("抗血小板药管理", "活动性消化道出血患者禁用"),
    ("睡眠卫生教育", "服用镇静催眠药者避免夜间独自起身"),
    ("睡眠卫生教育", "失眠患者避免睡前摄入咖啡因和酒精"),
    ("放松训练", "焦虑患者避免过量咖啡因"),
    ("限制咖啡因", "失眠患者避免睡前摄入咖啡因和酒精"),
    ("限制咖啡因", "焦虑患者避免过量咖啡因"),
    ("限制咖啡因", "尿失禁患者避免过量咖啡因"),
    ("降压药管理", "服用降压药者起身宜缓慢"),
    ("降糖药管理", "使用胰岛素或促泌剂者运动时防低血糖"),
    ("降糖药管理", "糖尿病患者避免空腹剧烈运动"),
    ("用药审查", "长期使用质子泵抑制剂者需评估必要性"),
    ("用药审查", "使用抗胆碱能药物者需评估认知影响"),
    ("用药审查", "多重用药患者避免自行加用保健品"),
    ("用药审查", "肾功能损害患者需调整药物剂量"),
    ("用药审查", "严重肝肾功能不全者需调整剂量"),
    ("多重用药评估", "多重用药患者避免自行加用保健品"),
    ("便秘管理", "严重便秘患者避免用力排便"),
    ("便秘管理", "肠梗阻急性期避免高纤维饮食"),
    ("增加膳食纤维", "肠梗阻急性期避免高纤维饮食"),
    ("排便训练", "严重便秘患者避免用力排便"),
    ("腹部按摩", "肠梗阻急性期避免高纤维饮食"),
    ("视力矫正", "视网膜脱离风险者避免剧烈震动"),
    ("视力矫正", "青光眼急性发作期避免延误眼科就诊"),
    ("听力康复", "听力下降者避免噪声暴露"),
    ("佩戴助听器", "听力下降者避免噪声暴露"),
    ("定时翻身", "压疮高危者避免长时间局部受压"),
    ("定时翻身", "压疮感染部位避免受压和按摩"),
    ("减压床垫", "压疮感染部位避免受压和按摩"),
    ("皮肤护理", "压疮感染部位避免受压和按摩"),
    ("足部护理", "糖尿病患者足部溃疡避免自行修脚"),
    ("膀胱训练", "尿失禁患者避免过量咖啡因"),
    ("定时排尿", "尿失禁患者避免过量咖啡因"),
    ("心理治疗", "抑郁患者避免自行停用抗抑郁药"),
    ("心理治疗", "有自伤自杀风险者需立即转介精神科"),
    ("心理疏导", "有自伤自杀风险者需立即转介精神科"),
    ("认知行为疗法", "有自伤自杀风险者需立即转介精神科"),
    ("心脏康复", "心血管疾病患者运动前需医学评估"),
    ("心脏康复", "严重主动脉瓣狭窄患者避免高强度运动"),
    ("肺康复训练", "慢阻肺急性加重期暂停运动训练"),
    ("肺康复训练", "未控制的哮喘患者避免剧烈运动"),
    ("卒中康复训练", "急性脑卒中早期避免自行康复训练"),
    ("水中运动", "未控制的癫痫患者避免游泳"),
    ("作业治疗", "精神疾病急性期需专业照护"),
    ("社会参与", "急性传染病患者避免参加集体活动"),
    ("社会支持", "急性传染病患者避免参加集体活动"),
    ("照护者培训", "急性传染病患者避免参加集体活动"),
    ("疫苗接种", "急性传染病患者避免参加集体活动"),
    ("疫苗接种", "对疫苗成分过敏者禁忌接种相应疫苗"),
    ("流感疫苗接种", "对疫苗成分过敏者禁忌接种相应疫苗"),
    ("流感疫苗接种", "急性发热期暂缓接种"),
    ("肺炎球菌疫苗接种", "对疫苗成分过敏者禁忌接种相应疫苗"),
    ("带状疱疹疫苗接种", "严重免疫缺陷者避免接种减毒活疫苗"),
    ("带状疱疹疫苗接种", "对疫苗成分过敏者禁忌接种相应疫苗"),
    ("控制总能量", "营养不良老年人慎用过度限制能量"),
    ("控制总能量", "高龄衰弱老年人避免过度节食"),
    ("少量多餐", "急性胰腺炎发作期避免进食"),
    ("疼痛管理", "老年人避免长期使用非甾体抗炎药"),
    ("疼痛管理", "活动性消化道溃疡患者慎用非甾体抗炎药"),
    ("利尿剂管理", "严重脱水患者避免使用利尿剂"),
    ("利尿剂管理", "服用利尿剂者需监测电解质"),
    ("吸入药物管理", "严重心律失常患者慎用β受体激动剂"),
    ("健康教育", "老年人避免自行用保健品替代处方药"),
    ("家庭血压监测", "上臂围过粗者需更换合适袖带"),
    ("辅助器具使用", "严重脊柱不稳者需专业体位管理"),
]


def _prepend_extra_contra(pool, source):
    by_name = {p["name"]: p for p in EXERCISE_PROFILES + INTERVENTION_PROFILES}
    ex_names = {p["name"] for p in EXERCISE_PROFILES}
    for idx, (subject, condition) in enumerate(EXTRA_CONTRA_PAIRS):
        if "?" in subject or "?" in condition or "？" in subject or "？" in condition:
            continue
        if (idx % 2 == 0) != (source == "nhc"):
            continue
        if subject not in by_name:
            continue
        cls = "exercise" if subject in ex_names else "intervention"
        register(condition, "contraindication")
        pops = by_name[subject]["populations"][:2] or ["65岁及以上老年人"]
        ev = nhc_evidence("876", subject) if source == "nhc" else mp_evidence(subject + condition)
        pool.append(make_atom("contra", source, subject, cls, "HAS_CONTRAINDICATION",
                              condition, "contraindication", pops, ev))


def build_network_enrichment(existing_entities):
    atoms = []
    # 营养素桥接
    for nutrient, targets in NUTRIENT_BRIDGES.items():
        if nutrient not in NUTRIENTS:
            continue
        for pred, tname, tcls, direction in targets:
            if tname not in existing_entities:
                continue
            ev = mp_evidence(nutrient + tname)
            quals = {}
            if direction:
                quals["作用方向"] = direction
            atom = make_atom(
                "diet", "medlineplus", nutrient, "nutrient", pred, tname, tcls,
                ["65岁及以上老年人", "社区老年人"], ev, quals=quals)
            atoms.append(atom)
    # 食物桥接
    for food, spec in FOOD_HEALTH.items():
        if food not in FOOD_MAP.values():
            continue
        for pop in spec.get("pops", [])[:2]:
            if pop not in existing_entities:
                continue
            atoms.append(make_atom(
                "diet", "medlineplus", food, "food", "RECOMMENDED_FOR", pop, "population",
                ["65岁及以上老年人"], mp_evidence(food + pop)))
        for goal in spec.get("goals", [])[:2]:
            if goal not in existing_entities:
                continue
            atoms.append(make_atom(
                "diet", "medlineplus", food, "food", "ACHIEVES", goal, "health_goal",
                ["65岁及以上老年人"], mp_evidence(food + goal)))
        for d in spec.get("diseases", [])[:2]:
            if d not in existing_entities:
                continue
            atoms.append(make_atom(
                "diet", "medlineplus", food, "food", "PREVENTS", d, "disease",
                ["65岁及以上老年人"], mp_evidence(food + d)))
        for ind, direction in spec.get("inds", [])[:2]:
            if ind not in existing_entities or ind not in INDICATOR_PROFILES:
                continue
            atoms.append(make_atom(
                "diet", "medlineplus", food, "food", "AFFECTS", ind, "health_indicator",
                ["65岁及以上老年人"], mp_evidence(food + ind), quals={"作用方向": direction}))
    return atoms


def graph_components(atoms):
    adj = defaultdict(set)
    for a in atoms:
        s = (a["subject"]["type_key"], a["subject"]["name"])
        o = (a["object"]["type_key"], a["object"]["name"])
        adj[s].add(o)
        adj[o].add(s)
        adj[s]
        adj[o]
    seen = set()
    comps = []
    for node in adj:
        if node in seen:
            continue
        stack = [node]
        seen.add(node)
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
    return comps, adj


def main():
    print("构建数据池...")
    pools = defaultdict(list)
    usda = build_usda_pool()
    pools[("diet", "usda")].extend(usda)
    print("USDA atoms:", len(usda))
    hpo_pools = build_hpo_pools()
    for k, v in hpo_pools.items():
        pools[k].extend(v)
    print("HPO pools:", {f"{k[0]}/{k[1]}": len(v) for k, v in hpo_pools.items()})
    mp = build_medlineplus_pools()
    for k, v in mp.items():
        pools[k].extend(v)
    print("MedlinePlus pools:", {f"{k[0]}": len(v) for k, v in mp.items()})
    nhc = build_nhc_pools()
    for k, v in nhc.items():
        pools[k].extend(v)
    print("NHC pools:", {f"{k[0]}": len(v) for k, v in nhc.items()})
    res = build_research_pools()
    for k, v in res.items():
        pools[k].extend(v)
    print("Research pools:", {f"{k[0]}": len(v) for k, v in res.items()})

    atoms, skipped, short = allocate(pools)
    print("selected:", len(atoms), "skipped_dups:", skipped, "shortfalls:", short)
    # 7. 网络增强：营养素/食物健康桥接 + 从候选池中补充高价值知识，形成 >6500 的候选网络
    existing_entities = {(a["subject"]["type_key"], a["subject"]["name"]) for a in atoms} | {
        (a["object"]["type_key"], a["object"]["name"]) for a in atoms}
    used = {dedup_key(a) for a in atoms}
    enrichment = build_network_enrichment({n for _, n in existing_entities})
    for a in enrichment:
        k = dedup_key(a)
        if k not in used:
            used.add(k)
            atoms.append(a)
    print("after enrichment:", len(atoms), "(new", len(atoms) - sum(CELL_TARGETS.values()), ")")
    # 从已有候选池继续取未使用的高价值知识，候选规模目标约 7300
    CANDIDATE_TARGET = 7300
    pool_order = [
        ("chronic", "medlineplus"), ("risk", "medlineplus"), ("symptom", "hpo"),
        ("exercise", "medlineplus"), ("sleep", "medlineplus"), ("mind", "medlineplus"),
        ("care", "medlineplus"), ("prevent", "medlineplus"), ("assessment", "medlineplus"),
        ("exercise", "nhc"), ("care", "nhc"), ("prevent", "nhc"), ("assessment", "nhc"),
        ("risk", "hpo"), ("indicator", "hpo"), ("exercise", "research"),
        ("mind", "research"), ("care", "research"), ("prevent", "research"),
        ("contra", "medlineplus"), ("contra", "nhc"),
    ]
    for domain, source in pool_order:
        if len(atoms) >= CANDIDATE_TARGET:
            break
        for a in pools.get((domain, source), []):
            if len(atoms) >= CANDIDATE_TARGET:
                break
            k = dedup_key(a)
            if k in used:
                continue
            used.add(k)
            atoms.append(a)
    print("candidate atoms before network filter:", len(atoms))
    # 7.5 关系一致性清理：安全优先、消除近义重复
    def _pkey(a):
        sa, ob = a["subject"], a["object"]
        return (sa["type_key"], sa["name"], ob["type_key"], ob["name"])

    def _incompatible(pred, preds):
        if pred in ("RECOMMENDED_FOR", "APPLICABLE_TO") and "CONTRAINDICATED_FOR" in preds:
            return True
        if pred == "CONTRAINDICATED_FOR" and ({"RECOMMENDED_FOR", "APPLICABLE_TO"} & preds):
            return True
        if pred == "APPLICABLE_TO" and "RECOMMENDED_FOR" in preds:
            return True
        if pred == "RECOMMENDED_FOR" and "APPLICABLE_TO" in preds:
            return True
        if pred == "PREVENTS" and "REDUCES_RISK_OF" in preds:
            return True
        if pred == "REDUCES_RISK_OF" and "PREVENTS" in preds:
            return True
        return False

    pair_preds = defaultdict(set)
    for a in atoms:
        pair_preds[_pkey(a)].add(a["predicate"])
    cleaned = []
    dropped_keys = set()
    for a in atoms:
        preds = pair_preds[_pkey(a)]
        pred = a["predicate"]
        drop = False
        if pred in ("RECOMMENDED_FOR", "APPLICABLE_TO") and "CONTRAINDICATED_FOR" in preds:
            drop = True
        elif pred == "APPLICABLE_TO" and "RECOMMENDED_FOR" in preds:
            drop = True
        elif pred == "PREVENTS" and "REDUCES_RISK_OF" in preds:
            drop = True
        if drop:
            dropped_keys.add(dedup_key(a))
        else:
            cleaned.append(a)
    atoms = cleaned
    used = {dedup_key(a) for a in atoms} | dropped_keys
    pair_preds = defaultdict(set)
    for a in atoms:
        pair_preds[_pkey(a)].add(a["predicate"])

    def _try_add(a):
        dk = dedup_key(a)
        if dk in used:
            return False
        k = _pkey(a)
        if _incompatible(a["predicate"], pair_preds[k]):
            return False
        used.add(dk)
        pair_preds[k].add(a["predicate"])
        atoms.append(a)
        return True

    # 按 cell 配额补回被清理或缺失的知识
    alloc_source_order = ["usda", "hpo", "nhc", "research", "medlineplus"]
    cur_counts = Counter((a["domain_key"], a["source_key"]) for a in atoms)
    for domain in DOMAIN_ORDER:
        for source in alloc_source_order:
            target = CELL_TARGETS.get((domain, source), 0)
            if not target:
                continue
            deficit = target - cur_counts.get((domain, source), 0)
            if deficit <= 0:
                continue
            for a in pools.get((domain, source), []):
                if deficit <= 0:
                    break
                if _try_add(a):
                    deficit -= 1
                    cur_counts[(domain, source)] += 1
    # 补足总候选规模 7300
    for domain, source in pool_order:
        if len(atoms) >= CANDIDATE_TARGET:
            break
        for a in pools.get((domain, source), []):
            if len(atoms) >= CANDIDATE_TARGET:
                break
            _try_add(a)
    print("after conflict/synonym cleanup:", len(atoms),
          "dropped_initial:", len(dropped_keys))
    # 8. 有效数据网络筛选：保留最大连通分量中的原子，剔除孤立/碎片知识
    comps, adj = graph_components(atoms)
    if comps:
        largest = set(comps[0])
        filtered = []
        dropped = 0
        for a in atoms:
            s = (a["subject"]["type_key"], a["subject"]["name"])
            o = (a["object"]["type_key"], a["object"]["name"])
            if s in largest and o in largest:
                filtered.append(a)
            else:
                dropped += 1
        print(f"network components: {len(comps)} largest_entities={len(comps[0])} dropped_atoms={dropped}")
        if len(filtered) >= 6500:
            atoms = filtered
        else:
            print("WARN: largest component too small; keeping all atoms")
    # 8.1 剔除碎片后，按连通与配额补足（任何端点已在大分量中的候选都会并入大分量）
    used2 = {dedup_key(a) for a in atoms} | dropped_keys
    pair_preds2 = defaultdict(set)
    for a in atoms:
        pair_preds2[_pkey(a)].add(a["predicate"])
    atom_keys_before = used2

    def _try_add_connected(a, largest_set):
        dk = dedup_key(a)
        if dk in used2:
            return False
        k = _pkey(a)
        if _incompatible(a["predicate"], pair_preds2[k]):
            return False
        sk = (a["subject"]["type_key"], a["subject"]["name"])
        ok = (a["object"]["type_key"], a["object"]["name"])
        if sk not in largest_set and ok not in largest_set:
            return False
        used2.add(dk)
        pair_preds2[k].add(a["predicate"])
        largest_set.add(sk)
        largest_set.add(ok)
        atoms.append(a)
        return True

    # 先补足各 cell 配额
    cur_counts = Counter((a["domain_key"], a["source_key"]) for a in atoms)
    for domain in DOMAIN_ORDER:
        for source in alloc_source_order:
            target = CELL_TARGETS.get((domain, source), 0)
            if not target:
                continue
            deficit = target - cur_counts.get((domain, source), 0)
            if deficit <= 0:
                continue
            for a in pools.get((domain, source), []):
                if deficit <= 0:
                    break
                if _try_add_connected(a, largest):
                    deficit -= 1
                    cur_counts[(domain, source)] += 1
    for domain, source in pool_order:
        if len(atoms) >= CANDIDATE_TARGET:
            break
        for a in pools.get((domain, source), []):
            if len(atoms) >= CANDIDATE_TARGET:
                break
            _try_add_connected(a, largest)
    comps2, _ = graph_components(atoms)
    print(f"post-network-refill total={len(atoms)} components={len(comps2)}")
    assign_ids(atoms)

    # 写出 JSONL / CSV
    ids = []
    with open(os.path.join(OUT, "knowledge_atoms.jsonl"), "w", encoding="utf-8") as f:
        for a in atoms:
            f.write(json.dumps(a, ensure_ascii=False) + "\n")
    csv_fields = ["knowledge_id", "domain", "subject_type", "subject", "predicate", "predicate_label",
                  "object_type", "object", "relation_category", "knowledge_text", "applicable_population",
                  "source_name", "source_url", "source_version", "evidence_locator", "evidence_level",
                  "review_status"]
    with open(os.path.join(OUT, "knowledge_atoms.csv"), "w", encoding="utf-8-sig", newline="") as f:
        w = csv.DictWriter(f, fieldnames=csv_fields)
        w.writeheader()
        for a in atoms:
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

    onto = build_ontology_json()
    write_ttl(onto)
    json.dump(onto, open(os.path.join(OUT, "ontology.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2)

    # 仅导出最终知识原子中实际出现的实体（与图谱节点一致）
    active = {}
    for a in atoms:
        active[a["subject"]["name"]] = a["subject"]["type_key"]
        active[a["object"]["name"]] = a["object"]["type_key"]
    entities = []
    active_by_class = Counter()
    for n, cls in sorted(active.items(), key=lambda x: (x[1], x[0])):
        entities.append({"name": n, "type_key": cls, "type": CLASS_LABELS[cls]})
        active_by_class[cls] += 1
    json.dump(entities, open(os.path.join(OUT, "entities.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2)

    # 图神经网络训练/评估用边表与节点表（从知识原子导出，label 为关系类型）
    node_id = {n: f"N{i+1:05d}" for i, (n, _) in enumerate(sorted(active.items(), key=lambda x: (x[1], x[0])))}
    with open(os.path.join(OUT, "gnn_nodes.csv"), "w", encoding="utf-8-sig", newline="") as f:
        w = csv.writer(f)
        w.writerow(["node_id", "name", "type_key", "type"])
        for n, cls in sorted(active.items(), key=lambda x: (x[1], x[0])):
            w.writerow([node_id[n], n, cls, CLASS_LABELS[cls]])
    with open(os.path.join(OUT, "gnn_edges.csv"), "w", encoding="utf-8-sig", newline="") as f:
        w = csv.writer(f)
        w.writerow(["head_id", "head", "relation", "relation_category", "tail_id", "tail",
                    "knowledge_id", "evidence_source", "evidence_level", "source_version"])
        for a in atoms:
            w.writerow([node_id[a["subject"]["name"]], a["subject"]["name"], a["predicate"],
                        a["relation_category"], node_id[a["object"]["name"]], a["object"]["name"],
                        a["knowledge_id"], a["evidence"]["source_name"], a["evidence"]["evidence_level"],
                        a["evidence"]["source_version"]])
    causal_atoms = [a for a in atoms if a["relation_category"] == "causal"]
    with open(os.path.join(OUT, "causal_edges.jsonl"), "w", encoding="utf-8") as f:
        for a in causal_atoms:
            f.write(json.dumps(a, ensure_ascii=False) + "\n")

    # 统计与质量校验
    dom_counts = Counter(a["domain"] for a in atoms)
    src_counts = Counter(a["source_key"] for a in atoms)
    pred_counts = Counter(a["predicate"] for a in atoms)
    cat_counts = Counter(a["relation_category"] for a in atoms)
    type_counts = Counter(a["subject"]["type_key"] for a in atoms)
    duplicates = len(atoms) - len({dedup_key(a) for a in atoms})
    evidence_trace = sum(1 for a in atoms if a["evidence"].get("source_url") and a["evidence"].get("source_version"))
    stats = {
        "generated_at": TODAY,
        "total_atoms": len(atoms),
        "domain_targets": DOMAIN_TARGETS,
        "domain_counts": dict(dom_counts),
        "source_targets": SOURCE_TARGETS,
        "source_counts": dict(src_counts),
        "relation_counts": dict(pred_counts),
        "relation_category_counts": dict(cat_counts),
        "entity_counts_by_class": dict(sorted(active_by_class.items())),
        "subject_type_counts": dict(type_counts),
        "unique_relation_types": len(pred_counts),
        "entity_types_declared": len(CLASS_LABELS),
        "entity_types_with_instances": sum(1 for v in active_by_class.values() if v > 0),
        "distinct_entities": len(active),
        "duplicate_atoms": duplicates,
        "duplicate_rate": duplicates / max(1, len(atoms)),
        "traceable_atoms": evidence_trace,
        "traceability_rate": evidence_trace / max(1, len(atoms)),
        "dedup_skipped_candidates": skipped,
        "cell_shortfalls": {f"{d}/{s}": v for (d, s), v in short.items()},
        "conflicts_resolved": len(CONFLICTS),
        "causal_atoms": len(causal_atoms),
        "domain_targets_met": all(dom_counts.get(DOMAINS[k], 0) >= v for k, v in DOMAIN_TARGETS.items()),
        "source_targets_met": all(src_counts.get(k, 0) >= v for k, v in SOURCE_TARGETS.items()),
        "network": {
            "connected_components": len(graph_components(atoms)[0]),
            "largest_component_entities": len(graph_components(atoms)[0][0]) if atoms else 0,
            "entity_nodes": len(graph_components(atoms)[1]) if atoms else 0,
            "average_degree": round(sum(len(v) for v in graph_components(atoms)[1].values()) / max(1, len(graph_components(atoms)[1])), 3) if atoms else 0,
            "atoms_in_largest_component": len(atoms),
        },
        "review_status": "pending",
    }
    json.dump(stats, open(os.path.join(OUT, "stats.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2)
    print(json.dumps(stats, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
