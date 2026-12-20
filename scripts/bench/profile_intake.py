"""Offline preparation only. No application credentials, ingestion or approval."""
import argparse
import hashlib
import io
import re
import warnings
from datetime import date
from pathlib import Path
from uuid import UUID
from zipfile import ZipFile

from openpyxl import Workbook, load_workbook
from openpyxl.styles import Alignment, Font, PatternFill
from openpyxl.utils import get_column_letter
from openpyxl.worksheet.datavalidation import DataValidation

# Match 0136's care projections. Never copy the catalog's sample values.
CATALOG = {
    "walk": ("activity", "walk_minutes", "min"),
    "meal": ("diet", "meal_servings", "serving"),
}
MULTI = "care_activity_v1"
MULTI_FIELDS = {"walk_minutes": "min", "activity_hour": "h"}
LINKS = ("候选规则 UUID", "核查规则 UUID", "核查版本 SHA-256", "角色", "目标字段", "依据 SHA-256", "适用范围")
OUTCOMES = {"允许": "allow", "排除": "exclude", "资料不足": "needs_data"}
HEADERS = {
    "范围": ("材料类型", "个案代号 UUID", "知识库 UUID", "场景", "用途", "授权凭证 SHA-256",
           "有效起日", "有效末日", "快照 UUID", "快照 SHA-256"),
    "字段映射": ("源字段代号", "目标字段", "单位", "读数", "状态", "脱敏来源 SHA-256",
               "来源行号", "映射依据 SHA-256", "谓词 UUID"),
    "独立预期": ("规则 UUID", "规则 SHA-256", "预期分类", "依据 SHA-256", "标定人代号 UUID", "标定日期"),
    "准备清单": ("检查内容", "核对结果"),
}
CHECKS = (
    "已核对用途、知识库、个案、有效期及隔离环境的授权范围",
    "已去除直接身份信息和自由文本，已检查文件属性和隐藏信息",
    "已逐项核对来源、单位、字段、谓词及已审快照",
    "运行前已独立列全允许、排除、资料不足项，空类别已核实",
)
CHOICES = {
    ("范围", 4): [*CATALOG, MULTI],
    ("候选核查", 4): ["支持", "禁止", "提示"],
    ("候选核查", 7): ["局部", "全部"],
    ("范围", 5): [v[0] for v in CATALOG.values()],
    ("字段映射", 5): ["已提供", "缺失"],
    ("独立预期", 3): list(OUTCOMES),
    ("准备清单", 2): ["已核对", "待核对"],
}
DEMO = "虚拟演练"
REAL = "脱敏个案"
LIMIT = 100  # one expectation per rule
MAX_BYTES = 2 * 1024 * 1024


def digest(data):
    return hashlib.sha256(data).hexdigest()


def sample_id(n):
    return str(UUID(int=n))


def sample_hash(n):
    return digest(f"simulation-only-{n}".encode())


def layout(multi):
    return {**HEADERS, "候选核查": LINKS} if multi else HEADERS


def row_limit(name, multi):
    return {"独立预期": LIMIT + 1, "准备清单": len(CHECKS) + 1,
            "字段映射": 3 if multi else 2, "候选核查": 1 + LIMIT * 16}.get(name, 2)


