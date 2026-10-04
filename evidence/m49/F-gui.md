# M49 F native GUI evidence

Status: partial native acceptance. The packaged application is discoverable,
isolated settings survive a real close/relaunch, and the real copied character
was loaded and exercised in the debug GUI. The picker stays responsive while
preparing and reuses a completed list for the same context. Release-profile
runtime, several user workflows, and three target viewport sizes remain
unverified.

## Build and app identity

- Source base: `689ef8bcff64d226bd319b566c70f6b5fcb3b879`; worktree source was
  uncommitted during review.
- GUI source SHA-256: `86de1132d4c9f475b06baaa10c68ee5219b23dcce98734afc0aa4629949c65ba`.
- Debug build: `cargo build -p gd-gui` passed before packaging work.
- Debug executable SHA-256:
  `d4398d7539bccb62ff1eba16a541d6de1796eb41f55a41acb4df9538b8874aa3`.
- The bundled `Contents/MacOS/gd-gui` has the same SHA-256. `plutil -lint` on
  `Contents/Info.plist`, `bash -n scripts/package-gui-macos.sh`, Rust formatting,
  and `git diff --check` passed.
- `cua.getApp` on the raw executable could not find an app. After packaging,
  `cua.getApp("/Volumes/Projects/gd/gdmm-worktrees/m49-gui/target/debug/gd-gui.app")`
  returned the real `gdmm improve` window and its AX tree. No install or custom
  launcher was used.
- The app ran as a debug build with
  `--settings-path /tmp/gdmm-m49-gui-f-settings-20261004.ron`.

## Observed UI and settings

- CUA captured the initial Configuration screen with `getAXStateAndScreenshot`
  after selecting the packaged app. It showed separate Configuration, Build,
  Search, and Results tabs, game-data and player-save fields, item-source choice,
  and a clear “load game data first” state for Search. Root reviewed this
  screenshot and found the visible groups and labels readable with no overlap.
- A later CUA `getAXStateAndScreenshot({disableDiffing:true})` after restart
  showed the exact saved game-data and copied player paths, with status “Saved”.
- Saving those paths wrote only the isolated `.ron`. It contains the expected
  `game_dir`, `save_path`, and `window` data, including
  `fullscreen:false, inner_size_points:(x:1280.0,y:820.0)`. Closing the window
  exited the owned process; relaunching the same bundled executable with the
  same option restored both paths. The owner settings file remained at SHA-256
  `8d21fcf5e47ef90c6ca32b3e2651d836e23a75d7baf6abe66e0052366ec6f7de`.
- The captured window image was 2560×1704 pixels. Combined with the persisted
  inner size (1280×820 points) and the native title bar, this corresponds to an
  outer size of 1280×852 points at 2× backing scale. This is the only measured
  viewport.
- Coordinate-based CUA resize attempts returned
  `-10005 noWindowsAvailable`; CUA AX clicks and screenshots worked. The exact
  1225×768, 960×768, and 960×640 viewports therefore remain unverified.
- Before the later real-data run, a missing player-save path was entered and
  Inspect save was clicked; the GUI stopped at “Load the Grim Dawn game data
  directory first.” This did not exercise missing/corrupt-save recovery, which
  remains unverified.

## Source integrity and limits

- The copied `player.gdc` and `transfer.gst` inputs remain at their supplied
  hashes: `37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e`
  and `94c9ad3e24376833c49a68333947b52e886ac6641313333f7a11926277e5d985`.
- A later native run loaded the supplied Grim Dawn data, inspected the copied
  CCarlos level-42 Demolitionist save, selected Fire Strike, and imported it.
  The Build editor showed all 14 slots, including separate Ring 1 and Ring 2.
  The Ring 2 suffix picker opened with the correct target label and the 100-row
  initial result count used in the responsiveness baseline. No candidate was
  equipped during that run. Build lock controls, item hovers, encounter help,
  search/results, and missing/corrupt-save recovery remain unverified.
- The CUA screenshot tool outputs are present in the agent conversation as the
  calls titled “Capture packaged GUI initial state” and “Capture GUI after
  isolated settings restart”; screenshot files were not fabricated or saved
  through an alternate capture path.

## M50 test scope correction

The fake `MemoryStorage` unit test `settings_round_trip_and_corruption_falls_back`
and its exclusive helper were removed after the native isolated-file save and
restart was observed. No production settings code changed. The native restart
proves path persistence for that run; malformed-file fallback remains
unverified and is not claimed by the native check.

## Item-picker responsiveness baseline and pending change

- On 2026-10-03 UTC, with the unchanged debug app and loaded current Grim Dawn
  data, I opened Ring 2's suffix picker at 23:49:59. The picker state returned
  normally around 23:51:33, about 94 seconds later, with the expected target
  and “100 matching items.” An AX state query at 23:50:27 timed out after 13.6
  seconds. Process snapshots showed 99.5–99.9% CPU and about 1.21 GiB RSS
  between 23:50:05 and 23:50:55; by 23:51:33 the process was idle and AX
  returned the picker contents. This measures the first-list stall, not a
  measured cached-repeat latency.
