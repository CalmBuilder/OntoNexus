"""Compare a single Kangyang import with both original JSONL files.

Print the query with --sql KB_UUID IMPORT_UUID, run it with psql -XAt
and pipe the JSON lines back to this program without arguments.
Use an isolated database. This verifies import fidelity only.
"""
import argparse
import hashlib
import json
import sys
from collections import Counter
from decimal import Decimal
from pathlib import Path
from uuid import UUID

DATA = Path(__file__).resolve().parents[2] / "examples/kangyang/dataset"
FILES = [
    ("relation_fact", "knowledge_atoms.jsonl", "knowledge_id"),
    ("attribute_fact", "entity_attributes.jsonl", "attribute_id"),
]


def query(kb: UUID, batch: UUID) -> str:
    return f"""
SELECT json_build_array(i.record_type,i.row_number,i.record_key,i.file_sha256,
       a.canonical_name,r.key,b.canonical_name,t.object_value,
       i.statement_id,i.document_id,i.fact_id,i.evidence_sha256)
  FROM dataset_import_fact_inputs i
  JOIN dataset_imports run ON run.id=i.import_id AND run.kb_id=i.kb_id
  JOIN documents d ON d.id=i.document_id AND d.kb_id=i.kb_id
   AND d.sha256=i.evidence_sha256 AND d.deleted_at IS NULL AND d.purged_at IS NULL
  JOIN facts s ON s.id=i.statement_id AND s.kb_id=i.kb_id
   AND s.layer='open' AND s.invalidated_at IS NULL
  JOIN typed_fact_sources link ON link.statement_id=s.id AND link.fact_id=i.fact_id
  JOIN facts t ON t.id=i.fact_id AND t.kb_id=i.kb_id
  JOIN entities a ON a.id=t.subject_id AND a.kb_id=i.kb_id
  LEFT JOIN entities b ON b.id=t.object_id AND b.kb_id=i.kb_id
  JOIN relation_types r ON r.id=t.predicate_id AND r.kb_id=i.kb_id
 WHERE i.kb_id='{kb}' AND i.import_id='{batch}' AND run.status='completed'
   AND t.layer='typed' AND t.invalidated_at IS NULL
   AND EXISTS (SELECT 1 FROM fact_evidence e JOIN chunks c ON c.id=e.chunk_id
               WHERE e.fact_id=s.id AND c.document_id=d.id AND c.superseded_at IS NULL)
 ORDER BY i.record_type,i.row_number;
"""


def canonical_name(text):
    # Same width and whitespace rules as structured/canonical.rs::normalize_name.
    text = "".join(chr(ord(c) - 0xFEE0) if "！" <= c <= "～" else c for c in text)
    return " ".join(text.split())


def check(lines):
    expected = {}
    for kind, filename, field in FILES:
        content = (DATA / filename).read_bytes()
        digest = hashlib.sha256(content).hexdigest()
        for number, line in enumerate(content.splitlines(), 1):
            row = json.loads(line, parse_float=Decimal)
            key = (kind, row[field])
            if key in expected:
                raise ValueError(f"Duplicate source key {key}")
            expected[key] = (number, digest, row)

    normalized = 0
    errors = Counter()
    samples = []
    counts = Counter()
    facts = set()

    def mismatch(key, field):
        errors[field] += 1
        if len(samples) < 10:
            samples.append([key, field])

    for line in lines:
        (kind, number, key, digest, subject, predicate, obj, value,
         statement, document, fact, evidence_hash) = json.loads(line, parse_float=Decimal)
        source = expected.pop((kind, key), None)
        if source is None:
            mismatch(key, "unexpected_or_duplicate")
            continue
        counts[kind] += 1
        pos, sha, row = source
        if number != pos or digest != sha:
            mismatch(key, "source_position_or_hash")
        if not all((statement, document, fact, evidence_hash)):
            mismatch(key, "missing_link")
        if fact in facts:
            mismatch(key, "duplicate_fact")
        facts.add(fact)
        if kind == "relation_fact":
            left, right = row["subject"]["name"], row["object"]["name"]
            if (subject, predicate, obj) != (
                canonical_name(left), row["predicate"].lower(), canonical_name(right)
            ):
                mismatch(key, "relation")
            elif (subject, obj) != (left, right):
                normalized += 1
        else:
            if (subject, predicate) != (
                canonical_name(row.get("subject_graph") or row["subject"]), row["attribute_key"]
            ):
                mismatch(key, "attribute")
            if not isinstance(value, dict) or value.get("value") != row["value"]:
                mismatch(key, "value")
    for _, key in expected:
        mismatch(key, "missing")
    return dict(rows=counts, distinct_facts=len(facts), normalized_relations=normalized,
                errors=errors, samples=samples)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sql", nargs=2, type=UUID, metavar=("KB", "IMPORT"))
    args = parser.parse_args()
    if args.sql:
        print(query(*args.sql))
    else:
        result = check(sys.stdin)
        print(json.dumps(result, ensure_ascii=False))
        sys.exit(int(bool(result["errors"])))
