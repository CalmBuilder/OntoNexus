"""No real case data or server access is required."""
import io
import re
import unittest
from pathlib import Path
from uuid import uuid4

import profile_intake as intake


def encode(book):
    stream = io.BytesIO()
    book.save(stream)
    return stream.getvalue()


class IntakeTests(unittest.TestCase):
    def setUp(self):
        self.book = intake.template("walk", "允许")

    def test_catalog_keys_match_care_migration(self):
        sql = (Path(__file__).resolve().parents[2] / "migrations/0136_virtual_profile_catalog.sql").read_text()
        care = re.findall(r"\('([a-z_0-9]+)','care'\)", sql)
        rows = re.findall(r"\('(\w+)','(\w+)','(\w+)','(\w+)',", sql)
        self.assertCountEqual([(s, *v) for s, v in intake.CATALOG.items()], [r for r in rows if r[0] in care])

    def test_round_trip_and_pin(self):
        for outcome in intake.OUTCOMES:
            data = encode(intake.template("walk", outcome))
            self.assertEqual(intake.inspect(data, True, intake.digest(data))[outcome], 1)
            with self.assertRaisesRegex(intake.IntakeError, "摘要"):
                intake.inspect(data, True, "0" * 64)

    def test_unfilled(self):
        for scenario in intake.CATALOG:
            with self.assertRaises(intake.IntakeError):
                intake.inspect(encode(intake.template(scenario)))

    def test_demo_must_be_explicit(self):
        with self.assertRaisesRegex(intake.IntakeError, "材料类型"):
            intake.inspect(encode(self.book))
        self.book["范围"]["A2"] = intake.REAL
        with self.assertRaisesRegex(intake.IntakeError, "演练编号"):
            intake.inspect(encode(self.book))

    def test_non_demo_layout_with_generated_identifiers_only(self):
        book = intake.template("meal", "允许")
        book["范围"]["A2"] = intake.REAL
        for page in book:
            for cell in page[2]:
                label = page.cell(1, cell.column).value
                if "UUID" in label:
                    cell.value = str(uuid4())
                if "SHA" in label:
                    cell.value = intake.digest(uuid4().bytes)
        self.assertEqual(intake.inspect(encode(book))["允许"], 1)

    def test_invalid_inputs(self):
        for sheet, cell, value in [
            ("范围", "E2", "diet"), ("范围", "H2", "2021-01-01"), ("范围", "G2", "2099-01-01"),
            ("范围", "F2", "missing"), ("范围", "I2", None), ("字段映射", "B2", "sodium"),
            ("字段映射", "C2", "h"), ("字段映射", "D2", True), ("字段映射", "D2", -1),
            ("字段映射", "D2", 0.5), ("字段映射", "D2", None), ("字段映射", "D2", "=1+1"),
            ("字段映射", "D2", 10**15), ("字段映射", "E2", "缺失"), ("字段映射", "G2", 0),
            ("字段映射", "J2", "extra"), ("准备清单", "B4", "待核对"),
            ("独立预期", "C2", "未知"), ("独立预期", "F2", "2099-02-01"),
        ]:
            with self.subTest(sheet=sheet, cell=cell, value=value):
                book = intake.template("walk", "允许")
                book[sheet][cell] = value
                with self.assertRaises(intake.IntakeError):
                    intake.inspect(encode(book), True)

    def test_candidate_dependencies(self):
        book = intake.template(intake.MULTI, "允许")
        self.assertEqual(intake.inspect(encode(book), True), {"允许": 2, "排除": 1, "资料不足": 1})
        for sheet, cell, value in [
            ("候选核查", "D5", "提示"), ("候选核查", "G3", "全部"), ("候选核查", "E3", "activity_hour"),
            ("候选核查", "C2", intake.sample_hash(58)), ("独立预期", "C4", "允许"),
            ("字段映射", "A3", "col_1"), ("字段映射", "C3", "min"),
        ]:
            with self.subTest(cell=cell):
                altered = intake.template(intake.MULTI, "允许")
                altered[sheet][cell] = value
                with self.assertRaises(intake.IntakeError):
                    intake.inspect(encode(altered), True)

    def test_zero_is_not_missing(self):
        book = intake.template("walk", "资料不足")
        book["字段映射"]["D2"] = 0
        with self.assertRaisesRegex(intake.IntakeError, "读数"):
            intake.inspect(encode(book), True)
        book["字段映射"]["D2"] = None
        book["独立预期"]["C2"] = "允许"
        with self.assertRaisesRegex(intake.IntakeError, "缺失"):
            intake.inspect(encode(book), True)

    def test_conflicting_rows(self):
        page = self.book["独立预期"]
        page.append(list(page.values)[1])
        page["C3"] = "排除"
        with self.assertRaisesRegex(intake.IntakeError, "冲突"):
            intake.inspect(encode(self.book), True)

    def test_hidden_and_unexpected_content(self):
        self.book["范围"].row_dimensions[2].hidden = True
        with self.assertRaises(intake.IntakeError):
            intake.inspect(encode(self.book), True)
        self.book.create_sheet("额外数据")
        with self.assertRaises(intake.IntakeError):
            intake.inspect(encode(self.book), True)


if __name__ == "__main__":
    unittest.main()
