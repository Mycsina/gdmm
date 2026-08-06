# M21e — Survival scenario calibration

- **Track**: A (tooling, autonomous) + B (encounter runs, owner)
- **Status**: not started
- **Depends on**: M17 (scenario survival), M16 (rotation), M21a (captures for leech/breaker inputs)
- **Blocks**: absolute TTW trust; relative ranking is the first gate
- **Owner decisions (locked)**: ONE character is capable of Ultimate boss
  encounters; the owner prefers NOT to create more. Under-100 characters
  exist in Normal and are usable for RELATIVE ranking only (labeled
  `difficulty: normal`, `confidence: qualitative`). The 10-build matrix in
  the review is aspirational; the actual matrix = the Ultimate character +
  as many Normal characters as the owner runs. Scenario data therefore
  carries difficulty + confidence per file.

## Context

The survival model is architecturally sound but scenario magnitudes are
qualitative calibrations; approximations remain (percent-life heals
missing, burst crit variance omitted, percentile burst spread uniformly
over the window, on-hit CC simplified cap). The review's protocol: validate
RELATIVE ranking before absolute time-to-death, then calibrate.

## Scope (Track A — autonomous)

1. **Versioned scenario data**: move scenario parameters out of code into
   versioned JSON, e.g. `data/scenarios/<name>.json`:
   ```json
   {
     "name": "celestial-ravager",
     "game_fingerprint": "1e81a1e4...",
     "source": "capture-set-2026-08",
     "confidence": "qualitative",   // -> "measured" after Track B
     "parameters": { }
   }
   ```
   The six generic scenarios stay, labeled `confidence: "qualitative"` in
   the data. Code reads the data; changing a scenario never recompiles.
2. **Encounter-run ingestion tool** (`gdmm ingest-encounter <json>`): the
   owner's observed run data (time alive, largest visible health loss,
   breaker triggers + uptime, healing per second, death cause/damage type,
   CC downtime, kill time) per encounter → stored with the scenario file,
   machine-comparable to predictions.
3. **Relative-ranking checker**: given N builds and one scenario, rank by
   predicted TTW-with-sustain and by observed time-alive; report
   Spearman-style agreement + per-build mismatch reasons (breakers,
   sustain, CC). The 10-build matrix (glass cannon, high armor, high
   phys-res, high DA, heavy sustain, shield/block, strong breakers, high
   CC-res, pet, retaliation) as fixture specs.
4. **Predicted-vs-observed details**: breaker trigger frequency
   plausibility, dominant-weakness match (death cause vs predicted), then
   absolute-TTW calibration only after ranking passes.

## Scope (Track B — owner provides)

- Encounter runs: fixed encounters (a celestial boss, a trash zone, an SR
  room) with the recorded fields above, for as many of the 10 builds as
  practical. Priority: one boss + one clear scenario minimum.

## Acceptance

- Scenarios are data files with confidence labels; `confidence: "qualitative"`
  for the generic six.
- Ingestion tool accepts a run and renders predicted-vs-observed.
- With ≥2 recorded builds per scenario: relative-ranking report produced;
  if ranking fails, a named-cause explanation (e.g. breaker model, leech
  input, CC) — no constant fitting.
- Full suite green.

## Verification

```
cargo nextest run --release --profile full
cargo run --release -- ingest-encounter captures/encounters/boss-run-01.json
cargo run --release -- calibrate-survival --scenario celestial-ravager --builds 10
```

## Report back

Files touched; scenario data format; ranking report (when data exists);
calibration verdict per scenario; OPTIMIZER_PROGRESS.md entry (scenario
data change — versioned).
