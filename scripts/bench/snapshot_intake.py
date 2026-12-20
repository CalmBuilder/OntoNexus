"""Offline candidate workbook from a trusted full ready snapshot. No patient import."""
import argparse
import json
import re
from collections import Counter
from datetime import date, datetime
from decimal import Decimal
from pathlib import Path

import profile_intake as base
from profile_intake import check_hash, check_id, day, digest, require

HEAD = {
    "范围": base.HEADERS["范围"] + ("计划执行时间 ISO 含时区",),
    "字段映射": ("谓词 UUID", "字段", "类型", "目标单位", "映射来源集合摘要", "状态", "目标读数（文本）", "来源 SHA-256", "行号"),
    "候选核查": ("候选 UUID", "核查 UUID", "版本 SHA-256", "角色", "范围", "谓词 UUID 列表", "动作", "生效", "失效", "预期原因"),
    "独立预期": ("候选 UUID", "业务分类", "流程状态", "依据 SHA-256", "标定人 UUID", "标定日期"),
    "准备清单": base.HEADERS["准备清单"],
}
REASONS = ("future", "expired", "outside", "exception", "missing", "hold", "review")
CHECKS = base.CHECKS + ("已独立核对待复核、每项预期原因及执行时间",)


def sha(obj):
    return digest(json.dumps(obj, ensure_ascii=False, sort_keys=True, allow_nan=False,
                             separators=(",", ":")).encode())


def instant(value):
    t = datetime.fromisoformat(value.replace("Z", "+00:00"))
    require(t.utcoffset() is not None, "时间必须包含时区")
    return t


def plan(s):
    m = s["manifest"]
    ctx, policy = m["context"], m["policy"]
    d = policy["decision"]
    require(s["status"] == "ready" and m["schema"] == "knowledge.ready.v1"
            and s["kb_id"] == m["kb_id"] and sha(m) == s["snapshot_sha256"]
            and ctx["scope"].startswith("virtual:") and not m["warnings"]
            and d["schema"] == "candidates.v1", "需要无警告的已发布虚拟候选快照，摘要必须一致")
    for key in ("kb_id", "id"):
        check_id(s[key], key, True)
    units, roles = d["units"], d["effects"]
    require(0 < len(units) <= 64, "字段数量不支持")
    fields, rules = {}, {}
    support = m["support"]
    require(set(policy["required"]) == set(support), "必查项与快照不一致")
    for i in m["items"]:
        h, t = i["target_sha256"], i["target"]
        if i["state"] != "approved":
            continue
        if t["kind"] == "attribute_fact" and t["predicate"] in units:
            p = t["predicate"]
            if h not in support.get("attribute_fact:" + t["fact"], []):
                continue
            check_id(p, "谓词", True)
            descriptor = (t["predicate_key"], t["datatype"], units[p])
            require(base.key(descriptor[0]) and base.key(units[p]) and
                    t["unit"] == units[p] and
                    descriptor[1] == ("text" if units[p] in m.get("vocabulary", {}) else
                                      {"bool": "bool", "state_v1": "text"}.get(units[p], "number")), "字段类型或单位不支持")
            previous, sources = fields.setdefault(p, (descriptor, set()))
            require(previous == descriptor, "字段定义冲突")
            sources.add(h)
        elif t["kind"] == "rule" and h in roles:
            check_id(t["rule"], "规则", True)
            require(support.get("rule:" + t["rule"]) == [h] and h not in rules
                    and roles[h] in ("support", "review", "prohibit"), "规则版本或角色不符")
            definition = t["definition"]
            ids = [c["predicate_id"] for c in definition["conditions"]]
            require(ids and set(ids) <= units.keys(), "规则字段未冻结")
            value = definition["conclude_value"]
            meta = None
            if isinstance(value, str) and value.startswith("review-only.v1:"):
                meta = json.loads(value.split(":", 1)[1])
                require(instant(meta["from"]) < instant(meta["until"])
                        and base.key(meta["rule"]["action"]), "动作或有效期无效")
            require(bool(meta) == bool(t.get("prepared_rule_sha256")), "预置规则元数据不一致")
            rules[h] = (t["rule"], ids, meta)
    require({p for _, ids, _ in rules.values() for p in ids} == units.keys(), "存在未使用字段")
    require(fields.keys() == units.keys() and rules.keys() == roles.keys()
            and len({a[0] for a, _ in fields.values()}) == len(fields), "字段或规则缺失、重复")
    links, shared = d.get("constraints", {}), set(d.get("global", []))
    subjects = {h for h in roles if roles[h] == "support"}
    guards = roles.keys() - subjects
    require(subjects and links.keys() == subjects and shared <= guards, "候选或限制关系无效")
    checks = {}
    for h in sorted(subjects):
        bound = links.get(h, [])
        require(shared <= set(bound) <= guards and len(set(bound)) == len(bound), "限制项不完整")
        for k in [h] + sorted(bound):
            rule, ids, meta = rules[k]
            checks[rules[h][0], rule] = (k, roles[k], "全局" if k in shared else "局部", ids, meta)
    require({v[0] for v in checks.values()} == roles.keys(), "存在未关联的核查项")
    return fields, checks


