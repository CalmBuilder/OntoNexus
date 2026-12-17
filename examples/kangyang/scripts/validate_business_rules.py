# -*- coding: utf-8 -*-
"""校验业务属性与业务规则数据集（离线、可重复）。"""
import json
import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DATASET = os.path.join(ROOT, "dataset")
REPORTS = os.path.join(ROOT, "reports")
os.makedirs(REPORTS, exist_ok=True)


def main():
    meta = json.load(open(os.path.join(DATASET, "business_rules.json"), encoding="utf-8"))
    attrs = [json.loads(l) for l in open(os.path.join(DATASET, "entity_attributes.jsonl"), encoding="utf-8")]
    conclusions = []
    cpath = os.path.join(DATASET, "business_rule_conclusions.jsonl")
    if os.path.exists(cpath):
        conclusions = [json.loads(l) for l in open(cpath, encoding="utf-8")]
    atoms = [json.loads(l) for l in open(os.path.join(DATASET, "knowledge_atoms.jsonl"), encoding="utf-8")]
    foods = {a["subject"]["name"] for a in atoms if a.get("subject", {}).get("type_key") == "food"}

    checks = []

    def check(name, ok, detail=""):
        checks.append({"name": name, "passed": bool(ok), "detail": str(detail)})

    attr_defs = {a["key"]: a for a in meta["attribute_defs"]}
    check("属性事实数量 >= 900", len(attrs) >= 900, len(attrs))
    keys = {(r["subject"], r["attribute_key"]) for r in attrs}
    check("属性事实 (主体,属性) 唯一", len(keys) == len(attrs), f"{len(keys)}/{len(attrs)}")
    missing_food = sorted({r["subject"] for r in attrs if r["subject"] not in foods})
    check("属性事实主体均为数据集食物实体", not missing_food, missing_food[:5])
    bad_attr = [r["attribute_id"] for r in attrs if r["attribute_key"] not in attr_defs or r["review_status"] != "pending"]
    check("属性事实均引用已定义属性且 pending", not bad_attr, bad_attr[:5])
    check("属性事实来源可追溯", all(r.get("knowledge_id") and r.get("source_url") for r in attrs))

    rules = meta["rule_defs"]
    check("业务规则数量 = 5", len(rules) == 5, len(rules))
    check("所有业务规则为 pending", all(r.get("review_status") == "pending" for r in rules))
    rule_ok = True
    for r in rules:
        for c in r["conditions"]:
            if c["attribute_key"] not in attr_defs or not isinstance(c["operand"], (int, float)):
                rule_ok = False
        if r["conclusion"]["attribute_key"] not in attr_defs:
            rule_ok = False
    check("规则条件/结论引用已定义属性", rule_ok)

    by_subject = {}
    for row in attrs:
        by_subject.setdefault(row["subject"], {})[row["attribute_key"]] = row["value"]
    offline_counts = {}
    for r in rules:
        c = r["conditions"][0]
        if c["op"] == "gte":
            n = sum(1 for v in by_subject.values() if c["attribute_key"] in v and v[c["attribute_key"]] >= c["operand"])
        else:
            n = 0
        offline_counts[r["rule_key"]] = n
        check(f"离线命中数符合预期：{r['name']}", n == r["expected_matches"] and n > 0,
              f"{n} / expected {r['expected_matches']}")
    check("规则命中合计 = 280", sum(offline_counts.values()) == 280, sum(offline_counts.values()))

    check("已物化规则结论导出 280 条", len(conclusions) == 280, len(conclusions))
    by_rule = {}
    for c in conclusions:
        by_rule.setdefault(c["rule_key"], []).append(c)
    for r in rules:
        rows = by_rule.get(r["rule_key"], [])
        good = all(x["concluded_value"] == r["conclusion"]["value"] and x.get("premises") for x in rows)
        check(f"规则结论与定义一致：{r['name']}", len(rows) == offline_counts[r["rule_key"]] and good,
              f"{len(rows)} rows")

    passed = sum(1 for c in checks if c["passed"])
    failed = len(checks) - passed
    out = {
        "generated_at": "2026-12-16",
        "summary": meta["counts"],
        "checks": checks,
        "passed": passed,
        "failed": failed,
        "total": len(checks),
    }
    json.dump(out, open(os.path.join(REPORTS, "business_rules_validation.json"), "w", encoding="utf-8"),
              ensure_ascii=False, indent=2)
    for c in checks:
        print(("PASS" if c["passed"] else "FAIL"), c["name"], "—", c["detail"])
    print(f"\n== {passed}/{len(checks)} checks passed ==")
    if failed:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
