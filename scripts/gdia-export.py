#!/usr/bin/env python3
"""Export a GDIA (Item Assistant) stash as a gdmm loot-pool JSON.

Usage: gdia-export.py <userdata.db> <out.json>

Reads the GDIA SQLite database (WAL mode) strictly read-only via the
Python sqlite3 driver (the macOS /usr/bin/sqlite3 CLI cannot open this
file). One output entry is emitted per
physical PlayerItem row. Rows whose base record is unresolved in IA's own ARZ
index (DatabaseItem_v2) remain in an explicit unresolved list. Read-only
SQLite mode includes a live WAL when present; output records main/WAL hashes
and a content hash for the exact snapshot consumed.
"""

import hashlib
import json
import os
import sqlite3
import sys

QUERY = """
SELECT pi.Id, pi.Name, d.name, pi.baserecord, pi.PrefixRecord, pi.SuffixRecord,
       pi.ModifierRecord, pi.TransmuteRecord, pi.MateriaRecord,
       pi.RelicCompletionBonusRecord, pi.EnchantmentRecord, pi.Seed,
       pi.RelicSeed, pi.EnchantmentSeed, pi.StackCount,
       pi.LevelRequirement, pi.Rarity, pi.PrefixRarity, pi.IsHardcore, pi.Mod,
       pi.AscendantAffixNameRecord, pi.AscendantAffix2hNameRecord,
       pi.RerollsUsed, pi.AffixRerollsUsed
FROM PlayerItem pi
LEFT JOIN DatabaseItem_v2 d ON d.baserecord = pi.baserecord
"""


def _file_sha256(path: str) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def export(db_path: str, out_path: str) -> None:
    wal_path = db_path + "-wal"
    con = sqlite3.connect(
        f"file:{db_path}?mode=ro",
        uri=True,
        isolation_level=None,
        timeout=5.0,
    )
    try:
        con.execute("PRAGMA query_only = ON")
        con.execute("PRAGMA busy_timeout = 5000")
        con.execute("BEGIN DEFERRED")
        try:
            rows = list(con.execute(QUERY))
            # Observe raw file hashes while the read transaction still pins
            # the WAL snapshot; snapshot_sha256 below is the canonical content
            # identity of the exact rows consumed.
            db_sha256 = _file_sha256(db_path)
            wal_sha256 = _file_sha256(wal_path) if os.path.isfile(wal_path) else None
        finally:
            con.execute("ROLLBACK")
    finally:
        con.close()

    items = []
    unresolved = []
    skipped_empty_base = 0
    for (
        gdia_id,
        item_name,
        base_name,
        base,
        prefix, suffix, modifier, transmute, materia, completion_bonus,
        enchant, seed, relic_seed, enchant_seed, stack_count, level,
        rarity, prefix_rarity, is_hardcore, mod, ascendant, ascendant_2h,
        rerolls, affix_rerolls,
    ) in rows:
        if not base:
            skipped_empty_base += 1
            continue
        if base_name is None:
            unresolved.append({"gdia_id": gdia_id, "base_record": base,
                               "reason": "unresolved in GDIA DatabaseItem_v2"})
            continue
        items.append(
            {
                "gdia_id": gdia_id,
                "name": item_name or base_name,
                "base_record": base,
                "record_path": base,
                "prefix_record": prefix or "", "suffix_record": suffix or "",
                "modifier_record": modifier or "", "transmute_record": transmute or "",
                "component_record": materia or "",
                "relic_completion_bonus_record": completion_bonus or "",
                "augment_record": enchant or "",
                "item_seed": int(seed or 0), "component_seed": int(relic_seed or 0),
                "augment_seed": int(enchant_seed or 0), "stack_count": int(stack_count or 0),
                "level_requirement": float(level or 0.0), "rarity": rarity or "",
                "prefix_rarity": int(prefix_rarity or 0), "is_hardcore": bool(is_hardcore),
                "mod": mod or "", "ascended_affix_record": ascendant or "",
                "ascended_affix_2h_record": ascendant_2h or "",
                "seed_rerolls": int(rerolls or 0), "affix_rerolls": int(affix_rerolls or 0),
            }
        )
    items.sort(key=lambda e: e["gdia_id"])
    unresolved.sort(key=lambda e: e["gdia_id"])
    base_counts = {}
    for entry in items:
        base_counts[entry["base_record"]] = base_counts.get(entry["base_record"], 0) + 1

    stats = {
        "rows": len(rows),
        "entries": len(items),
        "resolved_rows": len(items),
        "unresolved_rows": len(unresolved),
        "skipped_unresolved": len(unresolved),
        "skipped_empty_base": skipped_empty_base,
        "duplicate_rows_merged": 0,
        "duplicate_base_groups": sum(c > 1 for c in base_counts.values()),
        "with_component": sum(bool(e["component_record"]) for e in items),
        "with_augment": sum(bool(e["augment_record"]) for e in items),
        "with_affix": sum(bool(e["prefix_record"] or e["suffix_record"]) for e in items),
    }

    content = {"items": items, "unresolved": unresolved}
    snapshot_sha256 = hashlib.sha256(
        json.dumps(content, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()
    doc = {
        "schema": "gdmm-item-pool-v2",
        "source_db": db_path,
        "source_db_sha256": db_sha256,
        "source_wal": wal_path if wal_sha256 else None,
        "source_wal_sha256": wal_sha256,
        "snapshot_sha256": snapshot_sha256,
        "items": items,
        "unresolved": unresolved,
        "stats": stats,
    }
    tmp_path = f"{out_path}.tmp.{os.getpid()}"
    with open(tmp_path, "w", encoding="utf-8") as fh:
        json.dump(doc, fh, indent=2, sort_keys=False)
        fh.write("\n")
    os.replace(tmp_path, out_path)

    print(f"rows read: {stats['rows']}")
    print(f"physical rows exported: {stats['resolved_rows']}")
    print(f"unresolved in IA index: {stats['unresolved_rows']}")
    for row in unresolved:
        print(f"  gdia_id {row['gdia_id']}: {row['base_record']}")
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
