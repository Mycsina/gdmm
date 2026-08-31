"""Run narrow M24-E2 set-tier and addon necessity fixtures."""
import json
import pathlib
import subprocess
import sys
import time

from solve_gear import SLOTS, solve

ROOT = pathlib.Path(__file__).resolve().parents[2]
EVIDENCE = ROOT / "evidence/m24/constraint-solver-prototype"
MODEL_PATH = EVIDENCE / "model.json"

BASE_SET_GEAR = {
    "Head": "records/items/upgraded/gearhead/d010_head.dbr",
    "Shoulders": "records/items/gearshoulders/c017_shoulder.dbr",
    "Chest": "records/items/upgraded/geartorso/d011_torso.dbr",
    "Hands": "records/items/gearhands/d106_hands.dbr",
    "Legs": "records/items/upgraded/gearlegs/c022_legs.dbr",
    "Waist": "records/items/upgraded/gearaccessories/waist/d011_waist.dbr",
    "Feet": "records/items/awakened/gearfeet/c209_feet.dbr",
    "Amulet": "records/items/upgraded/gearaccessories/necklaces/d016_necklace.dbr",
    "Medal": "records/items/faction/accessories/medals/f202a_medal.dbr",
    "Ring 1": "records/items/gearaccessories/rings/d206_ring.dbr",
    "Ring 2": "records/items/gearaccessories/rings/d206_ring.dbr",
    "Main Hand": "records/items/upgraded/gearweapons/guns1h/d007_gun1h.dbr",
    "Off Hand": "records/items/upgraded/gearweapons/shields/d006_shield.dbr",
    "Relic": "records/items/gearrelic/d306_relic.dbr",
}
SET_ALTERNATIVES = {
    "Head": "records/items/gearhead/c033_head.dbr",
    "Chest": "records/items/geartorso/d211_torso.dbr",
    "Amulet": "records/items/gearaccessories/necklaces/d120_necklace.dbr",
    "Main Hand": "records/items/gearweapons/swords1h/b301c_sword.dbr",
}
ADDON_GEAR = {
    "Head": "records/items/gearhead/d215_head.dbr",
    "Shoulders": "records/items/gearshoulders/c024_shoulder.dbr",
    "Chest": "records/items/faction/torso/f111b_torso.dbr",
    "Hands": "records/items/gearhands/d206_hands.dbr",
    "Legs": "records/items/gearlegs/d307_legs.dbr",
    "Waist": "records/items/upgraded/gearaccessories/waist/d016_waist.dbr",
    "Feet": "records/items/gearfeet/d110_feet.dbr",
    "Amulet": "records/items/upgraded/gearaccessories/necklaces/c014_necklace.dbr",
    "Medal": "records/items/gearaccessories/medals/b015d_medal.dbr",
    "Ring 1": "records/items/gearaccessories/rings/d206_ring.dbr",
    "Ring 2": "records/items/gearaccessories/rings/c111_ring.dbr",
    "Main Hand": "records/items/gearweapons/caster/b013e_scepter.dbr",
    "Off Hand": "records/items/gearweapons/shields/d007_shield.dbr",
    "Relic": "records/items/gearrelic/d306_relic.dbr",
}
ADDON = "records/items/materia/compa_ugdenbogleather.dbr"
CONTEXT = {
    "id": "positive-fixture",
    "kind": "necessity-fixture",
    "categories": ["Grenado", "feasibility"],
    "level": 100,
    "classes": [2, 5],
    "mastery": [50, 50],
    "attributes": [0, 0, 0],
    "skills": {"records/skills/playerclass02/grenado1.dbr": 16},
    "devotions": {"constellations": [], "stars": [], "points_spent": 0},
    "main_skill": "records/skills/playerclass02/grenado1.dbr",
}


def write_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2) + "\n")


def make_spec(gear, layer, addon_slot=None, addon_path=None):
    encoded = dict(gear)
    if addon_slot:
        encoded[addon_slot] = {"item": gear[addon_slot], "component": addon_path}
    return {
        "context": CONTEXT | {"layer": layer},
        "classes": CONTEXT["classes"],
        "mastery": CONTEXT["mastery"],
        "attributes": CONTEXT["attributes"],
        "skills": CONTEXT["skills"],
        "devotions": CONTEXT["devotions"],
        "main_skill": CONTEXT["main_skill"],
        "level": CONTEXT["level"],
        "gear": encoded,
        "difficulty": "ultimate",
        "layer": layer,
    }


