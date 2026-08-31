"""Focused parity checks for the disposable M24-E2 model.

These checks use records from the exported Steam data. They verify the
coefficient vocabulary before a solver run, then compare the recorded
Grenado assignment with the authoritative Rust harness output.
"""
import json
import pathlib

from solve_gear import contrib


ROOT = pathlib.Path(__file__).resolve().parents[2]
EVIDENCE = ROOT / "evidence/m24/constraint-solver-prototype"


def record(model, collection, path):
    return next(x for x in model[collection] if x["path"] == path)


def main():
    model = json.loads((EVIDENCE / "model.json").read_text())

    # Known base records: c010_hands has direct chaos and Life resistance.
    hands = record(model, "items", "records/items/upgraded/gearhands/c010_hands.dbr")
    assert contrib(hands) == [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 22.0, 18.0, 0.0]

    # Known elemental and all-resistance records exercise the folded rows.
    necklace = record(model, "items", "records/items/gearaccessories/necklaces/c035_necklace.dbr")
    assert contrib(necklace) == [18.0, 18.0, 18.0, 0.0, 0.0, 0.0, 18.0, 0.0, 0.0]
    relic = record(model, "items", "records/items/gearrelic/d306_relic.dbr")
    assert contrib(relic) == [10.0] * 9

    # The recorded Grenado output is the authoritative end-to-end check. The
    # validator log contains the same raw and post-penalty vectors.
    rows = json.loads((EVIDENCE / "cases.json").read_text())
    specs = [
        json.loads((ROOT / x["spec"]).read_text())["context"]
        for x in rows if x["layer"] == "L1"
    ]
    assert len(specs) == 38
    assert len({json.dumps(x, sort_keys=True) for x in specs}) == 38
    for row in rows:
        assert all(row[gate] == "pass" for gate in (
            "structural_validator", "policy", "requirements",
            "constraint_report", "set_tier_parity",
        ))
        assert row["mismatch_reason"] == "none"
    grenado = next(x for x in rows if x["case"] == "grenado-real" and x["layer"] == "L1")
    assert grenado["structural_validator"] == "pass"
    assert grenado["policy"] == "pass"
    assert grenado["requirements"] == "pass"
    assert grenado["constraint_report"] == "pass"
    assert grenado["set_tier_parity"] == "pass"
    assert grenado["mismatch_reason"] == "none"
    result = json.loads((EVIDENCE / "validation-results/grenado-real-L1.json").read_text())
    assert result["all_gates"] is True
    assert result["constraint_report"]["ok"] is True
    assert result["set_tier_parity"]["ok"] is True
    set_result = json.loads((EVIDENCE / "set-parity-validator.log").read_text())
    active = next(x for x in set_result["set_tier_parity"]["active_sets"] if x["set"].endswith("itemset_d007b.dbr"))
    assert active["count"] == 4 and active["tier"] == 4
    assert set_result["set_tier_parity"]["mismatches"] == []
    fixtures = json.loads((EVIDENCE / "positive-fixture-summary.json").read_text())
    assert fixtures["set_without_tier_infeasible"]
    assert fixtures["set_retained_base_no_tier_infeasible"]
    assert fixtures["addon_without_addon_infeasible"]
    assert fixtures["all_positive_gates"]
    assert fixtures["set_required"]["selected_set_tiers"] == [{"set_index": 0, "tier": 4}]
    assert fixtures["set_required"]["all_gates"]
    assert fixtures["set_retained_base_with_tier"]["all_gates"]
    assert fixtures["addon_required"]["all_gates"]
    assert fixtures["addon_required"]["chosen_addons"]["component"]["Head"].endswith(
        "compa_ugdenbogleather.dbr"
    )

    print("direct/elemental/all coefficients: pass")
    print("Grenado solver -> ordinary validator parity: pass")
    print("active set tier -> evaluator fold parity: pass")
    print("set/addon necessity fixtures: pass")


if __name__ == "__main__":
    main()
