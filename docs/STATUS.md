# Status

_Last updated: 2026-11-10_

## Done

- Design interview and living docs.
- Guardrails skeleton (Phase 0). See `ROADMAP.md`.
- Guardrails the specs require: #17 (contained unsafe) is active in `cargo xtask check`. #7, #8, #15 and #16 have reusable, self-tested harnesses in `mvs_core::testkit`; each feature's own test plugs into them (see `docs/dev/GUARDRAILS.md`).
- `project-model` (`mvs-core`): the project model and `.mvs.json` save/load with versioning, migrations, unknown-field warnings and missing-media warnings (`project`, `project::file`); relative media paths with Windows drive and UNC handling (`media_path`); commands with inverses, and a `Document` with undo/redo, gesture coalescing, the 1000-step cap and the dirty flag (`project::command`, `project::history`); frame, visibility and fade math (`time`) and the `Tempo` API (`tempo`). Guardrails #7, #8 and #15 are active, with `tests/fixtures/project_v1.mvs.json` committed. Spec additions: `next_layer_id` is saved, and the command failure rules are written down.
- `audio` decoding, playback and clock (`mvs-audio`): symphonia decoding of MP3/FLAC on a background thread with progress, stereo downmix and gapless trimming (`decode`); the peak overview (`peaks`); clock math (`clock`); a device-free playback engine with resampling (rubato), padding, 5 ms fades on start/pause/seek, rate-limited scrub snippets and the latency-corrected audio clock (`engine`); cpal output (`output`). The app window is a temporary audio player (path field or `mvs song.mp3`, play/pause/Space, waveform with click-to-seek and drag-to-scrub) until the app shell replaces it. CI installs `libasound2-dev`. Checked by the user on Windows with a 4-minute FLAC and a 1h20m MP3 mix: playback, scrubbing and the clock work, with no clicks.
- `audio` analysis (`mvs_audio::analysis`): frame-exact `spectrum` (128 log bands), `rms`, `bass`/`mid`/`treble` with project crossovers, stored per frame in an `AnalysisTrack` computed by a background, multi-threaded `AnalysisJob`; on-demand `waveform`, `spectrum_raw` and `band(lo, hi)`. Unit tests on synthetic signals; the #5 analysis determinism test runs in Tier 1. `cargo run --release -p mvs-audio --example analyze -- song.mp3` times it (a 2-hour mix at 60 fps: ~1.6 s on 4 cores). Not wired into the app yet: the app shell starts the job after decoding and whenever fps, head padding or a crossover changes.
- MVP feature specs (`docs/features/`): `project-model`, `audio`, `compositor`, `preview-playback`, `export`, `modulation`, `script-runtime`, `script-drawing`. All their open decisions are settled with the user. The text layer, layer list and inspector and example scripts need no spec beyond `DESIGN.md` and their roadmap line.

- `render` compositor (`mvs-render`): pure, unit-tested math for the unit scale and preview scale (`units`), sRGB ↔ linear and color preparation (`color`), layer texture placement with clipping on/off and the layer transform (`geometry`), and which layers a frame draws with what fade (`frame`). On the GPU (wgpu 30, the version eframe uses), `Compositor` clears a pooled RGBA16F layer texture, lets the layer's `LayerContent` draw, runs its `Effect` stack (ping-pong plumbing, empty in the MVP), and composites onto the accumulator with the spec's blend formulas; `Readback` double-buffers frames for export. `content::Fill` (solid rectangles in units) is the only content so far. Blend modes: normal, add, screen, multiply and difference. `cargo run -p mvs-render --example contact_sheet` renders a sheet of blend modes, transforms, clipping and units for a check by eye. Guardrail #10 is active and #5 has its render-level test (`crates/mvs-render/tests/`), both on lavapipe in CI. Not wired into the app yet.

- Markdown-only changes skip the checks: the git hooks pass `--skip-if-docs-only` to `cargo xtask check`/`ci`, and CI ignores pushes that change only `.md` files.