def template(s, demo=False):
    fields, checks = plan(s)
    book = base.Workbook()
    book.remove(book.active)
    for name, columns in HEAD.items():
        book.create_sheet(name).append(columns)
    ctx = s["manifest"]["context"]
    book["范围"].append([base.DEMO if demo else base.REAL, None, s["kb_id"], ctx["scope"][8:],
                       ctx["purpose"], None, None, None, s["id"], s["snapshot_sha256"], None])
    for p, (desc, sources) in sorted(fields.items()):
        book["字段映射"].append([p, *desc, sha(sorted(sources))])
    for (subject, rule), (h, role, scope, ids, meta) in checks.items():
        extra = [meta["rule"]["action"], meta["from"], meta["until"]] if meta else [None]*3
        book["候选核查"].append([subject, rule, h, role, scope, ",".join(ids), *extra])
        if role == "support":
            book["独立预期"].append([subject])
    for label in CHECKS:
        book["准备清单"].append([label, "待核对"])
    for page in book:
        page.freeze_panes = "B2"
        for c in page[1]:
            c.fill = base.PatternFill("solid", fgColor="155568")
            c.font = base.Font(color="FFFFFF", bold=True)
            page.column_dimensions[c.column_letter].width = 29
        for row in page.iter_rows(min_row=2):
            for c in row:
                c.number_format = "@"
                if c.value is None or c.value == "待核对":
                    c.fill = base.PatternFill("solid", fgColor="FFF3CC")
                require(c.data_type != "f", "禁止公式")
    for name, col, options in [
        ("字段映射", "F", ["已提供", "缺失"]), ("候选核查", "J", [*REASONS, "hit", "not_triggered"]),
        ("独立预期", "B", base.OUTCOMES), ("独立预期", "C", ["待复核", "已分类"]),
        ("准备清单", "B", ["待核对", "已核对"]),
    ]:
        dv = base.DataValidation(type="list", formula1='"' + ",".join(options) + '"')
        book[name].add_data_validation(dv)
        dv.add(f"{col}2:{col}{book[name].max_row}")
    return book


def reading(kind, status, value, choices=("idle", "running", "fault")):
    if status == "缺失":
        require(value is None, "缺失不能填值")
        return None
    require(status == "已提供" and isinstance(value, str), "读数应使用文本")
    if kind == "bool":
        require(value in ("true", "false"), "布尔值只接受 true、false")
        return value == "true"
    if kind == "text":
        require(value in choices, "枚举值不符")
        return value
    require(re.fullmatch(r"(0|[1-9][0-9]*)(\.[0-9]+)?", value)
            and len(value.replace(".", "")) <= 15, "数值格式或精度不符")
    return json.loads(value)


