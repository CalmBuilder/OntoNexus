# -*- coding: utf-8 -*-
"""生成主图谱与卫健委标准图谱的数据清单（manifest.json，含 SHA-256）。"""
import hashlib
import json
import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def build_manifest(data_dir, stats_path, validation_path, version, name, extra=None):
    files = []
    for fn in sorted(os.listdir(data_dir)):
        p = os.path.join(data_dir, fn)
        if not os.path.isfile(p) or fn == "manifest.json":
            continue
        files.append({"name": fn, "bytes": os.path.getsize(p), "sha256": sha256(p)})
    stats = json.load(open(stats_path, encoding="utf-8")) if os.path.exists(stats_path) else {}
    validation = None
    if validation_path and os.path.exists(validation_path):
        v = json.load(open(validation_path, encoding="utf-8"))
        validation = {"checks": v.get("checks"), "passed": v.get("passed"), "failed": v.get("failed")}
    manifest = {
        "name": name,
        "version": version,
        "generated_at": "2026-12-16",
        "schema_version": "knowledge_atom/v2",
        "record_counts": {"knowledge_atoms": stats.get("total_atoms", 0),
                          "entities": stats.get("distinct_entities", 0)},
        "stats": {k: stats.get(k) for k in (
            "total_atoms", "domain_counts", "source_counts", "relation_category_counts",
            "distinct_entities", "duplicate_rate", "traceability_rate", "network") if k in stats},
        "validation": validation,
        "files": files,
        "source_versions": {
            "MedlinePlus": "XML 2026-12-15",
            "HPO": "v2026-12-09 (hp.obo)",
            "USDA FoodData Central": "Foundation Foods 2026-10 (CSV 2026-10-29)",
            "国家卫健委标准": "国卫通〔2026〕2号（WS/T 875/876/877/878/887/888/889-2026，2026-09-01 实施）",
            "ClinicalTrials.gov": "API v2 快照 2026-12-15",
        },
        "license_note": "来源许可各不相同，详见 DATASET_CARD.md；所有知识原子 review_status=pending，正式临床使用前需专业复核。",
    }
    if extra:
        manifest.update(extra)
    with open(os.path.join(data_dir, "manifest.json"), "w", encoding="utf-8") as f:
        json.dump(manifest, f, ensure_ascii=False, indent=2)
    print("wrote", os.path.join(data_dir, "manifest.json"), "files", len(files))


build_manifest(
    os.path.join(ROOT, "dataset"),
    os.path.join(ROOT, "dataset", "stats.json"),
    os.path.join(ROOT, "reports", "dataset_validation.json"),
    "v2.0",
    "康养轻量级知识图谱",
)
build_manifest(
    os.path.join(ROOT, "nhc_standards", "dataset"),
    os.path.join(ROOT, "nhc_standards", "dataset", "stats.json"),
    os.path.join(ROOT, "reports", "nhc_standards_validation.json"),
    "v1.0",
    "国家卫健委2026老年健康标准图谱",
    {"standards": [
        {"code": "WS/T 875-2026", "name": "老年人认知障碍预防干预技术标准"},
        {"code": "WS/T 876-2026", "name": "医养结合健康管理服务标准"},
        {"code": "WS/T 877-2026", "name": "医养结合健康教育服务标准"},
        {"code": "WS/T 878-2026", "name": "老年人失能预防服务标准"},
        {"code": "WS/T 887-2026", "name": "社区老年人跌倒预防控制技术标准"},
        {"code": "WS/T 888-2026", "name": "医疗机构老年综合评估技术操作标准"},
        {"code": "WS/T 889-2026", "name": "老年医学特色综合医院基本标准"},
    ]},
)
