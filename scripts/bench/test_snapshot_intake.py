"""Synthetic snapshots only. No labels are generated from runtime results."""
import io
import unittest
from datetime import date

import snapshot_intake as tool
from profile_intake import IntakeError, load_checked, sample_hash, sample_id


def snapshot(n, action):
    units, effects, support, items = {}, {}, {}, []

    def add(target, key, h):
        support[key] = [h]
        items.append(dict(target=target, target_sha256=h, state="approved"))

    for i in range(1, n+1):
        p = sample_id(i)
        units[p] = "bool"
        add(dict(kind="attribute_fact", fact=p, predicate=p, predicate_key=f"is_f{i}",
                 unit="bool", datatype="bool"), "attribute_fact:" + p, sample_hash(i))
    a, b = sample_hash(26), sample_hash(27)
    for i, h, role in [(26, a, "support"), (27, b, "review")]:
        rule = sample_id(i)
        effects[h] = role
        meta = {"from": "2020-01-01T00:00:00Z", "until": "2099-01-01T00:00:00Z",
                "rule": {"action": action}}
        prepared = role == "review"
        value = "review-only.v1:" + tool.json.dumps(meta) if prepared else "demo"
        definition = dict(conclude_value=value, conditions=[dict(predicate_id=p) for p in units])
        add(dict(kind="rule", rule=rule, definition=definition, prepared_rule_sha256=h if prepared else None),
            "rule:" + rule, h)
    decision = dict(schema="candidates.v1", effects=effects, units=units, constraints={a: [b]}, **{"global": [b]})
    m = dict(schema="knowledge.ready.v1", kb_id=sample_id(40), support=support, items=items,
             context=dict(scope="virtual:demo_v1", purpose="activity"), warnings=[],
             policy=dict(required=list(support), decision=decision))
    return dict(kb_id=m["kb_id"], status="ready", manifest=m, id=sample_id(41), snapshot_sha256=tool.sha(m))


def filled(s, subject, reason, classification):
    book = tool.template(s, True)
    today = str(date.today())
    for col, value in dict(B=subject, F=sample_hash(22), G="2020-01-01", H="2099-01-01",
                           K=today + "T09:00:00Z").items():
        book["范围"][col+"2"] = value
    for row in book["字段映射"].iter_rows(min_row=2):
        row[5].value = "已提供"
        row[6].value = "false" if row[1].value.startswith("except_") else "true"
        row[7].value = sample_hash(23)
        row[8].value = "1"
    for row in book["候选核查"].iter_rows(min_row=2):
        row[9].value = reason if row[6].value else "hit"
    for row in book["独立预期"].iter_rows(min_row=2):
        row[1].value = classification[row[0].value]
        row[2].value = "已分类" if row[1].value else "待复核"
        row[3].value = sample_hash(24)
        row[4].value = sample_id(30)
        row[5].value = today
    for row in book["准备清单"].iter_rows(min_row=2):
        row[1].value = "已核对"
    return book


