# Allocated-skill icon evidence

Status: mapping evidence satisfied; GUI runtime implementation is integrated,
while visual live acceptance remains pending. GUI implementation was pending
when the original read-only game-data report below was written. This evidence
does not change model, evaluation, or search behavior.

## Data identity

- Steam build: `24825149`.
- Data fingerprint: `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.
- Source archive: installed `resources/UI.arc`.
- Skill record: `records/skills/playerclass02/grenado1.dbr`.
- DBR field: `skillUpBitmapName`.
- Field value: `ui/skills/icons/class02/skillicon_grenado1_up.tex`.
- Matching ARC entry: `skills/icons/class02/skillicon_grenado1_up.tex`; the
  leading `ui/` in the DBR reference is stripped when resolving the archive
  entry.

The decoded Grenado icon is 32x32 pixels. Its TEX v2 DDSR payload is
uncompressed. The raw TEX SHA-256 is
`1eee28eede6ebc9501170b0a37bb7edf22b96502965ded6c851f44b131fed5b7`; the
decoded PNG SHA-256 is
`27895d25372441daf83ed1dd5a0eaaefd736763dba0814b3e72363d37313cc90`.

## Corpus check

A census of all 1,391 referenced skill-icon TEX resources found TEX v2 DDSR,
32x32, uncompressed payloads throughout. Pixel formats were 1,099 BGRA32 and
292 BGR24. The GUI decoder therefore needs to handle both byte layouts and
convert them to the native UI texture format.

## Implementation disposition

`gd-data/src/arc.rs` provides lazy ARC v3 access through `ArcIndex`, including
on-demand `get` for one named entry. At the revision that produced this report,
the GUI had no runtime skill-icon extraction, TEX decoder, or icon cache. The
integrated M38 implementation now resolves the verified DBR reference against
the configured installation's `resources/UI.arc`, decodes the payload, and
caches the native texture. It does not bundle game artwork; see
[`player-ux.md`](player-ux.md) for the integrated checkpoint and acceptance
status.

The extracted proof stayed at
`/tmp/gdmm-skill-icon-evidence/grenado1-up.png`; it is deliberately not
committed. No game files or production sources were changed for this evidence.
