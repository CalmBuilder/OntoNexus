"""CC BY 4.0, Costa et al., doi:10.5281/zenodo.4549307. Offline only."""
import hashlib
import json
import os
import statistics
import sys
from pathlib import Path

import openpyxl


def extract(path):
    if hashlib.sha256(path.read_bytes()).hexdigest() != (
        "7e1482ed5335aaf0fd5b08152c3040bfe6df69ce0b709d5604c0047ad6a61397"
    ):
        raise ValueError("unexpected study workbook")
    book = openpyxl.load_workbook(path, read_only=True, data_only=True)
    try:
        rows = list(book["1"].values)
    finally:
        book.close()
    header, *records = rows
    if len(records) != 34 or len({r[0] for r in records}) != 34:
        raise ValueError("unexpected study population")
    if not all(label.endswith("(1=yes;2=no)") for label in header[9:11]):
        raise ValueError("unexpected codebook")
    # External check against the published means and sample SD, DOI 10.1109/TNSRE.2022.3175688.
    for group, reference in [(0, (67.11, 51.07)), (1, (120.33, 53.64))]:
        days = [r[8] for r in records if r[3] == group and r[8] is not None]
        if (round(statistics.mean(days), 2), round(statistics.stdev(days), 2)) != reference:
            raise ValueError("study summary differs")
    cases = []
    for row in records:
        recovered, independent, aid = row[9:12]
        if not (row[2] >= 65 and recovered in (0, 1) and independent in (0, 1)
                and aid in (0, 1, 2, 3)):
            raise ValueError("unexpected response")
        # Compare the observed interval to the positive recovery mark, not 0 to 'no'.
        interval = row[8] is not None and row[8] > 0
        if interval != (recovered == 1):
            raise ValueError("recovery interval discrepancy")
        # A record filter only. Zero is undocumented for the two outcome columns.
        if (recovered, independent) != (1, 1):
            expected = "missing"
        elif aid in (1, 2, 3):
            expected = "review"
        else:
            expected = "include"
        cases.append([recovered, independent, aid, interval, expected])
    return sorted(cases)


if __name__ == "__main__":
    cases = extract(Path(sys.argv[1]))
    with os.fdopen(os.open(sys.argv[2], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as f:
        json.dump(cases, f, separators=(",", ":"))
