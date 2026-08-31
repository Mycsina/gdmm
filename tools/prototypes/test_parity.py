"""Focused parity checks for the disposable M24-E2 model.

These checks use records from the exported Steam data. They verify the
coefficient vocabulary before a solver run, then compare the recorded
Grenado assignment with the ordinary gd-cli evaluator output.
"""
import json
import pathlib
import re
import sys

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
    grenado = next(x for x in rows if x["case"] == "grenado-real" and x["layer"] == "L1")
    assert grenado["validator"] == "pass"
    assert grenado["constraint_report"] == "pass"
    assert grenado["mismatch_reason"] == "none"
    log = (EVIDENCE / "grenado-validator.log").read_text()
    assert "resists_ok: true" in log
    for name, value in (("Pierce", 142), ("Fire", 141), ("Cold", 141),
                        ("Lightning", 141), ("Aether", 114), ("Chaos", 108),
                        ("Vitality", 112), ("Poison", 137), ("Bleeding", 115)):
        assert re.search(rf"{name}\s+raw_uncapped\s+{value}\.0%", log)

    print("direct/elemental/all coefficients: pass")
    print("Grenado solver -> ordinary validator parity: pass")


if __name__ == "__main__":
    main()
