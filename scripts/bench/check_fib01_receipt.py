"""Read-only FIB-01 intake. Checks completeness, never signatures or approval."""
import argparse
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
from zipfile import ZipFile

from openpyxl import load_workbook

ROOT = Path(__file__).resolve().parents[2]
PACK = ROOT / "docs/康养最小案例_膳食纤维_20261218.zip"
PACK_SHA = "98521dbcb2a089685d06393712bde66cc7506b699b6fcc667baa114ab81b467a"
# The original receipt binds the source manifest. Also pin the two import dependencies.
EXTRA = {
    "examples/kangyang/dataset/entities.json": "32572282c2d6b2bd5c36faf66005522aa0b31ec623338a283e60b4749a66fbff",
    "examples/kangyang/dataset/ontology.json": "69dec78442d3fdc8334f5fd19feec5ffa92e0e282290227c0e857efcdc689fa2",
}
OPTIONS = {
    ("独立预期", "F"): {"命中", "不命中", "资料不足", "不适用"},
    ("规则意见", "C"): {"同意", "拒绝", "证据不足", "需修订"},
    ("逐项回执", "D"): {"是", "否"},
    ("逐项回执", "E"): {"同意", "拒绝", "证据不足", "需修订"},
}


def simulation_attachment(content):
    if content.lstrip().upper().startswith(b"SIMULATION:"):
        return True
    if not content.lstrip().startswith(b"{"):
        return False
    try:
        record = json.loads(content)
    except (ValueError, RecursionError):
        return False
    return isinstance(record, dict) and (
        record.get("simulation_only") is True
        or str(record.get("signoff", "")).strip().upper().startswith("SIMULATION:")
    )


def inspect_receipt(pack, receipt, signature=None, second_source=None):
    archive = pack.read_bytes()
    if sha256(archive).hexdigest() != PACK_SHA:
        raise ValueError("FIB-01 原始包摘要不符")
    with ZipFile(BytesIO(archive)) as z:
        template = z.read(PACK.with_suffix(".xlsx").name)
        manifest = z.read("输入清单.txt")
        # A repackaged excerpt is not a second source, even with a new filename.
        members = {sha256(z.read(name)).hexdigest() for name in z.namelist()}
    expected = dict(EXTRA)
    for line in manifest.decode().splitlines():
        digest, filename = line.split("  ", 1)
        expected[filename] = digest
    changed = [name for name, digest in expected.items()
               if sha256((ROOT / name).read_bytes()).hexdigest() != digest]
    original = load_workbook(BytesIO(template))
    data = receipt.read_bytes()
    actual = load_workbook(BytesIO(data))
    if original.sheetnames != actual.sheetnames:
        raise ValueError("工作表清单不符")
    missing, invalid = [], []
    manifest_hash = sha256(manifest).hexdigest()
    for sheet in original:
        copy = actual[sheet.title]
        # Derive writable coordinates only from the pinned original.
        for row in sheet:
            for cell in row:
                other = copy[cell.coordinate]
                loc = f"{sheet.title}!{cell.coordinate}"
                value = other.value
                if not str(cell.fill.fgColor.rgb).endswith("FFF1BF"):
                    if (value != cell.value
                            or (other.hyperlink and other.hyperlink.target)
                            != (cell.hyperlink and cell.hyperlink.target)):
                        invalid.append(loc)
                    continue
                options = OPTIONS.get((sheet.title, cell.column_letter))
                if value is None or not str(value).strip():
                    missing.append(loc)
                elif (other.data_type in ("e", "f") or other.hyperlink
                      or (options and value not in options)
                      or (loc == "必查与签署!C9" and str(value).strip() != manifest_hash)):
                    invalid.append(loc)
        height, width = sheet.max_row, sheet.max_column
        for row in copy:
            for cell in row:
                if (cell.row > height or cell.column > width) and (
                    cell.value is not None or cell.hyperlink
                ):
                    invalid.append(f"{sheet.title}!{cell.coordinate}")
    hashes = {"receipt": sha256(data).hexdigest(), "input_manifest": manifest_hash}
    seen = {hashes["receipt"], PACK_SHA, *members, *expected.values()}
    for label, path in [("签署附件", signature), ("第二来源", second_source)]:
        if not path:
            missing.append(label)
            continue
        content = path.read_bytes()
        digest = sha256(content).hexdigest()
        if not content.strip() or digest in seen or simulation_attachment(content):
            invalid.append(label)
        hashes[label] = digest
        seen.add(digest)
    return dict(status="需补正" if missing or invalid or changed else "待人工核实",
                changed_inputs=changed, missing=missing, invalid=invalid, sha256=hashes)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipt", type=Path)
    parser.add_argument("--pack", type=Path, default=PACK)
    parser.add_argument("--signature", type=Path)
    parser.add_argument("--second-source", type=Path)
    args = parser.parse_args()
    result = inspect_receipt(args.pack, args.receipt, args.signature, args.second_source)
    print(json.dumps(result, ensure_ascii=False, indent=2))
    raise SystemExit(1 if result["status"] == "需补正" else 0)
