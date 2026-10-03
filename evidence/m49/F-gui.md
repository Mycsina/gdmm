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
- A missing player-save path was entered and Inspect save was clicked, but the
  GUI correctly stopped at “Load the Grim Dawn game data directory first.” No
  game data was loaded during the E compute window. Missing/corrupt-save error
  recovery therefore remains unverified.

## Source integrity and limits

- The copied `player.gdc` and `transfer.gst` inputs remain at their supplied
  hashes: `37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e`
  and `94c9ad3e24376833c49a68333947b52e886ac6641313333f7a11926277e5d985`.
- No source build or game-data load was run after the parent released compute
  for E. No character import, skill selection, Build layers/locks, result
  alternative, item hover, search, or result recovery state was observed here.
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
