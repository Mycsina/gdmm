# M27 real-start source audit

Status: **no third honest fixed-mastery start exists in the current showcase
sources**. This audit did not run LNS, ALNS, UCB, or any controller comparison.

The fixed study requires source mastery `[50,0]`, level 100, classes `[2,5]`,
and the Grenado main skill. Mastery bars are source state for this audit: they
are not normalized, repaired, or otherwise changed. Broad skill respec is also
not permitted.

## Source disposition

| Source | Raw source SHA-256 | Raw mastery | Structural disposition | Repair disposition |
| --- | --- | --- | --- | --- |
| `survivalist` | `ff47f06c6dcc1304bcbb7ef32e11cc0e5330662a4c7cc0155b9e7510026cfb3c` | `[50,0]` | retained baseline | prior bounded artifact passes; raw/final canonical hash `7766727270167650193` |
| `high-dps` | `5321cae0992675ffb93b23ed403fbe24c254b60fdc6e89b47c01deaa3c96c825` | `[50,0]` | retained distinct source | prior bounded repair; raw canonical hash `1717358011772457911`, repaired `10256196426142657470` |
| `dps-extremum` | `5321cae0992675ffb93b23ed403fbe24c254b60fdc6e89b47c01deaa3c96c825` | `[50,0]` | byte-identical to `high-dps`; reject duplicate | no repair run |
| `celestial-killer` | `ff47f06c6dcc1304bcbb7ef32e11cc0e5330662a4c7cc0155b9e7510026cfb3c` | `[50,0]` | byte-identical to `survivalist`; reject duplicate | no repair run |
| `balanced-knee` | `67c2253e3490c850534466188d6eabe9cc96f5786d58f72426aa77258122f138` | `[50,17]` | ineligible source mastery; reject without normalization | no repair run |
| `knee` | `eadb64953652ad1f2adcde6a84dd3fc1436d964edbd8642718b76b232b35f921` | `[50,50]` | ineligible source mastery; reject without normalization | no repair run |
| `tanky-dps` | `9e08e53591801ff7fd57548ab31beb148572dae13be70bd546790aeacde25273` | `[50,50]` | ineligible source mastery; prior normalized artifact is not an honest fixed-mastery start | prior artifact retained as superseded evidence; do not use as a current study start |

The duplicate decisions are byte-level comparisons of the committed source
specs. Thus `dps-extremum` cannot replace `tanky-dps` without duplicating the
high-DPS basin, and `celestial-killer` cannot replace it without duplicating
the survivalist basin. `balanced-knee`, `knee`, and `tanky-dps` cannot be
accepted by changing mastery bars under this task's rules.

## Existing bounded repair evidence

The retained `survivalist` and `high-dps` artifacts are in
[`real-starts/manifest.json`](real-starts/manifest.json). The manifest records
the current data fingerprint, target, practical profile, full player-usable
domains, uniform scheduler, raw source hashes, repaired canonical hashes, and
every observed bounded gear/addon/attribute/skill mutation. The earlier
`tanky-dps` repaired artifact remains preserved there as historical evidence,
but is superseded for the strict source-mastery study because its source was
`[50,50]`.

No replacement is accepted. The bounded improve-start study must stop before
LNS until an additional genuinely distinct real source with source mastery
`[50,0]` is supplied, or the owner explicitly changes the source policy.
