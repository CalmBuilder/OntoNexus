"""Offline UCI 287 engineering oracle. No raw rows, file names or scores in stdout."""
import argparse
import csv
import hashlib
import io
import json
import os
from pathlib import Path
from zipfile import ZipFile

ARCHIVE = "0a056f0032e2e06e7af2309998af21bd3bdeee43bb3c0eff877f54e944198eed"
PREFIX = "Activity Recognition from Single Chest-Mounted Accelerometer/"
HZ = 52


def expected(n):
    # Predeclared reference in sample counts, independent of Rust minute conversion.
    # A = under 1 min, B = under 2 min, C = local clock unavailable,
    # D = any recorded walk under 24 hours. These are software checks only.
    if not 0 < n < 24 * 3600 * HZ:
        raise ValueError("outside benchmark bounds")
    return ["allow" if n < 3120 else "exclude", "allow" if n < 6240 else "exclude",
            "needs_data", "allow"]


def extract(path):
    raw = path.read_bytes()
    if hashlib.sha256(raw).hexdigest() != ARCHIVE:
        raise ValueError("unexpected UCI archive")
    cases = []
    with ZipFile(io.BytesIO(raw)) as z:
        for i in range(1, 16):
            data = z.read(PREFIX + str(i) + ".csv")
            samples = 0
            for seq, row in enumerate(csv.reader(io.StringIO(data.decode("ascii")))):
                if len(row) != 5 or row[4].strip() not in set("01234567"):
                    raise ValueError("unexpected UCI columns or label")
                # Source uses five significant digits above 99999. Verify
                # the exported sequence format and never deduplicate by it.
                if not abs(float(row[0]) - seq) <= (0 if seq < 100000 else 5):
                    raise ValueError("unexpected sample sequence at row " + str(seq))
                samples += int(row[4]) == 4
            cases.append(dict(source_sha256=hashlib.sha256(data).hexdigest(),
                              samples=samples, expected=expected(samples)))
    if len({row["source_sha256"] for row in cases}) != 15:
        raise ValueError("duplicate source")
    return dict(archive=ARCHIVE, hz=HZ, label=4, cases=cases)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("archive", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    result = extract(args.archive)
    payload = json.dumps(result, sort_keys=True, separators=(",", ":")).encode()
    with os.fdopen(os.open(args.output, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "wb") as dest:
        dest.write(payload)
    print("cases", len(result["cases"]), " manifest_sha256", hashlib.sha256(payload).hexdigest())
