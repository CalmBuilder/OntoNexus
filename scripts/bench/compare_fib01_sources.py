"""Rebuild the FIB-01 source comparison from pinned, local public datasets. No DB access."""
import argparse
import json
from hashlib import sha256
from io import BytesIO
from pathlib import Path
from zipfile import ZipFile

from openpyxl import Workbook, load_workbook
from openpyxl.styles import Alignment, Font, PatternFill
from openpyxl.utils import get_column_letter

from check_fib01_receipt import PACK, PACK_SHA

FILES = {
    "profiles.xlsx": "14cb3e73dbf58987b440e6299624c0fefd7a4e61591fc1f753995d9534e0efc9",
    "food.xlsx": "69aa096c45cb0699db60a9c544442312e9ff09af587b99c42dc78bc26f689629",
    "names2010.txt": "b9290600ae60570a588c81491e84c24ad10288132efa166d94cec17a10add06f",
    "data2010.txt": "d156cb09c82bd8e7072c5ac5aedd284faeca2931596ac19d84d33041fc82f5c7",
    "names2024.txt": "ccda4692d657fe6227d438f58e90cce04193849aef64e61bda1e3ee87d56c672",
    "data2024.txt": "f0d2016583189ea2c86a181b77b2dc70c4fef2a14ddbc3ead902b120e16c7dbb",
}
AFCD = "https://www.foodstandards.gov.au/science-data/food-nutrient-databases/afcd/"
NZ = "https://foodcomposition.co.nz/foodfiles/"


def read(path, digest):
    data = path.read_bytes()
    if sha256(data).hexdigest() != digest:
        raise ValueError(f"来源版本不符 {path.name}")
    return data


def nz_row(data, prefix):
    matches = [(i, row.strip(b'"').split(b'~')) for i, row in
               enumerate(data.splitlines(), 1) if row.lstrip(b'"').startswith(prefix)]
    if len(matches) != 1:
        raise ValueError(f"记录缺失或不唯一 {prefix}")
    return matches[0]


def table(book, name, columns, widths, rows):
    sheet = book.create_sheet(name)
    sheet.freeze_panes = "B2"
    sheet.sheet_view.showGridLines = False
    sheet.sheet_view.zoomScale = 85
    sheet.append(columns)
    for row in rows:
        sheet.append(row)
    for i, width in enumerate(widths, 1):
        sheet.column_dimensions[get_column_letter(i)].width = width
    for i, row in enumerate(sheet.rows, 1):
        sheet.row_dimensions[i].height = 32 if i == 1 else 64
        for cell in row:
            cell.alignment = Alignment(vertical="center", wrap_text=True)
            cell.font = Font(name="Microsoft YaHei", size=11, bold=i == 1 or cell.column == 1,
                             color="FFFFFF" if i == 1 else "163749")
            cell.fill = PatternFill("solid", fgColor="135865" if i == 1 else
                                    ("E5F4F4" if i % 2 == 0 else "F4F7FA"))
            if isinstance(cell.value, float):
                cell.number_format = "0.0"
    sheet.sheet_properties.pageSetUpPr.fitToPage = True
    sheet.page_setup.orientation = "landscape"
    sheet.page_setup.fitToWidth = sheet.page_setup.fitToHeight = 1
    return sheet


def build(folder, output):
    data = {name: read(folder / name, digest) for name, digest in FILES.items()}
    with ZipFile(BytesIO(read(PACK, PACK_SHA))) as z:
        attrs = {r["subject"]: r for r in map(json.loads, z.read(
            "原文/摘录_entity_attributes.jsonl").splitlines())}
        manifest_hash = sha256(z.read("输入清单.txt")).hexdigest()
    profiles, details = [
        {r[0]: (i, r) for i, r in enumerate(load_workbook(BytesIO(data[name]),
            read_only=True, data_only=True).worksheets[1].values, 1) if r[0]}
        for name in ("profiles.xlsx", "food.xlsx")]
    rows, locations = [], []
    for food, key, note in [
        ("西兰花", "F001905", "跨演示阈值。核对花球、茎及取样范围，暂不能共用一个数值。"),
        ("猕猴桃", "F004816", "同值。澳方限定去皮 Hayward，多项数据转引自新西兰 L1026。须核实纤维数据出处和适用范围。"),
        ("梨", "F006612", "数值不同。核对 Bartlett 的品种、带皮可食部与采样批次。"),
    ]:
        a = attrs[food]
        i, p = profiles[key]
        j, d = details[key]
        if p[3] != d[3] or a["unit"] != "g/100g" or a["review_status"] != "pending":
            raise ValueError(food)
        rows.append([food, a["source_locator"], float(a["value"]), key,
                     float(p[11]), note])
        locations.append([key, f"每 100 g 表 L{i}，食品详情 F{j}、J{j}", p[3], d[9],
                          AFCD + "search/food/" + key])
    nz = []
    for year, key, note in [
        ("2010", "L1026", "Hayward，果肉和籽，2003 与 2008 年资料。来源码 cz。与澳方转引合并看待。"),
        ("2024", "L1267", "Hayward，果肉和籽，2020 年样品。不能用同一品种名替换旧编号。"),
        ("2024", "X1020", "生西兰花，取花部。与澳方花球及茎的口径需另核。"),
    ]:
        prefix = (key + "~").encode()
        i, _ = nz_row(data[f"names{year}.txt"], prefix)
        j, row = nz_row(data[f"data{year}.txt"], prefix + b"FIBTG~")
        nz.append([year, key, float(row[2]), i, j, note])
    book = Workbook()
    book.remove(book.active)
    table(book, "待复核差异", ["FIB-01", "USDA 原记录", "g/100g", "澳方编号", "g/100g", "待复核 · 均未批准"],
          [15, 32, 13, 15, 13, 52], rows + [
              ["用途", "仅供对照", None, None, None, "3.0 仅是项目演示阈值。请独立判断规则与样品，不据此给出个人建议。"],
              ["回执", "请另附签署意见", None, None, None, "逐项说明是否可比、来源是否独立、可接受范围及冲突处理。请注明所审文件版本。"]])
    sheet = table(book, "澳方原表定位", ["AFCD 3", "工作簿位置", "食品名称", "可食部分", "官方详情"],
                  [16, 30, 39, 28, 22], locations)
    for cell in list(sheet["E"])[1:]:
        cell.hyperlink = cell.value
        cell.value = "查看原记录 ↗"
    table(book, "新西兰来源追溯", ["版本", "编号", "g/100g", "Names 行", "Standard DATA.FT 行", "FIBTG · 待核实"],
          [12, 15, 13, 15, 22, 52], nz)
    sheet = table(book, "版本与校验", ["输入", "SHA-256", "来源"], [26, 72, 34],
                  [["原复核包", PACK_SHA, "FIB-01"], ["原输入清单", manifest_hash, "FIB-01"]] +
                  [[name, digest, AFCD + "data-files" if name.endswith("xlsx") else NZ]
                   for name, digest in FILES.items()])
    for cell in list(sheet["C"])[3:]:
        cell.hyperlink = cell.value
        cell.value = "AFCD Release 3 ↗" if AFCD in cell.value else "FOODfiles 历史下载 ↗"
    with output.open("xb") as f:
        book.save(f)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    build(args.inputs, args.output)
