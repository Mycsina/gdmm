# M25 restricted constraint-kernel repair

This slice adds a production-facing, solver-independent restricted base-gear
repair boundary on top of the accepted Layer-1 kernel. It is deliberately not
wired into ALNS or any search loop.

## Contract

`RestrictedRepairRequest` accepts an authoritative baseline `Build`, an
explicit non-empty set of free base slots, candidate path domains for those
slots, optional compiled policy, selected `BuildConstraints`, limits, and a
caller-owned `FeasibilityBackend`. Non-free slots are singleton baseline
decisions and preserve all base/addon/roll/relic state. Free slots retain the
existing Layer-1 policy-driven clearing and preservation rules.

The compiled model adds `base_change_minimum >= 1` for repair requests and
retains the optional maximum change budget. An unchanged assignment is also
checked after translation. Item-to-empty and empty-to-item OffHand decisions
are changes. There is no fallback, retry, beam, quality objective, or ALNS
integration.

Every solved assignment is translated to an ordinary `Build` and passed through
completeness, `BuildValidator`, `CompiledBuildPolicy`, item requirements,
authoritative `BuildConstraints`, and Layer-1 set parity. Failures are typed
as invalid request/baseline, infeasible, limit, backend failure, translation
failure, or authoritative rejection. `kernel_repair_requests` is incremented
once per request; existing categorized counters and legacy `evals_used()` are
unchanged.

## Verification

Base commit: `e229d8c`.

Commands and results:

```text
cargo fmt --all
cargo check -p gd-search -p gd-constraints                 PASS
cargo test -p gd-constraints --lib                          30 passed
cargo test -p gd-search --lib constraint_kernel::tests      21 passed
```

Focused repair fixtures cover one-slot alternatives, minimum/maximum change
interaction, unchanged-domain infeasibility, empty free-slot rejection,
preservation of non-free decisions/state, and authoritative gate execution.
The fixture reports feasibility only; it makes no DPS or quality-improvement
claim.

## Real Grenado repair

The production API was exercised against the existing cached Grim Dawn model.
The bounded repair freed only `Head`; all other slots were singleton baseline
decisions. The candidate census was the complete player-usable Head domain.
The compiled policy retained a frozen Relic and a maximum one base change.

```text
M25_REPAIR=1 cargo run --release -q --manifest-path tools/prototypes/Cargo.toml \
  --bin layer1-acceptance -- \
  '/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn' \
  evidence/m24/constraint-solver-prototype/generated-specs \
  evidence/m25/constraint-kernel-layer1

data store: cache hit /Users/mycsina/Library/Caches/gdmm/store-34936f79f93df501cdedb1fcfca6e366bc50d9984b485a88f5f69a60e0697fa2.bin
repair=grenado-real candidate_census slot=Head player_usable_paths=744
repair=grenado-real status=repaired total_ms=130.553 backend_ms=92 changed_slots=["Head"]
model=ModelStats { variables: 1330, rows: 323, nonzeros: 4960 }
gates={complete:true,validator:true,policy:true,requirements:true,
       constraint_report:true,set_parity:true}
work={repair_requests:1,model_builds:1,solve_requests:1,translations:1,
      infeasible:0,limits:0,backend_failures:0,completeness:2,validator:2,
      policy:2,requirements:2,constraint_report:2,set_parity:1}
```

This is feasibility and boundary evidence only. It makes no DPS or quality
improvement claim.