- In source, `draw_item_picker` called `item_picker_choices` on every repaint.
  That synchronously scanned, filtered, sorted, and deduplicated the full
  candidate pool; prefix/suffix enumeration called the shared
  `gd_model::items::affix_reachable` predicate for each row. The current GUI
  change runs that same exact candidate enumeration in one background task and
  caches pool/index locators for the same immutable model, full build, slot, and
  layer. Search filtering and candidate eligibility remain unchanged. A
  pending picker shows a preparation message and remains closable; results
  from a stale context are discarded. The source change has passed formatting
  and whitespace checks only. Compilation, native responsiveness, context
  invalidation, and post-change list equivalence are still pending; no claim of
  instant first results is made.
- The picker patch is on branch `fix/m49-gui`; it keeps exact candidate
  predicates and only caches immutable pool/index locators. A context change
  discards stale results, and only one enumeration task can run at a time.
  Worker disconnection now leaves a context-keyed failure state with an
  explicit retry action instead of starting another scan on every repaint.
- On 2026-10-04, in the same debug app and Ring 2 suffix context, the picker
  first showed its preparation state while AX remained responsive. The list
  later showed 100 candidates. Reopening the unchanged picker returned the
  same 100-row list immediately from cache; equipping a temporary suffix in
  the draft caused the next picker to prepare a new list, demonstrating
  full-build invalidation. Lock All / Unlock All were also observed toggling
  the slot controls. These are debug-runtime observations, not a release
  latency benchmark.
- The prior 94-second first-list observation and the later roughly 33-second
  first-list observation occurred in different runs and are not a controlled
  before/after comparison. Do not claim a measured 94-to-33-second speedup.
- A real Search-page run on the copied CCarlos build entered Running and
  remained AX-queryable while reporting zero candidate evaluations. It later
  stopped with “Search canceled. Only the verified baseline is shown”; the
  Results tab remained disabled. The run was not manually canceled, so no
  cancellation latency was measured, and it produced no alternative result.
  The UI effort setting remained at its default 500; a 15-second timeout was
  visible. No search-quality or search-performance claim follows from this
  incomplete run.
- Debug `cargo test -p gd-gui` passed 59/59, and `cargo build -p gd-gui`
  passed for the picker failure-state source. The executable and bundled
  executable SHA-256 was
  `2c304bc7f83ad44a4e3996feb0cd4c204a2e7330ef8dccd5f70786d35c224ceb`.
  `plutil -lint` passed for the app plist. A release build and release GUI
  runtime check are still required before treating the normal product path as
  verified.

## Release runtime and Results interaction update (2026-10-04)

- The branch was synchronized through merge commit
  `8b761692cd342c079d9d1a90eaa24387939a12c4` (including current main
  `dbedb13`). The final two-line source adjustment uses the cached inspection
  for scenario outcomes and removes an unused closure binding. Final GUI source
  SHA-256: `6ac5d7df7c3b0b3ac10de4869448668ed4f547df0e5f7ed4095be23e15327724`.
- `cargo test -p gd-gui` passed 59/59 with both final source lines present;
  `cargo build --release -p gd-gui` and
  `./scripts/package-gui-macos.sh release` passed. `plutil -lint` passed for
  the packaged Info.plist. The release executable and app-bundle executable
  have SHA-256
  `29555b48ac49755ebfb2e25c0b6ef0bfa9899a369e8a3595abbad0f1c237fde5`.
- The release app ran as PID 44088 with explicit isolated settings argument
  `--settings-path /tmp/gdmm-m49-gui-f-settings-20261004.ron`. The current
  isolated settings file hash is
  `43775a3685669f68546a4c3ad05bf6039b69ccaa4a2531fc550d21e527c1c3e6`.
  The protected owner settings file at
  `~/Library/Application Support/gdmm-improve/app.ron` was read-only checked
  before and after the UI run and currently hashes to
  `19ebab3d8a9b934d24838e4e0940ec0e540861919eaba7e29fe6ccde9967c674`.
- On the real copied CCarlos level-42 save with Grim Dawn data loaded, Fire
  Strike selected, and the Add-ons-only draft applied, one search was run with
  the UI budget and timeout both set to 10. It retained no alternatives and
  showed the baseline: practical DPS 1198.5, survival 2.0 s, no-sustain
  tolerance 1.9 s, sustain 186.4 per second, and Approximate confidence with
  the Enrage estimate explanation. The baseline card was selected and rendered
  its cached inspection; no new evaluation or baseline delta was generated.
- After changing the draft equipment locks and returning to Results, the UI
  displayed “Search settings or build changed. Run Search again to refresh
  these results.” The owned-source-change warning did not appear. Save actions
  were disabled for the stale result. Root independently reviewed the live
  baseline and stale-result screenshots.
- These runtime checks cover baseline-only inspection and the changed-input
  freshness branch. They do not establish alternative-build inspection,
  owned-file-change freshness, missing/corrupt-save recovery, exact target
  viewport sizes beyond the previously measured default, or search quality.

## Settings-file incident clarification

The earlier statement above that owner settings stayed at the `8d21…` hash
applied to the earlier isolated-settings restart only. Later in this same task,
an accidental default-argument debug app launch and normal quit by the root
wrote the preferences file, changing the owner settings to the current
`19ebab…` hash. That write is attributable to the default app launch/quit; an
earlier `8d21…` to `6fc…` change remains unattributed. No exact `6fc…`
preimage was available to establish which preference fields changed. No
attempt was made to restore an assumed prior file. The exact `19ebab…` content
was captured before the remaining release checks and matches the current owner
file hash.
