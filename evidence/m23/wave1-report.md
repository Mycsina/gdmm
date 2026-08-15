# M23 Wave 1 report — headline evaluator fidelity (2026-08-15)

Status: complete. All three tasks merged into m23/integration, full wave
gate green. Wave 2 does not start until the owner approves.

## Gate results (actual counts, merge f3272b0)

- fmt: clean
- clippy: no new warnings beyond the documented baseline
- full suite: 700 passed (7 slow, 1 leaky), 4 skipped
- fast suite (count from the default profile): 643
- doc tests: 0

Count evolution across the wave: P0 end 655 full / 604 fast; A1 673/621;
A2 676/623; A3 700/643.

## A1 — item-granted skills (merge 6307553)

- Granted skills now enter the shared proc machinery
  (crates/gd-model/src/procs.rs). No second evaluator.
- Evaluated: 3 bound procs, 2 toggles, 2 pressables, 1 low-health buff,
  granted WPS under WPS mains, gear-granted skill levels.
- Explicitly unsupported (printed with record, mechanic, expected
  relevance, reason): when-hit procs, WPS under non-WPS mains, Other-class
  grants. Never silently zero.
- Owner-build effect: static imported 283,531 -> 296,163 (+4.5%);
  rotation imported 432,831 -> 490,425 (+13.3%). Sheet line 144,967 ->
  153,043. The ledger gate now passes exactly (the flat-pool fix).
- EVALUATOR_SEMANTIC_VERSION bumped v1 -> v2, justified.

## A2 — DPS discrepancy closure (merge f819f85)

- Rotation sheet line: 0.0 -> 153,043 (matches the static line).
- Crit +7% display added; leech display added; legs DA closed (rolled
  65, pinned); medal "wrong tier" closed (OCR artifact); FoA Augmented
  boosts closed (imported rolls); conversion verified in the ledger.
- Sheet residual 153,043 vs 160,642 (-4.7%) fully reconciled: every pool
  type matches the game to +/-1 except lightning +251, which is the
  Tempest star the game sheet excludes.
- Three capture requests WAITING_FOR_OWNER_EVIDENCE:
  1. The named record field for the skill-side "Mod" term
     (|base| x bonus/100).
  2. Tempest exclusion respec capture (also settles attack speed -3).
  3. The game sheet's "Life Steal" row.

## A3 — mechanics confidence metadata (merge f3272b0)

- Framework (phase 1): five ordinal classes, absolute = worst of all
  components, relative = worst of non-cancelling components. A term
  identical in baseline and candidate cancels, so a devotion-only delta
  stays reliable while the absolute is approximate.
- Classification (phase 2): charges CaptureValidated at the pinned
  points; pool term, Tempest star, survival magnitudes Approximate;
  when-hit procs, WPS under non-WPS mains Unsupported; display terms
  RuleValidated/Modeled with the cancelling tag.
- `gdmm explain` prints the confidence block: absolute + relative +
  BLOCKED/FLAGGED lines with record | mechanic | relevance | reason.
- Owner-build demo: absolute Unsupported / relative Unsupported, 8
  flagged mechanisms; rotation mode drops the evaluated procs from the
  flag list; a one-point skill move keeps relative CaptureValidated.
- Metadata only: no evaluation semantics changed, version stays v2, no
  fixture repin.

## Headline-bug check (owner rule: Wave 2 must not auto-start on a bug)

- A1 exposed no new bug. It fixed the granted-skill gap and the flat-pool
  fold; the ledger gate passes exactly.
- A2 exposed no new bug. The residual is attributed to the Tempest star
  and the missing pool term, both capture-requested.
- Verdict: Wave 1 exposes no new headline evaluator bug. Wave 2 can
  start on owner approval.

## Owner decisions pending

1. Dev-mode suite is red on the clean tree: the 2026-08-11 game update
   added armorClassification and characterEnergyAbsorptionPercent on
   npcgear records; the reject_unknown audit fails on 32,865 pairs in
   dev-mode live-data tests. Release gates are green. Options: extend
   the read set, exclude npcgear from the strict audit, or release-only
   gating.
2. The three A2 capture requests (above) — make when convenient; they
   mark Approximate components until captured.
3. The four P0-A capture requests (charges) remain open from wave 0.

## Tooling notes

- cargo affected: the coverage DB misses test files created after
  collect. The orchestrator re-collects a worktree's DB after test
  additions. New tests outside the DB run directly by name.
- Agents run affected tests only; the orchestrator runs the full suites
  at the merge gate.
