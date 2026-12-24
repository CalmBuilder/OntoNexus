# -*- coding: utf-8 -*-
"""把已验证的问答/搜索结果整理成页面截图演示数据集（JSON + Markdown）。"""
import json
import os
import re

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEMO = os.path.join(ROOT, "demo")
PUBLIC_BASE = os.environ.get("ONTONEXUS_PUBLIC_BASE", "http://192.168.124.229:1516")
LOGIN = {"email": "admin@kangyang.local", "password": "kangyang12345"}
MODELS = {
    "chat": "deepseek-v4.1-flash-1214",
    "embedding": "text-embedding-v4",
    "embedding_dim": 1024,
    "provider": "阿里云百炼 OpenAI 兼容端点",
}
KB_IDS = {
    "康养轻量级知识图谱": "01a27a6c-ac4c-74d0-b596-b364904a9729",
    "国家卫健委2026老年健康标准图谱": "01a27c72-d382-7ed3-a2a2-9330a6b91ee9",
}
CAVEAT = ("所有知识原子 review_status=pending，尚未完成人工医学/营养/康复审核；"
          "页面回答与检索结果仅作为知识图谱演示与复核线索，不能直接作为临床诊疗或个人健康处方。")


def knowledge_ids(text):
    seen = []
    for m in re.findall(r"KY-[A-Z]+-\d+", text or ""):
        if m not in seen:
            seen.append(m)
    return seen


