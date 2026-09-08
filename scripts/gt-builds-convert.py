#!/usr/bin/env python3
"""Convert GrimTools calc build exports to gdmm build specs.

Pipeline:
  1. Parse the GrimTools item database (itemdb.js) and the calc skill data
     (calc.js) with node (they are JS object literals, not JSON), keeping
     the maps keyed by GT record IDs (itXXXX / preXXXX / sufXXXX / skXXXX /
     btaXXX).
  2. For each buildInfo JSON under the raw dir, collect the GT ID -> name-tag
     lookups: itemNameTag in `a`, affix tags in `c`, component/enchant/relic
     name tags in `d`, class skill tags in dbMasteryData.
  3. Resolve tags to local record candidates with `gdmm map-tags` (one store
     load), then pick the candidate whose numeric fields match the GT entry
     (exact stats, itemLevel included). Relic completion bonuses (bta) have
     no name tag: they are matched by order through the relic's own bonus
     table on both sides (GT bonusTables vs the local LootRandomizerTable).
  4. Emit the gdmm build spec under fixtures/gt-builds/<name>.json and print
     a per-build mapping summary.

Requires: node (itemdb.js parsing), a release build of gdmm, and the game
data auto-discovered by gdmm.
"""

import argparse
import json
import os
import re
import subprocess
import sys

ITEMDB_MAPS = [
    "allItems",
    "prefixes",
    "suffixes",
    "bonusTableAffixes",
    "bonusTables",
    "dbMasteryData",
    "itemSkills",
    "shortNameMapping",
]

NODE_GRAB = r"""
const fs = require('fs');
const files = JSON.parse(process.argv[1]);
const out = {};
globalThis.window = {};
function grab(name, src) {
  const re = new RegExp('window\\.' + name + '\\s*=\\s*(\\{)');
  const m = src.match(re);
  if (!m) throw new Error('no window.' + name);
  let i = m.index + m[0].length - 1, depth = 0, instr = false, esc = false;
  while (i < src.length) {
    const c = src[i];
    if (instr) {
      if (esc) esc = false;
      else if (c === '\\') esc = true;
      else if (c === '"') instr = false;
    } else {
      if (c === '"') instr = true;
      else if (c === '{') depth++;
      else if (c === '}') { depth--; if (depth === 0) break; }
    }
    i++;
  }
  return src.slice(m.index, i + 1);
}
const itemdb = fs.readFileSync(files.itemdb, 'utf8');
for (const name of JSON.parse(process.argv[2])) {
  out[name] = eval(grab(name, itemdb));
}
const calc = fs.readFileSync(files.calc, 'utf8');
out['eSkills'] = eval(grab('eSkills', calc));
process.stdout.write(JSON.stringify(out));
"""

GT_SLOT_TO_SPEC = {
    "weapon1": "Main Hand",
    "weapon2": "Off Hand",
    "head": "Head",
    "chest": "Chest",
    "legs": "Legs",
    "feet": "Feet",
    "hands": "Hands",
    "shoulders": "Shoulders",
    "waist": "Waist",
    "amulet": "Amulet",
    "ring1": "Ring 1",
    "ring2": "Ring 2",
    "medal": "Medal",
    "relic": "Relic",
}

DEFAULT_ATTACK_TAG = "tagSkillDefaultAttackName01"


class UnsupportedConversionError(Exception):
    """The source contains fields the emitted build spec cannot represent."""


def source_unsupported_features(build, maps):
    """Return populated GrimTools fields that this importer cannot preserve.

    This check runs before tag mapping and spec emission.  A source field that
    is ignored here would make the resulting build look valid while changing
    its meaning, so conversion must stop instead.
    """
    data = build["data"]
    e_skills = maps.get("eSkills", {})
    db_mastery = maps.get("dbMasteryData", {})
    auto_cast_targets = {
        skill.get("autoCastSkill")
        for skill in data.get("skills", [])
        if skill.get("autoCastSkill")
    }

    devotion_skills = []
    current_constellation = None
    for skill in data.get("skills", []):
        skill_id = skill.get("name")
        entry = e_skills.get(skill_id, {})
        display_name = entry.get("skillDisplayName", "")
        if "Devotion" in display_name:
            current_constellation = display_name
        is_devotion = "Devotion" in display_name or (
            skill_id in auto_cast_targets and current_constellation is not None
        )
        if skill_id not in db_mastery and is_devotion:
            devotion_skills.append({
                "id": skill_id,
                "level": skill.get("level"),
                "constellation": current_constellation or display_name,
            })

    features = []
    if devotion_skills:
        by_constellation = {}
        for skill in devotion_skills:
            by_constellation.setdefault(skill["constellation"], []).append(
                skill["id"]
            )
        features.append({
            "feature": "devotion_allocations",
            "count": len(devotion_skills),
            "skills": devotion_skills,
            "constellations": {
                name: ids for name, ids in sorted(by_constellation.items())
            },
        })

    ascended = []
    for slot, slot_data in data.get("equipment", {}).items():
        if not isinstance(slot_data, dict):
            continue
        affix = slot_data.get("ascendedAffix")
        if affix:
            ascended.append({"slot": slot, "id": affix})
    if ascended:
        features.append({
            "feature": "ascended_affix_modifiers",
            "count": len(ascended),
            "entries": ascended,
        })

    return features


