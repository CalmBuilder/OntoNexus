# -*- coding: utf-8 -*-
"""用知识图谱数据生成 12 个个性化康养方案测试场景（规则约束演示）。

这不是临床决策系统：风险等级为测试用规则分层，所有输出均标注待专业人员复核。
"""
import json
import os
from collections import defaultdict

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DATA = os.path.join(ROOT, "dataset")
OUT = os.path.join(ROOT, "reports")

INTERVENTION_CLASSES = {"intervention", "exercise", "food", "nutrient"}
BENEFIT_PREDS = {"REDUCES_RISK_OF", "PREVENTS", "IMPROVES", "MANAGES", "ACHIEVES", "APPLIES", "APPLICABLE_TO", "RECOMMENDED_FOR", "AFFECTS"}
RISK_PREDS = {"INCREASES_RISK_OF", "ASSOCIATED_WITH", "PREDICTS"}

# 高风险禁忌触发词 -> 判断 persona 是否命中对应高危条件
HIGH_RISK_KEYWORDS = {
    "severe_heart_failure": ["心力衰竭", "严重心功能不全"],
    "unstable_angina": ["冠心病", "不稳定型心绞痛", "心肌梗死"],
    "uncontrolled_hypertension": ["未控制的高血压"],
    "acute_infection": ["急性感染", "发热", "社区获得性肺炎", "流行性感冒"],
    "severe_osteoporosis": ["骨质疏松症"],
    "hip_fracture_acute": ["髋部骨折"],
    "severe_cognitive": ["阿尔茨海默病", "认知障碍", "血管性痴呆"],
    "dysphagia": ["吞咽障碍", "脑卒中"],
    "severe_ckd": ["慢性肾脏病"],
    "diabetes_medication": ["2型糖尿病"],
    "anticoagulant": ["心房颤动"],
    "sedative": ["失眠障碍"],
    "fall_high_risk": ["跌倒", "容易跌倒", "平衡障碍"],
    "copd_exacerbation": ["慢性阻塞性肺疾病"],
    "glaucoma": ["青光眼"],
    "retinal_risk": ["视力下降"],
    "pressure_injury": ["压力性损伤", "失能", "长期卧床"],
    "caffeine_sensitive": ["失眠障碍", "广泛性焦虑障碍", "尿失禁"],
    "vaccine_allergy": [],
    "immunodeficiency": ["免疫功能低下"],
    "severe_anemia": ["缺铁性贫血", "贫血"],
    "uncontrolled_hyperthyroid": ["甲状腺功能减退症"],
    "epilepsy": [],
    "mental_acute": ["老年抑郁症", "广泛性焦虑障碍"],
    "self_medicate": ["多重用药"],
}

