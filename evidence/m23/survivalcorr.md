# M23 survivalcorr — CC removal + authored DoT pressure

Two owner rulings on the survival model, implemented together because
they share `gd-survival`. Both change survival outputs by design; DPS
outputs, the feasible set, and locked fixture pins are untouched.

## 1. Ruling A: crowd control leaves the calculations

Owner ruling 2026-08-25: "opponent-dependent, not worth modeling."

- Survival outcomes no longer consume ANY CC resist. The generic
  `defensiveCrowdControl` value, the six per-type values
  (`defensiveStun/Freeze/Knockdown/Trap/Petrify/Sleep`), and the authored
  cap are absent from `PlayerDefense` and from breaker payloads —
  non-consumption is compiler-enforced, not convention.
- The scenario presets keep `cc_chance`/`cc_duration`/`cc_kind` as
  DESCRIPTIVE documentation of each encounter's CC stream (data census:
  bosses stun via named skills; one enemy Knockdown instance game-wide).
  No calculation reads them; a unit test pins that mutating them changes
  nothing.
- Parsing/classification of the six defensive*Type fields is unchanged:
  they stay folded on the sheet and classified Supported in gd-model.
  They are documented as unused by survival math at every consumption
  site (charsheet fold, cb_refs, PlayerDefense).
- Confidence: the "crowd-control resist join" component (OQ-CC-1 flag)
  is REMOVED — the join it flagged is never computed anymore. Within-
  bucket additive stacking (GetTotalDefenseType 0x180107440) remains
  RE-confirmed for the sheet fold. OQ-CC-2/OQ-CC-3 (cap binding) are
  moot on the survival path.
- Sustain runs at full rate in every scenario (the old
  `leech × (1 − cc_fraction)` reduction died with the model).

Zero-CC builds are bit-identical to before Ruling A except for removed
report fields; CC-carrying builds join them (pinned by
`cc_resists_do_not_alter_any_outcome`).

CLI choice: the defense line drops the whole CC segment (generic +
per-type + cap) rather than marking it informational-only — none of it
feeds anything, and the sheet remains the place to inspect the values.
The per-scenario table's `cc_frac` column was replaced by `dot/s`.

## 2. Ruling B: incoming DoT ticks (owner-approved 2026-08-25)

Enemy damage-over-time on the player joins the incoming stream.

Pipeline position (as approved):

- AFTER dodge/block: DoT are applications, not strikes. No OA/DA roll,
  no dodge, no deflect, no block, no flat/percent absorption, no crit
  ever applies to them.
- BEFORE armor/resist per type: each type's steady-state pressure passes
  through its capped resist; the physical share additionally passes
  through the armor factor evaluated at the smoothed per-second scale
  (the engine's true tick cadence is unmodeled — documented
  approximation).
- Sustain interactions unchanged: regen + leech already net against the
  TOTAL incoming stream.
- Burst windows include DoT variance where the profile says so: the DoT
  stream contributes an independent normal term to the compound-Poisson
  percentile — mean `dot_pressure × W`, variance `W · Σ mitᵗ²/(3λᵗ)`
  (Poisson shot noise of the applications' window overlap: rare-and-large
  applications widen the tail, frequent-small ones do not). The joint
  strike+DoT tail shares one z-quantile; `burst_sim` realizes the episode
  as one uniform rho multiplier over BOTH streams so the simulated window
  equals the reported figure exactly.

### Assumption register (per preset)

All rates/magnitudes are QUALITATIVE endgame-encounter calibration,
flagged Approximate like every other survival magnitude. No capture
validates them. Little's law links the three authored quantities:
concurrent applications = rate × duration; one application carries
`steady-state DPS / rate` total damage.

| preset | span | total DoT DPS | notable types | rate × duration |
|---|---|---|---|---|
| trash-aoe | light | ~66 | poison 25 @1.0/s, fire 25 @0.8/s | dur 2.0 s; most packs apply nothing |
| fast-small-hits | light-mid | ~85 | pierce bleed 40 @2.0/s | dur 1.5 s; frequent small reapplications |
| large-burst | moderate, bleed-heavy | ~420 | phys bleed 300 @0.3/s | dur 4.0 s; one heavy bleed per smash |
| spell-burst | moderate elemental | ~670 | aether 200 @0.8/s, chaos 150 @0.6/s | dur 3.0 s; volley debuffs |
| sustained-boss | heavy | ~1300 | phys 350 @0.7/s, poison 250 @0.8/s | dur 5.0 s; several sources kept live |
| celestial | heaviest broad | ~3100 | all nine types, e.g. phys 500 @0.8/s, aether 450 @0.8/s | dur 6.0 s; benchmark coverage |

Assumptions shared by every row:

- APPLICATIONS-CADENCE: engine tick cadence unmodeled; continuous smear.
  Effect direction: discrete ticks would add per-tick granularity the
  smoothed stream lacks; the shot-noise variance term compensates at the
  burst scale only.
- ARMOR-AT-MEAN: armor factor evaluated at the smoothed per-second value,
  not per tick (armor is nonlinear in hit size).
- NO-DOT-INTERACTIONS: no DoT stacking/refresh dynamics, no cleansing,
  no DoT-driven procs on the player side.
- PROFILE-SHARE: the strike stream keeps its pre-survivalcorr meaning;
  DoT pressure is ADDITIONAL authored pressure, not carved out of
  `dps_by_type`.

## 3. Gates and pins

- EVALUATOR_SEMANTIC_VERSION NOT bumped (orchestrator bumps at merge).
- Locked fixtures pin DPS-side metrics (archetype rows, bench optima,
  acceptance sheet); expected: zero moved pins. Verified by fast-profile
  re-run; see fixtures/repin-diff.md for the disposition.
- Unit tests: zero-CC equivalence, descriptive-field inertness, payload
  drops CC stats, DoT monotonicity, strike-defense bypass vs
  resist/armor compliance, burst variance widening, preset profile
  authoring/ordering/serialization.
