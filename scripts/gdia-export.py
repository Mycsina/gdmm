#!/usr/bin/env python3
"""Export a GDIA (Item Assistant) stash as a gdmm loot-pool JSON.

Usage: gdia-export.py <userdata.db> <out.json>

Reads the GDIA SQLite database (WAL mode) strictly read-only via the
Python sqlite3 driver (the macOS /usr/bin/sqlite3 CLI cannot open this
file; see evidence/m22/gdia-format.md §6). One output entry per distinct
owned base record; copies of the same base are merged, their affixes
collected into distinct lists. Rows whose base record is unresolved in
IA's own ARZ index (DatabaseItem_v2) are skipped and reported.
"""

import collections
import json
import sqlite3
import sys

QUERY = """
SELECT pi.Id, pi.Name, d.name, pi.baserecord, pi.PrefixRecord, pi.SuffixRecord,
       pi.MateriaRecord, pi.EnchantmentRecord, pi.LevelRequirement, pi.Seed
FROM PlayerItem pi
LEFT JOIN DatabaseItem_v2 d ON d.baserecord = pi.baserecord
"""


def export(db_path: str, out_path: str) -> None:
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    try:
        rows = list(con.execute(QUERY))
    finally:
        con.close()

    by_base = collections.OrderedDict()
    skipped_unresolved = []
    skipped_empty_base = 0
    for (
        gdia_id,
        item_name,
        base_name,
        base,
        prefix,
        suffix,
        materia,
        enchant,
        level,
        seed,
    ) in rows:
        if not base:
            skipped_empty_base += 1
            continue
        if base_name is None:
            skipped_unresolved.append((gdia_id, base))
            continue
        entry = by_base.get(base)
        if entry is None:
            entry = {
                "record_path": base,
                "name": base_name,
                "level": 0.0,
                "prefixes": set(),
                "suffixes": set(),
                "has_component": False,
                "has_augment": False,
                "copies": 0,
                "gdia_ids": [],
                "seeds": set(),
            }
            by_base[base] = entry
        entry["copies"] += 1
        entry["gdia_ids"].append(gdia_id)
        entry["seeds"].add(seed)
        entry["level"] = max(entry["level"], float(level or 0.0))
        if prefix:
            entry["prefixes"].add(prefix)
        if suffix:
            entry["suffixes"].add(suffix)
        if materia:
            entry["has_component"] = True
        if enchant:
            entry["has_augment"] = True

    items = []
    for base, entry in by_base.items():
        items.append(
            {
                "record_path": base,
                "name": entry["name"],
                "level": entry["level"],
                "prefixes": sorted(entry["prefixes"]),
                "suffixes": sorted(entry["suffixes"]),
                "has_component": entry["has_component"],
                "has_augment": entry["has_augment"],
                "copies": entry["copies"],
                "gdia_ids": entry["gdia_ids"],
                "seeds": sorted(entry["seeds"]),
            }
        )
    items.sort(key=lambda e: e["record_path"])

    stats = {
        "rows": len(rows),
        "entries": len(items),
        "skipped_unresolved": len(skipped_unresolved),
        "skipped_empty_base": skipped_empty_base,
        "duplicate_rows_merged": len(rows)
        - len(skipped_unresolved)
        - skipped_empty_base
        - len(items),
        "with_component": sum(1 for e in items if e["has_component"]),
        "with_augment": sum(1 for e in items if e["has_augment"]),
        "with_affix": sum(
            1 for e in items if e["prefixes"] or e["suffixes"]
        ),
    }

    doc = {
        "schema": "gdmm-item-pool-v1",
        "source_db": db_path,
        "items": items,
        "stats": stats,
    }
    with open(out_path, "w", encoding="utf-8") as fh:
        json.dump(doc, fh, indent=2, sort_keys=False)
        fh.write("\n")

    print(f"rows read: {stats['rows']}")
    print(f"pool entries (distinct owned bases): {stats['entries']}")
    print(f"duplicate rows merged: {stats['duplicate_rows_merged']}")
    print(f"skipped unresolved in IA index: {stats['skipped_unresolved']}")
    for gdia_id, base in skipped_unresolved:
        print(f"  gdia_id {gdia_id}: {base}")
    print(f"skipped empty base record: {stats['skipped_empty_base']}")
    print(f"entries with component: {stats['with_component']}")
    print(f"entries with augment: {stats['with_augment']}")
    print(f"entries with affixes: {stats['with_affix']}")
    print(f"wrote {out_path}")


def main() -> None:
    if len(sys.argv) != 3:
        sys.stderr.write(f"usage: {sys.argv[0]} <userdata.db> <out.json>\n")
        sys.exit(2)
    export(sys.argv[1], sys.argv[2])


if __name__ == "__main__":
    main()