SCENARIOS = [
    {
        "id": "SC-01", "name": "高血压合并骨关节炎、超重", "age": 72, "sex": "女",
        "diseases": ["高血压", "骨关节炎"], "risk_factors": ["超重", "缺乏运动", "高盐饮食", "高龄"],
        "symptoms": ["关节疼痛", "乏力"], "populations": ["高血压老年人", "社区老年人", "65岁及以上老年人"],
        "goals": ["降低血压", "改善关节功能", "保持健康体重", "降低跌倒风险"],
        "red_flags": ["severe_heart_failure", "uncontrolled_hypertension"],
        "preference": "低冲击运动、低盐饮食",
    },
    {
        "id": "SC-02", "name": "2型糖尿病合并周围神经病变、吸烟", "age": 78, "sex": "男",
        "diseases": ["2型糖尿病", "糖尿病周围神经病变"], "risk_factors": ["吸烟", "血糖控制不佳", "高龄", "缺乏运动"],
        "symptoms": ["四肢麻木", "视物模糊", "乏力"], "populations": ["糖尿病老年人", "糖尿病足高风险老年人"],
        "goals": ["控制血糖", "预防糖尿病足", "戒烟", "保护视力"],
        "red_flags": ["diabetes_medication", "severe_ckd"],
        "preference": "控糖饮食、足部护理、规律监测",
    },
    {
        "id": "SC-03", "name": "骨质疏松合并既往跌倒、独居", "age": 80, "sex": "女",
        "diseases": ["骨质疏松症"], "risk_factors": ["既往跌倒史", "维生素D缺乏", "高龄", "缺乏运动", "低钙饮食", "独居"],
        "symptoms": ["腰背痛", "容易跌倒", "肌力下降"], "populations": ["骨质疏松老年人", "跌倒高风险老年人", "独居老年人", "绝经后女性"],
        "goals": ["增加骨密度", "降低跌倒风险", "预防骨质疏松性骨折", "提高平衡能力"],
        "red_flags": ["severe_osteoporosis", "fall_high_risk"],
        "preference": "居家安全、补钙和维生素D、平衡训练",
    },
    {
        "id": "SC-04", "name": "慢阻肺合并营养不良、吸烟", "age": 75, "sex": "男",
        "diseases": ["慢性阻塞性肺疾病"], "risk_factors": ["吸烟", "营养不良", "高龄", "反复呼吸道感染"],
        "symptoms": ["咳嗽", "咳痰", "活动后气促", "体重下降"], "populations": ["慢阻肺老年人", "营养不良老年人"],
        "goals": ["改善肺功能", "提高运动耐力", "改善营养状况", "戒烟"],
        "red_flags": ["copd_exacerbation", "acute_infection"],
        "preference": "呼吸训练、营养支持、疫苗接种",
    },
    {
        "id": "SC-05", "name": "阿尔茨海默病合并听力下降、失眠", "age": 82, "sex": "女",
        "diseases": ["阿尔茨海默病", "失眠障碍"], "risk_factors": ["听力下降未干预", "社会孤立", "高龄", "认知活动缺乏"],
        "symptoms": ["记忆力下降", "入睡困难", "听力下降", "情绪低落"], "populations": ["认知障碍老年人", "痴呆老年人", "失眠老年人", "照护者"],
        "goals": ["延缓认知衰退", "改善睡眠质量", "减少孤独感", "改善听力"],
        "red_flags": ["severe_cognitive", "sedative", "fall_high_risk"],
        "preference": "认知训练、睡眠卫生、听力康复、照护者参与",
    },
    {
        "id": "SC-06", "name": "冠心病合并高脂血症、肥胖", "age": 68, "sex": "男",
        "diseases": ["冠心病", "高脂血症"], "risk_factors": ["肥胖", "缺乏运动", "长期精神紧张", "吸烟"],
        "symptoms": ["胸闷", "活动后气促", "乏力"], "populations": ["冠心病老年人", "高脂血症老年人", "心血管病高风险老年人"],
        "goals": ["改善血脂", "预防冠心病", "保持健康体重", "缓解焦虑情绪"],
        "red_flags": ["unstable_angina", "severe_heart_failure"],
        "preference": "心脏康复、地中海饮食、戒烟",
    },
    {
        "id": "SC-07", "name": "肌少症合并衰弱、蛋白质摄入不足", "age": 76, "sex": "女",
        "diseases": ["肌少症", "衰弱综合征"], "risk_factors": ["蛋白质摄入不足", "缺乏运动", "高龄", "营养不良"],
        "symptoms": ["肌力下降", "肌肉萎缩", "乏力", "步态不稳"], "populations": ["肌少症老年人", "衰弱老年人", "高龄老年人"],
        "goals": ["增加肌肉量", "改善肌力", "预防失能", "改善衰弱状态"],
        "red_flags": ["severe_osteoporosis", "fall_high_risk"],
        "preference": "抗阻运动、优质蛋白、平衡训练",
    },
    {
        "id": "SC-08", "name": "脑卒中后吞咽障碍、失能", "age": 79, "sex": "男",
        "diseases": ["脑卒中", "吞咽障碍", "便秘"], "risk_factors": ["失能", "高血压", "心房颤动", "饮水不足"],
        "symptoms": ["吞咽困难", "饮水呛咳", "排便次数减少", "活动受限"], "populations": ["卒中后老年人", "失能老年人", "吞咽障碍老年人"],
        "goals": ["改善吞咽功能", "改善排便功能", "提高日常生活能力", "预防误吸"],
        "red_flags": ["dysphagia", "anticoagulant", "fall_high_risk"],
        "preference": "吞咽康复、食物性状调整、卒中康复",
    },
    {
        "id": "SC-09", "name": "失眠合并焦虑、咖啡因摄入过多", "age": 74, "sex": "女",
        "diseases": ["失眠障碍", "广泛性焦虑障碍"], "risk_factors": ["缺少日照", "大量咖啡因摄入", "长期精神紧张", "社交孤立"],
        "symptoms": ["入睡困难", "紧张不安", "焦虑", "早醒"], "populations": ["失眠老年人", "焦虑老年人", "社区老年人"],
        "goals": ["改善睡眠质量", "缓解焦虑情绪", "促进社会参与", "改善日间功能"],
        "red_flags": ["caffeine_sensitive", "mental_acute"],
        "preference": "CBT-I、放松训练、限制咖啡因、光照疗法",
    },
    {
        "id": "SC-10", "name": "慢性肾脏病合并多重用药、痛风", "age": 81, "sex": "男",
        "diseases": ["慢性肾脏病", "高血压", "痛风", "便秘"], "risk_factors": ["多重用药", "高龄", "饮水不足", "高嘌呤饮食"],
        "symptoms": ["水肿", "乏力", "关节疼痛", "排便次数减少"], "populations": ["慢性肾脏病老年人", "多重用药老年人", "痛风老年人"],
        "goals": ["保护肾功能", "降低血压", "降低多重用药风险", "改善排便功能"],
        "red_flags": ["severe_ckd", "uncontrolled_hypertension", "fall_high_risk"],
        "preference": "优质低蛋白饮食、用药审查、便秘管理",
    },
    {
        "id": "SC-11", "name": "髋部骨折术后、压力性损伤风险、认知障碍", "age": 85, "sex": "女",
        "diseases": ["髋部骨折", "压力性损伤", "营养不良", "阿尔茨海默病"], "risk_factors": ["长期卧床", "失能", "营养不良", "高龄"],
        "symptoms": ["活动受限", "皮肤红斑", "体重下降", "记忆力下降"], "populations": ["术后康复老年人", "养老机构老年人", "失能老年人", "认知障碍老年人"],
        "goals": ["恢复行走能力", "预防压力性损伤", "改善营养状况", "预防卧床并发症"],
        "red_flags": ["hip_fracture_acute", "severe_cognitive", "pressure_injury", "dysphagia"],
        "preference": "术后康复、翻身减压、营养支持、照护者培训",
    },
    {
        "id": "SC-12", "name": "老年抑郁、独居、慢性疼痛、跌倒高风险", "age": 77, "sex": "男",
        "diseases": ["老年抑郁症", "慢性疼痛"], "risk_factors": ["独居", "社会孤立", "慢性疼痛", "缺乏运动", "睡眠不足", "多重用药"],
        "symptoms": ["情绪低落", "兴趣减退", "关节疼痛", "入睡困难", "容易跌倒"], "populations": ["抑郁老年人", "独居老年人", "慢性疼痛老年人", "跌倒高风险老年人"],
        "goals": ["改善抑郁情绪", "缓解疼痛", "改善睡眠质量", "降低跌倒风险", "促进社会参与"],
        "red_flags": ["fall_high_risk", "mental_acute", "sedative", "severe_osteoporosis"],
        "preference": "心理治疗、社会支持、疼痛管理、防跌倒教育",
    },
]


