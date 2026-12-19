"""NHANES 2017-18 statistical benchmark. Only aggregate distributions leave memory."""
import hashlib
import json
import sys
from pathlib import Path

import pandas as pd

FILES = {
    "DEMO": ("c0b46e0345ea19404928656277c8b0d10b0cca348a9b2fe4fc3c67e8b7ee73ec", ["RIDAGEYR"]),
    "DIQ": ("1ecbf5360dfc331d1efbf32198553dc30e9a1f4cff0a907ed30ca72bac797f89", ["DIQ010"]),
    "PAQ": ("048120aa3a5c8b5cd457ad3e13dfd62d728b12ea6644960e933ad374ec907e79", ["PAQ635"]),
    "PFQ": ("114d6fea8e593de64ef63330f9ef491d48696e20826b32611ef546d25b87ca44",
            ["PFQ061B", "PFQ061L"]),
}


def aggregate(folder):
    frames = []
    for name, (digest, columns) in FILES.items():
        path = folder / (name + ".xpt")
        if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError("unexpected source " + name)
        frame = pd.read_sas(path, format="xport")
        if frame.SEQN.isna().any() or not frame.SEQN.is_unique:
            raise ValueError("invalid survey key")
        frames.append(frame.set_index("SEQN")[columns])
    cohort = frames[0].query("RIDAGEYR >= 65").join(frames[1:], how="left")
    if cohort.empty or not cohort.index.is_unique:
        raise ValueError("invalid join")
    result = {}
    complete = cohort.DIQ010.eq(1)
    for field in ["DIQ010", "PAQ635", "PFQ061B", "PFQ061L"]:
        values = cohort[field]
        functional = field.startswith("PFQ")
        if not values.dropna().isin([1, 2, 7, 9] + ([3, 4, 5] if functional else
                                                   [3] if field == "DIQ010" else [])).all():
            raise ValueError("unexpected survey response")
        # Independent vector counts. An absent response never means 'no'.
        yes = values.between(2, 4) if functional else values.eq(1)
        no = values.eq(1 if functional else 2)
        complete &= yes | no
        counts = values.fillna(0).astype(int).value_counts()
        result[field] = {"counts": {int(k): int(v) for k, v in counts.items()},
                         "expected": [int(mask.sum()) for mask in (yes, no, ~(yes | no))]}
    # The joint histogram is private temporary input. No respondent keys.
    grouped = cohort.loc[cohort.DIQ010.eq(1), ["PAQ635", "PFQ061B", "PFQ061L"]]
    joint = [[*codes, int(n)] for codes, n in grouped.fillna(0).astype(int).value_counts(
        sort=False).sort_index().items()]
    return {"total": len(cohort), "fields": result, "joint": joint,
            "complete": int(complete.sum())}


if __name__ == "__main__":
    print(json.dumps(aggregate(Path(sys.argv[1])), sort_keys=True))