def validate(s, book, demo=False):
    frozen = template(s, demo)
    base.check_layout(book, HEAD, lambda n: frozen[n].max_row)
    for page in book:
        expected = frozen[page.title]
        require(page.max_row == expected.max_row, "不得增删行")
        for row in expected:
            for c in row:
                if c.value is not None and (page.title != "准备清单" or c.column == 1):
                    require(page[c.coordinate].value == c.value, page.title + " 冻结值已变更")
    def rows(name):
        return list(book[name].values)[1:]

    _, case, _, _, _, grant, start, end, _, _, when = rows("范围")[0]
    check_id(case, "个案", demo)
    check_hash(grant, "授权", demo)
    at = instant(when)
    today = date.today()
    require(day(start, "起日") <= min(today, at.date()) <= max(today, at.date()) <= day(end, "末日"),
            "授权不覆盖核对日和计划运行日")
    require(all(v == "已核对" for _, v in rows("准备清单")), "准备清单未核对")
    values, reasons, expected = {}, {}, {}
    names = {}
    for p, name, kind, unit, _, state, raw, source, line in rows("字段映射"):
        names[p] = name
        check_hash(source, "来源", demo)
        require(re.fullmatch("[1-9][0-9]{0,8}", str(line)), "缺少来源行号")
        choices = s["manifest"].get("vocabulary", {}).get(unit, ("idle", "running", "fault"))
        values[p] = reading(kind, state, raw, choices)
    blocked, gaps, pending = set(), set(), set()
    for subject, rule, _, role, _, keys, action, lo, hi, reason in rows("候选核查"):
        ids = keys.split(",")
        missing = any(values[p] is None for p in ids)
        if action:
            if at < instant(lo):
                required = "future"
            elif at >= instant(hi):
                required = "expired"
            elif any(not names[p].startswith("except_") and values[p] is False for p in ids):
                required = "outside"
            elif any(names[p].startswith("except_") and values[p] is True for p in ids):
                required = "exception"
            elif missing:
                required = "missing"
            else:
                required = "hold" if action == "hold" else "review"
            require(reason == required, "有效期、条件、动作或缺失与预期原因不符")
        else:
            require(reason in ("hit", "not_triggered", "missing") and
                    (reason == "hit" or missing == (reason == "missing")), "普通规则核查原因无效")
        reasons[subject, rule] = reason
        if reason == "hold" or (role == "prohibit" and reason in ("hit", "review")):
            blocked.add(subject)
        elif reason == "missing":
            gaps.add(subject)
        elif action or (role == "review" and reason == "hit"):
            pending.add(subject)
    for subject, outcome, state, evidence, assessor, marked in rows("独立预期"):
        check_hash(evidence, "独立依据", demo)
        check_id(assessor, "标定人", demo)
        require(assessor != case and day(marked, "标定") <= min(today, at.date()), "标定信息无效")
        if state == "待复核":
            require(outcome is None and subject not in blocked | gaps
                    and (subject in pending or reasons[subject, subject] == "not_triggered"),
                    "待复核须单列且有依据")
            expected[subject] = "needs_review"
        else:
            require(state == "已分类" and outcome in base.OUTCOMES, "独立分类无效")
            require((outcome == "排除") == (subject in blocked), "排除与限制依据不符")
            if outcome == "资料不足":
                require(subject in gaps, "缺少资料不足依据")
            if outcome == "允许":
                require(subject not in gaps | pending and reasons[subject, subject] == "hit",
                        "允许缺少支持或仍有限制")
            expected[subject] = base.OUTCOMES[outcome]
    return case, values, reasons, expected


def check_conversion(spec, actual):
    """Check the frozen input key and scale, including the distinction between zero and missing."""
    require(actual.get("source_field", actual["field"]) == spec["source"]
            and actual.get("source_unit") == spec["unit"], "原始字段或单位不符")
    raw, value = actual["source_value"], actual["value"]
    if "choices" in spec:
        require(raw == value and (raw is None or raw in spec["choices"]), "枚举与原始记录不符")
    elif raw is None:
        require(value is None, "缺失读数不能换算为零")
    else:
        require(type(raw) in (int, float) and type(value) in (int, float)
                and spec["target_unit"] == actual["unit"]
                and Decimal(str(raw)) * spec["factor"] == Decimal(str(value)), "换算倍数或结果不符")


