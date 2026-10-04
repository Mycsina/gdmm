# M49 F native GUI evidence

Status: partial native acceptance. The packaged application is discoverable and
the isolated settings path survives a real close/relaunch. The initial
Configuration view was captured. The remaining workflow and four viewport
checks are not proven.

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
- The picker patch is on branch `fix/m49-gui` after merge commit `332107c`.
  Its source SHA-256 before commit is
  `fc1b68ea57f3fd6d8235c3b65edca237e51d03a8c7a9732b0e33d63f1ddc8a92`.
  `rustfmt --check --edition 2024` and `git diff --check` passed. Cargo and
  post-change UI checks are waiting for the serialized compute window.