def template(scenario, outcome=None):
    multi = scenario == MULTI
    purpose, field, unit = CATALOG["walk" if multi else scenario]
    book = Workbook()
    book.remove(book.active)
    for name, headers in layout(multi).items():
        page = book.create_sheet(name)
        page.append(headers)
        page.freeze_panes = "B2"
        page.sheet_view.showGridLines = False
        page.sheet_properties.pageSetUpPr.fitToPage = True
        page.page_setup.orientation = "landscape"
        page.page_setup.fitToWidth = 1
        page.page_setup.fitToHeight = 0
        page.print_title_rows = "1:1"
        for col, header in enumerate(headers, 1):
            width = 72 if "SHA" in header else 41 if "UUID" in header else 21
            if header == "检查内容":
                width = 76
            page.column_dimensions[get_column_letter(col)].width = width
        last = row_limit(name, multi)
        for (tab, col), choices in CHOICES.items():
            if tab == name:
                dv = DataValidation(type="list", formula1='"' + ",".join(choices) + '"',
                                    showErrorMessage=True, error="请从下拉列表选择")
                page.add_data_validation(dv)
                letter = get_column_letter(col)
                dv.add(f"{letter}2:{letter}{last}")

    if outcome:
        i = list(OUTCOMES).index(outcome) + 1
        book["范围"].append([DEMO, sample_id(i), sample_id(10), scenario, purpose,
                           sample_hash(1), "2020-01-01", "2099-12-31", sample_id(11), sample_hash(2)])
        value = {"允许": 30, "排除": 0, "资料不足": None}[outcome]
        book["字段映射"].append(["col_1", field, unit, value, "缺失" if value is None else "已提供",
                              sample_hash(i + 2), 2, sample_hash(6), sample_id(12)])
        book["独立预期"].append([sample_id(20+i), sample_hash(10+i), outcome, sample_hash(7),
                              sample_id(13), "2020-01-02"])
    else:
        book["范围"].append([REAL, None, None, scenario, purpose])
        book["字段映射"].append([None, field, unit])
    if multi:
        if outcome:
            book["字段映射"].append(["col_2", "activity_hour", "h", None, "缺失",
                                 sample_hash(14), 3, sample_hash(15), sample_id(14)])
            expected = book["独立预期"]
            expected.delete_rows(2)
            for n, verdict in enumerate(["允许", "排除", "资料不足", "允许"]):
                rule = sample_id(21+n)
                version, evidence = sample_hash(20+n), sample_hash(30+n)
                expected.append([rule, version, verdict, evidence, sample_id(13), "2020-01-02"])
                book["候选核查"].append([rule, rule, version, "支持", field, evidence, "局部"])
                book["候选核查"].append([rule, sample_id(41+n), sample_hash(40+n), "禁止",
                                     "activity_hour" if n == 2 else field, sample_hash(50+n), "局部"])
        else:
            book["字段映射"].append([None, "activity_hour", "h"])
    for item in CHECKS:
        book["准备清单"].append([item, "已核对" if outcome else "待核对"])
    for page in book:
        for row in page.iter_rows(max_row=max(2, page.max_row)):
            page.row_dimensions[row[0].row].height = 27
            for cell in row:
                title = cell.row == 1
                cell.font = Font(name="Microsoft YaHei", size=11, bold=title,
                                 color="FFFFFF" if title else "193646")
                cell.fill = PatternFill("solid", fgColor="155D60" if title else "ECF6F5")
                cell.alignment = Alignment(vertical="center", indent=1)
                if not title and page.cell(1, cell.column).value in ("有效起日", "有效末日", "标定日期"):
                    cell.number_format = "@"
    return book


class IntakeError(ValueError):
    pass


def require(ok, message):
    if not ok:
        raise IntakeError(message)


def key(value):
    return isinstance(value, str) and bool(re.fullmatch("[a-z][a-z0-9_]{0,63}", value))


def check_id(value, label, demo):
    require(isinstance(value, str) and bool(re.fullmatch(
        r"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}", value))
        and UUID(value).int > (0 if demo else 99), label + " 需要有效 UUID，不能沿用演练编号")


def check_hash(value, label, demo):
    require(isinstance(value, str) and bool(re.fullmatch("[0-9a-f]{64}", value))
            and len(set(value)) > 1 and (demo or value not in {sample_hash(i) for i in range(64)}),
            label + " 需要真实来源的 SHA-256")


def day(value, label):
    try:
        result = date.fromisoformat(value)
        require(result.isoformat() == value, label + " 日期格式应为 YYYY-MM-DD")
        return result
    except (ValueError, TypeError):
        raise IntakeError(label + " 日期格式应为 YYYY-MM-DD") from None


def check_layout(book, columns, limit):
    require(not book.defined_names, "请移除定义名称与外部引用")
    require(book.sheetnames == list(columns), "工作表清单不符")
    for page in book:
        headers = columns[page.title]
        last = limit(page.title)
        require(page.sheet_state == "visible" and not page.merged_cells
                and page.max_column == len(headers) and 2 <= page.max_row <= last
                and not any(d.hidden for d in page.row_dimensions.values())
                and not any(d.hidden for d in page.column_dimensions.values()),
                page.title + " 行列范围或可见性不符")
        for row in page:
            for cell in row:
                require(cell.data_type not in ("f", "e") and not cell.comment and not cell.hyperlink,
                        page.title + " " + cell.coordinate + " 禁止公式、批注、链接和错误值")
        require(tuple(c.value for c in page[1]) == headers, page.title + " 列名或顺序不符")


