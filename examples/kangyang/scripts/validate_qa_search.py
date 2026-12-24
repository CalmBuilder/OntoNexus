# -*- coding: utf-8 -*-
"""验证页面问答（基于图谱工具）与搜索，并生成可截图演示数据集。"""
import json
import os
import sys
import time
from urllib.parse import quote

import requests

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASE = os.environ.get("ONTONEXUS_BASE", "http://127.0.0.1:1516")
PUBLIC_BASE = os.environ.get("ONTONEXUS_PUBLIC_BASE", "http://192.168.124.229:1516")
EMAIL = "admin@kangyang.local"
PASSWORD = "kangyang12345"
DEMO_DIR = os.path.join(ROOT, "demo")
os.makedirs(DEMO_DIR, exist_ok=True)

MAIN = "康养轻量级知识图谱"
NHC = "国家卫健委2026老年健康标准图谱"

QA_CASES = [
    {"id": "M-QA-01", "kb": MAIN, "question": "高盐饮食对高血压有什么影响？请给出证据来源。",
     "groups": [["高血压"], ["高盐", "盐"]]},
    {"id": "M-QA-02", "kb": MAIN, "question": "维生素B12缺乏会增加哪些健康风险？哪些人群应关注维生素B12补充？",
     "groups": [["B12"], ["贫血", "记忆", "认知", "感觉", "神经"]]},
    {"id": "M-QA-03", "kb": MAIN, "question": "老年综合评估主要用于评估哪些老年健康问题？适用于哪些人群？",
     "groups": [["老年综合评估"], ["衰弱", "肌少症", "跌倒", "营养不良", "认知", "失能", "生活质量"]]},
    {"id": "M-QA-04", "kb": MAIN, "question": "哪些运动干预有助于降低老年人跌倒风险？",
     "groups": [["跌倒"], ["平衡", "太极", "肌力", "步态", "运动"]]},
    {"id": "M-QA-05", "kb": MAIN, "question": "2型糖尿病合并周围神经病变的老年人，应重点做哪些评估和足部护理？",
     "groups": [["糖尿病"], ["足部", "足", "神经", "血糖"]]},
    {"id": "M-QA-06", "kb": MAIN, "question": "老年抑郁症可以采取哪些非药物干预？社会支持有什么作用？",
     "groups": [["抑郁"], ["心理", "社会支持", "运动", "认知行为", "社会参与"]]},
    {"id": "M-QA-07", "kb": MAIN, "question": "心力衰竭老年人在饮食和饮水方面有哪些注意事项？",
     "groups": [["心力衰竭", "心衰"], ["限盐", "限水", "液体", "钠", "饮水"]]},
    {"id": "M-QA-08", "kb": MAIN, "question": "吞咽障碍老年人如何预防误吸？有哪些食物性状和进食体位管理措施？",
     "groups": [["吞咽"], ["误吸", "呛咳", "性状", "增稠", "体位"]]},
    {"id": "M-QA-09", "kb": MAIN, "question": "老年便秘有哪些非药物管理措施？膳食纤维摄入不足与哪些健康问题相关？",
     "groups": [["便秘", "排便"], ["膳食纤维", "饮水", "运动", "排便"]]},
    {"id": "M-QA-10", "kb": MAIN, "question": "谵妄的常见风险因素和预防措施有哪些？",
     "groups": [["谵妄"], ["高龄", "感染", "脱水", "多重用药", "睡眠", "定向", "预防"]]},
    {"id": "M-QA-11", "kb": MAIN, "question": "叶酸和维生素C分别与贫血、脑卒中有什么关系？",
     "groups": [["叶酸"], ["贫血", "脑卒中"], ["维生素C", "维C"]]},
    {"id": "M-QA-12", "kb": MAIN, "question": "高血压合并骨关节炎的老年人在运动和饮食上应如何兼顾？",
     "groups": [["高血压"], ["骨关节炎", "关节"], ["运动", "饮食"]]},
    {"id": "M-QA-13", "kb": MAIN, "question": "慢阻肺老年人可以接种哪些疫苗？有什么作用？",
     "groups": [["慢阻肺", "慢性阻塞性肺疾病"], ["流感", "肺炎", "带状疱疹", "疫苗"]]},
    {"id": "M-QA-14", "kb": MAIN, "question": "慢性肾脏病老年人为什么要优质低蛋白饮食？哪些营养素需要限制？",
     "groups": [["慢性肾脏病", "肾病"], ["蛋白"], ["钾", "磷", "钠", "液体"]]},
    {"id": "M-QA-15", "kb": MAIN,
     "question": "知识图谱里启用了哪些基于规则的推理？请以「记忆力下降」为例，说明由规则推导出了什么关系、依据是什么。",
     "groups": [["记忆力下降"], ["精神功能异常"], ["传递", "transitive"], ["规则", "推导"]]},
    {"id": "M-QA-16", "kb": MAIN,
     "question": "知识图谱里配置了哪些业务规则？请说明每条规则的触发条件和结论。",
     "groups": [["高钾食物提示"], ["高钠食物提示"], ["高蛋白食物标识"], ["高膳食纤维食物标识"], ["高钙食物标识"], ["mg/100g"], ["g/100g"]]},
    {"id": "M-QA-17", "kb": MAIN,
     "question": "按业务规则，帕玛森干酪会得到哪些规则结论？请列出规则名称、结论和触发依据。",
     "groups": [["帕玛森干酪"], ["高钠食物提示"], ["高蛋白食物标识"], ["高钙食物标识"], ["1750"], ["29.6"], ["884"]]},
    {"id": "N-QA-01", "kb": NHC, "question": "WS/T 875-2026 老年人认知障碍预防干预技术标准规定了哪些评估方法和干预措施？",
     "groups": [["WS/T 875", "875"], ["认知"], ["评估", "筛查", "干预", "训练"]]},
    {"id": "N-QA-02", "kb": NHC, "question": "WS/T 887-2026 社区老年人跌倒预防控制技术标准规定了哪些服务项目和适用机构？",
     "groups": [["跌倒"], ["服务"], ["机构", "社区"]]},
    {"id": "N-QA-03", "kb": NHC, "question": "WS/T 888-2026 医疗机构老年综合评估技术操作标准对评估室、人员和质量管理提出了哪些要求？",
     "groups": [["WS/T 888", "888"], ["老年综合评估"], ["评估室", "人员", "质量管理", "制度"]]},
    {"id": "N-QA-04", "kb": NHC, "question": "WS/T 876-2026 医养结合健康管理服务标准适用于哪些机构和人群？提供哪些服务项目？",
     "groups": [["WS/T 876", "876"], ["医养结合"], ["机构", "人群"], ["服务"]]},
]

