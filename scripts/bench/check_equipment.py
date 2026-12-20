"""Independent cross-check of the synthetic equipment run and browser receipt."""
import json
import sys
from pathlib import Path

import snapshot_intake as tool
from profile_intake import require


def check(proof, browser):
    snapshot, report = proof["snapshot"], proof["report"]
    fields, checks = tool.plan(snapshot)
    values = {"elapsed": 150, "operating_mode": "locked", "velocity": None}
    measurements = {p: values[field[0][0]] for p, field in fields.items()}
    names = {i["target"]["rule"]: i["target"]["name"] for i in snapshot["manifest"]["items"]
             if i["target"]["kind"] == "rule"}
    require(sorted(names.values()) == ["Inspect", "Lock", "Lubricate", "Measure"], "规则清单不符")
    reasons = {key: "missing" if names[key[1]] == "Measure" else "hit" for key in checks}
    outcomes = {"Inspect": "allow", "Lubricate": "exclude", "Measure": "needs_data"}
    expected = {k: outcomes[name] for k, name in names.items() if name != "Lock"}
    tool.compare(snapshot, (report["subject_id"], measurements, reasons, expected), proof)
    receipt, publication = proof["review"], proof["publication"]
    require(receipt["decision"] == "approved" and receipt["review_id"] == publication["review_id"]
            and receipt["report_sha256"] == proof["report_sha256"]
            and receipt["run_id"] == publication["run_id"] == report["run_id"], "签署或发布记录不符")
    body = {"template": "virtual-delivery.v3", "simulation": True, "run_id": report["run_id"],
            "items": report["candidates"]}
    require(tool.sha(body) == receipt["body_sha256"], "交付正文不符")
    line = " ".join(("fan verified", report["run_id"], snapshot["snapshot_sha256"],
                     proof["report_sha256"], receipt["body_sha256"]))
    require(line in browser.splitlines() and "published, exact content, KB isolation, revoked delivery denied"
            in browser.splitlines(), "浏览器运行或撤权记录不符")
    return line


if __name__ == "__main__":
    print(check(json.loads(Path(sys.argv[1]).read_bytes()), Path(sys.argv[2]).read_text()))
