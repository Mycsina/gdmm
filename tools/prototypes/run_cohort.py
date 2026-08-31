"""Run the disposable M24-E2 cohort with distinct fixed contexts."""
import csv, json, pathlib, subprocess, sys, time
from solve_gear import solve, SLOTS

CLASS_IDS = {"Soldier": 1, "Demolitionist": 2, "Occultist": 3, "Nightblade": 4, "Arcanist": 5, "Shaman": 6, "Inquisitor": 7, "Necromancer": 8, "Oathkeeper": 9}


def fixture_context(root, name, classes, main_skill, skill_max):
    """Load the real archetype fixture when one exists."""
    instance = root / "data/instances" / f"{name}.json"
    context = {
        "level": 100, "classes": classes, "mastery": [50, 50],
        "attributes": [0, 0, 0], "skills": {main_skill: 16},
        "devotions": {"constellations": [], "stars": [], "points_spent": 0},
    }
    if instance.is_file():
        raw = json.loads(instance.read_text())
        fixture = raw.get("initialization", {}).get("fixture")
        if fixture:
            path = root / fixture
            if path.is_file():
                source = json.loads(path.read_text()).get("spec", {})
                context.update({k: source[k] for k in ("classes", "mastery", "attributes", "skills", "devotions") if k in source})
        context["instance"] = name
    context["classes"] = [CLASS_IDS.get(x, x) for x in classes]
    context["main_skill"] = main_skill
    context["skills"] = context.get("skills") or {main_skill: 16}
    # Fixed stage-1 skeletons only name the engine. Use its authoritative hard
    # cap so the generated context is a legal minimum structure, while real
    # archetype fixture allocations remain unchanged when already legal.
    context["skills"] = {path: min(int(rank), int(skill_max.get(path, rank))) for path, rank in context["skills"].items()}
    return context


def case_rows(root, skill_max):
    def timed(*args):
        started = time.perf_counter(); context = fixture_context(root, *args); return context, time.perf_counter() - started
    out = []
    context, elapsed = timed("grenado-real", [2, 5], "records/skills/playerclass02/grenado1.dbr", skill_max)
    out.append({"id": "grenado-real", "kind": "full-scale", "categories": ["Grenado", "caster"], "context": context, "context_construction_s": elapsed})
    for p in sorted((root / "evidence/m24/discovery-32/stage1").glob("skeleton-*.json"), key=lambda p: int(p.stem.split("-")[-1])):
        x = json.loads(p.read_text())
        context, elapsed = timed(p.stem, x["pair"], x["main_skill"], skill_max)
        out.append({"id": p.stem, "kind": "fixed-32", "categories": [], "context": context, "context_construction_s": elapsed})
    controls = [("pet-real", ["pet"]), ("dar-real", ["WPS/DAR"]), ("rotation-real", ["channeler"]), ("dot-real", ["DoT"]), ("retal-real", ["retaliation/RATA"])]
    for name, categories in controls:
        instance = root / "data/instances" / f"{name}.json"
        if instance.is_file():
            raw = json.loads(instance.read_text())
            context, elapsed = timed(name, raw["classes"], raw["main_skill"], skill_max)
            out.append({"id": name, "kind": "style-control", "categories": categories, "context": context, "context_construction_s": elapsed})
    return out


def build_spec(case, chosen, layer):
    ctx = case["context"]
    gear = {s: chosen[("base", s)]["path"] for s in SLOTS}
    for kind in ("component", "augment"):
        for s in SLOTS:
            if (kind, s) in chosen:
                gear[s] = {"item": gear[s], kind: chosen[(kind, s)]["path"]}
    return {"context": {"id": case["id"], "kind": case["kind"], "categories": case["categories"], **ctx}, "classes": ctx["classes"], "mastery": ctx.get("mastery", [50, 50]), "attributes": ctx.get("attributes", [0, 0, 0]), "skills": ctx.get("skills", {}), "devotions": ctx.get("devotions", {"constellations": [], "stars": [], "points_spent": 0}), "main_skill": ctx["main_skill"], "level": ctx.get("level", 100), "gear": gear, "difficulty": "ultimate", "layer": layer}


