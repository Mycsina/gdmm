# M22 lock tier fix — 20 s smoke

Reproduces the tier-audit scenario end-to-end after the fix
(`m22/lock-tier-fix`, evidence/m22/tier-audit.md is the investigation):

```
gd-cli search demolitionist arcanist --skill grenado --objective dps \
  --seconds 20 --init-budget 5 --search-mode alns \
  --lock-item salvo --lock-item crossfire --seed 1308 \
  --enemy-da 3000 --enemy-armor 4000 --enemy-absorption 100 \
  --enemy-resists 60,60,60,60,60,60,60,60,60,60 \
  --save smoke-spec.json > smoke-20s.log 2>&1
```

- `smoke-20s.log`: full run output. The lock header shows both tiers per
  lock ("lvl 65" and "lvl 94" matches); the final build equips both
  Barrelsmith pistols (DPS 30,312).
- `smoke-spec.json`: the saved build spec. The tier assertion is the gear
  paths:
  - Main Hand `records/items/upgraded/gearweapons/guns1h/d008_gun1h.dbr`
    (lvl 94 Salvo)
  - Off Hand `records/items/upgraded/gearweapons/guns1h/d009_gun1h.dbr`
    (lvl 94 Crossfire)
  The lvl 65 tier lives under `records/items/gearweapons/guns1h/` — before
  the fix every run pinned those paths (the audit's cause 1). Three
  consecutive runs of the smoke save the upgraded paths.

The 20 s build is not resistance-feasible against the resists-60 target
(9 violations: effective resists below the 80 floor — the search is cut at
20 s, a known budget artifact, unrelated to the locks). The lock feasibility
is clean in every run.
