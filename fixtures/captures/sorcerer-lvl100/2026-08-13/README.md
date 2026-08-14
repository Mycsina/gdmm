# 2026-08-13 — full-build capture (M22 anchor session)

The owner captured their real character BATE EM MIM (level-100 Sorcerer,
Demolitionist + Arcanist, Grenado build, Mythical Barrelsmith's pistols)
in Ultimate on 2026-08-13: 26 screenshots covering the three character-sheet
pages, every detailed stat page, the Grenado tooltip with gear, and all 14
equipped item tooltips.

- `transcriptions.md` — the full OCR transcription of every screenshot
  (macOS Vision via `scripts/ocr.swift`, two identical passes per image;
  load-bearing values additionally cross-checked with high-zoom region
  crops). Raw PNGs stay under `/Volumes/Projects/gd/captures/` and are
  referenced by path.
- `manifest.json` — schema `gdmm-capture-manifest-v1`: the character sheet,
  damage-per-hit page, pet bonuses, the Grenado/Arcane Bomb tooltips, and
  all 14 gear tooltips with per-line values. `missing` is empty: the task
  briefing expected legs/waist/medal to be missing, but the capture set
  contains all three (Stormcage Legguards 17.26.33, Ulzuin's Torment
  17.26.40, Kymon's Badge of Thunder 17.26.59) — never inferred, always
  OCR-verified against the DBR records.

The comparison of every captured term against the model output and the
fixes this session anchored live in `evidence/m22/full-build-verify.md`.
