# M23 additive modifier-sum implementation

Date: 2026-08-26

The chance-gated offensive modifier stream now uses one typed deterministic
expected-value accumulator. A paired modifier contributes `value * chance /
100` for partial chances, remains bare at zero or absent chance, and is full
at chance 100 or higher. The accumulator is added once with the ordinary
character and skill percent pools.

The same EV path is used by `compute_hit`, rotation-owned inputs,
`proc_inputs`, closed-form proc credit, and the damage ledger. The previous
staged `|Value| * (1 + Modifier / 100)` operation and separate sheet bucket
are removed. The evaluator semantic identity is v7.

Scope limit: the installed data contains `offensiveSlow{Type}ModifierChance`
families, but the available engine verdict covers the direct offensive
modifier accumulator only. DoT chance fields remain outside this EV change
and are not claimed as parity-validated; they require a separate capture and
source-aware implementation.

Validation completed:

- `cargo test -p gd-evaluator --lib` — 188 passed.
- `cargo test -p gd-rotation --lib` — 38 passed.
- `cargo test -p gd-cli --tests --no-run` — passed.
- `cargo test -p gd-cli --release --test import_save
  acceptance_fixture_with_imported_rolls_reproduces_the_captured_sheet_live_data`
  — passed against installed data.
- `cargo clippy -p gd-evaluator -p gd-rotation --all-targets -- -D warnings`
  passes when the repository's pre-existing `type-complexity` and
  `too-many-arguments` lints are allowed.

The debug build reaches the existing 65-pair unclassified-field audit and
stops before evaluation. The release binary bypasses that development gate
and evaluates the imported acceptance build: `SHEET-MODE dps 125914`, per-hit
`95167`, rate `1.323/s`, combat DPS `300596`. The 330-point increase over the
previous 300,266 rerun is the Tempest +75 player-wide EV reaching the full proc
payload; the acceptance ledger has no direct gear source for this delta. The
integration tree must record both historical repins in `fixtures/repin-diff.md`.
The game anchor remains 160,642, leaving a measured -21.6% residual for the
separate flat/composition audit.