def compare(s, result, saved):
    case, values, reasons, expected = result
    specs = {f["target"]: f for f in s["manifest"].get("field_specs", [])}
    fields, checks = plan(s)
    r = saved["report"]
    require(saved["report_sha256"] == sha(r) and r["subject_id"] == case
            and r["snapshot_id"] == s["id"] and r["snapshot_sha256"] == s["snapshot_sha256"]
            and r["kb"] == s["kb_id"] and r["purpose"] == s["manifest"]["context"]["purpose"],
            "报告摘要或范围不符")
    items = r["decision"]["items"]
    require(Counter(i["subject"] for i in items) == Counter(expected.keys()), "候选清单不符")
    seen = set()
    for item in items:
        subject = item["subject"]
        require(not item["capped"] and item["verdict"] == expected[subject], "分类不符或结果截断")
        for c in item["checks"]:
            key = subject, c["rule"]
            h, role, _, ids, meta = checks[key]
            info = c.get("review_only") or {}
            require(key not in seen and c["sha256"] == h and c["role"] == role
                    and info.get("meta") == meta
                    and (info["reason"] if meta else c["status"]) == reasons[key],
                    "核查版本、角色或原因不符")
            if meta:
                evaluated = instant(info["evaluated_at"])
                start, end = instant(meta["from"]), instant(meta["until"])
                require((evaluated < start) == (info["reason"] == "future") and
                        (evaluated >= end) == (info["reason"] == "expired"), "实际执行时间与原因不符")
            seen.add(key)
            require(Counter(ids) == Counter(a["input_id"] for a in c["readings"]), "核查字段不符")
            for a in c["readings"]:
                p = a["input_id"]
                (name, _, unit), sources = fields[p]
                value = values[p]
                if name in specs:
                    check_conversion(specs[name], a)
                require(a["field"] == name and a["unit"] == a["expected_unit"] == unit
                        and sorted(a["mapping_sources"]) == sorted(sources)
                        and a["valid"] is (value is not None)
                        and a["issue"] == ("missing_value" if value is None else None)
                        and a["value"] == value and isinstance(a["value"], bool) == isinstance(value, bool),
                        "读数、缺失状态或映射依据不符")
    require(seen == checks.keys(), "缺少核查项")
    allowed = {k: checks[k, k][0] for k, v in expected.items() if v == "allow"}
    require(len(r["candidates"]) == len(allowed) and
            {a["rule"]: a["evidence"]["rule_sha256"] for a in r["candidates"]} == allowed,
            "允许候选或依据不符")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["build", "check", "compare"])
    parser.add_argument("snapshot", type=Path)
    parser.add_argument("xlsx", type=Path)
    parser.add_argument("--demo", action="store_true")
    parser.add_argument("--expect-sha256")
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    try:
        s = json.loads(args.snapshot.read_bytes())
        if args.command == "build":
            book = template(s, args.demo)
            with args.xlsx.open("xb") as stream:
                book.save(stream)
            return
        require(args.xlsx.stat().st_size <= base.MAX_BYTES, "工作簿过大")
        data = args.xlsx.read_bytes()
        result = validate(s, base.load_checked(data, args.expect_sha256), args.demo)
        if args.command == "compare":
            require(args.expect_sha256 and args.report, "需要原工作簿摘要与报告")
            compare(s, result, json.loads(args.report.read_bytes()))
        print(args.command, "演练" if args.demo else "脱敏", digest(data), dict(Counter(result[-1].values())))
    except base.IntakeError as exc:
        parser.error(str(exc))
    except Exception:
        parser.error("文件格式或内容无效，请检查快照、工作簿和报告，输出文件不得已存在")


if __name__ == "__main__":
    main()
