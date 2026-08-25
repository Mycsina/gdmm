# M23 mechanics family #4 — default-attack / WPS filler stream

Status: IMPLEMENTED (branch `m23/mech-filler`, based on
integration@4f603c7).
Task: evidence/m23/mechanics-backlog.md row 4 ("granted WPS ignored
unless main is WPS", 84 WPS grants data-wide).

## 1. What changed

`grant_reports` printed one blanket unsupported reason for every
weapon-pool grant under a non-WPS main, and the rotation scheduler
jumped its idle windows (`ScanResult::Idle`) without acting. All legs
are gone:

- **Scheduler filler insertion.** When the main action stream leaves a
  window with nothing to press — cooldown/charge waits
  (`ScanResult::Idle`) or APM-throttled button rhythm
  (`ScanResult::Deferred`) — the simulator weaves default-attack swings
  at the weapon rate model: one swing per
  `Evaluator::default_attack_interval()` (main-hand APS from the speed
  tag × sheet % attack speed; the same rule `sim_skill` applies to
  weapon-pool skills, now delegated to one shared
  `Evaluator::main_hand_base_aps`). A swing is scheduled only when it
  fully fits before the next event or movement pause, so no skill press
  is ever delayed; swings cost zero energy and draw no rng values, so
  seeded cast schedules stay byte-identical.
- **Damage.** Each swing rolls the weapon-pool mix through the new
  `Evaluator::default_attack_mix()` wrapper over the existing
  `compute_attack_mix`: allocated class-tree WPS at renormalized
  chances, granted WPS (Barrelsmith's Crossfire/Salvo/Duelist class),
  and the basic attack filling the remainder — post-resist, armor,
  crit, RATA shares, and per-row ADCTH exactly like the static
  attack-mix branch. The ledger carries a `"default-attack filler"`
  term; `RotationReport.filler` summarizes cadence.
- **Trigger interaction.** Filler hits are attack events: OnAttack/
  OnCrit binding gains the swing stream as a candidate and the binder
  keeps its max-renewal rule. Filler-bound procs report APPROXIMATE
  with the cadence assumption cited inline, never Modeled.
- **grant_reports.** Per-grant status replaces the blanket reason:
  - main IS WPS → Evaluated (unchanged; the pool already rides the
    main's own attack-mix path);
  - rotation + filler covers the grant → Approximate with the cadence
    assumption text and `proc_dps = Some(mix share)`;
  - rotation + no filler scheduled → Unsupported naming the cause
    (`--no-filler` disables it);
  - static mode → Unsupported naming the path split (no timeline;
    rotation schedules it). The leech-exclusion pass skips grants now
    credited through the mix rows.
- **Confidence wiring.** Per-grant Approximate components flow through
  the existing grant loop; the filler's own DPS term adds an explicit
  `"default-attack filler"` component (Approximate) citing the
  idle-window cadence assumption.

## 2. Rate-assumption register

| quantity | value | derivation |
|---|---|---|
| swing interval | 1 / (main-hand APS × sheet attack-speed %) | authored speed tag + sheet stat; shared rule with weapon-skill scheduling |
| idle windows | measured on the simulated stream | no external assumption about HOW MUCH idle time exists |
| fill discipline | every full window filled to the last complete swing | behavioral assumption: the player always attacks while waiting; real play fills less when repositioning (movement pauses stay empty by definition) |
| swing payload | weapon-pool mix weights × hit × crit | data-derived; no assumption |

Everything riding the filler reports Approximate (confidence component
+ report row), never Modeled. Attack-cancel weaving (starting a swing
that a skill press interrupts for partial credit) is unmodeled: a
window shorter than one full swing contributes nothing.

## 3. Toggle and determinism

- Default ON. `--no-filler` on build/explain/search, or the spec's
  `"rotation": {"no_filler": true}` key, disables the stream and
  reproduces pre-filler schedule bytes byte-for-byte (unit test pins a
  seeded family-#6 reset-roll build: identical cast times with and
  without the plan; disabled run contains no FillerAttack actions).
- The filler consumes no rng draws, so family-#6 reset rolls converge
  identically in both modes.

## 4. Live before/after — crossfire carrier

Owner fixture sorcerer_ZP4m7YGZ (Grenado main; carries Barrelsmith's
Crossfire + Salvo + Duelist via d009_gun1h/d008_gun1h/itemset_d008b):

| evaluation | before (= --no-filler) | after (filler ON) |
|---|---|---|
| rotation-perfect (u=1.0) window | 413312 DPS | **413312 — unchanged**: the charge-pool Grenado stream packs itself; no idle window fits one 0.437 s swing, so grants keep precise unsupported reasons |
| relaxed profile (u=0.5, delay 0.25 s, APM 60) | 108452 DPS | **121613 DPS (+12.1%)**: 18 swings at 0.600/s across 7.86 s of idle windows |

Relaxed-mode term detail (after):

- `"default-attack filler"` ledger line: 0.600/s × 18499.7/cast =
  11099.8 DPS, player ADCTH 1110.0/s;
- Crossfire 2397.5 / Salvo 2397.5 / Duelist 3030.9 DPS as Approximate
  grant rows (cadence assumption verbatim), each now crediting global
  ADCTH (~240–303/s leech) that was previously an explicit zero term;
- OnAttack devotion/component streams re-bind to the filler cadence
  (1755.5 + 652.9 DPS) and the OnCrit stream to filler crits at
  0.297/s (2974.2 DPS), all Approximate;
- energy cost/sec identical between modes (83.34/s): filler swings are
  free.

## 5. Gates

- cargo fmt clean; clippy (-p gd-model -p gd-evaluator -p gd-search
  -p gd-rotation -p gd-cli, --all-targets --all-features): warning set
  identical to baseline (pre-existing locations only).
- Fast profile (release, markers excluded): 896/896 green. One pin
  re-applied with justification: the C3 parity digest
  `improve_without_only_matches_c1_front_save_and_archive_output`
  moved because grant-reason prose entered the canonical JSON; archive
  points and entry hashes asserted unchanged in the same test (see
  fixtures/repin-diff.md). No addon_search flake encountered this run.
- EVALUATOR_SEMANTIC_VERSION not bumped by this branch (orchestrator
  bumps at merge).

## 6. Open risks

- The fill-everything discipline is optimistic: players move,
  reposition, and cancel swings. Sensitivity is linear in the achieved
  swing count; --no-filler bounds the effect from above.
- Attack-cancel weaving is unmodeled; short fragments (< one swing)
  contribute zero even though a real player would start a swing there.
- Dual-wield swing timing uses the main-hand rate only (pre-existing
  model limitation of the weapon-rate rule, shared with WPS mains).
- Mix-row DoT payloads are out of scope (family #2 folds proc
  payloads); filler DoT sources contribute zero today, consistent with
  the mix rows carrying direct damage only.
