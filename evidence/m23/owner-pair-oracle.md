# Owner pair oracle

`gdmm dev owner-pair-oracle` is a development-only validation command. It
does not change the bounded two-slot gear advice path.

The command reads one current build spec and one exact physical inventory
envelope. It creates one deterministic shard for each unordered pair of slots
with candidates. Each pair uses the normal physical-item application,
loadout and policy checks, evaluator, and unbounded tier-3 coupled gear
repair. A shard is published by atomic rename only after it finishes.

Example:

```text
cargo run --release -p gd-cli -- dev owner-pair-oracle \
  /path/to/current-owner.json \
  --stash /path/to/inventory.json \
  --out evidence/m23/owner-pair-oracle
```

Run one shard at a time with `--shard N`. An interrupted run can continue
with `--resume`; shard files are accepted only when their input hash, save
hash, data fingerprint, evaluator semantic version, semantic fingerprint,
candidate-list hash, slot counts, source fingerprints, and repair settings
match the current run.

`report.json` is complete only when every non-empty slot-pair shard exists.
It records raw assignments, same-instance rejects, policy and legality
rejects, repair-stage rejects, feasible pairs, strict and negligible gains,
reported repair evaluations, actual evaluator calls, the best physical pair,
and a replay comparison against the production beam and cap. The production
comparison uses `--production-pair-top 6` and `--production-max-evals 20000`
by default. It is validation telemetry only; it does not alter production
ordering or caps.

The target visit ordinal is the deterministic encounter number in the
production beam loop. `reached_before_cap` is stronger: it is true only when
the target pair passed the cap check and reached the production evaluator.

The raw assignment count is the sum of the cross-products of the exact
candidate lists. Same physical IDs are rejected only when one copy would be
placed in both slots. Duplicate copies, exact rolls, source identity, set
effects, legal transitions, and the selected BuildPolicy remain in scope.
