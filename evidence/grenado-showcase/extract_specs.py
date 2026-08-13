#!/usr/bin/env python3
import json
import os
import shutil

EVID = "evidence/grenado-showcase"
SPECS = os.path.join(EVID, "specs")
os.makedirs(SPECS, exist_ok=True)

arch = json.load(open(os.path.join(EVID, "03-diverse-archive.json")))
builds = arch["builds"]
assert builds, "empty archive"
for b in builds:
    assert set(b["build"].keys()) == {
        "attributes", "classes", "devotion_points_spent", "devotion_stars",
        "devotions", "enemy_absorption", "enemy_armor", "enemy_da",
        "enemy_resists", "gear", "main_skill", "mastery", "skills",
        "weapon_swap",
    }, f"unexpected spec keys {set(b['build'].keys())} for {b['hash']}"

def dump(path, entry):
    with open(path, "w") as f:
        json.dump(entry["build"], f, indent=1)
    print(f"wrote {path}  hash={entry['hash']}  dps={entry['scores']['dps']:.1f}  survival={entry['scores']['survival']:.1f}s")

dps_extremum = max(builds, key=lambda b: b["scores"]["dps"])
survivalist = max(builds, key=lambda b: b["scores"]["survival"])
celest = max((b for b in builds if b["scores"]["survival"] >= 30.0),
             key=lambda b: b["scores"]["dps"])
knee = next(b for b in builds if b["hash"] == "888c0020b5e00a03")

dump(os.path.join(SPECS, "dps-extremum.json"), dps_extremum)
dump(os.path.join(SPECS, "survivalist.json"), survivalist)
dump(os.path.join(SPECS, "celestial-killer.json"), celest)
dump(os.path.join(SPECS, "knee.json"), knee)
shutil.copy("/tmp/showcase-balanced-knee.json", os.path.join(SPECS, "balanced-knee.json"))
print("copied /tmp/showcase-balanced-knee.json -> specs/balanced-knee.json")

rows = sorted(builds, key=lambda b: -b["scores"]["dps"])
with open(os.path.join(EVID, "06-frontier-table.md"), "w") as f:
    f.write("# Grenado locked-search frontier (diverse archive)\n\n")
    f.write(f"Archive size: {len(builds)} nondominated builds "
            f"(compacted, epsilons {json.dumps(arch['epsilons'])})\n\n")
    f.write("| # | hash | dps | clear | survival (s) | burst | energy | buttons | apm | farm |\n")
    f.write("|---|------|-----|-------|--------------|-------|--------|---------|-----|------|\n")
    for i, b in enumerate(rows, 1):
        s = b["scores"]
        f.write(f"| {i} | {b['hash']} | {s['dps']:.1f} | {s['clear']:.3f} | "
                f"{s['survival']:.1f} | {s['burst']:.2f} | {s['energy']:.2f} | "
                f"{s['buttons']:.0f} | {s['apm']:.1f} | {s['farm']:.2f} |\n")
    f.write("\nSelection note: balanced knee (survival weight 3) = hash 888c0020b5e00a03 "
            "(row 16), dps 4424, survival 28.2s.\n")
print("wrote 06-frontier-table.md")