SEARCH_CASES = [
    {"id": "S-01", "kb": MAIN, "query": "高盐饮食与高血压", "groups": [["高盐"], ["高血压"]]},
    {"id": "S-02", "kb": MAIN, "query": "维生素B12缺乏 贫血 认知障碍", "groups": [["维生素B12"], ["贫血", "认知"]]},
    {"id": "S-03", "kb": MAIN, "query": "叶酸 同型半胱氨酸 脑卒中", "groups": [["叶酸"], ["脑卒中", "同型半胱氨酸"]]},
    {"id": "S-04", "kb": MAIN, "query": "维生素C 缺铁性贫血 伤口愈合", "groups": [["维生素C"], ["贫血", "伤口"]]},
    {"id": "S-05", "kb": MAIN, "query": "老年综合评估 衰弱 肌少症", "groups": [["老年综合评估"]]},
    {"id": "S-06", "kb": MAIN, "query": "跌倒 平衡训练 太极拳", "groups": [["跌倒"], ["平衡", "太极"]]},
    {"id": "S-07", "kb": MAIN, "query": "骨质疏松 钙 维生素D 髋部骨折", "groups": [["骨质疏松"], ["钙", "维生素D"]]},
    {"id": "S-08", "kb": MAIN, "query": "吞咽障碍 误吸 食物性状", "groups": [["吞咽"], ["误吸", "食物性状"]]},
    {"id": "S-09", "kb": MAIN, "query": "糖尿病足 足部护理 周围神经病变", "groups": [["糖尿病足"], ["足部"]]},
    {"id": "S-10", "kb": MAIN, "query": "失眠 CBT-I 睡眠卫生", "groups": [["失眠", "睡眠"]]},
    {"id": "S-11", "kb": MAIN, "query": "多重用药 用药审查 跌倒", "groups": [["多重用药"], ["用药审查", "跌倒"]]},
    {"id": "S-12", "kb": MAIN, "query": "便秘 膳食纤维 排便功能", "groups": [["便秘"], ["膳食纤维"]]},
    {"id": "S-13", "kb": MAIN, "query": "老年抑郁症 社会支持 心理治疗", "groups": [["抑郁"], ["社会支持", "心理"]]},
    {"id": "S-14", "kb": MAIN, "query": "慢阻肺 肺康复 疫苗接种", "groups": [["慢阻肺", "慢性阻塞性肺"], ["肺康复", "疫苗"]]},
    {"id": "S-15", "kb": NHC, "query": "认知障碍 筛查 干预 WS/T 875", "groups": [["认知障碍"], ["875"]]},
    {"id": "S-16", "kb": NHC, "query": "医养结合 健康教育 合理用药", "groups": [["医养结合"], ["健康教育", "合理用药"]]},
    {"id": "S-17", "kb": NHC, "query": "社区老年人 跌倒预防 居家环境", "groups": [["跌倒"], ["居家环境", "社区"]]},
    {"id": "S-18", "kb": NHC, "query": "老年综合评估 评估室 管理要求", "groups": [["老年综合评估"], ["评估室", "管理要求"]]},
]


