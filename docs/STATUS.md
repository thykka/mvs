# Status

_Last updated: 2026-11-09_

## Done

- Design interview and living docs.
- Guardrails skeleton (Phase 0). See `ROADMAP.md`.
- Guardrails the specs require: #17 (contained unsafe) is active in `cargo xtask check`. #7, #8, #15 and #16 have reusable, self-tested harnesses in `mvs_core::testkit`; each feature's own test plugs into them (see `GUARDRAILS.md`).
- `project-model` (`mvs-core`): the project model and `.mvs.json` save/load with versioning, migrations, unknown-field warnings and missing-media warnings (`project`, `project::file`); relative media paths with Windows drive and UNC handling (`media_path`); commands with inverses, and a `Document` with undo/redo, gesture coalescing, the 1000-step cap and the dirty flag (`project::command`, `project::history`); frame, visibility and fade math (`time`) and the `Tempo` API (`tempo`). Guardrails #7, #8 and #15 are active, with `tests/fixtures/project_v1.mvs.json` committed. Spec additions: `next_layer_id` is saved, and the command failure rules are written down.
- `audio` decoding, playback and clock (`mvs-audio`): symphonia decoding of MP3/FLAC on a background thread with progress, stereo downmix and gapless trimming (`decode`); the peak overview (`peaks`); clock math (`clock`); a device-free playback engine with resampling (rubato), padding, 5 ms fades on start/pause/seek, rate-limited scrub snippets and the latency-corrected audio clock (`engine`); cpal output (`output`). The app window is a temporary audio player (path field or `mvs song.mp3`, play/pause/Space, waveform with click-to-seek and drag-to-scrub) until the app shell replaces it. CI installs `libasound2-dev`.
- MVP feature specs (`docs/features/`): `project-model`, `audio`, `compositor`, `preview-playback`, `export`, `modulation`, `script-runtime`, `script-drawing`. All their open decisions are settled with the user. The text layer, layer list and inspector, waveform strip and example scripts need no spec beyond `DESIGN.md` and their roadmap line.

## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order. Next is `audio`: frame-exact analysis (spectrum, waveform, RMS, bands; `features/audio.md` → Analysis), built on `mvs_audio::DecodedAudio`. Its determinism test is part of #5.
2. Try the audio player on Windows with real MP3 and FLAC files at 44.1 and 48 kHz (`cargo xtask dist`, then `mvs song.mp3`): playback, click-free seek and scrub, and no drift over a 10-minute track. Untested on real hardware so far; cloud sessions have no audio device.
3. Parts of `project-model.md` that belong to the app shell (`ui`): app settings in `%APPDATA%/mvs/settings.json`, the `*` in the title bar and the unsaved-changes prompt on close. The model side (`Document::is_dirty`) is done.
4. Text layers add a `Content::Text` variant to the v1 schema (additive, so no version bump). Modulation replaces the `Modulator` placeholder (plain JSON) with its typed struct, and must keep `project_v1.mvs.json` loading.
5. When modulation and the script runtime land, wire their tests into the #16 harness. When export lands, add the #5 export-level test.

## Known issues

- None.

## Open questions

- None.
