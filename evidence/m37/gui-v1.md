# M37 GUI v1 evidence

Status: implementation integrated; interactive acceptance pending.

## Observation

The integrated native binary launched as `gdmm improve` on macOS. The live
acceptance pass entered the installed Grim Dawn data directory and character
save path, and the main-skill field retained the `grenado` value. The exact
paths used were:

```text
/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn
/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/userdata/182501360/219990/remote/save/main/_CCarlos/player.gdc
```

The native window remained visible and accepted keyboard focus and long path
entry. The raw screenshots and acceptance log are retained under
`target/m37-gui-acceptance-20260915/`; the report is
`target/m37-gui-acceptance-20260915/acceptance-report.md`.

The first live pass did not reach imported character, improve, plot,
inspection, or save states. Source inspection and direct reproduction found
that model loading and character import/build parsing were synchronous egui
callbacks. With a warm model cache, the equivalent direct CLI import took
27.6 seconds. While that callback ran, the form could not repaint or process
the next control event, which explains the unchanged form after Load data and
Import.

## Interpretation

The entered values were retained in GUI state. The visible path fields were
horizontally clipped, and the unchanged form reflected the blocked UI thread,
not an invalid path or a lost main-skill value. The exact paths exist on the
acceptance machine, and the direct CLI import completed successfully.

Commit `aac53ec` fixes this interaction defect. Model loading and save/build
parsing now run on background workers. The egui loop polls completion, requests
repaint, disables conflicting controls while work is active, and shows a
spinner/status or error in the import panel. Regression tests verify both
successful worker completion and visible import errors without losing the
entered paths.

## Automated verification

Before the responsive-import fix, the accepted fast workspace nextest gate
reported **1,257 passed and 68 skipped**. Workspace format/check, focused
tests, and doc tests passed. Strict workspace Clippy reported only the
pre-existing `gd-model` type-complexity diagnostics; GUI Clippy had no errors.

After `aac53ec`:

- `cargo fmt --all -- --check`: passed.
- `cargo check -p gd-gui -p gd-app`: passed.
- `cargo test -p gd-gui`: **12 passed**.
- `cargo test -p gd-app`: **10 passed**.
- `cargo clippy -p gd-gui --all-targets`: passed with existing warnings.
- `git diff --check`: passed.

No evaluator semantic identity or game-data fingerprint changed.

## Decision and remaining proof

The implementation is suitable for merge from a code and automated-gate
perspective. Full M37 acceptance remains pending. The final interactive pass
was blocked by the locked macOS console, so the post-fix sequence through
import, improve, plot selection, inspection, and save was not observed. This
is the only current interactive acceptance limitation; no further code
blocker is known.

When the console is unlocked, rerun the native binary with the exact paths,
wait for the visible model-load completion, import the save with `grenado`,
run a bounded hypothetical improve, select a plotted alternative, inspect its
delta/survival/confidence fields, and exercise the two save dialogs. Record
which scenarios complete and preserve this report's incomplete conclusion
until that sequence is observed.

## Unknowns and limits

- No live end-to-end import-to-plot result was produced in this pass.
- No owner calibration or global-optimality claim is made.
- Discovery UI and save-file writing remain outside M37 scope; the GUI save
  dialogs write selected build/front JSON only.
- Generated screenshots/logs remain in the target artifact directory and are
  intentionally not tracked by this evidence report.
