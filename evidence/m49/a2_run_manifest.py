#!/usr/bin/env python3
"""Decode every original indexed in M48 and write a hash-guarded summary."""
from __future__ import annotations

import csv
import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
sys.path.insert(0, str(HERE))
from a2_decode_minimal import Reader  # noqa: E402

INDEX = REPO / "evidence/m48-product-audit/cli/save-copies.tsv"
OUTPUT = HERE / "a2_decode_results.json"


def fingerprint(path: Path) -> tuple[int, str]:
    data = path.read_bytes()
    return len(data), hashlib.sha256(data).hexdigest()


def main() -> None:
    with INDEX.open(newline="") as f:
        rows = list(csv.DictReader(f, delimiter="\t"))
    if not rows:
        raise SystemExit("save-copy index is empty")

    results = []
    for row in rows:
        path = Path(row["original_path"])
        label = path.parent.name
        expected_size, expected_hash = int(row["bytes"]), row["sha256"]
        before_size, before_hash = fingerprint(path)
        if (before_size, before_hash) != (expected_size, expected_hash):
            raise SystemExit(f"pre-decode fingerprint mismatch for {label}")

        decoded = Reader(path.read_bytes()).decode()
        equipped = {
            slot: record
            for slot, record in decoded["block3"]["equipped"].items()
            if record
        }
        class_skills = [
            {"record": skill["record"], "level": skill["level"],
             "enabled": skill["enabled"]}
            for skill in decoded["block8"]["skills"]
            if skill["record"].startswith("records/skills/playerclass")
        ]
        after_size, after_hash = fingerprint(path)
        if (after_size, after_hash) != (before_size, before_hash):
            raise SystemExit(f"post-decode fingerprint changed for {label}")

        results.append({
            "source_label": label,
            "bytes": before_size,
            "sha256": before_hash,
            "bytes_before": before_size,
            "sha256_before": before_hash,
            "bytes_after": after_size,
            "sha256_after": after_hash,
            "header_version": decoded["header_version"],
            "archive_version": decoded["archive_version"],
            "block2_version": decoded["block2"]["version"],
            "header_level": decoded["header"]["level"],
            "bio_level": decoded["block2"]["level"],
            "header_bio_level_match": (
                decoded["header"]["level"] == decoded["block2"]["level"]
            ),
            "header_tag": decoded["header"]["tag"],
            "expansion": decoded["header"]["expansion"],
            "block3_version": decoded["block3"]["version"],
            "block8_version": decoded["block8"]["version"],
            "masteries_allowed": decoded["block8"]["masteries_allowed"],
            "equipped": equipped,
            "class_skill_count": len(class_skills),
            "class_skills": class_skills,
            "source_unchanged": True,
        })

    OUTPUT.write_text(json.dumps({
        "decoder": "evidence/m49/a2_decode_minimal.py",
        "index": "evidence/m48-product-audit/cli/save-copies.tsv",
        "decoded_source_count": len(results),
        "results": results,
    }, indent=2, sort_keys=True) + "\n")
    print(f"decoded={len(results)} output={OUTPUT.relative_to(REPO)}")
    for result in results:
        print("{} {} {} {} {} {} unchanged={}".format(
            result["source_label"], result["sha256"], result["header_tag"] or "<empty>",
            result["header_level"], result["bio_level"],
            f"{result['block3_version']}/{result['block8_version']}",
            result["source_unchanged"],
        ))


if __name__ == "__main__":
    main()
