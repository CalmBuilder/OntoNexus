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
WITH passages AS MATERIALIZED (
  SELECT c.id,c.document_id,c.doc_version,v.sha256 AS digest
    FROM chunks c JOIN document_versions v ON v.document_id=c.document_id
     AND v.version=c.doc_version
   WHERE c.kb_id='{kb}' AND c.superseded_at IS NULL AND c.seq=0
     AND right(c.text,1)=chr(10)
     AND NOT EXISTS (SELECT 1 FROM chunks x WHERE x.document_id=c.document_id
                     AND x.superseded_at IS NULL AND x.id<>c.id)
     AND NOT EXISTS (SELECT 1 FROM document_versions x WHERE x.document_id=c.document_id
                     AND x.version>c.doc_version)
     AND v.sha256=encode(sha256(convert_to(left(c.text,-1),'UTF8')),'hex')
)
SELECT json_build_array(i.record_type,i.row_number,i.record_key,i.file_sha256,
       a.canonical_name,r.key,b.canonical_name,t.object_value,
       i.statement_id,i.document_id,i.fact_id,i.evidence_sha256,r.unit,
       (SELECT jsonb_object_agg(substr(q.role,10),q.value)
          FROM statement_qualifiers q
         WHERE q.fact_id=s.id AND q.chunk_id=c.id AND q.role IN
           ('evidence.source_name','evidence.source_url','evidence.source_version',
            'evidence.locator','evidence.evidence_level','evidence.knowledge_id')))
  FROM dataset_import_fact_inputs i
  JOIN dataset_imports run ON run.id=i.import_id AND run.kb_id=i.kb_id
  JOIN documents d ON d.id=i.document_id AND d.kb_id=i.kb_id
   AND d.sha256=i.evidence_sha256 AND d.deleted_at IS NULL AND d.purged_at IS NULL
   AND d.missing_since IS NULL AND d.status='ready' AND d.graph_status='done'
  JOIN passages c ON c.document_id=d.id AND c.digest=d.sha256
  JOIN fact_evidence e ON e.fact_id=i.statement_id AND e.chunk_id=c.id
   AND e.document_id=d.id AND e.doc_version=c.doc_version
  JOIN facts s ON s.id=i.statement_id AND s.kb_id=i.kb_id
   AND s.layer='open' AND s.invalidated_at IS NULL
  JOIN typed_fact_sources link ON link.statement_id=s.id AND link.fact_id=i.fact_id
  JOIN facts t ON t.id=i.fact_id AND t.kb_id=i.kb_id
  JOIN entities a ON a.id=t.subject_id AND a.kb_id=i.kb_id
  LEFT JOIN entities b ON b.id=t.object_id AND b.kb_id=i.kb_id
  JOIN relation_types r ON r.id=t.predicate_id AND r.kb_id=i.kb_id
 WHERE i.kb_id='{kb}' AND i.import_id='{batch}' AND run.status='completed'
   AND t.layer='typed' AND t.invalidated_at IS NULL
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
    trimmed_evidence = 0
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
         statement, document, fact, evidence_hash, unit, evidence) = json.loads(line, parse_float=Decimal)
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
        raw = row.get("evidence", row)
        expected_evidence = {k: raw[k] for k in ("source_name", "source_url", "source_version")}
        if kind == "relation_fact":
            expected_evidence.update(locator=raw["locator"], evidence_level=raw["evidence_level"])
        else:
            expected_evidence.update(locator=raw["source_locator"], knowledge_id=raw["knowledge_id"])
            if unit != row["unit"]:
                mismatch(key, "unit")
        # dataset_import::qualifier_text trims the source *before* storing it.
        # Preserve a count of byte differences; never trim the database value.
        stored_form = {k: v.strip() for k, v in expected_evidence.items()}
        if evidence != stored_form:
            mismatch(key, "source_evidence")
        elif evidence != expected_evidence:
            trimmed_evidence += 1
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
                trimmed_evidence=trimmed_evidence,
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
