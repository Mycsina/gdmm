# M23 scoreproc — closed-form trigger-stream credit inside search scoring

Worktree `m23/scoreproc` (integration@d92e6a6). The search score path
(`score_target_inner`) now adds a closed-form approximation of the static
trigger-stream DPS so discovery rankings see proc-heavy engines; the fold
path (`evaluate_targets_fold`) is untouched and stays the final/front
number.

## Model

credit = Σ_terms `renewal_trigger_rate(p, λ, icd)` · [ crit ·
(Σ_{t≠phys} D̄[t]·S[t] + armor·D̄[phys]·S[phys] + wdshare · Σ_t
breakdown[t]) + Σ_t `dotDps[t](sat)` ]

- λ provenance mirrors `static_term` exactly: OnAttack → the main skill's
  isolated rate; OnCrit → rate × crit_fraction(sheet OA vs target DA);
  defensive families → `TriggerRates::event_rate` over the default
  `EncounterAssumptions` on the live sheet. CastBuff / LowHealth /
  LowMana / OnEquip / unparsed never credit.
- S[t] is compute_hit's character-side % read: per-type pool clamped at 0,
  plus offensiveDamageMultModifier + offensiveTotalDamageModifier, plus the
  elemental modifier into fire/cold/lightning, plus the proc's own authored
  per-type terms through `.abs()` (the damage-math rule).
- One crit roll per evaluation over the direct component (`crit_mult`);
  physical share × `armor_factor_post_resist` once.
- DoT mirrors compute_dot's per-source rule at the proc's own trigger rate:
  mean dps from min/max pools, DoT-% family scaling, duration extension,
  same-source saturation `(rate·dur).min(1)`, no crit.
- `weaponDamagePct`/`weaponDamageMultiplier` shares ride the main hit's
  post-mitigation per-type average (`dmg_breakdown`, which is per-hit
  post-resist/armor pre-crit — hence no `/rate` on the design's term and
  one shared crit multiplier).

Documented deviations from the fold number (approximate by construction):
no target resists/RR on the flat component (the weapon-share component
inherits the main hit's mitigation); no leech terms from credited procs;
family-#2 payload stat windows stay fold-path-only. Reported APPROXIMATE;
no report rows added.

## Cost

Per-build immutable `ProcCreditPlan` (trigger kind, chance, icd, pooled
flats/dots/wd share, authored % terms) built once through the shared
`proc_inputs` pooling, memoized in a thread-local single-entry slot keyed
by (evaluator items/vocab pointers, canonical build hash). A plan hit is a
key compare plus arithmetic; an empty plan returns after one emptiness
check. The canonical build hash arrives from the wrappers that already
computed it for the M12 score cache; the disabled-cache arms pay one
signature walk only when the credit is enabled. Residual risk: a u64 build
hash collision across two builds of the same model would reuse a stale plan
(~n²/2⁶⁴ per run).

Toggle: `EvalCache::set_proc_credit_enabled` (AtomicBool, default ON);
the M12 score-cache key carries the flag, so a mid-process switch
recomputes instead of serving stale rows. CLI: `improve --no-proc-credit`.

## Tests

- `proccredit::tests`: closed-form exactness for one OnAttack term
  (p·λ/(1+p·λ·c) × mean flat × crit); exclusions never credit
  (CastBuff/LowHealth/LowMana/OnEquip/Other); zero-chance and pure-buff
  payloads credit nothing; multi-term plan sums both procs; toggle OFF
  reproduces the pre-change pipeline bit-for-bit through the real score
  path with the cache enabled and restores the ON value after flipping
  back (cache-key coverage).
- Correlation: 20 synthetic builds (attack/crit/hit/block/kill triggers ×
  chance/icd/pool grid), zero-resist default target, credit vs the fold
  path's `static_trigger_stream` total — Pearson r = 1.0000 (> 0.9 gate);
  magnitude band holds.
- Live data (GDMM_REAL_TEST): owner Sorcerer fixture
  (`sorcerer_ZP4m7YGZ`, Grenado main, Crossfire/Salvo/Duelist stars) —
  score-path dps 188597.30 ON vs 185120.48 OFF (+3476.81, +1.9%).

## Throughput

Standard workload (skills-only improve on the owner Sorcerer, 60 s budget,
release build, quiet machine, wall clock):

| state | runs | median |
|---|---|---|
| before (integration@d92e6a6) | 3.66 / 3.42 / 3.44 s | 3.44 s |
| after, credit ON (final) | 3.26 / 3.21 / 3.28 s | 3.26 s |
| after, --no-proc-credit | 3.31 / 3.16 s | ~3.2 s |

Within run-to-run noise in all three states; no measurable regression
(the improve run finds no improvements on this fixture either way, so the
printed rows are byte-identical across states by design — final/front
numbers come from the fold path).

## Gates

- fmt clean; clippy `-p gd-search -p gd-evaluator -p gd-cli --all-targets
  --all-features`: warning set identical to baseline (2× too-many-args 8/7,
  1× 11/7, 1× 71/7, 2× type-complexity — all pre-existing sites).
- Fast profile at the final state: 909 run / 908 passed / 72 skipped; the
  only failure is pre-existing and verified identical at base d92e6a6:
  `gear_swap_sweeps_the_owner_sorcerer_against_the_stash_fixture` dies in
  the strict data audit ("unclassified fields on model-visited records",
  exit 1 at base too — machine data state, not a code regression); the
  addon_search pair remains load-flaky as recorded.
- Archetype regression table re-evaluated live: every row identical to its
  pin (thorned-horror pet row sits at its already-committed pending-pin
  value 1450.5). No fixture row moved → repin-diff entry records "no pin
  moved".
- EVALUATOR_SEMANTIC_VERSION unchanged (v4): score-side only, approximate
  by construction; fold-path results are bit-identical.