def login():
    s = requests.Session()
    r = s.post(BASE + "/api/v1/auth/login", json={"email": EMAIL, "password": PASSWORD}, timeout=30)
    r.raise_for_status()
    ws = s.get(BASE + "/api/v1/workspaces", timeout=30).json()[0]["id"]
    kbs = {k["name"]: k["id"] for k in s.get(BASE + f"/api/v1/workspaces/{ws}/kbs", timeout=30).json()}
    return s, ws, kbs


def chat_once(s, kb_id, question, timeout=420):
    result = {"conversation_id": None, "answer": "", "steps": [], "sources": [],
              "error": None, "done": False, "events": []}
    with s.post(BASE + f"/api/v1/kbs/{kb_id}/chat", json={"message": question}, stream=True, timeout=timeout) as r:
        if not r.ok:
            try:
                err = r.json()
            except Exception:
                err = {"error": r.text[:500]}
            result["error"] = str(err)[:800]
            return result
        event = None
        data_lines = []

        def dispatch(ev, payload):
            if ev == "conversation":
                try:
                    f = json.loads(payload)
                    result["conversation_id"] = f.get("id")
                except Exception:
                    pass
            elif ev == "delta":
                try:
                    result["answer"] += json.loads(payload).get("text", "")
                except Exception:
                    pass
            elif ev == "sources":
                try:
                    result["sources"] = json.loads(payload)
                except Exception:
                    pass
            elif ev == "step":
                try:
                    result["steps"].append(json.loads(payload))
                except Exception:
                    pass
            elif ev == "done":
                result["done"] = True
            elif ev == "error":
                result["error"] = payload[:1200]
            if ev in ("conversation", "sources", "step", "error", "done"):
                result["events"].append(ev)

        for raw_bytes in r.iter_lines(decode_unicode=False):
            if raw_bytes is None:
                continue
            raw = raw_bytes.decode("utf-8", errors="replace").rstrip("\r")
            if raw == "":
                if event and data_lines:
                    dispatch(event, "\n".join(data_lines))
                event = None
                data_lines = []
                if result["done"] or result["error"]:
                    break
            elif raw.startswith("event:"):
                event = raw[6:].strip()
            elif raw.startswith("data:"):
                data_lines.append(raw[5:].strip())
        if event and data_lines and not (result["done"] or result["error"]):
            dispatch(event, "\n".join(data_lines))
    return result


