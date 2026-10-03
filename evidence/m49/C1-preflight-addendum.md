# M49 C1 preflight addendum — live player-usability predicate

This addendum records a current runtime query that was unavailable to the
row-only preflight. It supersedes only the earlier statement that the four
story-sign paths' `ItemDb::is_player_usable` membership had not been surfaced;
it does not revise the original row ledger, hashes, or source evidence.

Using the installed Store with fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`, the
current `build_item_db` and `resolve_physical_pool` implementations were run
against the retained 210-row player+transfer envelope and 44-row save-only
envelope. `is_player_usable` returned `true` for each of:

- `records/storyelements/signs/signh.dbr` — equipped Head;
- `records/storyelements/signs/signt.dbr` — equipped Chest;
- `records/storyelements/signs/signf.dbr` — equipped Feet;
- `records/storyelements/signs/signs.dbr` — equipped Shoulders.

None appears in `ItemDb::not_player_usable`. Under the current modeled rule,
the resolver therefore returned 67 candidate rows and 143 known non-gear rows
from the 210-row envelope, and 39 candidate rows and 5 known non-gear rows
from the 44-row envelope. Neither had blocking unresolved rows. This is the
current code's classification result, not independent evidence of generalized
loot eligibility for those story records. Keep their broader availability
unknown; a physically equipped source row supports only the held-item
assumption for this character under the unmodded-game scope.

The one-shot run compared every restored physical row by its existing
`instance_id` and all serialized fields, verified that each source fingerprint
was unchanged, and checked that incoming unresolved diagnostics remained
present. The exact census and focused validation are in
`evidence/m49/C-owned.md`.
