#!/usr/bin/env python3
"""Convert GrimTools calc build exports to gdmm build specs.

Pipeline:
  1. Parse the GrimTools item database (itemdb.js) and calc data (calc.js)
     with node (they are JS object literals, not JSON), keeping maps keyed
     by GT IDs and extracting the primary devotion constellation/button graph.
  2. For each buildInfo JSON under the raw dir, collect the GT ID -> name-tag
     lookups: itemNameTag in `a`, affix tags in `c`, component/enchant/relic
     name tags in `d`, class skill tags in dbMasteryData.
  3. Resolve devotion IDs through exact local constellation tag, affinity,
     button ordinal, button record, and skillName paths. Resolve other tags
     to local records with `gdmm map-tags`, then match numeric fields.
     Relic completion bonuses (bta) are mapped through each relic's bonus
     table on both sides.
  4. Reject unrepresented source fields before emitting any build spec;
     otherwise emit under fixtures/gt-builds/<name>.json.

Requires: node (itemdb.js parsing), a release build of gdmm, and the game
data auto-discovered by gdmm.
"""

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile

ITEMDB_MAPS = [
    "allItems",
    "ascensionAffixes",
    "ascensionAffixData",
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
const devotionButtons = {};
const devotionGraph = [];
const constellationRe = /devotionConstellation\d+\s*:\s*\{/g;
let match;
while ((match = constellationRe.exec(calc))) {
  const start = constellationRe.lastIndex - 1;
  let i = start, depth = 0, instr = false, quote = '', esc = false;
  for (; i < calc.length; i++) {
    const c = calc[i];
    if (instr) {
      if (esc) esc = false;
      else if (c === '\\') esc = true;
      else if (c === quote) instr = false;
    } else if (c === '"' || c === "'") { instr = true; quote = c; }
    else if (c === '{') depth++;
    else if (c === '}' && --depth === 0) { i++; break; }
  }
  const constellation = eval('(' + calc.slice(start, i) + ')');
  const constellationId = match[0].match(/devotionConstellation\d+/)[0];
  const graphButtons = [];
  for (const [key, button] of Object.entries(constellation)) {
    if (/^devotionButton\d+$/.test(key) && button.X) {
      if (Object.prototype.hasOwnProperty.call(devotionButtons, button.X)) {
        throw new Error('duplicate devotion button skill ' + button.X);
      }
      devotionButtons[button.X] = {
        constellation: constellation.ta || '',
        constellation_id: constellationId,
        button: Number(key.match(/\d+/)[0]),
      };
      graphButtons.push({button: Number(key.match(/\d+/)[0]), skill_id: button.X});
    }
  }
  const affinities = [];
  for (let n = 1; n <= 5; n++) {
    if (constellation[`affinityGivenName${n}`] || constellation[`affinityRequiredName${n}`]) {
      affinities.push({
        given_name: constellation[`affinityGivenName${n}`] || null,
        given: constellation[`affinityGiven${n}`] || 0,
        required_name: constellation[`affinityRequiredName${n}`] || null,
        required: constellation[`affinityRequired${n}`] || 0,
      });
    }
  }
  devotionGraph.push({id: constellationId, tag: constellation.ta || '',
                      affinities, buttons: graphButtons});
  constellationRe.lastIndex = i;
}
out['devotionButtons'] = devotionButtons;
out['devotionGraph'] = devotionGraph;
process.stdout.write(JSON.stringify(out));
"""

# A GT skill ID only has meaning with the calc.js snapshot that assigned it.
# This adapter is deliberately limited to the current 1.3.0.8 batch.
GT_MAPPING_ADAPTERS = {
    "1.3.0.8": {
        "itemdb.js": "a2b5f1f3e2c8ca08e5bfc2933dd890a5313a06dba7b7036770c72a133e051842",
        "calc.js": "263c223b5efcd8aaf57dcf4b46913dac844f3521f969de3863756c4419ae0964",
    },
}
GT_ASSET_URLS = {
    "itemdb.js": "https://www.grimtools.com/db/itemdb/itemdb.js?1789115170",
    "calc.js": "https://www.grimtools.com/calc/calc.js?1789115170",
}
GT_BUILD_URLS = {
    "cabalist_ZoXG4R9N": "https://www.grimtools.com/calc/ZoXG4R9N",
    "cold_conjurer_NnMYM8AZ": "https://www.grimtools.com/calc/NnMYM8AZ",
    "conjurer_2ELAo6PN": "https://www.grimtools.com/calc/2ELAo6PN",
    "ritualist_N4DWQyxN": "https://www.grimtools.com/calc/N4DWQyxN",
}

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

class UnsupportedConversionError(Exception):
    """The source contains fields the emitted build spec cannot represent."""


def validate_mapping_lineage(source_version, itemdb_path, calc_path):
    """Require the payload version and exact lookup bytes for this adapter."""
    expected = GT_MAPPING_ADAPTERS.get(source_version)
    if expected is None:
        raise UnsupportedConversionError(
            f"source version {source_version!r} has no pinned GT lookup adapter"
        )
    for label, path in (("itemdb.js", itemdb_path), ("calc.js", calc_path)):
        with open(path, "rb") as asset:
            observed = hashlib.sha256(asset.read()).hexdigest()
        if observed != expected[label]:
            raise UnsupportedConversionError(
                f"{label} lookup SHA-256 {observed} does not match the "
                f"{source_version} adapter {expected[label]}"
            )


def devotion_skill_rows(build, maps):
    """Separate graph-listed devotion stars from other GT skill rows."""
    buttons = maps.get("devotionButtons", {})
    rows = []
    unknown = []
    for row in build.get("data", {}).get("skills", []):
        skill_id = row.get("name")
        if skill_id in buttons:
            rows.append({
                "id": skill_id,
                "level": row.get("level"),
                "constellation": buttons[skill_id]["constellation"],
                "constellation_id": buttons[skill_id]["constellation_id"],
                "button": buttons[skill_id]["button"],
            })
        elif skill_id not in maps.get("dbMasteryData", {}):
            unknown.append(skill_id)
    return rows, unknown


def local_constellation_signature(fields):
    """Return the UI button ordinals and affinities from a Store row."""
    ordinals = sorted(
        int(key[len("devotionButton"):]) for key in fields
        if key.startswith("devotionButton")
    )
    affinities = []
    for index in range(1, 6):
        given_name = (fields.get(f"affinityGivenName{index}") or [None])[0]
        given = (fields.get(f"affinityGiven{index}") or [0])[0]
        required_name = (fields.get(f"affinityRequiredName{index}") or [None])[0]
        required = (fields.get(f"affinityRequired{index}") or [0])[0]
        if given_name or required_name:
            affinities.append((given_name, float(given), required_name,
                               float(required)))
    return ordinals, affinities


def source_constellation_signature(graph):
    """Return the corresponding structural signature from pinned calc.js."""
    return (
        sorted(button["button"] for button in graph["buttons"]),
        [(row["given_name"], float(row["given"]), row["required_name"],
          float(row["required"])) for row in graph["affinities"]],
    )


def resolve_devotion_button_paths(builds, maps, constellation_records):
    """Resolve GT devotion IDs through tag, affinity, and the UI button graph."""
    graphs = {graph["id"]: graph for graph in maps.get("devotionGraph", [])}
    by_tag = {}
    for record in constellation_records:
        tag = (record.get("fields", {}).get("constellationDisplayTag") or [None])[0]
        if tag:
            by_tag.setdefault(tag, []).append(record)

    resolved = {}
    errors = {}
    for name, build in builds.items():
        stars, unknown = devotion_skill_rows(build, maps)
        mapping = {}
        for star in stars:
            graph = graphs.get(star["constellation_id"])
            if graph is None or not graph["tag"]:
                errors.setdefault(name, []).append(
                    f"{star['id']}: missing pinned constellation graph"
                )
                continue
            signature = source_constellation_signature(graph)
            matches = [record for record in by_tag.get(graph["tag"], [])
                       if local_constellation_signature(record["fields"]) == signature]
            if len(matches) != 1:
                errors.setdefault(name, []).append(
                    f"{star['id']}: {len(matches)} local constellation records match "
                    f"tag, affinity, and button graph"
                )
                continue
            field = f"devotionButton{star['button']}"
            button_paths = matches[0]["fields"].get(field, [])
            if len(button_paths) != 1 or not isinstance(button_paths[0], str):
                errors.setdefault(name, []).append(
                    f"{star['id']}: {matches[0]['path']} has no unique {field} record"
                )
                continue
            mapping[star["id"]] = button_paths[0]
        if unknown:
            errors.setdefault(name, []).extend(
                f"{skill_id}: source skill ID is not in the pinned graph"
                for skill_id in unknown
            )
        if len(mapping) != len(stars):
            errors.setdefault(name, []).append(
                "source devotion rows do not have distinct resolved button paths"
            )
        resolved[name] = mapping
    return resolved, errors


def resolve_devotion_skill_paths(builds, button_paths, button_records):
    """Resolve exact button record paths to their unique local skill paths."""
    resolved = {}
    errors = {}
    for name, mapping in button_paths.items():
        skill_paths = {}
        for skill_id, button_path in mapping.items():
            candidates = button_records.get(button_path, [])
            if len(candidates) != 1:
                errors.setdefault(name, []).append(
                    f"{skill_id}: {button_path} has {len(candidates)} local records"
                )
                continue
            values = candidates[0]["fields"].get("skillName", [])
            if len(values) != 1 or not isinstance(values[0], str):
                errors.setdefault(name, []).append(
                    f"{skill_id}: {button_path} has no unique skillName path"
                )
                continue
            skill_paths[skill_id] = values[0]
        by_path = {}
        for skill_id, skill_path in skill_paths.items():
            by_path.setdefault(skill_path, []).append(skill_id)
        for skill_path, skill_ids in by_path.items():
            if len(skill_ids) > 1:
                errors.setdefault(name, []).append(
                    f"{skill_path}: multiple GT star IDs resolve to this skill path"
                )
        resolved[name] = skill_paths
    # The `builds` argument makes missing build maps visible instead of
    # silently returning a partial source set.
    for name in builds:
        resolved.setdefault(name, {})
    return resolved, errors


def source_unsupported_features(build, maps, resolved_devotion_paths=None,
                                devotion_resolution_errors=None):
    """Return populated semantic fields that cannot enter a faithful BuildSpec."""
    data = build["data"]
    devotion_skills, unknown_skills = devotion_skill_rows(build, maps)
    resolved_devotion_paths = resolved_devotion_paths or {}
    missing_devotion_paths = [
        row for row in devotion_skills
        if not resolved_devotion_paths.get(row["id"])
    ]
    features = []
    if missing_devotion_paths or devotion_resolution_errors:
        features.append({
            "feature": "devotion_star_record_paths",
            "reason": "GT devotion button IDs lack a unique local skill path",
            "count": max(len(missing_devotion_paths),
                         len(devotion_resolution_errors or [])),
            "entries": missing_devotion_paths,
            "resolution_errors": devotion_resolution_errors or [],
        })
    if unknown_skills:
        features.append({
            "feature": "unclassified_skill_rows",
            "reason": "skill ID is neither a pinned devotion button nor in dbMasteryData",
            "count": len(unknown_skills),
            "ids": unknown_skills,
        })

    bindings = [
        {"source_path": f"data.skills[{index}].autoCastSkill",
         "skill_id": row.get("name"), "target_id": row["autoCastSkill"]}
        for index, row in enumerate(data.get("skills", []))
        if row.get("autoCastSkill")
    ]
    if bindings:
        features.append({
            "feature": "devotion_proc_bindings",
            "reason": "GT source-skill-to-target-star edges are not conserved against local proc bindings",
            "count": len(bindings),
            "entries": bindings,
        })

    item_skills = data.get("itemSkills", [])
    if item_skills:
        features.append({
            "feature": "item_granted_skill_rows",
            "reason": "GT item/grant/binding rows are not verified against gear-derived local grants",
            "count": len(item_skills),
            "entries": item_skills,
        })

    potions = data.get("potions", {})
    if potions:
        features.append({
            "feature": "potion_configuration",
            "reason": "Build has no potion grant/configuration field",
            "entries": potions,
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
            "feature": "ascended_affix_record_paths",
            "reason": "GT ascension IDs need unambiguous local record paths",
            "count": len(ascended),
            "entries": ascended,
        })

    return features


def validate_source_supported(name, build, maps, resolved_devotion_paths=None,
                              devotion_resolution_errors=None):
    """Raise with a precise field list before an unsupported spec is emitted."""
    features = source_unsupported_features(
        build, maps, resolved_devotion_paths, devotion_resolution_errors
    )
    if not features:
        return
    details = []
    for feature in features:
        if feature["feature"] == "devotion_star_record_paths":
            details.append(
                f"{feature['count']} devotion star path mappings are missing or ambiguous"
            )
        elif feature["feature"] == "devotion_proc_bindings":
            details.append(
                f"{feature['count']} GT skill-to-star proc bindings need local verification"
            )
        elif feature["feature"] == "item_granted_skill_rows":
            details.append(f"{feature['count']} unverified item-granted skill rows")
        elif feature["feature"] == "potion_configuration":
            details.append("unrepresented potion configuration")
        elif feature["feature"] == "ascended_affix_record_paths":
            details.append(
                f"{feature['count']} Ascended slot IDs need exact local paths"
            )
        elif feature["feature"] == "unclassified_skill_rows":
            details.append(f"{feature['count']} unclassified GT skill IDs")
    raise UnsupportedConversionError(
        f"{name}: unsupported source fields cannot be represented faithfully: "
        + "; ".join(details)
    )


def rejection_report(builds, maps, error, resolved_devotion_paths=None,
                     devotion_resolution_errors=None):
    """Build a stable, reviewable report for a rejected conversion."""
    return {
        "status": "rejected",
        "reason": str(error),
        "builds": {
            name: {
                "unsupported": source_unsupported_features(
                    build, maps,
                    (resolved_devotion_paths or {}).get(name, {}),
                    (devotion_resolution_errors or {}).get(name, []),
                ),
            }
            for name, build in sorted(builds.items())
            if source_unsupported_features(
                build, maps,
                (resolved_devotion_paths or {}).get(name, {}),
                (devotion_resolution_errors or {}).get(name, []),
            )
        },
    }


def write_rejection_report(path, builds, maps, error, resolved_devotion_paths=None,
                           devotion_resolution_errors=None):
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        json.dump(rejection_report(
            builds, maps, error, resolved_devotion_paths,
            devotion_resolution_errors,
        ), f, indent=1)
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
    """Pick one uniquely best stat match; return ambiguity instead of guessing."""
    if not candidates:
        return None, "no candidates"
    gt_numeric = numeric_fields(gt_entry)
    if not gt_numeric:
        return None, "GT entry has no numeric stats to match"
    best_score = None
    best_candidates = []
    for cand in candidates:
        score = match_score(gt_numeric, cand["fields"])
        if best_score is None or score > best_score:
            best_score = score
            best_candidates = [cand]
        elif score == best_score:
            best_candidates.append(cand)
    matched, total = best_score
    if matched < total:
        return None, f"stats match {matched}/{total}"
    if len(best_candidates) != 1:
        return None, f"{len(best_candidates)} candidates tie at stats match {matched}/{total}"
    return best_candidates[0], f"stats match {matched}/{total}"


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

    versions = {build.get("created_for_build") for build in builds.values()}
    if len(versions) != 1:
        sys.exit(f"mixed or missing source versions cannot share one GT lookup: {sorted(versions)}")
    source_version = next(iter(versions))
    try:
        validate_mapping_lineage(source_version, args.itemdb, args.calc)
    except UnsupportedConversionError as error:
        sys.exit(str(error))
    asset_hashes = dict(GT_MAPPING_ADAPTERS[source_version])
    source_hashes = {
        name: hashlib.sha256(
            open(os.path.join(args.raw_dir, f"{name}.json"), "rb").read()
        ).hexdigest()
        for name in names
    }

    tag_requests = set()
    per_build = {}

    for name, build in builds.items():
        info = {"item_tags": {}, "affix_tags": {}, "skill_tags": {},
                "granted_skills": {}, "mastery_skills": {}, "relic_bonus": None,
                "unresolved": []}
        data = build["data"]
        seen_skill_ids = set()
        for sk in data["skills"]:
            sk_id = sk["name"]
            if sk_id in seen_skill_ids:
                info["unresolved"].append({
                    "field": "data.skills",
                    "source_id": sk_id,
                    "reason": "duplicate source skill rows cannot be merged unambiguously",
                })
                continue
            seen_skill_ids.add(sk_id)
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
        for gt_slot, slot_data in data["equipment"].items():
            if not slot_data:
                continue
            if gt_slot not in GT_SLOT_TO_SPEC:
                info["unresolved"].append({
                    "field": f"data.equipment.{gt_slot}",
                    "source_id": slot_data,
                    "reason": "populated equipment slot has no BuildSpec destination",
                })
                continue
            supported_layers = {
                "item", "prefix", "suffix", "component", "augment",
                "relicBonus", "ascendedAffix",
            }
            for layer, value in slot_data.items():
                if value and layer not in supported_layers:
                    info["unresolved"].append({
                        "field": f"data.equipment.{gt_slot}.{layer}",
                        "source_id": value,
                        "reason": "populated equipment layer has no BuildSpec destination",
                    })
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
                        info["unresolved"].append({
                            "field": f"data.equipment.{gt_slot}.{kind}",
                            "source_id": gt_id,
                            "reason": f"ID is absent from the pinned {kind} lookup",
                        })
                    else:
                        info["affix_tags"][(gt_slot, kind)] = None
                else:
                    entry = all_items.get(gt_id)
                    tag = (entry.get("a") or entry.get("d")) if entry else None
                    if not tag:
                        info["unresolved"].append({
                            "field": f"data.equipment.{gt_slot}.{kind}",
                            "source_id": gt_id,
                            "reason": ("ID is absent from the pinned item lookup" if entry is None
                                       else "pinned item lookup has no local name tag"),
                        })
                        continue
                    info["item_tags"][(gt_slot, kind)] = tag
                    tag_requests.add(tag)
            relic_bonus = slot_data.get("relicBonus")
            if relic_bonus:
                if relic_bonus not in bta:
                    info["unresolved"].append({
                        "field": f"data.equipment.{gt_slot}.relicBonus",
                        "source_id": relic_bonus,
                        "reason": "ID is absent from the pinned relic-bonus lookup",
                    })
                else:
                    info["relic_bonus"] = relic_bonus
        per_build[name] = info

    # Resolve the pinned GT devotion graph through exact local UI records.
    graph_by_id = {graph["id"]: graph for graph in maps["devotionGraph"]}
    devotion_tags = sorted({
        graph_by_id[map_data["devotionButtons"][row["name"]]["constellation_id"]]["tag"]
        for build in builds.values()
        for row in build.get("data", {}).get("skills", [])
        if row.get("name") in maps["devotionButtons"]
    })
    devotion_queries = ([{"fields": {"constellationDisplayTag": devotion_tags}}]
                        if devotion_tags else None)

    # Round 1: map direct tags and constellation identities in one Store pass.
    candidate_map = run_map_tags(
        args.gdmm, sorted(tag_requests), queries=devotion_queries
    )
    constellation_records = candidate_map.pop("_query0", [])
    button_paths, graph_errors = resolve_devotion_button_paths(
        builds, maps, constellation_records
    )
    exact_button_paths = sorted({
        path for mapping in button_paths.values() for path in mapping.values()
    })
    button_records = (run_map_tags(args.gdmm, exact_button_paths)
                      if exact_button_paths else {})
    devotion_paths, button_errors = resolve_devotion_skill_paths(
        builds, button_paths, button_records
    )
    devotion_errors = {
        name: graph_errors.get(name, []) + button_errors.get(name, [])
        for name in builds
        if graph_errors.get(name) or button_errors.get(name)
    }
    try:
        for name, build in builds.items():
            validate_source_supported(
                name, build, maps, devotion_paths.get(name, {}),
                devotion_errors.get(name, []),
            )
    except UnsupportedConversionError as error:
        status_out = args.status_out or os.path.join(
            os.path.dirname(args.out_dir) or ".", "conversion-rejected.json"
        )
        write_rejection_report(
            status_out, builds, maps, error, devotion_paths, devotion_errors
        )
        sys.exit(str(error))

    # Continue the normal mapping rounds after the source-wide semantic gate.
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
        for class_id in source_mastery_ids(builds[name]):
            tag_requests.add(f"records/skills/playerclass{class_id:02d}/"
                             f"_classtree_class{class_id:02d}.dbr")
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

    converted = {}
    for name in names:
        converted[name] = build_spec(
            name, builds[name], per_build[name], maps, candidate_map,
            tagless_queries, source_hash=source_hashes[name],
            asset_hashes=asset_hashes,
            devotion_paths=devotion_paths.get(name, {}))

    try:
        publish_specs(converted, args.out_dir, args.gdmm)
    except UnsupportedConversionError as error:
        status_out = args.status_out or os.path.join(
            os.path.dirname(args.out_dir) or ".", "conversion-rejected.json"
        )
        write_output_rejection(status_out, converted, error)
        sys.exit(str(error))

    for name, (spec, report, _) in converted.items():
        out_path = os.path.join(args.out_dir, f"{name}.json")
        print(f"== {name} -> {out_path}")
        for line in report:
            print("  " + line)
        print()


def validate_emitted_spec(gdmm, out_path):
    """Reject a staged spec unless the canonical CLI accepts it."""
    run = subprocess.run([gdmm, "build", str(out_path)],
                         capture_output=True, text=True)
    if run.returncode == 0:
        return
    details = [line.strip() for line in run.stderr.splitlines()
               if line.startswith("Error") or line.startswith("  [Error]")]
    raise UnsupportedConversionError(
        f"canonical build validation rejected {os.path.basename(out_path)}: "
        + ("; ".join(details) if details else run.stderr.strip() or "unknown error")
    )


def publish_specs(converted, out_dir, gdmm):
    """Validate every complete spec in staging before replacing any output."""
    unresolved = {
        name: rows
        for name, (_, _, rows) in converted.items()
        if rows
    }
    if unresolved:
        details = "; ".join(
            f"{name}: " + ", ".join(
                f"{entry['field']}={entry['source_id']} ({entry['reason']})"
                for entry in rows
            )
            for name, rows in sorted(unresolved.items())
        )
        raise UnsupportedConversionError(
            "ordinary source fields have missing or ambiguous local mappings: " + details
        )

    os.makedirs(out_dir, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".gt-builds-stage-", dir=out_dir) as staging:
        staged = {}
        for name, (spec, _, _) in converted.items():
            path = os.path.join(staging, f"{name}.json")
            with open(path, "w", encoding="utf-8") as f:
                json.dump(spec, f, indent=1)
                f.write("\n")
            validate_emitted_spec(gdmm, path)
            staged[name] = path
        for name, path in staged.items():
            os.replace(path, os.path.join(out_dir, f"{name}.json"))


def write_output_rejection(path, converted, error):
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    report = {
        "status": "rejected",
        "reason": str(error),
        "builds": {
            name: {
                "unresolved": unresolved,
                "source": spec.get("source", {}),
            }
            for name, (spec, _, unresolved) in sorted(converted.items())
            if unresolved
        },
    }
    with open(path, "w", encoding="utf-8") as f:
        json.dump(report, f, indent=2, sort_keys=True)
        f.write("\n")


def build_spec(name, build, info, maps, candidate_map, tagless_queries=None,
               source_hash=None, asset_hashes=None, devotion_paths=None):
    tagless_queries = tagless_queries or {}
    data = build["data"]
    devotion_paths = devotion_paths or {}
    bio = data["bio"]
    report = []
    unresolved = list(info.get("unresolved", []))
    for entry in unresolved:
        report.append(
            f"{entry['field']} {entry['source_id']}: unresolved ({entry['reason']})"
        )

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
            unresolved.append({
                "field": f"data.bio.{label}",
                "source_id": raw,
                "reason": "raw attribute value is not exactly representable in BuildSpec",
            })

    classes = source_mastery_ids(build)
    mastery_skills = {}
    for gt_id, (level, tag) in info["mastery_skills"].items():
        class_id = class_of_tag(tag)
        if class_id in mastery_skills:
            unresolved.append({
                "field": "data.skills",
                "source_id": gt_id,
                "reason": f"multiple source mastery rows map to class {class_id}",
            })
        mastery_skills[class_id] = level
    missing_mastery = [c for c in classes if c not in mastery_skills]
    mastery = [mastery_skills.get(c, 50) for c in classes]
    if missing_mastery:
        report.append(f"mastery levels missing for classes {missing_mastery}: {mastery_skills}")
        unresolved.extend({
            "field": "data.skills",
            "source_id": None,
            "reason": f"mastery level missing for class {class_id}",
        } for class_id in missing_mastery)

    skills = {}
    tree_skills = collect_tree_skills(candidate_map, classes)
    for sk_id, tag in info["skill_tags"].items():
        level = level_of(data, sk_id)
        path = pick_skill(candidate_map.get(tag, []), report, f"skill {sk_id}",
                          candidate_map, tree_skills)
        if path and level is not None:
            if path in skills:
                unresolved.append({
                    "field": "data.skills",
                    "source_id": sk_id,
                    "reason": f"multiple source skill rows map to local path {path}",
                })
            else:
                skills[path] = level
        elif level is not None:
            report.append(f"skill {sk_id} ({tag}): not a class-tree skill "
                          "(pet sub-skill), excluded from the spec")
            unresolved.append({"field": "data.skills", "source_id": sk_id,
                               "reason": "skill tag did not resolve to an allocated class-tree skill"})
        else:
            unresolved.append({"field": "data.skills", "source_id": sk_id,
                               "reason": "skill rank row has no source level"})

    gear = {}
    all_items = maps["allItems"]
    for (gt_slot, kind), tag in info["item_tags"].items():
        spec_slot = GT_SLOT_TO_SPEC[gt_slot]
        gt_id = data["equipment"][gt_slot][kind]
        cand, note = pick_candidate(candidate_map.get(tag, []), all_items.get(gt_id, {}))
        if not cand:
            unresolved.append({"field": f"data.equipment.{gt_slot}.{kind}",
                               "source_id": gt_id,
                               "reason": f"local candidates unresolved ({note})"})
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
            unresolved.append({"field": f"data.equipment.{gt_slot}.{kind}",
                               "source_id": gt_id,
                               "reason": f"local candidates unresolved ({note})"})
            report.append(f"{spec_slot} {kind} {gt_id} ({tag}): unresolved ({note})")
            continue
        if "/prefixunique/" in cand["path"] or "/suffixunique/" in cand["path"]:
            unresolved.append({"field": f"data.equipment.{gt_slot}.{kind}",
                               "source_id": gt_id,
                               "reason": "unique affix is outside the model's legal affix pools"})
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
        report.append("source has an Off Hand alongside a two-handed Main Hand; "
                      "both source layers are retained for central validation")
    elif mh and oh and mh_class in one_hand and oh_class in one_hand:
        report.append("source has two one-hand weapons; both source layers are "
                      "retained for central validation because dual-wield "
                      "requires a set-tier dual-wield grant that this build "
                      "may reject (gdmm validator TwoHandWithOffhand)")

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
            local_members_missing = len(members) != len(local_order)
            gt_order = list(bonus_tables_of(maps, relic_bonus_id))
            if relic_bonus_id not in gt_order:
                unresolved.append({"field": "data.equipment.relic.relicBonus",
                                   "source_id": relic_bonus_id,
                                   "reason": "source relic bonus is not in the mapped local bonus table"})
                report.append(f"relic_bonus {relic_bonus_id}: not in its GT bonus table")
            elif len(gt_order) != len(local_order):
                unresolved.append({"field": "data.equipment.relic.relicBonus",
                                   "source_id": relic_bonus_id,
                                   "reason": "local and source relic bonus tables differ in size"})
                report.append(f"relic table size mismatch: GT {len(gt_order)} "
                              f"vs local {len(local_order)}")
            elif local_members_missing:
                unresolved.append({"field": "data.equipment.relic.relicBonus",
                                   "source_id": relic_bonus_id,
                                   "reason": "one or more local relic table members are unresolved"})
                report.append("relic table has local member paths absent from the mapping results")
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
                    unresolved.append({"field": "data.equipment.relic.relicBonus",
                                       "source_id": relic_bonus_id,
                                       "reason": "no relic table member matches source stats"})
                    report.append(f"relic_bonus {relic_bonus_id}: no table member "
                                  "matches its stats")
                else:
                    unresolved.append({"field": "data.equipment.relic.relicBonus",
                                       "source_id": relic_bonus_id,
                                       "reason": "multiple relic table members match source stats"})
                    report.append(f"relic_bonus {relic_bonus_id}: {len(matches)} "
                                  "table members match; exact source member is "
                                  "ambiguous and was not selected")
        else:
            unresolved.append({"field": "data.equipment.relic.relicBonus",
                               "source_id": relic_bonus_id,
                               "reason": "source relic bonus has no mapped relic table"})
            report.append("relic bonus skipped: relic item unresolved")

    main_skill = None
    report.append("main skill omitted: quickbar commands/actions do not prove a "
                  "valid role-based damage anchor; explicit selection required")

    spec = {
        "level": bio["level"],
        "attributes": attributes,
        "classes": classes,
        "mastery": mastery,
        "skills": skills,
        "gear": gear,
        "devotion_stars": [
            devotion_paths[row["name"]]
            for row in data.get("skills", [])
            if row.get("name") in devotion_paths
        ],
    }
    if main_skill:
        spec["main_skill"] = main_skill
    spec["source"] = {
        "gt_build": name,
        "gt_url": build.get("gt_url") or GT_BUILD_URLS.get(name, ""),
        "created_for_build": build.get("created_for_build"),
        "level": bio["level"],
    }
    if source_hash:
        spec["source"]["gt_payload_sha256"] = source_hash
    if asset_hashes:
        spec["source"]["gt_lookup_assets"] = {
            asset: {"url": GT_ASSET_URLS[asset], "sha256": asset_hashes[asset]}
            for asset in ("itemdb.js", "calc.js")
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
        for entry in unresolved:
            report.append(
                f"  {entry['field']} {entry['source_id']}: {entry['reason']}"
            )
    return spec, report, unresolved


def level_of(data, sk_id):
    for s in data["skills"]:
        if s["name"] == sk_id:
            return s["level"]
    return None


def source_mastery_ids(build):
    """Return source mastery IDs in their indexed class-slot order."""
    masteries = build["masteries"]

    def source_integer(value):
        if isinstance(value, bool):
            raise ValueError
        if isinstance(value, int):
            return value
        if isinstance(value, str) and value.isascii() and value.isdigit():
            return int(value)
        raise ValueError

    try:
        if isinstance(masteries, dict):
            slot_ids = [source_integer(key) for key in masteries]
            if sorted(slot_ids) != [0, 1]:
                raise UnsupportedConversionError(
                    "source mastery object must have exactly slots 0 and 1"
                )
            ids = [source_integer(masteries[key])
                   for key in sorted(masteries, key=source_integer)]
        else:
            ids = [source_integer(master_id) for master_id in masteries]
    except (TypeError, ValueError):
        raise UnsupportedConversionError("source mastery IDs must be integers") from None
    if len(ids) != 2 or len(set(ids)) != 2:
        raise UnsupportedConversionError(
            f"source must contain exactly two distinct mastery IDs, got {ids}"
        )
    return ids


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


if __name__ == "__main__":
    main()
