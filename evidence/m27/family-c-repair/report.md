# Family C feasibility repair

Status: accepted study fixture.

Fixture label: `REAL-SOURCE / MINIMALLY-FEASIBILITY-REPAIRED`

## Source identity

The source is a byte-exact copy of the CrossOver save. The source save SHA-256
is `d7b5e599275d59fb936d0a74ef7e23745025af9552ece46163f8693ff380d548`.
The imported source spec SHA-256 is
`062764096469048a63b11aae04b156a1f4dc9fd0dad6b1aa18eb93f1c5cb36a9`.
The source canonical build hash is `cf478c8ca3fa7169` (decimal
`14936061224871948649`).

The source retains classes `[2,5]`, mastery `[50,50]`, Grenado as the primary
skill, the original devotion layout, all base items, and all source affixes.
The byte-exact save copy retains the source roll seeds. The repair fixture is
evaluated in nominal roll mode, as required by the matched study. The current
installed data is Steam build `24825149` with fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.

## Repair rule

The normalizer is study-only. It is not the production DPS-ranked composed
repair selector. It reuses production ItemDb records and the public slot
applicability predicate, then invokes the central validator, compiled policy,
item requirements, loadout, and hard-constraint report. It does not call a
quality rank or select by DPS. The production addon-pool helper is private, so
the shared applicability boundary is recorded here. It enumerated one
component or augment replacement at a time. It tested `1201` applicable addon
candidates and `151` candidates with a Pierce-related stat.

The source had one hard-floor deficit: effective Pierce `77%`, required `80%`.
No base item, component, skill, devotion, attribute, set, mastery, weapon, or
form decision changed. The selected delta is:

| Slot | Field | Before | After | Result |
| --- | --- | --- | --- | --- |
| Main Hand | augment | `records/items/enchants/b221a_enchant.dbr` | `records/items/enchants/a25a_enchant.dbr` (Dermapteran Chitin) | effective Pierce `77% -> 85%` |

The repaired canonical build hash is `718b6f8f757a7325` (decimal
`8181755809990603557`).

The replacement adds 8 Pierce resistance. The resulting effective resistance
vector is `[19,85,124,96,96,107,153,104,105,86]`. The loss of 10 Vitality
resistance is an attachment side effect of replacing the original augment.
It is retained in the exact delta and was not optimized.

## Minimality and alternatives

One attachment change is the first successful lexicographic class. No base
change is needed, so base distance is zero. The smallest feasible effective
Pierce value among one-attachment repairs is `85%`; this is the minimum excess
repair found. There are `59` structurally minimal feasible one-attachment
alternatives. After applying the next lexicographic key, minimum Pierce
overclosure, there are two tied selected-optimum alternatives:

1. Main Hand augment -> `records/items/enchants/a25a_enchant.dbr`.
2. Off Hand augment -> `records/items/enchants/a25a_enchant.dbr`.

The first is selected by stable slot order. Both preserve all protected source
decisions. The complete structural-minimal list, tied optimum list, and exact
pre/post gate reports are in `family-c-repair-result.json`.

## Authoritative gates

The source passes structural, policy, loadout, and item-requirement gates. It
fails only the hard constraint report with Pierce deficit `3`.

The repaired ordinary canonical Build passes:

- structural validator;
- compiled BuildPolicy;
- loadout legality;
- all item requirements;
- the nine-resistance hard constraint report;
- the normal `gd-cli build` path.

The repair was run twice against the same data store. It kept all `14` source
roll-seed entries, and the repaired roll map equals the source map. The emitted
repaired spec SHA-256 was identical in both runs:
`769ab2bf56ad81844abbc9f1201369a84e41d211327da75f35615339269c03d1`.
The result manifest is deterministic after sorting gate rows and candidates.

This fixture is a real source with a bounded feasibility normalization. It is
not an untouched save and it is not a DPS-optimized build.