def validate_source_supported(name, build, maps):
    """Raise with a precise field list before an unsupported spec is emitted."""
    features = source_unsupported_features(build, maps)
    if not features:
        return
    details = []
    for feature in features:
        if feature["feature"] == "devotion_allocations":
            details.append(
                f"devotion allocations ({feature['count']} stars; "
                f"{', '.join(feature['constellations'])})"
            )
        elif feature["feature"] == "ascended_affix_modifiers":
            details.append(
                f"ascendedAffix modifiers ({feature['count']} equipment entries)"
            )
    raise UnsupportedConversionError(
        f"{name}: unsupported source fields cannot be represented faithfully: "
        + "; ".join(details)
    )


def rejection_report(builds, maps, error):
    """Build a stable, reviewable report for a rejected conversion."""
    return {
        "status": "rejected",
        "reason": str(error),
        "builds": {
            name: {
                "unsupported": source_unsupported_features(build, maps),
            }
            for name, build in sorted(builds.items())
            if source_unsupported_features(build, maps)
        },
    }


def write_rejection_report(path, builds, maps, error):
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        json.dump(rejection_report(builds, maps, error), f, indent=1)
        f.write("\n")

GT_SKIP_NUMERIC = {
    "k", "i", "h", "p", "o", "f", "l", "n", "a", "c", "d", "b", "m", "MI",
    "maxAffixes", "mods", "cls", "itemSkillName", "itemSkillLevelEq",
    "itemSkillAutoController", "templateName", "artifactName",
    "artifactCreationCost", "artifactCreateQuantity", "forcedRelicCompletion",
    "fromBlacksmith", "droppable", "monsterInfrequent",
}

# Class-10 shapeshift abilities granted at the shapeshift's level (see
# eSkills[*].grantedSkills); they cost no skill points in GT's accounting.
GRANTED = set()

SHORTNAMES = {}


def parse_maps(itemdb_path, calc_path):
    cmd = ["node", "-e", NODE_GRAB, json.dumps({"itemdb": itemdb_path, "calc": calc_path}),
           json.dumps(ITEMDB_MAPS)]
    raw = subprocess.run(cmd, check=True, capture_output=True, text=True)
    return json.loads(raw.stdout)


def numeric_fields(entry):
    fields = {}
    for k, v in entry.items():
        if k in GT_SKIP_NUMERIC or isinstance(v, (str, bool, list, dict)):
            continue
        if isinstance(v, (int, float)):
            fields[k] = float(v)
    return fields


def match_score(gt_numeric, rec_fields):
    matched, total = 0, 0
    for name, gt_value in gt_numeric.items():
        values = rec_fields.get(name)
        if not values:
            continue
        total += 1
        if any(isinstance(v, (int, float)) and abs(float(v) - gt_value) < 0.51
               for v in values):
            matched += 1
    return matched, total


def pick_candidate(candidates, gt_entry):
    """Pick the local record whose stats match the GT entry; (None, why)."""
    if not candidates:
        return None, "no candidates"
    gt_numeric = numeric_fields(gt_entry)
    if not gt_numeric:
        return None, "GT entry has no numeric stats to match"
    best = None
    for cand in candidates:
        score = match_score(gt_numeric, cand["fields"])
        if best is None or score > best[1]:
            best = (cand, score)
    cand, (matched, total) = best
    if matched < total:
        return None, f"stats match {matched}/{total}"
    return cand, f"stats match {matched}/{total}"