def validate(validator, game_dir, path):
    started = time.perf_counter()
    process = subprocess.run(
        [str(validator), str(game_dir), str(path)],
        capture_output=True, text=True, timeout=60,
    )
    return json.loads(process.stdout), time.perf_counter() - started, process.returncode


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: run_positive_fixtures.py GAME_DIR")
    game_dir = pathlib.Path(sys.argv[1])
    source = json.loads(MODEL_PATH.read_text())
    by_path = {item["path"]: item for item in source["items"]}
    addon_by_path = {item["path"]: item for item in source["components"]}
    set_record = next(
        item for item in source["sets"]
        if item["path"].endswith("itemset_d007b.dbr")
    )
    validator = ROOT / "tools/prototypes/target/release/validate-builds"
    model_dir = EVIDENCE / "fixture-models"
    spec_dir = EVIDENCE / "fixture-specs"
    result_dir = EVIDENCE / "fixture-results"

    set_items = [
        by_path[path]
        for path in list(BASE_SET_GEAR.values()) + list(SET_ALTERNATIVES.values())
    ]
    set_model = {"items": set_items, "sets": [set_record], "components": [], "augments": []}
    no_set_model = {
        "items": [item for item in set_items if item["path"] not in set_record["members"]],
        "sets": [], "components": [], "augments": [],
    }
    retained_items = [by_path[path] for path in BASE_SET_GEAR.values()]
    retained_model = {"items": retained_items, "sets": [], "components": [], "augments": []}
    retained_tier_model = {
        "items": retained_items, "sets": [set_record], "components": [], "augments": [],
    }
    addon_items = [by_path[path] for path in ADDON_GEAR.values()]
    addon = addon_by_path[ADDON]
    addon_model = {"items": addon_items, "sets": [], "components": [addon], "augments": []}
    write_json(model_dir / "set-required.json", set_model)
    write_json(model_dir / "set-without-tier.json", no_set_model)
    write_json(model_dir / "set-retained-base-no-tier.json", retained_model)
    write_json(model_dir / "set-retained-base-with-tier.json", retained_tier_model)
    write_json(model_dir / "addon-required.json", addon_model)

    set_context = CONTEXT | {"required_full_sets": [0]}
    cases = [
        ("set-without-tier", no_set_model, CONTEXT, None),
        ("set-required", set_model, set_context, None),
        ("set-retained-base-no-tier", retained_model, CONTEXT, None),
        ("set-retained-base-with-tier", retained_tier_model, set_context, None),
        ("addon-required-L1", addon_model, CONTEXT, (None, None)),
        ("addon-required-L2", addon_model, CONTEXT, ([addon], [])),
    ]
    rows = []
    for case, model, context, layer_args in cases:
        started = time.perf_counter()
        chosen, info = solve(
            model["items"],
            *(layer_args or (None, None)),
            items_sets=model["sets"], context=context,
        )
        row = {
            "case": case, "status": info.get("status"),
            "variables": info.get("variables"), "constraints": info.get("constraints"),
            "nonzeros": info.get("nonzeros"), "solver_wall_s": info.get("solver_wall_s"),
            "selected_set_tiers": info.get("selected_set_tiers", []),
            "raw_resists": info.get("raw_resists"),
            "solve_call_s": time.perf_counter() - started,
            "solver_feasible": chosen is not None, "all_gates": False,
            "mismatch_reason": "solver infeasible",
        }
        if chosen is not None:
            gear = {slot: chosen[("base", slot)]["path"] for slot in SLOTS}
            layer = "L2" if layer_args and any(value is not None for value in layer_args) else "L1"
            addon_slot = next(
                (slot for (kind, slot) in chosen if kind == "component"), None
            )
            addon_path = (
                chosen[("component", addon_slot)]["path"] if addon_slot else None
            )
            spec_path = spec_dir / f"{case}.json"
            result_path = result_dir / f"{case}.json"
            write_json(spec_path, make_spec(gear, layer, addon_slot, addon_path))
            details, validation_s, returncode = validate(validator, game_dir, spec_path)
            write_json(result_path, details)
            row.update({
                "validation_s": validation_s,
                "structural_validator": "pass" if details["structural_validator"]["ok"] else "fail",
                "policy": "pass" if details["policy"]["ok"] else "fail",
                "requirements": "pass" if details["requirements"]["ok"] else "fail",
                "constraint_report": "pass" if details["constraint_report"]["ok"] else "fail",
                "set_tier_parity": "pass" if details["set_tier_parity"]["ok"] else "fail",
                "all_gates": bool(details["all_gates"]) and returncode == 0,
                "mismatch_reason": "none" if details["all_gates"] and returncode == 0 else "authoritative gate failure",
                "spec": str(spec_path.relative_to(ROOT)),
                "validation_result": str(result_path.relative_to(ROOT)),
                "chosen_base": gear,
                "chosen_addons": {
                    kind: {slot: value["path"] for (selected_kind, slot), value in chosen.items() if selected_kind == kind}
                    for kind in ("component", "augment")
                },
            })
            if case == "set-required" and gear != BASE_SET_GEAR:
                raise AssertionError("set fixture did not return the retained-base assignment")
        rows.append(row)

    summary = {
        "set_without_tier_infeasible": rows[0]["solver_feasible"] is False,
        "set_required": next(row for row in rows if row["case"] == "set-required"),
        "set_retained_base_no_tier_infeasible": next(
            row for row in rows if row["case"] == "set-retained-base-no-tier"
        )["solver_feasible"] is False,
        "set_retained_base_with_tier": next(
            row for row in rows if row["case"] == "set-retained-base-with-tier"
        ),
        "addon_without_addon_infeasible": next(
            row for row in rows if row["case"] == "addon-required-L1"
        )["solver_feasible"] is False,
        "addon_required": next(row for row in rows if row["case"] == "addon-required-L2"),
        "all_positive_gates": (
            next(row for row in rows if row["case"] == "set-required")["all_gates"]
            and next(row for row in rows if row["case"] == "set-retained-base-with-tier")["all_gates"]
            and next(row for row in rows if row["case"] == "addon-required-L2")["all_gates"]
        ),
        "rows": rows,
    }
    write_json(EVIDENCE / "positive-fixture-summary.json", summary)
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