def validate(book, demo, today):
    multi = "候选核查" in book.sheetnames
    check_layout(book, layout(multi), lambda name: row_limit(name, multi))
    kind, case, kb, scenario, purpose, grant, start, end, snapshot, sha = list(book["范围"].values)[1]
    require(kind == (DEMO if demo else REAL), "材料类型不符，虚拟演练需单独使用 --demo")
    for label, value in [("个案", case), ("知识库", kb), ("快照", snapshot)]:
        check_id(value, label, demo)
    check_hash(grant, "授权凭证", demo)
    check_hash(sha, "知识快照", demo)
    start, end = day(start, "有效起日"), day(end, "有效末日")
    require(start <= today <= end, "授权日期不在有效期内")
    require(len({case, kb, snapshot}) == 3, "个案、知识库和快照编号不能重复")
    if multi:
        require((scenario, purpose) == (MULTI, "activity"), "多字段场景或用途不匹配")
        targets = MULTI_FIELDS
    else:
        require(scenario in CATALOG and CATALOG[scenario][0] == purpose, "场景与用途不匹配")
        targets = {CATALOG[scenario][1]: CATALOG[scenario][2]}
    states, sources, predicates = {}, set(), set()
    for src, field, unit, number, state, source, line, anchor, predicate in list(book["字段映射"].values)[1:]:
        require(key(src), "源字段请使用短代号")
        require(field in targets and targets[field] == unit, "目标字段或单位与用途不符，不可自动换算")
        require((state == "缺失" and number is None) or
                (state == "已提供" and type(number) is int and 0 <= number < 10**15),
                "读数须为非负整数且不超过 15 位，缺失请留空并选择缺失")
        require(type(line) is int and 1 <= line <= 10**15-1, "来源行号须为正整数")
        check_hash(source, "脱敏来源", demo)
        check_hash(anchor, "映射依据", demo)
        check_id(predicate, "谓词", demo)

        require(field not in states and src not in sources and predicate not in predicates, "字段或谓词重复")
        if field == "activity_hour" and number is not None:
            require(number < 24, "本地小时超出范围")
        states[field] = state
        sources.add(src)
        predicates.add(predicate)
    require(set(states) == set(targets), "字段映射不完整")
    expected_rows = {}
    rules = set()
    counts = dict.fromkeys(OUTCOMES, 0)
    for n, row in enumerate(list(book["独立预期"].values)[1:], 2):
        rule, version, expected, evidence, reviewer, marked = row
        label = f"独立预期第 {n} 行"
        check_id(rule, label + "规则", demo)
        require(rule not in rules, label + " 规则重复或预期冲突")
        rules.add(rule)
        check_hash(version, label + "规则版本", demo)
        check_hash(evidence, label + "依据", demo)
        check_id(reviewer, label + "标定人", demo)
        require(start <= day(marked, label) <= today, label + " 标定日期超出范围")
        require(expected in OUTCOMES, label + " 预期分类无效")
        expected_rows[rule] = (version, evidence, expected)
        require(multi or state != "缺失" or expected == "资料不足", label + " 唯一输入缺失时只能标为资料不足")
        counts[expected] += 1
    require(list(book["准备清单"].values)[1:] == [(item, "已核对") for item in CHECKS],
            "准备清单不完整或尚未逐项核对")
    if multi:
        validate_links(book["候选核查"], states, expected_rows, demo)
    return counts


def validate_links(page, states, expected, demo):
    seen, support, used, guards, unknown = set(), set(), set(), set(), set()
    shared, definitions, bindings = {}, {}, {}
    for candidate, rule, version, role, field, evidence, scope in list(page.values)[1:]:
        require(candidate in expected and field in states, "未知候选或字段")
        check_id(rule, "核查规则", demo)
        check_hash(version, "核查版本", demo)
        check_hash(evidence, "核查依据", demo)
        require(scope in ("全部", "局部") and role in ("支持", "禁止", "提示"), "角色或范围不符")
        pair = (candidate, rule, field)
        require(pair not in seen, "候选核查重复")
        seen.add(pair)
        used.add(field)
        definition = (role, version, evidence, scope)
        require(definitions.setdefault(rule, definition) == definition, "同一规则定义不一致")
        if role == "支持":
            require(rule == candidate and scope == "局部" and
                    (version, evidence) == expected[candidate][:2], "支持规则与预期不一致")
            support.add(candidate)
        elif role == "禁止":
            guards.add(candidate)
        bindings.setdefault(rule, {}).setdefault(candidate, set()).add(field)
        if scope == "全部":
            shared.setdefault((rule, field), set()).add(candidate)
        if states[field] == "缺失":
            unknown.add(candidate)
    for fields in bindings.values():
        require(len({frozenset(v) for v in fields.values()}) == 1, "同一规则引用的字段不一致")
    require(support == set(expected) and used == set(states), "候选或字段未覆盖")
    require(all(ids == support for ids in shared.values()), "共用规则未覆盖全部候选")
    for candidate, (_, _, verdict) in expected.items():
        require(verdict != "允许" or candidate not in unknown, "允许项依赖缺失字段")
        require(verdict != "资料不足" or candidate in unknown, "未标明缺失字段")
        require(verdict != "排除" or candidate in guards, "排除项缺少限制")