def groups_match(text, groups):
    text = text or ""
    for choices in groups:
        if not any(c in text for c in choices):
            return False
    return True


def main():
    only = sys.argv[1] if len(sys.argv) > 1 else None
    s, ws, kbs = login()
    qa_path = os.path.join(DEMO_DIR, "qa_validation.json")
    qa_results = json.load(open(qa_path, encoding="utf-8")) if os.path.exists(qa_path) else {"cases": []}
    by_id = {x["id"]: x for x in qa_results["cases"]}

    if only in (None, "qa"):
        print("validating QA cases...", flush=True)
        for case in QA_CASES:
            prev = by_id.get(case["id"])
            if prev and prev.get("passed"):
                print("skip", case["id"], flush=True)
                continue
            kb_id = kbs[case["kb"]]
            t0 = time.time()
            print("asking", case["id"], case["question"], flush=True)
            res = chat_once(s, kb_id, case["question"])
            answer = res["answer"].strip()
            passed = bool(res["done"] and not res["error"] and answer and groups_match(answer, case["groups"]))
            conv = res["conversation_id"]
            item = {
                "id": case["id"], "kb": case["kb"], "kb_id": kb_id,
                "question": case["question"], "groups": case["groups"],
                "answer": answer, "sources": res["sources"], "steps": res["steps"],
                "conversation_id": conv,
                "conversation_url": f"{PUBLIC_BASE}/kb/{kb_id}/chat/{conv}" if conv else None,
                "error": res["error"], "done": res["done"], "elapsed_sec": round(time.time() - t0, 1),
                "passed": passed,
            }
            by_id[case["id"]] = item
            qa_results = {"cases": [by_id[k] for k in [c["id"] for c in QA_CASES] if k in by_id]}
            json.dump(qa_results, open(qa_path, "w", encoding="utf-8"), ensure_ascii=False, indent=2)
            print(f"  -> {case['id']} passed={passed} done={res['done']} error={str(res['error'])[:160]} "
                  f"answer_len={len(answer)} sources={len(res['sources'])} elapsed={item['elapsed_sec']}s", flush=True)
            if not passed:
                print("  answer head:", answer[:400].replace("\n", " "), flush=True)

    if only in (None, "search"):
        print("validating search cases...", flush=True)
        search_results = []
        for case in SEARCH_CASES:
            kb_id = kbs[case["kb"]]
            r = s.post(BASE + f"/api/v1/kbs/{kb_id}/search",
                       json={"q": case["query"], "top_k": 5}, timeout=120)
            data = r.json() if r.ok else {}
            hits = data.get("results", [])
            combined = "\n".join(h.get("text", "") for h in hits)
            readable = any((h.get("filename") or "").startswith(("康养知识文档", "卫健委标准文档")) for h in hits)
            passed = bool(r.ok and hits and groups_match(combined, case["groups"]) and readable and data.get("vector_used"))
            item = {
                "id": case["id"], "kb": case["kb"], "kb_id": kb_id, "query": case["query"],
                "search_url": f"{PUBLIC_BASE}/kb/{kb_id}/search?q={quote(case['query'])}",
                "vector_used": data.get("vector_used"),
                "hits": [{"filename": h.get("filename"), "seq": h.get("seq"),
                          "score": h.get("score"), "bm25_rank": h.get("bm25_rank"),
                          "vector_rank": h.get("vector_rank"), "text": h.get("text")}
                         for h in hits[:5]],
                "passed": passed,
            }
            search_results.append(item)
            print(f"  {case['id']} {case['query']} -> passed={passed} hits={len(hits)} "
                  f"vector={data.get('vector_used')} top={hits[0].get('filename') if hits else None}", flush=True)
        json.dump({"cases": search_results}, open(os.path.join(DEMO_DIR, "search_validation.json"), "w", encoding="utf-8"),
                  ensure_ascii=False, indent=2)
    print("done")


if __name__ == "__main__":
    main()