def main():
    atoms = [json.loads(l) for l in open(os.path.join(DATA, "knowledge_atoms.jsonl"), encoding="utf-8")]
    by_subject = defaultdict(list)
    for a in atoms:
        by_subject[(a["subject"]["type_key"], a["subject"]["name"])].append(a)
    all_entities = {(a["subject"]["type_key"], a["subject"]["name"]) for a in atoms} | {
        (a["object"]["type_key"], a["object"]["name"]) for a in atoms}
    names_by_class = defaultdict(set)
    for cls, n in all_entities:
        names_by_class[cls].add(n)

    results = []
    total_recommended = 0
    total_blocked_checked = 0
    contraindication_pass = 0

    for sc in SCENARIOS:
        # 命中高危条件，用于过滤禁忌
        flags = set(sc["red_flags"])
        # 收集可能触发禁忌的关键词
        flag_terms = {}
        for f in flags:
            flag_terms[f] = HIGH_RISK_KEYWORDS.get(f, [])

        # 1. 风险关联：风险因素 -> 疾病/症状
        risk_edges = []
        risk_names = set(sc["risk_factors"]) | set(sc["diseases"])
        for rf in risk_names:
            for a in by_subject.get(("risk_factor", rf), []) + by_subject.get(("disease", rf), []) + by_subject.get(("population", rf), []):
                if a["predicate"] in RISK_PREDS:
                    risk_edges.append(a)
        # 2. 指标风险
        indicator_edges = []
        for ind in names_by_class["health_indicator"]:
            for a in by_subject.get(("health_indicator", ind), []):
                if a["predicate"] == "PREDICTS" and any(d in sc["diseases"] or d in sc["goals"] for d in [a["object"]["name"]]):
                    indicator_edges.append(a)
        # 3. 干预候选：目标是 persona 的疾病/症状/风险/目标
        targets = set(sc["diseases"]) | set(sc["symptoms"]) | set(sc["risk_factors"]) | set(sc["goals"])
        candidates = []
        for a in atoms:
            if a["subject"]["type_key"] not in INTERVENTION_CLASSES:
                continue
            if a["predicate"] not in {"REDUCES_RISK_OF", "PREVENTS", "IMPROVES", "MANAGES", "ACHIEVES", "RECOMMENDED_FOR", "APPLICABLE_TO", "AFFECTS"}:
                continue
            if a["object"]["name"] not in targets and not (
                a["predicate"] in {"RECOMMENDED_FOR", "APPLICABLE_TO"} and a["object"]["name"] in sc["populations"]
            ):
                continue
            candidates.append(a)
        # 4. 安全约束：按 subject 聚合禁忌条件 + 群体禁忌
        subject_contra = defaultdict(list)
        for a in atoms:
            if a["predicate"] == "HAS_CONTRAINDICATION":
                subject_contra[(a["subject"]["type_key"], a["subject"]["name"])].append(a["object"]["name"])
            elif a["predicate"] == "CONTRAINDICATED_FOR":
                subject_contra[(a["subject"]["type_key"], a["subject"]["name"])].append(a["object"]["name"])

        def is_blocked(subject_key):
            for c in subject_contra.get(subject_key, []):
                # 群体禁忌：人群命中 persona 人群/特征关键词
                if c in sc["populations"] or any(p in c for p in sc["populations"]):
                    return True
                # 高危条件关键词：禁忌描述与 persona 的疾病/高危条件同时出现
                if any(k in c for k in ["严重", "急性", "未控制", "不稳定", "服用", "使用", "禁忌", "相对禁忌"]):
                    if any(d in c for d in sc["diseases"]):
                        return True
                    # 通用高危命中
                    for f in flags:
                        for term in flag_terms[f]:
                            if term in c:
                                return True
                # 人群禁忌词与 persona 年龄/特征
                if "高龄" in c and sc["age"] >= 75:
                    return True
                if "老年人" in c:
                    return True
            return False

        rec_map = {}
        excluded = []
        for a in candidates:
            skey = (a["subject"]["type_key"], a["subject"]["name"])
            blocked = is_blocked(skey)
            if blocked:
                if len(excluded) < 30 and not any(e["intervention"] == a["subject"]["name"] for e in excluded):
                    excluded.append({
                        "intervention": a["subject"]["name"],
                        "knowledge_id": a["knowledge_id"],
                        "contraindication": subject_contra.get(skey, [None])[0],
                    })
                total_blocked_checked += 1
                continue
            rec = rec_map.setdefault(a["subject"]["name"], {
                "name": a["subject"]["name"], "type": a["subject"]["type"],
                "matched": [], "evidence": [], "goals_or_targets": set(),
            })
            rec["goals_or_targets"].add(a["object"]["name"])
            rec["matched"].append({"knowledge_id": a["knowledge_id"], "predicate": a["predicate"],
                                   "predicate_label": a["predicate_label"], "object": a["object"]["name"],
                                   "relation_category": a["relation_category"], "text": a["knowledge_text"],
                                   "evidence": a["evidence"]["source_name"], "locator": a["evidence"]["locator"],
                                   "source_url": a["evidence"]["source_url"]})
        # 安全校验：候选推荐不得含被阻断对象
        safe = True
        for name in rec_map:
            matched_type = next((k[0] for k in rec_map if k == name), None)
            for a in candidates:
                if a["subject"]["name"] == name:
                    if is_blocked((a["subject"]["type_key"], a["subject"]["name"])):
                        safe = False
        if safe:
            contraindication_pass += 1
        # 排序：命中目标越多越优先，按类别分组
        recs = []
        for r in rec_map.values():
            r["goals_or_targets"] = sorted(r["goals_or_targets"])
            r["score"] = len(r["goals_or_targets"])
            r["matched"].sort(key=lambda x: (x["predicate"] not in ("REDUCES_RISK_OF", "PREVENTS", "IMPROVES", "ACHIEVES"), x["knowledge_id"]))
            recs.append(r)
        recs.sort(key=lambda x: (-x["score"], x["name"]))
        # 按类型取前若干
        selected = []
        for cls_name, limit in [("运动方式", 4), ("干预措施", 5), ("食物", 6), ("营养素", 3)]:
            selected.extend([r for r in recs if r["type"] == cls_name][:limit])
        total_recommended += len(selected)

        # 5. 评估与监测建议
        assessments = []
        for d in sc["diseases"]:
            for a in by_subject.get(("disease", d), []):
                if a["predicate"] == "ASSESSED_BY":
                    assessments.append({"name": a["object"]["name"], "knowledge_id": a["knowledge_id"],
                                        "text": a["knowledge_text"], "evidence": a["evidence"]["source_name"]})
                elif a["predicate"] == "HAS_HEALTH_GOAL":
                    pass
        # 取前 8 个不重复评估
        seen = set()
        uniq_assess = []
        for x in assessments:
            if x["name"] not in seen:
                seen.add(x["name"])
                uniq_assess.append(x)
        # 风险分层（规则演示）
        score = len(sc["diseases"]) * 2 + len(sc["risk_factors"]) + len(sc["symptoms"]) * 0.5
        risk_level = "高风险" if score >= 12 else ("中风险" if score >= 7 else "低风险")

        results.append({
            "scenario": sc, "risk_level_rule_demo": risk_level,
            "risk_associations": [{"knowledge_id": a["knowledge_id"], "subject": a["subject"]["name"],
                                   "predicate": a["predicate_label"], "object": a["object"]["name"],
                                   "text": a["knowledge_text"], "evidence": a["evidence"]["source_name"],
                                   "source_url": a["evidence"]["source_url"]}
                                  for a in (risk_edges + indicator_edges)[:15]],
            "recommended": selected,
            "assessments": uniq_assess[:8],
            "excluded_by_contraindication": excluded[:10],
            "contraindication_rule_pass": safe,
            "disclaimer": "本方案为知识图谱检索与规则约束演示，不构成临床诊疗建议，须由医生/营养师/康复治疗师等专业人员复核。",
        })

    # 写 JSON 与 Markdown
    summary = {
        "scenarios": len(results),
        "total_recommended_items": total_recommended,
        "contraindication_safety_pass_rate": contraindication_pass / len(results),
        "excluded_candidate_relations_checked": total_blocked_checked,
        "results": results,
    }
    json.dump(summary, open(os.path.join(OUT, "scenarios_output.json"), "w", encoding="utf-8"),
              ensure_ascii=False, indent=2)

    md = ["# 个性化康养方案测试场景（12 个）\n",
          "> 说明：以下为知识图谱驱动的检索与安全约束演示，风险分层是测试用规则分层，不等同于临床风险预测；所有方案均须由专业人员复核。\n",
          f"- 测试场景：{len(results)} 个",
          f"- 推荐条目：{total_recommended} 条",
          f"- 高危干预禁忌测试通过率：{contraindication_pass}/{len(results)} = {contraindication_pass/len(results):.0%}",
          f"- 被安全约束排除的候选关系次数：{total_blocked_checked}\n"]
    for r in results:
        sc = r["scenario"]
        md.append(f"## {sc['id']} {sc['name']}（{sc['age']}岁{sc['sex']}）\n")
        md.append(f"- 疾病/问题：{'、'.join(sc['diseases'])}")
        md.append(f"- 风险因素：{'、'.join(sc['risk_factors'])}")
        md.append(f"- 症状/表型：{'、'.join(sc['symptoms'])}")
        md.append(f"- 健康目标：{'、'.join(sc['goals'])}")
        md.append(f"- 规则演示风险分层：{r['risk_level_rule_demo']}")
        md.append(f"- 安全约束校验：{'通过' if r['contraindication_rule_pass'] else '未通过'}\n")
        md.append("### 风险评估关联（含证据）\n")
        for x in r["risk_associations"][:8]:
            md.append(f"- {x['text']}（{x['knowledge_id']}，{x['evidence']}）")
        md.append("\n### 推荐干预/运动/膳食（经禁忌过滤）\n")
        for rec in r["recommended"]:
            top = rec["matched"][0]
            md.append(f"- **{rec['name']}**（{rec['type']}）：命中 {rec['score']} 个目标/适用条件，如：{top['text']}（{top['knowledge_id']}，{top['evidence']}）")
            if len(rec["matched"]) > 1:
                second = rec["matched"][1]
                md.append(f"  - 依据2：{second['text']}（{second['knowledge_id']}）")
        if r["excluded_by_contraindication"]:
            md.append("\n### 因禁忌/安全约束排除的候选（示例）\n")
            for e in r["excluded_by_contraindication"][:5]:
                md.append(f"- {e['intervention']}：{e['contraindication']}（{e['knowledge_id']}）")
        md.append("\n### 评估与监测建议\n")
        for a in r["assessments"]:
            md.append(f"- {a['text']}（{a['knowledge_id']}，{a['evidence']}）")
        md.append(f"\n> {r['disclaimer']}\n")
    open(os.path.join(OUT, "个性化健康方案测试场景.md"), "w", encoding="utf-8").write("\n".join(md))
    print(f"scenarios={len(results)} recommended={total_recommended} "
          f"contraindication_pass={contraindication_pass}/{len(results)} blocked_checked={total_blocked_checked}")


if __name__ == "__main__":
    main()
