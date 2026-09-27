# M44 live acceptance update — 2026-09-27

Status: `PARTIAL`. M44 code is integrated locally; engineering checks and code
review passed. The original full-width equipment layout failed live review and
is superseded by the paper-doll implementation. The redesigned implementation
has no live visual acceptance yet.

The original report at `target/m44-gui-acceptance/acceptance-report.md` records
the 1225x768 grid clipping, missing item icons, picker widget-ID notices, and
obscured Apply/Discard controls. It also records Search gating after a draft
edit. That report is `SUPERSEDED` for the current visual claim because it
describes the old layout only; its ignored screenshots stay at
`target/m44-gui-acceptance/`.

The redesigned binary built and launched, and Sky listed it as running. Sky
then timed out obtaining state for the bundle ID, display name, and app path.
On retry, the desktop was confirmed open and unlocked, but the same timeout
prevented a screenshot or accessibility tree. Therefore no redesigned UI
behavior or visual quality is accepted. The required 1225x768, 960x768, and
960x640 checks remain untested, including all 14 slots, frame scaling, art and
fallbacks, picker warnings, locks, affix choices, draft gating, and Apply/
Discard reachability.

Ignored diagnostic artifacts are retained in the feature worktree:

- `/Volumes/Projects/gd/gdmm-worktrees/m44-equipment-responsive/target/m44-gui-acceptance/redesign-final/acceptance-report.md`
- `/Volumes/Projects/gd/gdmm-worktrees/m44-equipment-responsive/target/m44-gui-acceptance/live-retry/acceptance-report.md`

The redesign-final report records release build success and the first Sky
timeout. The live-retry report records the open desktop, running process, and
repeat timeout. Both have empty GUI logs and no screenshots. Resume manual
acceptance or retry Sky when interaction control is available.