def main():
    qa = json.load(open(os.path.join(DEMO, "qa_validation.json"), encoding="utf-8"))
    sr = json.load(open(os.path.join(DEMO, "search_validation.json"), encoding="utf-8"))

    qa_cases = []
    for c in qa["cases"]:
        combined = c["answer"] + "\n" + "\n".join(s.get("excerpt", "") for s in c.get("sources", [])[:10])
        qa_cases.append({
            "id": c["id"],
            "knowledge_base": c["kb"],
            "kb_id": c["kb_id"],
            "question": c["question"],
            "page_action": "登录后进入知识库 → 问答（Chat）→ 新建会话 → 粘贴问题并发送",
            "question_url": f"{PUBLIC_BASE}/kb/{c['kb_id']}/chat",
            "conversation_id": c.get("conversation_id"),
            "conversation_url": c.get("conversation_url"),
            "verified": bool(c["passed"]),
            "validation": {
                "done": c.get("done"),
                "error": c.get("error"),
                "elapsed_sec": c.get("elapsed_sec"),
                "keyword_groups": c.get("groups"),
                "sources_count": len(c.get("sources", [])),
                "tool_steps": [
                    {"kind": s.get("kind"), "label": s.get("label"), "status": s.get("status"),
                     "detail": s.get("detail")}
                    for s in c.get("steps", [])
                ],
                "knowledge_ids_in_answer": knowledge_ids(c["answer"]),
                "knowledge_ids_in_sources": knowledge_ids(combined)[:30],
            },
            "answer": c["answer"],
            "sources": c.get("sources", []),
        })

    search_cases = []
    for c in sr["cases"]:
        hits = c.get("hits", [])
        search_cases.append({
            "id": c["id"],
            "knowledge_base": c["kb"],
            "kb_id": c["kb_id"],
            "query": c["query"],
            "page_action": "登录后进入知识库 → 搜索（Search）→ 输入检索词回车 → 截图结果与来源片段",
            "search_url": c["search_url"],
            "verified": bool(c["passed"]),
            "vector_used": c.get("vector_used"),
            "top_hits": [
                {"rank": i + 1, "filename": h.get("filename"), "score": h.get("score"),
                 "bm25_rank": h.get("bm25_rank"), "vector_rank": h.get("vector_rank"),
                 "text": h.get("text")}
                for i, h in enumerate(hits[:5])
            ],
        })

    qa_out = {
        "title": "康养知识图谱页面问答演示数据集（基于图谱问数）",
        "generated_at": "2026-12-16",
        "public_base": PUBLIC_BASE,
        "login": LOGIN,
        "models": MODELS,
        "knowledge_bases": KB_IDS,
        "review_status": "pending",
        "caveat": CAVEAT,
        "summary": {
            "total": len(qa_cases),
            "passed": sum(1 for x in qa_cases if x["verified"]),
            "main_kb": sum(1 for x in qa_cases if x["knowledge_base"] == "康养轻量级知识图谱"),
            "nhc_kb": sum(1 for x in qa_cases if x["knowledge_base"] == "国家卫健委2026老年健康标准图谱"),
        },
        "cases": qa_cases,
    }
    json.dump(qa_out, open(os.path.join(DEMO, "qa_cases.json"), "w", encoding="utf-8"),
              ensure_ascii=False, indent=2)

    sr_out = {
        "title": "康养知识图谱页面搜索演示数据集（混合检索：BM25 + 向量）",
        "generated_at": "2026-12-16",
        "public_base": PUBLIC_BASE,
        "login": LOGIN,
        "models": MODELS,
        "knowledge_bases": KB_IDS,
        "review_status": "pending",
        "caveat": CAVEAT,
        "summary": {
            "total": len(search_cases),
            "passed": sum(1 for x in search_cases if x["verified"]),
            "main_kb": sum(1 for x in search_cases if x["knowledge_base"] == "康养轻量级知识图谱"),
            "nhc_kb": sum(1 for x in search_cases if x["knowledge_base"] == "国家卫健委2026老年健康标准图谱"),
        },
        "cases": search_cases,
    }
    json.dump(sr_out, open(os.path.join(DEMO, "search_cases.json"), "w", encoding="utf-8"),
              ensure_ascii=False, indent=2)

    # Markdown: QA
    lines = [
        "# 页面问答演示数据集（基于图谱问数）",
        "",
        f"- 验证时间：2026-12-16；公开访问：{PUBLIC_BASE}",
        f"- 登录账号：`{LOGIN['email']}` / `{LOGIN['password']}`",
        f"- 对话模型：`{MODELS['chat']}`；向量模型：`{MODELS['embedding']}`（{MODELS['embedding_dim']} 维）",
        f"- 验证结果：**{qa_out['summary']['passed']}/{qa_out['summary']['total']} 通过**"
        f"（主图谱 {qa_out['summary']['main_kb']} 条，标准图谱 {qa_out['summary']['nhc_kb']} 条）",
        f"- 说明：{CAVEAT}",
        "",
        "## 页面操作与截图路径",
        "",
        "1. 浏览器打开 `" + PUBLIC_BASE + "/login`，使用上方账号登录。",
        "2. 在左侧/顶部选择知识库：「康养轻量级知识图谱」或「国家卫健委2026老年健康标准图谱」。",
        "3. 进入「问答 / Chat」页面，点击新建会话，复制下方「提问」发送。",
        "4. 等待流式回答完成，页面会显示工具调用步骤、回答正文与引用来源；直接截图。",
        "5. 也可以直接打开每条用例附带的 `conversation_url` 回放同一已验证会话。",
        "",
    ]
    for c in qa_cases:
        lines += [
            f"## {c['id']} · {c['question']}",
            "",
            f"- 知识库：**{c['knowledge_base']}**",
            f"- 页面入口：`{c['question_url']}`",
            f"- 已验证会话：`{c['conversation_url']}`",
            f"- 验证状态：{'✅ PASS' if c['verified'] else '❌ FAIL'}；耗时 {c['validation']['elapsed_sec']} 秒；"
            f"工具步骤 {len(c['validation']['tool_steps'])} 个；引用来源 {c['validation']['sources_count']} 条",
            f"- 命中知识编号（答案）：{', '.join(c['validation']['knowledge_ids_in_answer'][:12]) or '见回答引用'}",
            "",
            "**提问（可直接复制到页面问答框）**",
            "",
            "> " + c["question"],
            "",
            "**回答摘要（完整回答见 qa_cases.json）**",
            "",
            "```text",
            c["answer"][:700].replace("\r", ""),
            "```",
            "",
        ]
    open(os.path.join(DEMO, "qa_cases.md"), "w", encoding="utf-8").write("\n".join(lines))

    # Markdown: Search
    lines = [
        "# 页面搜索演示数据集（BM25 + 向量混合检索）",
        "",
        f"- 验证时间：2026-12-16；公开访问：{PUBLIC_BASE}",
        f"- 登录账号：`{LOGIN['email']}` / `{LOGIN['password']}`",
        f"- 验证结果：**{sr_out['summary']['passed']}/{sr_out['summary']['total']} 通过**"
        f"（主图谱 {sr_out['summary']['main_kb']} 条，标准图谱 {sr_out['summary']['nhc_kb']} 条）；全部用例 `vector_used=true`",
        f"- 说明：{CAVEAT}",
        "",
        "## 页面操作与截图路径",
        "",
        "1. 登录后进入对应知识库，点击「搜索 / Search」。",
        "2. 复制下方「搜索词」输入回车（也可直接打开该条 `search_url`，查询词已写入 URL）。",
        "3. 页面展示命中文件、可读知识段落以及 BM25/向量排名；在向量可用时结果页会同时使用语义检索。",
        "4. 直接截图搜索结果页。",
        "",
        "## 搜索词速查表",
        "",
        "| ID | 知识库 | 搜索词 | 入口 | Top1 命中文件 |",
        "|---|---|---|---|---|",
    ]
    for c in search_cases:
        top = c["top_hits"][0]["filename"] if c["top_hits"] else "-"
        lines.append(f"| {c['id']} | {c['knowledge_base']} | {c['query']} | `{c['search_url']}` | {top} |")
    lines += [""]
    for c in search_cases:
        lines += [
            f"## {c['id']} · {c['query']}",
            "",
            f"- 知识库：**{c['knowledge_base']}**",
            f"- 搜索 URL（可直接打开截图）：`{c['search_url']}`",
            f"- 验证状态：{'✅ PASS' if c['verified'] else '❌ FAIL'}；vector_used={str(c['vector_used']).lower()}",
            "",
        ]
        for h in c["top_hits"][:3]:
            snippet = (h.get("text") or "").replace("\n", " ")[:220]
            lines.append(f"{h['rank']}. `{h['filename']}`（score={h['score']:.4f}，BM25 #{h['bm25_rank']}，向量 #{h['vector_rank']}）— {snippet}")
        lines.append("")
    open(os.path.join(DEMO, "search_cases.md"), "w", encoding="utf-8").write("\n".join(lines))
    print(f"wrote qa_cases.json/md ({len(qa_cases)} cases, {qa_out['summary']['passed']} passed)")
    print(f"wrote search_cases.json/md ({len(search_cases)} cases, {sr_out['summary']['passed']} passed)")


if __name__ == "__main__":
    main()
