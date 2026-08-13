#!/usr/bin/env python3
"""Diff a saved search spec's gear against a loot pool JSON.

Usage: pool-gear-diff.py <pool.json> <spec.json>

Prints the equipped items split into owned (base record in the pool) and
unowned (the farm list), one line per item with its slot.
"""
import json
import sys

SLOT_ORDER = [
    "Amulet", "Chest", "Feet", "Hands", "Head", "Legs", "Main Hand",
    "Medal", "Off Hand", "Relic", "Ring 1", "Ring 2", "Shoulders", "Waist",
]


def main() -> None:
    if len(sys.argv) != 3:
        sys.stderr.write(f"usage: {sys.argv[0]} <pool.json> <spec.json>\n")
        sys.exit(2)
    pool_doc = json.load(open(sys.argv[1], encoding="utf-8"))
    pool = {e["record_path"]: e.get("name", "") for e in pool_doc["items"]}
    spec = json.load(open(sys.argv[2], encoding="utf-8"))
    gear = spec.get("gear", {})
    owned = []
    unowned = []
    for slot in SLOT_ORDER:
        choice = gear.get(slot) or {}
        item = choice.get("item")
        if not item:
            continue
        (owned if item in pool else unowned).append((slot, item))
    print(f"equipped: {len(owned) + len(unowned)}  owned: {len(owned)}  unowned (farm list): {len(unowned)}")
    for slot, item in unowned:
        print(f"  FARM  {slot:10} {item}")
    for slot, item in owned:
        print(f"  OWNED {slot:10} {item}  # {pool[item]}")


if __name__ == "__main__":
    main()
