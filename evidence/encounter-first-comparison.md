# W5 — First comparison: model vs observed Beronath fight (M21e calibration input)

Date: 2026-08-12. Branch m21/encounter-capture.

## Captured observation (authoritative source)

`fixtures/captures/sorcerer-lvl100/encounter-beronath-2026-08-12.json`
(transcription; confidence "video-derived, lower-bound, source attribution
unverified"). Owner character "bate em mim": the level-100 Sorcerer whose
real save is `fixtures/import/sorcerer_v11_fixture.gdc`. Videos (evidence, not
in repo): `/Volumes/Projects/gd/captures/Grim Dawn - 2026-08-12 18-06-05.mp4`
(fight 1, player death at ~17.5 s) and
`/Volumes/Projects/gd/captures/Grim Dawn - 2026-08-12 18-09-51.mp4`
(fight 2, boss killed at ~133 s).

## Model run (this branch, release)

    cargo run --release -q -- import-save fixtures/import/sorcerer_v11_fixture.gdc --output /tmp/sorc.json
    cargo run --release -q -- build /tmp/sorc.json --scenarios all

Spec provenance: imported save = the real character (fingerprint
d53bac85... matches loaded data steam-build-24619876), roll mode nominal.

Model sheet: life 12006, regen 1454.1/s, DA 2446, armor 1779 (78.4%
absorption), leech 10.0% (ADCTH) but health returned 0.0/s (static
evaluation schedules no direct damage: DPS 0, main_skill null).

Per-scenario survival (model):

    scenario           inc_dps   burst99  ttw_no  ttw_su  burst-surv
    trash-aoe               51      582     300     300   yes
    fast-small-hits         96      724     300     300   yes
    large-burst            733    11544      21     300   yes (margin 462)
    spell-burst            234     2769      85     300   yes
    sustained-boss         332     6001      67     300   yes
    celestial              766    11312      25     300   yes

## Comparison table

| # | Term | Model | Observed (video, lower-bound) | Verdict | Reason |
|---|------|-------|-------------------------------|---------|--------|
| 1 | Player max HP | 12006 | 12119 | **CLOSE** | Model 0.93% under; same magnitude, likely sheet-vs-UI rounding sources. |
| 2 | Base recovery | regen 1454.1/s (VF on; ~622/s if Vindictive Flame off, per the capture manifest's toggle) | base_recovery_tick_A ~372 HP/s (modal +93/0.25 s, net-rise lower bound) | **FAR** | Model is 3.9x (VF on) or 1.7x (VF off) the observed base tick. Regen model at 0.04/phys + flat 437/s x3.25 needs source attribution (Vindictive Flame alone is 256 flat). Observed value is a lower bound, so the true gap may be smaller — but not closed by the bound. |
| 3 | Attack-linked sustain | leech 0.0/s (no modeled direct DPS) | recovery_pulse_A +760..+779 at ~1 s cadence in damaged windows | **FAR / unverifiable** | The build's real sustain has an ~770 HP/s pulse component the model cannot produce because the dual-wield/Barrelsmith damage path is unmapped (DPS 0). |
| 4 | Total sustain | 1454/s (regen only) | ~372 base + ~770 pulses ≈ 1142/s combined while attacking | **CLOSE by magnitude, wrong composition** | 1.27x apart, but only because the model's over-large regen compensates for its zero attack-linked sustain. Neither term matches its counterpart. |
| 5 | Lethal burst magnitude | burst99 = 11544 (large-burst, 3 s window); 11312 (celestial) | lethal cluster ≥11825 net drop in one 0.25 s sample (97.6% of 12119) | **CLOSE** | 2.4% apart. The model's 99th-percentile window total sits exactly at the observed death boundary (model margin 462 HP, i.e. 96.2% of life). |
| 6 | Burst time-scale / lethality | burst window 3 s (large-burst); verdict: survives | delivered in ≤0.25 s; killed the player | **FAR** | Same magnitude, 12x faster in the observation. The model's burst99 is a window total, the observation is one sample: the real burst is a single-sample event the model spreads over the window. Model says "survives"; the player died. |
| 7 | TTW without healing | large-burst 21 s; celestial 25 s | death at ~17.5 s (fight 1) | **CLOSE** | 1.2x (large-burst) — the un-healed TTW ranking places the death in the right regime. |
| 8 | TTW with sustain | 300 s (capped) in all six scenarios (regen > inc_dps for every scenario) | death at ~17.5 s (fight 1); survived fight 2 | **FAR** | The model's regen overestimate + zero leech make this build infinitely sustainable; observed death time is 1/17 of the prediction. Absolute TTW-with-sustain is not trustworthy for this build yet. |
| 9 | Player damage on boss | DPS 0 (static evaluation, main_skill null) | fight 1, 10-16 s window: (7828961-3248602)/6 ≈ 763,393 boss-HP/s (segments 440,712 / 803,045 / 1,046,422 per 2 s); fight 2 total: 7,828,961 HP / ~133 s ≈ 58,865/s average | **FAR / unverifiable** | No modeled damage path, so no kill-time prediction. Note the huge variance the scenario layer must not smooth: ~13x between the fight-2 average and the fight-1 burn window. |
| 10 | Incoming damage rate | inc_dps ≤ 766 (celestial) | largest single-interval net drop 16022 (fight 1) / 26871 (fight 2) — per-second incoming not derivable without the event CSV | **unverifiable** | Scenario incoming magnitudes are in the right broad range, but the observed per-interval drops (16022 > max HP 12119, implying heal overlap) exceed the model's per-window totals; a rate comparison needs the full event log (partially preserved). |

## Verdict summary

- Match: none yet. Close: HP (1), burst magnitude (5), un-healed TTW (7),
  sustain total by accident (4). Far: regen term (2), burst lethality (6),
  TTW-with-sustain (8), boss throughput (9).
- The single most decisive calibration finding: the observed lethal cluster
  (≥11825 in ≤0.25 s) sits exactly on the model's large-burst burst99 (11544
  over 3 s), yet the model answers "survives" — both because the burst is
  spread 12x too wide in time and because the regen term (1454/s vs ~372/s
  observed) would have healed the difference anyway.
- Second finding: the build's sustain composition is inverted (model: all
  regen, no attack-linked sustain; observed: ~770/s pulse component), and
  the model's DPS is 0, so neither the pulse source nor the boss kill-time
  (~59k/s average, ~763k/s burn window) can be reproduced.

No survival-model changes were made in this task; these rows are the
calibration input for M21e (see `data/scenarios/beronath-2026-08-12.json`
and its m21e_integration_notes).

## Open questions

1. What is the observed base_recovery_tick_A (~372 HP/s)? Is the model's
   flat-regen attribution (Vindictive Flame 256, devotion stars 166, gear 15)
   correct, and was Vindictive Flame on during the fights? (The manifest's
   equipped state records it off.)
2. Is high_recovery_tick_B (~1396 HP/s) the same underlying state as the
   model's 1454/s regen? Source unmapped.
3. What produces the ~770 HP/s pulses (attack-linked heal source)?
4. Beronath's attacker profile (OA, attack cadence, per-type split, CC) is
   unmeasurable from video; the CSV would bound rates, not the profile.
