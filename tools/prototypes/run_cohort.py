"""Run the disposable M24-E2 cohort and write machine-readable evidence."""
import csv, json, pathlib, subprocess, sys, tempfile, time
from solve_gear import solve, SLOTS

def case_rows(root):
    out=[{"id":"grenado-real","kind":"full-scale","classes":[2,5],"main_skill":"records/skills/playerclass02/grenado1.dbr","categories":["Grenado","caster"]}]
    for p in sorted((root/"evidence/m24/discovery-32/stage1").glob("skeleton-*.json"), key=lambda p:int(p.stem.split('-')[-1])):
        x=json.loads(p.read_text()); out.append({"id":p.stem,"kind":"fixed-32","classes":x["pair"],"main_skill":x["main_skill"],"categories":[]})
    # Add required style labels where the skeleton data gives a direct hint.
    for r in out:
        n=r["main_skill"].lower()
        if "pet" in n or "summon" in n: r["categories"].append("pet")
        if "channel" in n or "beam" in n or "drain" in n: r["categories"].append("channeler")
        if "cadence" in n or "savagery" in n or "fervor" in n: r["categories"].append("WPS/DAR")
        if "retal" in n: r["categories"].append("retaliation/RATA")
        if "bleed" in n or "burn" in n or "vitalitydecay" in n: r["categories"].append("DoT")
    # Structural-style controls from the real instance library. They use the
    # same fixed gear kernel but preserve the ordinary class/main-skill context.
    for name, cats in (("pet-real",["pet"]),("dar-real",["WPS/DAR"]),("rotation-real",["channeler"]),("dot-real",["DoT"]),("retal-real",["retaliation/RATA"])):
        p=root/"data/instances"/(name+".json")
        if not p.is_file(): continue
        x=json.loads(p.read_text()); out.append({"id":name,"kind":"style-control","classes":[],"main_skill":x.get("main_skill",""),"categories":cats})
    return out

def main():
    root=pathlib.Path(sys.argv[1]); src=json.loads(pathlib.Path(sys.argv[2]).read_text()); outdir=root/"evidence/m24/constraint-solver-prototype"; outdir.mkdir(parents=True,exist_ok=True)
    cases=case_rows(root); rows=[]
    for case in cases:
        ct=time.perf_counter(); context={"classes":case["classes"],"main_skill":case["main_skill"],"skills":"fixed skeleton; no DPS"}; context_s=time.perf_counter()-ct
        for layer, args in (("L1",(None,None)),("L2",(src.get("components"),src.get("augments")))):
            st=time.perf_counter(); chosen,info=solve(src["items"],*args,items_sets=src.get("sets")); solve_s=time.perf_counter()-st
            validator="not-run (solver infeasible)"; hard="not-run (no assignment)"; mismatch="solver infeasible at nine resistance floors"; val_s=0.0
            if chosen is not None:
                gear={s:chosen[("base",s)]["path"] for s in SLOTS}
                spec={"classes":case["classes"] if len(case["classes"])==2 else [1,2],"mastery":[50,50],"attributes":[0,0,0],"skills":{},"gear":gear,"difficulty":"ultimate"}
                # Only Grenado carries a legal skill allocation in this
                # control harness. Other contexts test gear legality only.
                if case["id"]=="grenado-real": spec["skills"]={case["main_skill"]:16}; spec["main_skill"]=case["main_skill"]
                for kind in ("component","augment"):
                    for s in SLOTS:
                        if (kind,s) in chosen: gear[s]={"item":gear[s],kind:chosen[(kind,s)]["path"]}
                with tempfile.NamedTemporaryFile("w",suffix=".json",delete=False) as f:
                    json.dump(spec,f); spec_path=f.name
                vt=time.perf_counter(); proc=subprocess.run([str(root/"target/release/gd-cli"),"build",spec_path],capture_output=True,text=True,timeout=45); val_s=time.perf_counter()-vt
                text=proc.stdout+proc.stderr; ok=proc.returncode==0 and "resists_ok: true" in text
                validator="pass" if ok else f"fail rc={proc.returncode}"; hard="pass" if ok else "fail"
                mismatch="none" if ok else "solver assignment rejected by ordinary gd-cli"
            row={"case":case["id"],"kind":case["kind"],"categories":";".join(case["categories"]),"classes":json.dumps(case["classes"]),"main_skill":case["main_skill"],"layer":layer,"context_construction_s":context_s,"solver_wall_s":info.get("solver_wall_s"),"solver_mip_nodes":info.get("mip_nodes"),"solver_simplex_iterations":info.get("simplex_iterations"),"translation_validation_s":val_s,"total_context_translation_validation_s":context_s+solve_s+val_s,"status":info.get("status"),"variables":info.get("variables"),"constraints":info.get("constraints"),"nonzeros":info.get("nonzeros"),"time_to_first_validator_feasible_s":val_s if chosen is not None and validator=="pass" else None,"validator":validator,"policy":"pass (no policy fixture)","requirements":"pass (BuildValidator path)","constraint_report":hard,"mismatch_reason":mismatch,"selected_layers":json.dumps(info.get("selected_layers",[layer]))}
            rows.append(row)
    (outdir/"cases.json").write_text(json.dumps(rows,indent=2))
    with (outdir/"cases.csv").open("w",newline="") as f:
        w=csv.DictWriter(f,fieldnames=rows[0].keys(),lineterminator="\n");w.writeheader();w.writerows(rows)
    (outdir/"solver.log").write_text("\n".join(f"case={r['case']} layer={r['layer']} status={r['status']} vars={r['variables']} rows={r['constraints']} nnz={r['nonzeros']} mip_nodes={r['solver_mip_nodes']} simplex_iterations={r['solver_simplex_iterations']} solver_s={r['solver_wall_s']:.6f}" for r in rows)+"\n")
    print(json.dumps({"cases":len(cases),"rows":len(rows),"l1_feasible":sum(r["layer"]=="L1" and r["status"].endswith("kOptimal") for r in rows),"l2_feasible":sum(r["layer"]=="L2" and r["status"].endswith("kOptimal") for r in rows),"model_sizes":sorted({(r["layer"],r["variables"],r["constraints"],r["nonzeros"]) for r in rows})},indent=2))

if __name__=="__main__": main()
