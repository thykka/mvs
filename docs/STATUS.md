# Status

_Last updated: 2026-11-09_

## Done

- Design interview and living docs.
- Guardrails skeleton (Phase 0). See `ROADMAP.md`.
- Guardrails the specs require: #17 (contained unsafe) is active in `cargo xtask check`. #7, #8, #15 and #16 have reusable, self-tested harnesses in `mvs_core::testkit`; each feature's own test plugs into them (see `docs/dev/GUARDRAILS.md`).
- `project-model` (`mvs-core`): the project model and `.mvs.json` save/load with versioning, migrations, unknown-field warnings and missing-media warnings (`project`, `project::file`); relative media paths with Windows drive and UNC handling (`media_path`); commands with inverses, and a `Document` with undo/redo, gesture coalescing, the 1000-step cap and the dirty flag (`project::command`, `project::history`); frame, visibility and fade math (`time`) and the `Tempo` API (`tempo`). Guardrails #7, #8 and #15 are active, with `tests/fixtures/project_v1.mvs.json` committed. Spec additions: `next_layer_id` is saved, and the command failure rules are written down.
- `audio` decoding, playback and clock (`mvs-audio`): symphonia decoding of MP3/FLAC on a background thread with progress, stereo downmix and gapless trimming (`decode`); the peak overview (`peaks`); clock math (`clock`); a device-free playback engine with resampling (rubato), padding, 5 ms fades on start/pause/seek, rate-limited scrub snippets and the latency-corrected audio clock (`engine`); cpal output (`output`). The app window is a temporary audio player (path field or `mvs song.mp3`, play/pause/Space, waveform with click-to-seek and drag-to-scrub) until the app shell replaces it. CI installs `libasound2-dev`. Checked by the user on Windows with a 4-minute FLAC and a 1h20m MP3 mix: playback, scrubbing and the clock work, with no clicks.
- `audio` analysis (`mvs_audio::analysis`): frame-exact `spectrum` (128 log bands), `rms`, `bass`/`mid`/`treble` with project crossovers, stored per frame in an `AnalysisTrack` computed by a background, multi-threaded `AnalysisJob`; on-demand `waveform`, `spectrum_raw` and `band(lo, hi)`. Unit tests on synthetic signals; the #5 analysis determinism test runs in Tier 1. `cargo run --release -p mvs-audio --example analyze -- song.mp3` times it (a 2-hour mix at 60 fps: ~1.6 s on 4 cores). Not wired into the app yet: the app shell starts the job after decoding and whenever fps, head padding or a crossover changes.
- MVP feature specs (`docs/features/`): `project-model`, `audio`, `compositor`, `preview-playback`, `export`, `modulation`, `script-runtime`, `script-drawing`. All their open decisions are settled with the user. The text layer, layer list and inspector, waveform strip and example scripts need no spec beyond `DESIGN.md` and their roadmap line.

- `render` compositor (`mvs-render`): pure, unit-tested math for the unit scale and preview scale (`units`), sRGB ↔ linear and color preparation (`color`), layer texture placement with clipping on/off and the layer transform (`geometry`), and which layers a frame draws with what fade (`frame`). On the GPU (wgpu 30, the version eframe uses), `Compositor` clears a pooled RGBA16F layer texture, lets the layer's `LayerContent` draw, runs its `Effect` stack (ping-pong plumbing, empty in the MVP), and composites onto the accumulator with the spec's blend formulas; `Readback` double-buffers frames for export. `content::Fill` (solid rectangles in units) is the only content so far. Blend modes: normal, add, screen, multiply and difference. `cargo run -p mvs-render --example contact_sheet` renders a sheet of blend modes, transforms, clipping and units for a check by eye. Guardrail #10 is active and #5 has its render-level test (`crates/mvs-render/tests/`), both on lavapipe in CI. Not wired into the app yet.

- Markdown-only changes skip the checks: the git hooks pass `--skip-if-docs-only` to `cargo xtask check`/`ci`, and CI ignores pushes that change only `.md` files.

## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order. Next is `ui`: the app shell (`docs/features/preview-playback.md`). It creates a `Compositor` on eframe's wgpu device and shows `Compositor::output()` (RGBA8 holding sRGB-encoded values, over black). Then `image-layers` adds an image `LayerContent`, `fit_rect` and its tests (`docs/features/compositor.md`).
2. Parts of `project-model.md` that belong to the app shell (`ui`): app settings in `%APPDATA%/mvs/settings.json`, the `*` in the title bar and the unsaved-changes prompt on close. The model side (`Document::is_dirty`) is done. The shell also starts an `AnalysisJob` after decoding and whenever fps, head padding or a crossover changes.
3. Text layers add a `Content::Text` variant to the v1 schema (additive, so no version bump). Modulation replaces the `Modulator` placeholder (plain JSON) with its typed struct, and must keep `project_v1.mvs.json` loading.
4. When modulation and the script runtime land, wire their tests into the #16 harness. When export lands, add the #5 export-level test.

## Known issues

- None.

## Open questions

- None.
