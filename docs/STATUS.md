# Status

_Last updated: 2026-11-09_

## Done

- Design interview and living docs.
- Guardrails skeleton (Phase 0). See `ROADMAP.md`.
- Guardrails the specs require: #17 (contained unsafe) is active in `cargo xtask check`. #7, #8, #15 and #16 have reusable, self-tested harnesses in `mvs_core::testkit`; each feature's own test plugs into them (see `GUARDRAILS.md`).
- MVP feature specs (`docs/features/`): `project-model`, `audio`, `compositor`, `preview-playback`, `export`, `modulation`, `script-runtime`, `script-drawing`. All their open decisions are settled with the user. The text layer, layer list and inspector, waveform strip and example scripts need no spec beyond `DESIGN.md` and their roadmap line.

## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order, starting with `project-model`. This is the first feature built in a fresh session, as a test of the docs. Its tests must use the #7, #8 and #15 harnesses and commit `project_v1.mvs.json`.
2. When modulation and the script runtime land, wire their tests into the #16 harness. When export lands, add the #5 export-level test.

## Known issues

- None.

## Open questions

- None.
