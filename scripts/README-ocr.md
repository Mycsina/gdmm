# ocr.swift — macOS Vision OCR for game captures

Usage: swift scripts/ocr.swift <image.png>

Reads the text of a Grim Dawn screenshot via the macOS Vision framework
(VNRecognizeTextRequest, accurate level, no language correction). Used by the
M22 calibration tasks to transcribe character sheets and item tooltips into
capture manifests. The transcription is the durable artifact; raw screenshots
stay under /Volumes/Projects/gd/captures/ (referenced by path).

Known quirks: OCR is not pixel-truth. Values that matter (dps, HP, resists)
must be cross-checked against a second capture or the manifest's provenance
field, exactly like the 2026-08-12 amulet roll (60/38/23, twice-verified).