class SnapshotTests(unittest.TestCase):
    def setUp(self):
        self.s = snapshot(11, "hold")
        self.book = filled(self.s, sample_id(31), "hold", {sample_id(26): "排除"})

    def test_hold_and_review(self):
        for n, action, reason, output in [(11, "hold", "hold", "排除"), (9, "assess", "review", None)]:
            s = snapshot(n, action)
            b = filled(s, sample_id(31), reason, {sample_id(26): output})
            buf = io.BytesIO()
            b.save(buf)
            result = tool.validate(s, load_checked(buf.getvalue()), True)
            self.assertEqual(len(result[1]), n)
            self.assertEqual(result[-1][sample_id(26)], "exclude" if output else "needs_review")
            b["独立预期"]["B2"] = "允许" if output else "排除"
            b["独立预期"]["C2"] = "已分类"
            with self.assertRaises(IntakeError):
                tool.validate(s, b, True)

    def test_frozen(self):
        for sheet, cell in [("候选核查", c+"3") for c in "CDEFGHI"] + [("字段映射", "E3"), ("范围", "I2")]:
            old = self.book[sheet][cell].value
            self.book[sheet][cell] = "changed"
            with self.assertRaises(IntakeError):
                tool.validate(self.s, self.book, True)
            self.book[sheet][cell] = old
        self.book["字段映射"].delete_rows(2)
        with self.assertRaises(IntakeError):
            tool.validate(self.s, self.book, True)

    def test_fail_closed(self):
        with self.assertRaises(IntakeError):
            tool.validate(self.s, self.book)
        self.s["manifest"]["policy"]["decision"]["constraints"] = {}
        with self.assertRaises(IntakeError):
            tool.template(self.s)
        self.s["snapshot_sha256"] = tool.sha(self.s["manifest"])
        with self.assertRaises(IntakeError):
            tool.template(self.s)

    def test_time_and_missing(self):
        self.book["范围"]["K2"] = "2099-01-01T00:00:00Z"
        with self.assertRaises(IntakeError):
            tool.validate(self.s, self.book, True)
        self.book["范围"]["K2"] = str(date.today())+"T09:00:00Z"
        self.book["字段映射"]["F2"] = "缺失"
        with self.assertRaises(IntakeError):
            tool.validate(self.s, self.book, True)
        self.book["字段映射"]["G2"] = None
        self.book["候选核查"]["J3"] = "missing"
        self.book["候选核查"]["J2"] = "missing"
        self.book["独立预期"]["B2"] = "资料不足"
        tool.validate(self.s, self.book, True)

    def test_types(self):
        self.assertEqual(tool.reading("number", "已提供", "0"), 0)
        self.assertIsNone(tool.reading("number", "缺失", None))
        self.assertEqual(tool.reading("text", "已提供", "idle"), "idle")
        for t, v in (("bool", "0"), ("number", "NaN"), ("text", "free"), ("bool", 1)):
            with self.assertRaises(IntakeError):
                tool.reading(t, "已提供", v)

    def test_compare_rejects_changed_checks_and_extra_candidates(self):
        result = tool.validate(self.s, self.book, True)
        fields, checks = tool.plan(self.s)
        subject = sample_id(26)
        rows = []
        for (_, rule), (h, role, _, ids, meta) in checks.items():
            row = dict(rule=rule, sha256=h, role=role, status="hit", readings=[
                dict(input_id=p, field=fields[p][0][0], unit="bool", expected_unit="bool",
                     mapping_sources=sorted(fields[p][1]), valid=True, issue=None, value=True)
                for p in ids])
            if meta:
                row["review_only"] = dict(reason="hold", meta=meta, evaluated_at="2026-12-20T00:00:00Z")
            rows.append(row)
        item = dict(subject=subject, verdict="exclude", checks=rows, capped=0)
        report = dict(kb=self.s["kb_id"], purpose="activity", subject_id=result[0],
                      snapshot_id=self.s["id"], snapshot_sha256=self.s["snapshot_sha256"],
                      decision=dict(items=[item]), candidates=[])

        def run():
            tool.compare(self.s, result, dict(report=report, report_sha256=tool.sha(report)))

        run()
        for obj, key, changed in [
            (item, "checks", rows[:1]), (item, "verdict", "allow"), (rows[0], "sha256", sample_hash(50)),
            (rows[0]["readings"][0], "value", 1), (report, "candidates", [{}]),
            (rows[1]["review_only"], "reason", "review"),
        ]:
            old = obj[key]
            obj[key] = changed
            with self.assertRaises(IntakeError):
                run()
            obj[key] = old

    def test_template_dictionary_and_factor(self):
        self.assertEqual(tool.reading("text", "已提供", "locked", ["ready", "locked"]), "locked")
        with self.assertRaises(IntakeError):
            tool.reading("text", "已提供", "running", ["ready", "locked"])
        scale = dict(source="cycles", unit="block", target_unit="min", factor=30)
        actual = dict(source_field="cycles", field="elapsed", source_unit="block",
                      unit="min", source_value=5, value=150)
        tool.check_conversion(scale, actual)
        for bad in [dict(source_value=4), dict(source_field="wrong"), dict(source_value=None, value=0)]:
            with self.assertRaises(IntakeError):
                tool.check_conversion(scale, {**actual, **bad})
