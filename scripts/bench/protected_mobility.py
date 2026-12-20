"""Bind the pinned R9 simulated review to a new isolated run. Invoked by rehab-bench."""
import json
import sys
from datetime import date, datetime, timezone
from pathlib import Path
from uuid import NAMESPACE_URL, uuid5

import snapshot_intake as tool
from profile_intake import digest, load_checked, require


def freeze(folder, snapshot):
    require(not (folder / "preview.json").exists(), "预期必须在执行之前冻结")
    source = folder.parent
    raw = (source / "expected.json").read_bytes()
    gold = json.loads(raw)
    approval = (source / "review.json").read_bytes()
    review = json.loads(approval)
    inputs = (source / "observations.json").read_bytes()
    require(digest(approval) == "669b2021c4dabe411f6ff46c5f827abe224f123b6fff8d05ab7b5b3c72617346"
            and digest(raw) == "c9e92f89fcee567e3f4671ea0bca30d3d55886729389804e852ae0e9844e5ddc"
            and digest(inputs) == "3b61864199d3e0d97238fe90967b760c6ae24e26807d5bb6c6ac2af0ee951319",
            "材料摘要不符")
    ctx = snapshot["manifest"]["context"]
    require(review["checks"] == list(tool.CHECKS) and review["reviewer"] == gold["reviewer"]
            and ctx["scope"] == review["scope"] and ctx["purpose"] == review["purpose"]
            and str(folder.name) == snapshot["kb_id"], "模拟复核与当前范围不符")
    readings = json.loads(inputs)
    subject = json.loads((folder / "subject.json").read_bytes())
    names = {t["rule"]: t["name"] for i in snapshot["manifest"]["items"]
             if (t := i["target"])["kind"] == "rule"}
    # Project simulation only. Preserve the original review date and assessor alias.
    reviewer = str(uuid5(NAMESPACE_URL, gold["reviewer"]))
    today = date.today().isoformat()
    book = tool.template(snapshot)
    scope = book["范围"]
    scope["B2"] = subject["subject_id"]
    scope["F2"] = digest(approval)
    scope["G2"] = scope["H2"] = today
    scope["K2"] = datetime.now().astimezone().isoformat()
    for row in book["字段映射"].iter_rows(min_row=2):
        v = readings[row[1].value]
        row[5].value = "缺失" if v is None else "已提供"
        row[6].value = None if v is None else json.dumps(v)
        row[7].value = gold["source_sha256"]
        # XML body paragraph, one-based. Detailed location in the review index.
        row[8].value = "4" if row[1].value == "older_adult" else "15"
    reasons = review["reasons"]
    for row in book["候选核查"].iter_rows(min_row=2):
        row[9].value = reasons[names[row[1].value]]
    outcomes = {v: k for k, v in tool.base.OUTCOMES.items()}
    for row in book["独立预期"].iter_rows(min_row=2):
        item = gold["items"][names[row[0].value]]
        row[1].value = outcomes[item["verdict"]]
        row[2].value = "已分类"
        row[3].value = digest(raw)
        row[4].value = reviewer
        row[5].value = review["date"]
    for row in book["准备清单"].iter_rows(min_row=2):
        row[1].value = "已核对"
    with (folder / "frozen.xlsx").open("xb") as stream:
        book.save(stream)


def main(mode, folder, pin):
    snapshot = json.loads((folder / "snapshot.json").read_bytes())
    if mode == "freeze":
        freeze(folder, snapshot)
    else:
        require(mode == "compare" and len(pin) == 64, "需要冻结摘要")
    data = (folder / "frozen.xlsx").read_bytes()
    result = tool.validate(snapshot, load_checked(data, pin or None))
    if mode == "compare":
        tool.compare(snapshot, result, json.loads((folder / "preview.json").read_bytes()))
    with (folder / (mode + ".log")).open("x") as stream:
        print(datetime.now(timezone.utc).isoformat(), digest(data), mode, file=stream)
    print(digest(data))


if __name__ == "__main__":
    main(sys.argv[1], Path(sys.argv[2]), sys.argv[3])