def main():
    root = pathlib.Path(sys.argv[1]); game_dir = pathlib.Path(sys.argv[2]); src = json.loads(pathlib.Path(sys.argv[3]).read_text())
    outdir = root / "evidence/m24/constraint-solver-prototype"; specdir = outdir / "generated-specs"; resultdir = outdir / "validation-results"; specdir.mkdir(parents=True, exist_ok=True); resultdir.mkdir(parents=True, exist_ok=True)
    skill_max = {s["path"]: s["max"] for c in src.get("classes", []) for s in c.get("skills", [])}
    cases, rows = case_rows(root, skill_max), []
    validator_bin = root / "tools/prototypes/target/release/validate-builds"
    for case in cases:
        context_s = case["context_construction_s"]
        for layer, args in (("L1", (None, None)), ("L2", (src.get("components"), src.get("augments")))):
            st = time.perf_counter(); chosen, info = solve(src["items"], *args, items_sets=src.get("sets"), context=case["context"]); solve_s = time.perf_counter() - st
            gates = {"structural_validator": "not-run", "policy": "not-run", "requirements": "not-run", "constraint_report": "not-run", "set_tier_parity": "not-run"}; details, mismatch, validation_s = {}, "solver infeasible at nine resistance floors", 0.0; spec_path = None
            if chosen is not None:
                spec_path = specdir / f"{case['id']}-{layer}.json"; spec_path.write_text(json.dumps(build_spec(case, chosen, layer), indent=2) + "\n")
                vt = time.perf_counter(); proc = subprocess.run([str(validator_bin), str(game_dir), str(spec_path)], capture_output=True, text=True, timeout=60); validation_s = time.perf_counter() - vt
                try:
                    details = json.loads(proc.stdout)
                    (resultdir / f"{case['id']}-{layer}.json").write_text(json.dumps(details, indent=2) + "\n")
                    for gate in gates: gates[gate] = "pass" if details.get(gate, {}).get("ok") else "fail"
                    mismatch = "none" if proc.returncode == 0 and details.get("all_gates") else "authoritative gate failure"
                except json.JSONDecodeError:
                    mismatch = f"validation harness output invalid rc={proc.returncode}"
            rows.append({"case": case["id"], "kind": case["kind"], "categories": ";".join(case["categories"]), "classes": json.dumps(case["context"]["classes"]), "main_skill": case["context"]["main_skill"], "layer": layer, "context_construction_s": context_s, "solver_wall_s": info.get("solver_wall_s"), "solver_mip_nodes": info.get("mip_nodes"), "solver_simplex_iterations": info.get("simplex_iterations"), "translation_validation_s": validation_s, "total_context_translation_validation_s": context_s + solve_s + validation_s, "status": info.get("status"), "variables": info.get("variables"), "constraints": info.get("constraints"), "nonzeros": info.get("nonzeros"), "time_to_first_validator_feasible_s": validation_s if mismatch == "none" else None, **gates, "mismatch_reason": mismatch, "selected_layers": json.dumps(info.get("selected_layers", [layer])), "spec": str(spec_path.relative_to(root)) if spec_path else "", "validation_result": str((resultdir / f"{case['id']}-{layer}.json").relative_to(root)) if details else ""})
    (outdir / "cases.json").write_text(json.dumps(rows, indent=2) + "\n")
    with (outdir / "cases.csv").open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=rows[0].keys(), lineterminator="\n"); w.writeheader(); w.writerows(rows)
    (outdir / "solver.log").write_text("\n".join(f"case={r['case']} layer={r['layer']} status={r['status']} vars={r['variables']} rows={r['constraints']} nnz={r['nonzeros']} mip_nodes={r['solver_mip_nodes']} simplex_iterations={r['solver_simplex_iterations']} solver_s={r['solver_wall_s']:.6f} mismatch={r['mismatch_reason']}" for r in rows) + "\n")
    print(json.dumps({"cases": len(cases), "rows": len(rows), "l1_feasible": sum(r["layer"] == "L1" and r["mismatch_reason"] == "none" for r in rows), "l2_feasible": sum(r["layer"] == "L2" and r["mismatch_reason"] == "none" for r in rows), "model_sizes": sorted({(r["layer"], r["variables"], r["constraints"], r["nonzeros"]) for r in rows})}, indent=2))


if __name__ == "__main__": main()
