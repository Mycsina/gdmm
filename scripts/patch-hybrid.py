#!/usr/bin/env python3
"""Patch a saved search spec into the hybrid used by the loot-pool
validation: keep the searched gear, substitute the owner's frozen
skills/devotions/mastery/attributes (the owner's build spec, e.g. the
import-save output) so both sides of the comparison share the same
character allocation.

Usage: patch-hybrid.py <owner-spec.json> <search-spec.json> <out.json>
"""
import json
import sys

FROZEN_KEYS = [
    "classes",
    "mastery",
    "attributes",
    "skills",
    "devotion_points_spent",
    "main_skill",
]
# The import-save spec carries the exact in-game star list under
# `devotion_stars` (no `devotions`); the search spec carries both. The
# build evaluator rejects the pair, so the frozen devotion section is the
# owner's `devotion_stars` with the search's `devotions` dropped.
DEVOTION_KEYS = ["devotions", "devotion_stars"]


def main() -> None:
    if len(sys.argv) != 4:
        sys.stderr.write(f"usage: {sys.argv[0]} <owner.json> <search.json> <out.json>\n")
        sys.exit(2)
    owner = json.load(open(sys.argv[1], encoding="utf-8"))
    search = json.load(open(sys.argv[2], encoding="utf-8"))
    hybrid = dict(search)
    for key in FROZEN_KEYS:
        if key in owner:
            hybrid[key] = owner[key]
    for key in DEVOTION_KEYS:
        if key in owner:
            hybrid[key] = owner[key]
        elif key in hybrid and "devotion_stars" in owner:
            hybrid.pop(key, None)
    with open(sys.argv[3], "w", encoding="utf-8") as fh:
        json.dump(hybrid, fh, indent=2)
        fh.write("\n")
    print(f"hybrid: gear from {sys.argv[2]}, frozen allocation from {sys.argv[1]}")
    print(f"  -> {sys.argv[3]}")


if __name__ == "__main__":
    main()