def load_checked(data, expected=None):
    require(len(data) <= MAX_BYTES, "文件过大")
    if expected is not None:
        require(digest(data) == expected, "工作簿与预先保存的摘要不符")
    with ZipFile(io.BytesIO(data)) as z:
        names = z.namelist()
        require(len(names) == len(set(names)) <= 64 and
                sum(i.file_size for i in z.infolist()) <= 8 * MAX_BYTES, "工作簿包结构异常")
        for name in names:
            require(name.endswith((".xml", ".rels")) and not name.startswith(
                ("xl/externalLinks/", "xl/drawings/", "xl/embeddings/", "customXml/")),
                "仅支持无附件、无外部引用的普通工作簿")
    with warnings.catch_warnings():
        warnings.simplefilter("error")
        book = load_workbook(io.BytesIO(data), data_only=False)
    return book


def inspect(data, demo=False, expected=None):
    return validate(load_checked(data, expected), demo, date.today())


def acceptance_sheet():
    """Keep post-run evidence separate so the pre-run digest stays stable."""
    book = Workbook()
    page = book.active
    page.title = "运行核对"
    page.append(["验收项目", "隔离环境内的记录要求", "记录编号或摘要", "结果"])
    for item, detail in [
        ("输入冻结", "预检工作簿 SHA-256 与独立留存值相同"),
        ("授权复查", "个案代号、库、用途、快照及有效授权版本一致"),
        ("运行定位", "记录运行 UUID、代码版本和环境版本的索引"),
        ("读数与单位", "逐项比对字段、谓词、来源、单位、数值与缺失状态"),
        ("允许", "逐项匹配规则 UUID、版本与允许候选，无额外候选"),
        ("排除", "限制、排除理由及依据齐全，排除结果无候选"),
        ("资料不足", "逐项匹配缺项及原因，不将缺失作为零值"),
        ("待复核", "分开核查流程状态、动作和原因，待复核不计为允许"),
        ("最终结果", "核对最终裁定、规则证据、报告摘要与页面输出"),
        ("复核与交付", "登记复核人代号、日期、意见、模拟标记及正文摘要"),
        ("回放与撤权", "核对历史版本，撤权后重试、回放和交付均被拒"),
        ("隔离", "跨库、缓存、检索、导出与 MCP 不泄露个案"),
        ("差异与复跑", "保留差异、旧运行与复跑记录，未解决差异不得放行"),
    ]:
        page.append([item, detail, None, "待核对"])
    page.freeze_panes = "B2"
    page.sheet_view.showGridLines = False
    for letter, width in zip("ABCD", (22, 66, 72, 18)):
        page.column_dimensions[letter].width = width
    for row in page:
        page.row_dimensions[row[0].row].height = 28
        for cell in row:
            header = cell.row == 1
            cell.font = Font(name="Microsoft YaHei", bold=header, color="FFFFFF" if header else "193646")
            cell.fill = PatternFill("solid", fgColor="155D60" if header else "ECF6F5")
            cell.alignment = Alignment(vertical="center", indent=1)
    dv = DataValidation(type="list", formula1='"待核对,一致,有差异,未验证"', showErrorMessage=True)
    page.add_data_validation(dv)
    dv.add(f"D2:D{page.max_row}")
    return book


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(dest="action", required=True)
    build = commands.add_parser("build")
    build.add_argument("directory", type=Path)
    check = commands.add_parser("check")
    check.add_argument("file", type=Path)
    check.add_argument("--demo", action="store_true")
    check.add_argument("--expect-sha256")
    args = cli.parse_args()
    if args.action == "build":
        args.directory.mkdir(mode=0o700, parents=True, exist_ok=False)
        acceptance_sheet().save(args.directory / "验收清单_运行后单独填写.xlsx")
        template(MULTI, "允许").save(args.directory / "虚拟演练_多候选.xlsx")
        template(MULTI).save(args.directory / "空表_多候选.xlsx")
        for scenario in CATALOG:
            template(scenario).save(args.directory / f"空表_{scenario}.xlsx")
        for outcome in OUTCOMES:
            template("walk", outcome).save(args.directory / f"虚拟演练_{outcome}.xlsx")
        return
    try:
        with args.file.open("rb") as f:
            data = f.read(MAX_BYTES + 1)
        counts = inspect(data, args.demo, args.expect_sha256)
    except IntakeError as err:
        cli.exit(1, f"预检未通过 · {err}\n")
    except Exception:
        cli.exit(1, "预检未通过 · 文件不可读取或格式错误\n")
    print(DEMO if args.demo else REAL, "格式预检通过，未验证授权真实性或业务结论")
    print(" / ".join(f"{name} {count}" for name, count in counts.items()))
    print("SHA-256", digest(data))


if __name__ == "__main__":
    main()