def run_map_tags(gdmm, tags, queries=None):
    tags_file = "/tmp/gt-tags.json"
    request = {"tags": tags}
    if queries:
        request["queries"] = queries
    with open(tags_file, "w", encoding="utf-8") as f:
        json.dump(request, f)
    out_file = "/tmp/gt-map.json"
    subprocess.run([gdmm, "map-tags", tags_file, "--out", out_file], check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    with open(out_file, encoding="utf-8") as f:
        data = json.load(f)
    missing = data.pop("_missing", [])
    if missing:
        print(f"map-tags: no local candidate for tags: {missing}")
    return data


def run_final_map(gdmm, tag_requests, queries):
    return run_map_tags(gdmm, sorted(tag_requests), queries=queries or None)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--itemdb", required=True, help="path to the fetched itemdb.js")
    ap.add_argument("--calc", required=True, help="path to the fetched calc.js")
    ap.add_argument("--raw-dir", default="target/gdmm/gt-raw", help="buildInfo JSONs")
    ap.add_argument("--out-dir", default="fixtures/gt-builds", help="spec output")
    ap.add_argument("--status-out", default=None,
                    help="rejection report path (defaults beside --out-dir)")
    ap.add_argument("--gdmm", default="target/release/gd-cli", help="gdmm binary")
    args = ap.parse_args()

    global SHORTNAMES, GRANTED
    maps = parse_maps(args.itemdb, args.calc)
    all_items, prefixes, suffixes = maps["allItems"], maps["prefixes"], maps["suffixes"]
    bta, bonus_tables = maps["bonusTableAffixes"], maps["bonusTables"]
    db_mastery = maps["dbMasteryData"]
    SHORTNAMES = maps["shortNameMapping"]
    GRANTED = {g for entry in maps["eSkills"].values()
               for g in (entry.get("grantedSkills") or [])}

    names = sorted(f[:-5] for f in os.listdir(args.raw_dir) if f.endswith(".json"))
    if not names:
        sys.exit(f"no buildInfo JSONs under {args.raw_dir}")
    builds = {n: json.load(open(os.path.join(args.raw_dir, f"{n}.json"), encoding="utf-8"))
              for n in names}

    # Validate the source before any mapping or output.  Existing output files
    # are intentionally left untouched when a source cannot be represented.
    try:
        for name, build in builds.items():
            validate_source_supported(name, build, maps)
    except UnsupportedConversionError as error:
        status_out = args.status_out or os.path.join(
            os.path.dirname(args.out_dir) or ".", "conversion-rejected.json"
        )
        write_rejection_report(status_out, builds, maps, error)
        sys.exit(str(error))

    tag_requests = {DEFAULT_ATTACK_TAG}
    missing_gt_ids = []
    per_build = {}

    for name, build in builds.items():
        info = {"item_tags": {}, "affix_tags": {}, "skill_tags": {},
                "granted_skills": {}, "mastery_skills": {}, "relic_bonus": None}
        data = build["data"]
        for sk in data["skills"]:
            sk_id = sk["name"]
            m = db_mastery.get(sk_id)
            if not m:
                continue
            if m.get("isMastery"):
                info["mastery_skills"][sk_id] = (sk["level"], m["name"])
            elif sk_id in GRANTED:
                info["granted_skills"][sk_id] = sk["level"]
            else:
                info["skill_tags"][sk_id] = m["name"]
                tag_requests.add(m["name"])
        mouse1 = (data["quickbar"].get("mouse1") or {}).get("left") or {}
        if mouse1.get("isSkill") and mouse1.get("skillName") != "sk1350":
            sk_id = mouse1.get("skillName")
            m = db_mastery.get(sk_id)
            tag = m["name"] if m else (maps["eSkills"].get(sk_id) or {}).get(
                "skillDisplayName")
            if tag:
                tag_requests.add(tag)
        for gt_slot, slot_data in data["equipment"].items():
            if not slot_data or gt_slot not in GT_SLOT_TO_SPEC:
                continue
            for kind in ("item", "prefix", "suffix", "component", "augment"):
                gt_id = slot_data.get(kind)
                if not gt_id:
                    continue
                if kind in ("prefix", "suffix"):
                    table = prefixes if kind == "prefix" else suffixes
                    entry = table.get(gt_id)
                    tag = entry.get("c") if entry else None
                    if tag:
                        info["affix_tags"][(gt_slot, kind)] = tag
                        tag_requests.add(tag)
                    elif entry is None:
                        missing_gt_ids.append(gt_id)
                    else:
                        info["affix_tags"][(gt_slot, kind)] = None
                else:
                    entry = all_items.get(gt_id)
                    tag = (entry.get("a") or entry.get("d")) if entry else None
                    if not tag:
                        missing_gt_ids.append(gt_id)
                        continue
                    info["item_tags"][(gt_slot, kind)] = tag
                    tag_requests.add(tag)
            relic_bonus = slot_data.get("relicBonus")
            if relic_bonus:
                if relic_bonus not in bta:
                    missing_gt_ids.append(relic_bonus)
                info["relic_bonus"] = relic_bonus
        per_build[name] = info

    # Round 1: map the direct tags; discover the local relic bonus tables.
    candidate_map = run_map_tags(args.gdmm, sorted(tag_requests))
    for name, build in builds.items():
        info = per_build[name]
        if info["relic_bonus"]:
            bta_entry = maps["bonusTableAffixes"][info["relic_bonus"]]
            for n in range(1, 11):
                tag = bta_entry.get(f"augmentSkillName{n}")
                if tag:
                    tag_requests.add(tag)
        tag = info["item_tags"].get(("relic", "item"))
        if not tag:
            continue
        candidates = candidate_map.get(tag, [])
        if len(candidates) != 1:
            print(f"[{name}] relic tag {tag}: {len(candidates)} candidates, "
                  "bonus table walk skipped")
            continue
        table_paths = candidates[0]["fields"].get("bonusTableName")
        if not table_paths:
            print(f"[{name}] relic record has no bonusTableName")
            continue
        tag_requests.add(table_paths[0])

    # Round 2: map the bonus tables; request their completion-bonus members.
    candidate_map = run_map_tags(args.gdmm, sorted(tag_requests))
    for name, build in builds.items():
        info = per_build[name]
        tag = info["item_tags"].get(("relic", "item"))
        if not tag:
            continue
        candidates = candidate_map.get(tag, [])
        if len(candidates) != 1:
            continue
        table_paths = candidates[0]["fields"].get("bonusTableName")
        if not table_paths:
            continue
        table_fields = (candidate_map.get(table_paths[0]) or [{}])[0].get("fields", {})
        for i in range(1, 200):
            member = table_fields.get(f"randomizerName{i}")
            if not member:
                break
            tag_requests.add(member[0])

    # Round 3: final map including the relic completion-bonus members.
    candidate_map = run_map_tags(args.gdmm, sorted(tag_requests))
    for name, build in builds.items():
        info = per_build[name]
        tag = info["item_tags"].get(("relic", "item"))
        if not tag:
            continue
        candidates = candidate_map.get(tag, [])
        if len(candidates) != 1:
            continue
        table_paths = candidates[0]["fields"].get("bonusTableName")
        if not table_paths:
            continue
        table_fields = (candidate_map.get(table_paths[0]) or [{}])[0].get("fields", {})
        for i in range(1, 200):
            member = table_fields.get(f"randomizerName{i}")
            if not member:
                break
            member_records = candidate_map.get(member[0], [])
            if not member_records:
                continue
            for n in range(1, 11):
                for path in member_records[0]["fields"].get(f"augmentSkillName{n}", []):
                    tag_requests.add(path)

    # Tagless affixes (GrimTools entries with no lootRandomizerName): build
    # stats queries — the affix's own numeric fields, plus its skill
    # modifiers' stats (GT modifier ids resolve to stats in itemSkills).
    for name, info in per_build.items():
        for tag in info["skill_tags"].values():
            for c in candidate_map.get(tag, []):
                base = buff_base_path(c["path"])
                if base:
                    tag_requests.add(base)
        for class_id in builds[name]["masteries"]:
            tag_requests.add(f"records/skills/playerclass{int(class_id):02d}/"
                             f"_classtree_class{int(class_id):02d}.dbr")
    queries = []
    tagless_queries = {}
    for name, info in per_build.items():
        data = builds[name]["data"]
        for (gt_slot, kind), tag in info["affix_tags"].items():
            if tag is not None:
                continue
            gt_id = data["equipment"][gt_slot][kind]
            table = maps["prefixes"] if kind == "prefix" else maps["suffixes"]
            entry = table[gt_id]
            affix_q = len(queries)
            affix_fields = {"Class": ["LootRandomizer"]}
            affix_fields.update({k: [v] for k, v in numeric_fields(entry).items()})
            queries.append({"fields": affix_fields})
            mod_qs = []
            for n in range(1, 11):
                mid = entry.get(f"modifierSkillName{n}")
                if not mid:
                    continue
                mstats = numeric_fields(maps["itemSkills"].get(mid, {}))
                if not mstats:
                    continue
                mod_qs.append(len(queries))
                mod_fields = {"Class": ["Skill_Modifier"]}
                mod_fields.update({k: [v] for k, v in mstats.items()})
                queries.append({"fields": mod_fields})
            tagless_queries[(name, gt_slot, kind)] = (affix_q, mod_qs)

    # Final pass: include records queued after the previous tag walk, notably
    # the class-tree records needed to validate allocated skills.
    candidate_map.update(run_final_map(args.gdmm, tag_requests, queries))

    for tag, cands in sorted(candidate_map.items()):
        if len(cands) > 1:
            print(f"multi-candidate tag {tag}: {len(cands)}")

    os.makedirs(args.out_dir, exist_ok=True)
    for name in names:
        spec, report, unresolved = build_spec(
            name, builds[name], per_build[name], maps, candidate_map,
            tagless_queries)
        out_path = os.path.join(args.out_dir, f"{name}.json")
        with open(out_path, "w", encoding="utf-8") as f:
            json.dump(spec, f, indent=1)
            f.write("\n")
        print(f"== {name} -> {out_path}")
        validate_emitted_spec(args.gdmm, out_path, report)
        for line in report:
            print("  " + line)
        print()


def validate_emitted_spec(gdmm, out_path, report):
    """Check the emitted spec without changing or dropping source fields."""
    run = subprocess.run([gdmm, "build", str(out_path)],
                         capture_output=True, text=True)
    if run.returncode == 0:
        return
    report.append("gdmm build rejected the emitted spec; source fields were kept:")
    for line in run.stderr.splitlines():
        if line.startswith("Error") or line.startswith("  [Error]"):
            report.append("  " + line.strip())


def build_spec(name, build, info, maps, candidate_map, tagless_queries=None):
    tagless_queries = tagless_queries or {}
    data = build["data"]
    bio = data["bio"]
    report = []
    unresolved = []

    attributes = [
        (bio["physique"] - 50) // 8,
        (bio["cunning"] - 50) // 8,
        (bio["spirit"] - 50) // 8,
    ]
    for label, attr, raw in (("physique", attributes[0], bio["physique"]),
                             ("cunning", attributes[1], bio["cunning"]),
                             ("spirit", attributes[2], bio["spirit"])):
        if raw != 50 + 8 * attr:
            report.append(f"attribute {label}: raw {raw} not 50 + 8*{attr}")

    classes = [int(m) for m in build["masteries"]]
    mastery_skills = {class_of_tag(tag): level for level, tag in info["mastery_skills"].values()}
    missing_mastery = [c for c in classes if c not in mastery_skills]
    mastery = [mastery_skills.get(c, 50) for c in classes]
    if missing_mastery:
        report.append(f"mastery levels missing for classes {missing_mastery}: {mastery_skills}")

    skills = {}
    tree_skills = collect_tree_skills(candidate_map, classes)
    for sk_id, tag in info["skill_tags"].items():
        level = level_of(data, sk_id)
        path = pick_skill(candidate_map.get(tag, []), report, f"skill {sk_id}",
                          candidate_map, tree_skills)
        if path and level is not None:
            skills[path] = level
        elif level is not None:
            report.append(f"skill {sk_id} ({tag}): not a class-tree skill "
                          "(pet sub-skill), excluded from the spec")
            unresolved.append(("skill", sk_id))
        else:
            unresolved.append(("skill", sk_id))

    gear = {}
    all_items = maps["allItems"]
    for (gt_slot, kind), tag in info["item_tags"].items():
        spec_slot = GT_SLOT_TO_SPEC[gt_slot]
        gt_id = data["equipment"][gt_slot][kind]
        cand, note = pick_candidate(candidate_map.get(tag, []), all_items.get(gt_id, {}))
        if not cand:
            unresolved.append((f"{spec_slot}/{kind}", gt_id))
            report.append(f"{spec_slot} {kind} {gt_id} ({tag}): unresolved ({note})")
            continue
        gear.setdefault(spec_slot, {})[kind] = cand["path"]

    for (gt_slot, kind), tag in info["affix_tags"].items():
        spec_slot = GT_SLOT_TO_SPEC[gt_slot]
        table = maps["prefixes"] if kind == "prefix" else maps["suffixes"]
        gt_id = data["equipment"][gt_slot][kind]
        entry = table[gt_id]
        if tag:
            candidates = candidate_map.get(tag, [])
        else:
            candidates = tagless_candidates(
                candidate_map, tagless_queries, info, name, gt_slot, kind,
                entry, report)
        cand, note = pick_candidate(candidates, entry)
        if not cand:
            unresolved.append((f"{spec_slot}/{kind}", gt_id))
            report.append(f"{spec_slot} {kind} {gt_id} ({tag}): unresolved ({note})")
            continue
        if "/prefixunique/" in cand["path"] or "/suffixunique/" in cand["path"]:
            unresolved.append((f"{spec_slot}/{kind}", gt_id))
            report.append(f"{spec_slot} {kind} {gt_id}: unique affix {cand['path']} "
                          "is not in gdmm's affix pools (model gap)")
            continue
        gear.setdefault(spec_slot, {})[kind] = cand["path"]

    one_hand = {"WeaponMelee_Sword", "WeaponMelee_Axe", "WeaponMelee_Mace",
                "WeaponMelee_Dagger", "WeaponMelee_Scepter",
                "WeaponHunting_Ranged1h"}
    mh = gear.get("Main Hand", {}).get("item")
    oh = gear.get("Off Hand", {}).get("item")
    mh_class = next((c["class"] for cands in candidate_map.values() for c in cands
                     if c["path"] == mh), None)
    oh_class = next((c["class"] for cands in candidate_map.values() for c in cands
                     if c["path"] == oh), None)
    if mh and oh and mh_class and mh_class.endswith("2h"):
        report.append("Off Hand dropped: GrimTools clears weapon2 when weapon1 "
                      "is two-handed")
        del gear["Off Hand"]
    elif mh and oh and mh_class in one_hand and oh_class in one_hand:
        report.append("Off Hand dropped: dual-wielding two one-hand weapons "
                      "requires a set-tier dual-wield grant that this build "
                      "has no set for (gdmm validator TwoHandWithOffhand)")
        del gear["Off Hand"]

    relic_bonus_id = info["relic_bonus"]
    if relic_bonus_id:
        relic_path = gear.get("Relic", {}).get("item")
        table_path = None
        if relic_path:
            for cands in candidate_map.values():
                for c in cands:
                    if c["path"] == relic_path:
                        table_path = c["fields"].get("bonusTableName", [None])[0]
        if table_path:
            table_cands = candidate_map.get(table_path, [])
            table_fields = table_cands[0]["fields"] if table_cands else {}
            local_order = []
            for i in range(1, 200):
                names = table_fields.get(f"randomizerName{i}")
                if not names:
                    break
                local_order.append(names[0])
            members = [next((c for cands in candidate_map.values() for c in cands
                             if c["path"] == path), None) for path in local_order]
            members = [m for m in members if m]
            gt_order = list(bonus_tables_of(maps, relic_bonus_id))
            if relic_bonus_id not in gt_order:
                report.append(f"relic_bonus {relic_bonus_id}: not in its GT bonus table")
            elif len(gt_order) != len(local_order):
                report.append(f"relic table size mismatch: GT {len(gt_order)} "
                              f"vs local {len(local_order)}")
            else:
                bta_entry = maps["bonusTableAffixes"][relic_bonus_id]
                path_to_tag = {
                    c["path"]: tag
                    for tag, cands in candidate_map.items()
                    if not tag.startswith("_") and not tag.startswith("records/")
                    for c in cands
                }
                bta_tags = {bta_entry[f"augmentSkillName{n}"]
                            for n in range(1, 11)
                            if bta_entry.get(f"augmentSkillName{n}")}

                def tag_score(member):
                    got = set()
                    for n in range(1, 11):
                        for p in member["fields"].get(f"augmentSkillName{n}", []):
                            if p in path_to_tag:
                                got.add(path_to_tag[p])
                            else:
                                for rec in candidate_map.get(p, []):
                                    for bp in rec["fields"].get("buffSkillName", []):
                                        if bp in path_to_tag:
                                            got.add(path_to_tag[bp])
                    return len(bta_tags & got)

                matches = [m for m in members
                           if pick_candidate([m], bta_entry)[0]]
                if bta_tags:
                    scored = [(tag_score(m), m) for m in matches]
                    best = max((s for s, _ in scored), default=0)
                    if best > 0:
                        matches = [m for s, m in scored if s == best]
                if len(matches) == 1:
                    gear.setdefault("Relic", {})["relic_bonus"] = matches[0]["path"]
                elif not matches:
                    unresolved.append(("Relic/relic_bonus", relic_bonus_id))
                    report.append(f"relic_bonus {relic_bonus_id}: no table member "
                                  "matches its stats")
                else:
                    report.append(f"relic_bonus {relic_bonus_id}: {len(matches)} "
                                  "table members match (identical bonuses), picked "
                                  f"{matches[0]['path']}")
                    gear.setdefault("Relic", {})["relic_bonus"] = matches[0]["path"]
        else:
            unresolved.append(("Relic/relic_bonus", relic_bonus_id))
            report.append("relic bonus skipped: relic item unresolved")

    main_skill = None
    tree_skills = collect_tree_skills(candidate_map, classes)
    mouse1 = (data["quickbar"].get("mouse1") or {}).get("left") or {}
    if mouse1.get("isSkill") and mouse1.get("skillName"):
        sk_id = mouse1["skillName"]
        if sk_id == "sk1350":
            cand = pick_default_attack(candidate_map.get(DEFAULT_ATTACK_TAG, []))
            if cand:
                main_skill = cand["path"]
        else:
            m = maps["dbMasteryData"].get(sk_id)
            tag = m["name"] if m else (maps["eSkills"].get(sk_id) or {}).get("skillDisplayName")
            main_skill = (pick_skill(candidate_map.get(tag, []), report,
                                     f"main skill {sk_id}", candidate_map,
                                     tree_skills) if tag else None)
        if not main_skill:
            report.append(f"main skill {sk_id}: no Skill_WeaponPool_Default candidate")
    else:
        report.append("quickbar mouse1: no skill bound")

    spec = {
        "attributes": attributes,
        "classes": classes,
        "mastery": mastery,
        "skills": skills,
        "gear": gear,
    }
    if main_skill:
        spec["main_skill"] = main_skill
    spec["source"] = {
        "gt_build": name,
        "gt_url": build.get("gt_url", ""),
        "created_for_build": build.get("created_for_build"),
        "level": bio["level"],
    }

    allocated = sum(skills.values())
    total = allocated + sum(mastery) + int(bio.get("skillPoints", 0))
    report.append(f"attributes {attributes} (sum {sum(attributes)})")
    report.append(f"classes {classes}, mastery {mastery}")
    report.append(f"skills: {len(skills)} mapped, {allocated} pts allocated "
                  f"(granted, not mapped: {sorted(info['granted_skills'])}); "
                  f"total incl. mastery + unspent = {total} (budget 250)")
    report.append(f"main_skill: {main_skill}")
    slots = sum(1 for s in data["equipment"]
                if s in GT_SLOT_TO_SPEC and data["equipment"][s])
    report.append(f"gear: {len(gear)}/{slots} slots mapped")
    if unresolved:
        report.append(f"UNRESOLVED ({len(unresolved)}):")
        for kind, gt_id in unresolved:
            report.append(f"  {kind} {gt_id}")
    return spec, report, unresolved


def level_of(data, sk_id):
    for s in data["skills"]:
        if s["name"] == sk_id:
            return s["level"]
    return None


def class_of_tag(tag):
    """Class id from a mastery name tag: tagClass03SkillName00A -> 3,
    tagGDX3Class10SkillName00A -> 10."""
    m = re.search(r"Class(?:GDX\d+)?(\d{2})SkillName", tag)
    return int(m.group(1)) if m else 0


def bonus_tables_of(maps, bta_id):
    for members in maps["bonusTables"].values():
        if bta_id in members:
            return members.keys()
    return []


def is_ultimate_variant(path):
    """GD ultimate-variant records append 'b' to the variant number segment
    (e.g. petskill_xxxwrath1b_buff.dbr vs petskill_xxxwrath1_buff.dbr)."""
    return re.search(r"[0-9]+b[_.]", path) is not None


def buff_base_path(path):
    """The toggle/buff wrapper records carry the display tag; the tree
    skill is the record that buffs them (X_buff.dbr -> X.dbr)."""
    for suffix in ("_buff_debuff.dbr", "_debuff.dbr", "_buff.dbr",
                   "debuff.dbr", "buff.dbr"):
        if path.endswith(suffix):
            return path[: -len(suffix)] + ".dbr"
    return None


def collect_tree_skills(candidate_map, classes):
    """The allocatable skills of the build's classes: the game's own
    _classtree_classNN records list them in their skillNameN fields."""
    out = set()
    for class_id in classes:
        tree_path = (f"records/skills/playerclass{class_id:02d}/"
                     f"_classtree_class{class_id:02d}.dbr")
        for rec in candidate_map.get(tree_path, []):
            for name, values in rec["fields"].items():
                if name.startswith("skillName") and values:
                    out.add(values[0])
    return out


def pick_skill(candidates, report, label, candidate_map, tree_skills):
    if len(candidates) == 1:
        return prefer_buff_base(candidates[0], candidate_map, report, label,
                                tree_skills)
    class_skills = [c for c in candidates
                    if c["path"].startswith("records/skills/playerclass")]
    if len(class_skills) == 1:
        return prefer_buff_base(class_skills[0], candidate_map, report, label,
                                tree_skills)
    base = [c for c in class_skills if not is_ultimate_variant(c["path"])]
    if len(base) == 1:
        report.append(f"{label}: {len(candidates)} candidates, picked the base "
                      f"variant {base[0]['path']}")
        return prefer_buff_base(base[0], candidate_map, report, label,
                                tree_skills)
    report.append(f"{label}: {len(candidates)} candidates, unresolved")
    return None


def prefer_buff_base(candidate, candidate_map, report, label, tree_skills):
    """If the tag lives on a buff wrapper, the build must allocate the tree
    record that buffs it (X_buff.dbr -> X.dbr via buffSkillName)."""
    base = buff_base_path(candidate["path"])
    if not base:
        return candidate["path"] if candidate["path"] in tree_skills else None
    records = candidate_map.get(base, [])
    for rec in records:
        if rec["path"] != base:
            continue
        chain = {candidate["path"]}
        current = rec
        for _ in range(4):
            nxt = current["fields"].get("buffSkillName", [])
            if not nxt or nxt[0] not in chain:
                break
            if nxt[0] == candidate["path"]:
                if base in tree_skills:
                    report.append(f"{label}: {candidate['path']} is a buff "
                                  f"wrapper; allocating {base}")
                    return base
                return None
            chain.add(nxt[0])
            current = next((r for cands in candidate_map.values() for r in cands
                            if r["path"] == nxt[0]), None)
            if current is None:
                break
    return candidate["path"] if candidate["path"] in tree_skills else None


def tagless_candidates(candidate_map, tagless_queries, info, name, gt_slot,
                       kind, entry, report):
    """Candidates for a GrimTools affix that has no lootRandomizerName:
    first the slot item's itemNameOnly records, then a stats query
    (affix stats + the skill modifiers' stats from GT's itemSkills)."""
    item_tag = info["item_tags"].get((gt_slot, "item"))
    by_item = [c for c in candidate_map.get(item_tag, [])
               if item_tag in (c["fields"].get("itemNameOnly") or [])]
    if by_item and pick_candidate(by_item, entry)[0]:
        return by_item
    key = (name, gt_slot, kind)
    if key not in tagless_queries:
        return []
    affix_q, mod_qs = tagless_queries[key]
    hits = [c for c in candidate_map.get(f"_query{affix_q}", [])
            if (c["fields"].get("Class") or [None])[0] == "LootRandomizer"]
    mod_paths = [c["path"] for qi in mod_qs
                 for c in candidate_map.get(f"_query{qi}", [])]
    if mod_paths:
        linked = [h for h in hits if any(
            (h["fields"].get(f"modifierSkillName{n}") or []) and any(
                m in h["fields"][f"modifierSkillName{n}"] for m in mod_paths)
            for n in range(1, 11))]
        if linked:
            hits = linked
    if not hits:
        report.append(f"{GT_SLOT_TO_SPEC[gt_slot]} {kind} ({key[1]}): "
                      "stats query found nothing")
        return []
    gt_numeric = numeric_fields(entry)
    full = [c for c in hits
            if match_score(gt_numeric, c["fields"])[0] == len(gt_numeric)]
    if len(full) == 1:
        return full
    if entry.get("onlyForItems"):
        uniq = [c for c in full if "/suffixunique/" in c["path"]
                or "/prefixunique/" in c["path"]]
        if len(uniq) == 1:
            return uniq
        if len(uniq) > 1:
            item_cands = candidate_map.get(item_tag, [])
            desc = (item_cands[0]["fields"].get("FileDescription") or [""])[0] \
                if item_cands else ""
            slug = re.sub(r"[^a-z0-9]", "", desc.lower())
            if slug:
                slugged = [c for c in uniq
                           if slug in re.sub(r"[^a-z0-9]", "",
                                             c["path"].split("/")[-1])]
                if len(slugged) == 1:
                    return slugged
    return full if len(full) == 1 else []


def pick_default_attack(candidates):
    for c in candidates:
        if c["class"] == "Skill_WeaponPool_Default":
            return c
    return None


if __name__ == "__main__":
    main()
