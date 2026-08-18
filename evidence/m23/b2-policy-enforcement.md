# M23 B2 policy enforcement

Status: complete on `m23/b2-policy-enforcement`.

`CompiledBuildPolicy` is now the one policy contract for the search. The fast
check returns a boolean and the diagnostic check returns a separate
`PolicyReport`. Policy errors do not look like game constraint deficits.

The search checks the policy before candidate scoring, acceptance, normal
archive insertion, shared archive insertion, target-cell reseeding, and final
result reporting. The gear beam rejects invalid items before scoring and beam
trim. Warm starts, random starts, allocator results, repairs, and reseeds are
seeded and checked again. Exact skill and attribute allocators preserve policy
pins and frozen values.

Gear base state, component state, and augment state are separate. Destroy and
repair paths can change a free add-on without changing a frozen add-on. Gear
beam base-item scans also keep free add-ons searchable when the base item is
frozen.

Devotion required and forbidden rules are checked during add, remove, and
swap moves. A mixed star and constellation build uses one canonical union
layout in both the fast and diagnostic checks.

Aggregate legacy lock counts are deferred during partial gear-beam scans. A
complete build still needs every lock count. A count-two regression covers
this rule.

Legacy `--lock-item` values enter `cfg.policy.gear.legacy_locks` at the CLI
boundary. Library callers using `cfg.locked_items` are absorbed once by
`SearchEngine::new`. CLI preflight, search, lock reporting, NPC-only records,
and tier matching use the same effective lock source.

The search engine owns normal and shared archive insertion through a final
policy gate. Raw archive mutation methods are crate-private. The small public
test-harness methods are used only by the existing fuzz checks.

Tests cover:

- fast and diagnostic policy equivalence, including `Free` gear state;
- mixed devotion layout equivalence;
- required gear in the wrong slot fails at policy compile time;
- partial gear-beam checks defer aggregate lock counts;
- non-empty frozen devotion layouts;
- policy-invalid optimize input with a domain-specific rejection;
- coordinate and ALNS freeze-all runs;
- target-cell reseed with non-zero iterations, bias events, and reseeds;
- independent component and augment freezes;
- legacy and policy lock equivalence, including NPC-only and tier cases;
- mixed restricted ALNS policies on R1, R3, and R8, two fixed seeds each;
- a mixed adversarial ALNS policy with frozen classes, head and boots,
  components, attributes, a skill minimum, and required and forbidden
  devotions across three fixed seeds;
- candidate and archive policy validity;
- policy-gated ALNS candidates and shared archive paths;
- policy-enabled diverse shared archive and target reseed checks;
- exact unrestricted R1 parity against commit `34306e7`: score `430.86255`,
  feasible result, and archive build hash `6392583962100540797`.

Checks completed:

- `cargo fmt --check`
- clippy warning locations unchanged from the eight-site baseline;
- final fast gate: 718 passed, 63 skipped;
- full workspace gate: 777 passed, 11 slow, 4 skipped;
- restricted ALNS corpus: candidates generated and accepted for both seeds on
  R1, R3, and R8;
- unrestricted R1 coordinate result matched the exact pre-B2 reference.

No B3 work is included.
