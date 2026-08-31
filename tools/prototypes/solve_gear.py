"""Disposable M24-E2 HiGHS gear-feasibility study.

The Rust exporter supplies ordinary gdmm ItemDb values. This script models
slot assignment plus the canonical direct resistance fields, elemental/all
resistance expansion, and exact set-tier activation. It emits canonical-ish
build specs for the prototype validator harness; it never enters a
production crate.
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
    # gdmm's authoritative sheet uses direct defensive<Type> fields, with
    # vitality authored as defensiveLife. Preserve the old elemental/all
    # expansion while including the individual resistance vocabulary.
    direct = [
        float(s.get("defensiveFire", 0.0)),
        float(s.get("defensiveCold", 0.0)),
        float(s.get("defensiveLightning", 0.0)),
        float(s.get("defensivePoison", 0.0)),
        float(s.get("defensivePierce", 0.0)),
        float(s.get("defensiveAether", 0.0)),
        float(s.get("defensiveChaos", 0.0)),
        float(s.get("defensiveLife", 0.0)),
        float(s.get("defensiveBleeding", 0.0)),
    ]
    return [v + allr + (elem if i < 3 else 0.0) for i, v in enumerate(direct)]

def candidates(items, slot, context=None):
    # Ring base records resolve in either ring UI slot. Main/offhand are kept
    # conservative so a one-item-per-slot assignment remains loadout-legal.
    out=[]
    for x in items:
        xs=x["slot"]
        if slot in ("Ring 1","Ring 2") and xs == "Ring 1": ok=True
        else: ok=xs == slot
        if slot == "Main Hand" and x.get("two_hand"): ok=False
        if slot == "Off Hand" and xs not in ("Off Hand",): ok=False
        if ok and context is not None:
            # L3 is not active. A context therefore carries a fixed level and
            # fixed attribute allocation; reject records that the shared
            # folded requirement predicate cannot possibly equip. Mastery,
            # devotion, and item bonuses are intentionally not invented here.
            level = int(context.get("level", 100))
            attrs = context.get("attributes", [0, 0, 0])
            available = [50.0 + 8.0 * float(a) for a in attrs]
            req = x.get("reqs", [0, 0, 0, 0])
            ok = int(req[0]) <= level and all(float(req[i + 1]) <= available[i] for i in range(3))
        if ok: out.append(x)
    return out

def addon_slots(addon, slot):
    want = slot.lower().replace(" ", "")
    if slot in ("Ring 1", "Ring 2"): want = "ring"
    return any(flag == want and enabled for flag, enabled in addon.get("augment_slots", []))

def item_flags(item):
    slot=item["slot"]
    if slot == "Ring 1": return {"ring","bracelet"}
    fixed={"Head":"head","Shoulders":"shoulders","Chest":"chest","Hands":"hands","Legs":"legs","Waist":"waist","Feet":"feet","Amulet":"amulet","Medal":"medal","Relic":"relic"}
    if slot in fixed: return {fixed[slot]}
    t=item.get("type_name","")
    if slot == "Off Hand": return {"shield"} if t == "WeaponArmor_Shield" else {"offhand"}
    if item.get("two_hand"):
        return {"sword2h" if "Sword" in t else "axe2h" if "Axe" in t else "mace2h" if "Mace" in t else "spear2h" if "Spear" in t else "ranged2h"}
    return {"ranged1h"} if "Ranged1h" in t else {"sword" if "Sword" in t else "axe" if "Axe" in t else "mace" if "Mace" in t else "dagger" if "Dagger" in t else "scepter" if "Scepter" in t else "ranged1h"}

def addon_matches_item(addon, item):
    return any(enabled and flag in item_flags(item) for flag,enabled in addon.get("augment_slots",[]))

def solve(items, components=None, augments=None, enforce_floors=True, items_sets=None, context=None):
    pool={s:candidates(items,s,context) for s in SLOTS}
    if any(not v for v in pool.values()): return None, {"status":"empty-domain"}
    vars=[]
    for s in SLOTS:
        for i in pool[s]: vars.append(("base",s,i))
    base_vars=vars[:]; addon_vars=[]
    if components is not None and augments is not None:
        for kind, addons in (("component",components),("augment",augments)):
            for s in SLOTS:
                for a in addons:
                    # Keep the slot filter as a cheap prefilter. The selected
                    # base-item type is checked by the conditional row below.
                    if addon_slots(a,s): addon_vars.append((kind,s,a))
        vars.extend(addon_vars)
    # Exact active set tiers. Threshold variables encode count >= q, and tier
    # variables select exactly one active tier without summing lower tiers.
    set_thresholds=[]; set_tiers=[]
    for si,st in enumerate(items_sets or []):
        tiers=st.get("tiers",[])
        if not tiers: continue
        for q in range(1,len(st["members"])+1):
            set_thresholds.append((si,q))
            vars.append(("set_count",si,q,None))
        for ti,tier in enumerate(tiers[:len(st["members"])]):
            set_tiers.append(("set_tier",si,ti,tier.get("stats",{})))
            vars.append(("set_tier",si,ti,tier.get("stats",{})))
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
            for aj in idx:
                addon=vars[aj][2]
                compatible=[j for j,v in enumerate(vars) if v[0]=="base" and v[1]==s and addon_matches_item(addon,v[2])]
                rows.append(([aj]+compatible,[1.0]+[-1.0]*len(compatible),float("-inf"),0.0))
    # Threshold and active-tier equations for each set.
    for si,st in enumerate(items_sets or []):
        members=set(st.get("members",[])); nmem=max(1,len(members));
        member_idx=[j for j,v in enumerate(vars) if v[0]=="base" and v[2].get("path") in members]
        counts=[j for j,v in enumerate(vars) if v[0]=="set_count" and v[1]==si]
        for j in counts:
            q=vars[j][2]
            # Exact equivalence: y_q == 1 iff member count m >= q.
            # m - q*y_q >= 0 and m - n*y_q <= q-1.
            rows.append((member_idx+[j],[1.0]*len(member_idx)+[-float(q)],0.0,float("inf")))
            rows.append((member_idx+[j],[1.0]*len(member_idx)+[-float(nmem)],float("-inf"),float(q-1)))
        tiers=[j for j,v in enumerate(vars) if v[0]=="set_tier" and v[1]==si]
        for j in tiers:
            ti=vars[j][2]; qidx=next(k for k in counts if vars[k][2]==ti+1)
            nextidx=next((k for k in counts if vars[k][2]==ti+2),None)
            if nextidx is None: rows.append(([j,qidx],[1.0,-1.0],0.0,0.0))
            else: rows.append(([j,qidx,nextidx],[1.0,-1.0,1.0],0.0,0.0))
    # Optional fixture-only requirement used to prove that a real set tier
    # participates in feasibility. Production callers do not set this field.
    for si in (context or {}).get("required_full_sets", []):
        st = (items_sets or [])[int(si)]
        members = set(st.get("members", []))
        member_idx = [j for j,v in enumerate(vars) if v[0] == "base" and v[2].get("path") in members]
        rows.append((member_idx, [1.0] * len(member_idx), float(len(members)), float("inf")))
    if enforce_floors:
        for ri in range(9):
            idx=[]; vals=[]
            for j,v in enumerate(vars):
                idx.append(j)
                if v[0] in ("base","component","augment"):
                    vals.append(contrib(v[2])[ri])
                elif v[0]=="set_tier":
                    s=v[3]; vals.append(float(s.get("defensiveAllResistance",0))+float(s.get("defensiveElementalResistance",0) if ri<3 else 0)+float(s.get("defensiveFire",0) if ri==0 else 0)+float(s.get("defensiveCold",0) if ri==1 else 0)+float(s.get("defensiveLightning",0) if ri==2 else 0)+float(s.get("defensivePoison",0) if ri==3 else 0)+float(s.get("defensivePierce",0) if ri==4 else 0)+float(s.get("defensiveAether",0) if ri==5 else 0)+float(s.get("defensiveChaos",0) if ri==6 else 0)+float(s.get("defensiveLife",0) if ri==7 else 0)+float(s.get("defensiveBleeding",0) if ri==8 else 0))
                else: vals.append(0.0)
            rows.append((idx,vals,float(TARGET[ri]+PENALTY[ri]),float("inf")))
    for idx,vals,lo,hi in rows: h.addRow(lo,hi,len(idx),idx,vals)
    # Neutral deterministic tie-break: stable low item id/path, no quality.
    h.changeColsCost(n, list(range(n)), [float(j)/n for j in range(n)])
    t=time.perf_counter(); st=h.run(); elapsed=time.perf_counter()-t
    hi=h.getInfo()
    info={"status":str(h.getModelStatus()),"solver_wall_s":elapsed,"variables":n,"constraints":len(rows),"nonzeros":sum(len(x[0]) for x in rows),"mip_nodes":hi.mip_node_count,"simplex_iterations":hi.simplex_iteration_count,"enforce_floors":enforce_floors,"context":context or {}}
    if h.getModelStatus() != HighsModelStatus.kOptimal: return None,info
    sol=h.getSolution().col_value
    chosen={}
    selected_tiers=[]
    for j,v in enumerate(sol):
        if v > .5:
            entry = vars[j]
            if entry[0] in ("base", "component", "augment"):
                kind, slot, item = entry
                chosen[(kind,slot)] = item
            elif entry[0] == "set_tier":
                selected_tiers.append((entry[1], entry[2]))
    info["selected_layers"]= ["L2" if components is not None and augments is not None else "L1"]
    info["raw_resists"]=[sum(contrib(chosen[("base",s)])[r] for s in SLOTS) for r in range(9)]
    for kind,slot,item in addon_vars:
        if (kind,slot) in chosen:
            info["raw_resists"]=[v + contrib(chosen[(kind,slot)])[r] for r,v in enumerate(info["raw_resists"])]
    for si,ti in selected_tiers:
        stats = next(stats for kind,sj,st,stats in set_tiers if sj == si and st == ti)
        info["raw_resists"]=[v+contrib({"stats":stats})[r] for r,v in enumerate(info["raw_resists"])]
    info["selected_set_tiers"] = [{"set_index": si, "tier": ti + 1} for si,ti in selected_tiers]
    info["effective_resists"]=[info["raw_resists"][r]-PENALTY[r] for r in range(9)]
    return chosen,info

def main():
    src=pathlib.Path(sys.argv[1]); out=pathlib.Path(sys.argv[2]); x=json.loads(src.read_text())
    t0=time.perf_counter(); chosen,info=solve(x["items"],x.get("components"),x.get("augments"),True,x.get("sets"),x.get("context")); info["context_construction_s"]=0.0; info["translation_validation_s"]=0.0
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