- `ui` app shell (`mvs-app`, `docs/features/preview-playback.md`): `mvs [project.mvs.json | song.mp3]`, or Open… (Ctrl+O) with the OS file dialog (`rfd`). A `Compositor` runs on eframe's wgpu device and its output is shown as an egui texture in a letterboxed canvas (`preview`); colors were checked to reach the screen unchanged. The transport shows play/pause, bar:beat, `mm:ss.ff` and the frame, the preview scale (1, ½, ¼), and the stats (rendered fps, frame ms, skipped frames and drift events); the waveform under it seeks on click and scrubs on drag. Fixed-step planning is the pure `tick::plan_tick` (cap 8), and frames render only when the frame, scale, project or project end changes. Shortcuts: Space, Home/End, ←/→, Shift+←/→ (beats, `position::beat_step`), Ctrl+Z/Ctrl+Shift+Z, Ctrl+S. Ctrl+S on a project opened from an audio file saves `<audio name>.mvs.json` next to it, and never over an existing file. The shell keeps the engine's padding in sync and starts an `AnalysisJob` after decoding and whenever its parameters change; the track is stored for modulation. The title shows `*` for unsaved changes. Script layers don't draw yet. The app crate is now a library plus a thin `main.rs`, so its unit tests run in Tier 0. Checked by the user on Windows: play, scrubbing (including Shift fine-drag), stepping, the Open dialog and the tempo controls work. The preview scale was checked through the render-size readout in the canvas corner. The tempo is set by hand in the transport: a BPM field and **Beat 1 here** (first beat at the playhead); a new project starts at 120 BPM with the first beat at 0 s. Bars before the first beat skip bar 0 (`-1:4` precedes `1:1`), arrow-key steps play a scrub snippet, and Shift-drag on the scrub bar fine-tunes from the playhead (no jump to the pointer) at a quarter frame per pixel.

- `image-layers` (`mvs-render`, `mvs-app`): PNG and JPEG image layers in all five fit modes. `fit_rect` and `blur_plan` (`fit`) are pure and unit-tested; `image` decodes and builds the mip chain on the CPU in linear light; `image_layer::Image` is the `LayerContent` (mipmapped sRGB texture, a mirror sampler for `mirror_extend`, and for `blur_extend` a downscaled, separably blurred and dimmed `cover` backdrop). `blur` is the Gaussian's sigma in units and `dim` darkens by `1 − dim` (spec implementation notes). The app's `ImageCache` (`crates/mvs-app/src/images.rs`) decodes each image on a background thread, uploads it once, drops it when no layer uses it, and redraws when one finishes. GPU tests per fit mode, a determinism check and contact-sheet rows (`cargo run -p mvs-render --example contact_sheet`). Checked in the app under Xvfb with a hand-written project; there's no UI to add layers until the layer list.


## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order. Next is `export` (`docs/features/export.md`). Export must wait for every image layer to load (the preview leaves unloaded images out), so it loads images itself or waits on `ImageCache::is_loading`.
2. Parts of `project-model.md` that belong to the app shell (`ui`): app settings in `%APPDATA%/mvs/settings.json` and the unsaved-changes prompt on close (also before Open replaces a dirty project). The `*` in the title is done.
3. Text layers add a `Content::Text` variant to the v1 schema (additive, so no version bump). Modulation replaces the `Modulator` placeholder (plain JSON) with its typed struct, and must keep `project_v1.mvs.json` loading.
4. When modulation and the script runtime land, wire their tests into the #16 harness, and fill the `TODO(script)`/`TODO(modulation)` stepping in `App::tick`. When export lands, add the #5 export-level test and the preview/export equivalence test from `preview-playback.md` (the planning half is `tick::tests::stepping_one_frame_at_a_time_matches_a_straight_run`).

## Known issues

- None.

## Open questions

- None.
