# M26-C closure

Status: **closed**. This report records the integration decision. It does not
reinterpret or regenerate the accepted experiment artifacts.

## Accepted result

Compatible joint actions are valid and useful. Real action costs are highly
heterogeneous, about 0.3 to 60 seconds. The owner profile completed 275/276
actions. Of those cells, 91/275 produced distinct builds and 35/275 produced
improvements.

Uniform compatible-action scheduling is the selected controller for
constrained `improve`. The controller comparison found no useful adaptive
advantage:

| Controller | Median gain versus uniform | Wins |
| --- | ---: | ---: |
| Adaptive ALNS | -24.89% | 2/4 |
| UCB | -11.87% | 1/4 |

Neither adaptive method met the predeclared improvement threshold. Adaptive
controller research is stopped. The comparison must not be rerun.

## Integrated architecture

`improve` is now:

`feasible incumbent -> compatible LNS neighborhoods -> uniform scheduling`.

The implementation uses the typed neighborhood action, compatibility, and
applicability boundary. It records action selection and categorized work
telemetry. The `improve` CLI route enables this path intentionally. Other
search defaults and `discover` remain unchanged.

`discover` remains a separate raw-search problem. It is expected to use a
multi-start skeleton portfolio with local improvement underneath. Discovery
does not depend on further controller research.

## Scope and limitations

This checkpoint does not claim that LNS is globally adequate. Real start
sensitivity is the only remaining `improve` question:

> Starting from materially different feasible real builds, does uniform
> compatible-action LNS converge toward comparable strong fronts, or does it
> remain confined to separate basins?

That question is not answered here. The next work must be a bounded real-start
sensitivity test. Then run a bounded multi-start portfolio study for
`discover`, and only then decide whether either workflow needs a macro or
hierarchical layer.

GA, macro search, larger MILP domains, Search Space Compiler, and
EvaluationSession are not part of this checkpoint.

## Evidence retained

The accepted machine-readable owner profile and controller comparison remain
unchanged:

- `owner-action-profile-v2.json` and `owner-action-profile-v2-summary.md`;
- `controller-comparison-owner/controller-comparison.json`;
- `controller-comparison-owner/controller-manifest-v2.json`;
- `controller-comparison-owner/report.md`;
- `controller-comparison-owner/commands.txt`.

The comparison report's telemetry/validator caveats remain evidence metadata.
They do not change the recorded paired result or this product decision.

## Implementation disposition

Integrated source commits: `1363745`, `c6dd65c`, `7ffa9bd`, `81cce48`,
`93707d9`, `35f3828`, `27cd4fb`, `e7d4d4a`, `909fc73`, and `3f40dce`.
The later bake-off runners, validators, prototypes, and experiment harnesses
were not integrated. The accepted static artifacts from `4dec605` and
`c44a68d` were preserved.

Semantic disposition: no evaluator numbers, legality rules, policy rules,
ranking semantics, persisted build identity, or discovery behavior changed.
Search coverage changed only for constrained `improve`, which now selects from
the typed compatible action set. Action cost and work telemetry are
diagnostic.

## Verification

Focused controller tests passed: 7 `gd-search` joint-action tests and 27
`gd-cli` improve-route tests. `cargo fmt --all -- --check` passed. Normal
workspace clippy passed with existing warnings.

The fast release nextest run completed 1,103 tests: 1,102 passed, 73 were
skipped by the fast profile, and one live-data transfer fixture failed. The
full release nextest run completed 1,170 tests: 1,160 passed, 6 were skipped,
and 10 live-data/fixture tests failed. Those failures report the installed
`steam-build-24825149`, while the repository pins `steam-build-24512838` and
`steam-build-24619876`; this is a known isolated data-fingerprint mismatch.
The full run marked eight tests slow. `cargo test --doc --workspace` passed:
all eight workspace crates reported zero doc tests and no failures.

No new controller experiment or evidence validator was run.
