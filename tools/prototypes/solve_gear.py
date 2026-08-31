"""Disposable M24-E2 HiGHS gear-feasibility study.

The Rust exporter supplies ordinary gdmm ItemDb values. This script models
only slot assignment plus additive defensiveElementalResistance and
defensiveAllResistance. It emits canonical-ish build specs for the gd-cli
validator harness; it never enters a production crate.
"""
import csv, json, pathlib, sys, time
from highspy import Highs, HighsModelStatus, HighsVarType

RESISTS = ["fire", "cold", "lightning", "poison", "pierce", "aether", "chaos", "vitality", "bleeding"]
SLOTS = ["Head", "Shoulders", "Chest", "Hands", "Legs", "Waist", "Feet", "Amulet", "Medal", "Ring 1", "Ring 2", "Main Hand", "Off Hand", "Relic"]
PENALTY = [50,50,50,50,50,25,25,25,25]
TARGET = [80]*9

def contrib(item):
    s = item.get("stats", {})
    allr = float(s.get("defensiveAllResistance", 0.0))
    elem = float(s.get("defensiveElementalResistance", 0.0))
    return [allr + elem if i < 3 else allr for i in range(9)]

def candidates(items, slot):
    # Ring base records resolve in either ring UI slot. Main/offhand are kept
    # conservative so a one-item-per-slot assignment remains loadout-legal.
    out=[]
    for x in items:
        xs=x["slot"]
        if slot in ("Ring 1","Ring 2") and xs == "Ring 1": ok=True
        else: ok=xs == slot
        if slot == "Main Hand" and x.get("two_hand"): ok=False
        if slot == "Off Hand" and xs not in ("Off Hand",): ok=False
        if ok: out.append(x)
    return out

def addon_slots(addon, slot):
    want = slot.lower().replace(" ", "")
    if slot in ("Ring 1", "Ring 2"): want = "ring"
    return any(flag == want and enabled for flag, enabled in addon.get("augment_slots", []))

def solve(items, components=None, augments=None, enforce_floors=True):
    pool={s:candidates(items,s) for s in SLOTS}
    if any(not v for v in pool.values()): return None, {"status":"empty-domain"}
    vars=[]
    for s in SLOTS:
        for i in pool[s]: vars.append(("base",s,i))
    addon_vars=[]
    if components is not None and augments is not None:
        for kind, addons in (("component",components),("augment",augments)):
            for s in SLOTS:
                for a in addons:
                    if addon_slots(a,s): addon_vars.append((kind,s,a))
        vars.extend(addon_vars)
    h=Highs(); h.setOptionValue("output_flag", False); h.setOptionValue("presolve", "on")
    # x binaries and nine additive floor rows.
    n=len(vars); h.addVars(n, [0.0]*n, [1.0]*n)
    for j in range(n): h.changeColIntegrality(j, HighsVarType.kInteger)
    rows=[]
    for s in SLOTS:
        idx=[j for j,v in enumerate(vars) if v[0]=="base" and v[1]==s]
        rows.append((idx,[1.0]*len(idx),1.0,1.0))
        for kind in ("component", "augment"):
            idx=[j for j,v in enumerate(vars) if v[0]==kind and v[1]==s]
            if idx: rows.append((idx,[1.0]*len(idx),0.0,1.0))
    if enforce_floors:
        for ri in range(9):
            idx=[]; vals=[]
            for j,v in enumerate(vars):
                it = v[2]
                idx.append(j); vals.append(contrib(it)[ri])
            rows.append((idx,vals,float(TARGET[ri]+PENALTY[ri]),float("inf")))
    for idx,vals,lo,hi in rows: h.addRow(lo,hi,len(idx),idx,vals)
    # Neutral deterministic tie-break: stable low item id/path, no quality.
    h.changeColsCost(n, list(range(n)), [float(j)/n for j in range(n)])
    t=time.perf_counter(); st=h.run(); elapsed=time.perf_counter()-t
    hi=h.getInfo()
    info={"status":str(h.getModelStatus()),"solver_wall_s":elapsed,"variables":n,"constraints":len(rows),"nonzeros":sum(len(x[0]) for x in rows),"mip_nodes":hi.mip_node_count,"simplex_iterations":hi.simplex_iteration_count,"enforce_floors":enforce_floors}
    if h.getModelStatus() != HighsModelStatus.kOptimal: return None,info
    sol=h.getSolution().col_value
    chosen={}
    for j,v in enumerate(sol):
        if v > .5:
            kind, slot, item = vars[j]
            chosen[(kind,slot)] = item
    info["selected_layers"]= ["L2" if components is not None and augments is not None else "L1"]
    info["raw_resists"]=[sum(contrib(chosen[("base",s)])[r] for s in SLOTS) for r in range(9)]
    for kind,slot,item in addon_vars:
        if (kind,slot) in chosen:
            info["raw_resists"]=[v + contrib(chosen[(kind,slot)])[r] for r,v in enumerate(info["raw_resists"])]
    info["effective_resists"]=[info["raw_resists"][r]-PENALTY[r] for r in range(9)]
    return chosen,info

def main():
    src=pathlib.Path(sys.argv[1]); out=pathlib.Path(sys.argv[2]); x=json.loads(src.read_text())
    t0=time.perf_counter(); chosen,info=solve(x["items"],x.get("components"),x.get("augments")); info["context_construction_s"]=0.0; info["translation_validation_s"]=0.0
    if chosen:
        info["paths"]={s:chosen[("base",s)]["path"] for s in SLOTS}
        info["components"]={s:chosen[("component",s)]["path"] for s in SLOTS if ("component",s) in chosen}
        info["augments"]={s:chosen[("augment",s)]["path"] for s in SLOTS if ("augment",s) in chosen}
        # Ordinary build spec: fixed lvl-100 structural shell. Central gdmm
        # validation is run by the wrapper, not reproduced here.
        info["build_spec"]={"classes":[1,2],"mastery":[50,50],"attributes":[0,0,0],"skills":{},"gear":{s:chosen[("base",s)]["path"] for s in SLOTS},"difficulty":"ultimate"}
        for s,p in info["components"].items(): info["build_spec"]["gear"][s]={"item":info["paths"][s],"component":p}
        for s,p in info["augments"].items():
            g=info["build_spec"]["gear"].get(s,{"item":info["paths"][s]}); g["augment"]=p; info["build_spec"]["gear"][s]=g
    info["total_script_s"]=time.perf_counter()-t0
    out.write_text(json.dumps(info,indent=2))
    print(json.dumps(info,indent=2))

if __name__ == "__main__": main()
