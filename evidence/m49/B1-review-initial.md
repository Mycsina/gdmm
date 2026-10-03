# B1 independent review: pre-integration snapshot

Read-only Luna High review of `/Volumes/Projects/gd/gdmm-worktrees/m49-actions`,
base `2928e86c338ae2e1e81c20d35ece3668a28828a9`, diff SHA-256
`5959cc17a59b8f69a33f815ea99c44e4362e4b042dad328e170fcf8a6d373853`.
No compilation, test, data load, or GUI runtime check ran during this review.

## Confirmed code-path findings

- GUI choice enumeration filters a tree skill at its hard rank before shared
  effective-rank admission. A damage payload beginning at rank two is hidden
  with one hard point and an equipped +1 bonus, despite backend admission.
- GUI choices enumerate allocated tree skills but omit actual equipped active
  item grants, although app/search admission can accept those grants.
- The parser validates a non-tree grant and then inserts it into a mastery.
  Effective-rank resolution uses tree-index membership to bypass grant-level
  resolution. A level-two equipped grant can therefore become rank one after
  parsing and fail later admission. This is a caller-order inconsistency.

## Conditional findings and evidence limits

- Inherent basic/default attacks require a native action and equipped-weapon
  witness, not mastery investment. Current native registration remains to be
  established; blanket unallocated-tree rejection can exclude that path.
- Reactive button classification may include a pressable damaging attack with
  defensive fields and a long cooldown. Blanket reactive rejection needs exact
  activation semantics; no current native example was established here.
- Synthetic parser/skill fixtures prove algorithm behavior, not installed
  class membership, native movement/replacer availability, or owner equipment.

Root disposition: this snapshot is blocked from integration. The B1 worker
has the exact findings and correction requirements. A corrected-tree review,
focused correctness checks, and bounded native action census are still needed.
This note remains the record of the initial snapshot, not its eventual state.
