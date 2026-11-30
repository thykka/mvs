# Roadmap

Each phase begins with a short design interview, and its results are written into `DESIGN.md`, ADRs or `features/` specs. Features are listed roughly in build order. A feature gets a spec in `docs/features/` only if it needs design work.

## Phase 0: Foundations

- [x] Design interview and living docs
- [x] Cargo workspace skeleton (crate layout)
- [x] `cargo xtask` commands: `check` (Tier 0), `ci` (Tier 1), `dist` (local Windows build), each with a time budget
- [x] Git hooks (pre-commit runs `check`, pre-push runs `ci`) with a one-line install
- [x] Claude Code hooks (rustfmt after edits; commit and push blocked on failed checks)
- [x] Clippy configuration, including the wall-clock and RNG `disallowed_methods` ban
- [x] Lua sandbox stub and determinism test harness
- [x] Actions workflow: both tiers on every push (the Windows cross-build job was later removed; Windows builds are local)
- [x] Saved setup script for the cloud development environment (personal cloud environment "mvs")

## Phase 1: MVP

- [x] `project`: project model, `.mvs.json` save/load, schema version, relative media paths ([spec](features/project-model.md))
- [x] `project`: command layer with undo/redo ([spec](features/project-model.md))
- [x] `audio`: MP3/FLAC decoding, playback, audio clock ([spec](features/audio.md))
- [x] `audio`: frame-exact analysis (spectrum, waveform, RMS, bands) ([spec](features/audio.md))
- [x] `timeline`: duration with head/tail padding, BPM and first-beat offset, beat/bar math ([spec](features/project-model.md))
- [x] `render`: compositor (16F buffers, linear blending toggle, opacity, blend modes, transform, fades, empty effect stack) ([spec](features/compositor.md))
- [x] `ui`: app shell (preview canvas, play/pause/scrub, preview scale, frame skipping) ([spec](features/preview-playback.md))
- [x] `image-layers`: image layer with contain/cover/stretch/blur-extend/mirror-extend ([spec](features/compositor.md))
- [x] `export`: offline deterministic render piped to ffmpeg (NVENC/x264, MP3 copied unchanged, FLAC → AAC 384k) ([spec](features/export.md))
- [x] `text-layers`: text layer (fonts, styling, outline/shadow, timing, fades) ([spec](features/text-layer.md))
- [x] `ui`: layer list (add image/text, remove, duplicate, reorder, hide/show, rename, selection) ([spec](features/layer-list-inspector.md#1-layer-list))
- [x] `ui`: inspector core (sections, field types, reset/clear, image and script content) ([spec](features/layer-list-inspector.md#2-inspector-core))
- [x] `ui`: time fields (`bar:beat.ff` positions and durations, the Timing section) ([spec](features/layer-list-inspector.md#3-time-fields))
- [x] `ui`: text inspector (searchable installed-family dropdown; the other text fields came with the inspector core) ([spec](features/layer-list-inspector.md#4-text-inspector))
- [x] `timeline`: waveform strip with zoom, draggable in/out bars, beat/bar grid and the looping scrub snippet ([spec](features/timeline-strip.md))
- [x] `modulation`: sources (audio features, tempo LFOs, seeded random) and the processing chain ([spec](features/modulation.md))
- [x] `script`: Lua runtime (sandbox, lifecycle, params → inspector, hot reload, error overlay, watchdog, seek modes) ([spec](features/script-runtime.md))
- [x] `script`: vector mode API: shapes, colors, transforms, blending, persist and fade ([spec](features/script-drawing.md))
- [x] `script`: sticky colors, script asset loading (shared cache, top-level loads, asset hot reload) and images in scripts (`load_image`, `image`, `img:sprite`), vector mode ([spec](features/script-drawing.md#text-and-images))
- [x] `script`: text in scripts (`load_font`, `font`, `text`, `text_size`), vector mode, on the previous item's loading and textured quads ([spec](features/script-drawing.md#text-and-images))
- [x] `script`: pixel mode API (palette, previous frame) ([spec](features/script-drawing.md))
- [x] `script`: one Lua API reference, `docs/scripting/API.md`, so scripting needs one doc instead of `script-runtime.md` and `script-drawing.md` side by side. Gathered from the two specs: the script's top-level declarations (`meta`, params), lifecycle and globals, then the API calls, with separate sections for what only applies in vector mode or only in pixel mode. The user then reviews and edits it
- [x] `layers`: separate Scale X and Scale Y in the layer transform, with a toggle that links them (scale Y follows scale X), so images can be flipped and scale animated without keeping the aspect ratio
- [x] `audio`: keep working when another app takes the audio device (opening OBS Studio while mvs runs stops the preview updating or the playhead moving; see STATUS → Known issues)
- [x] `ui`: copy and paste: select and copy error and log messages, and copy and paste in text fields
- [x] `ui`: hide the right-hand panel (layer list and inspector) until a song is loaded. Today layers can be added before a song, and loading one then discards them, which is unexpected data loss. Disabling the Add buttons would leave the panel with nothing to do, so it goes until there's a song
- [x] `modulation`: keyframe core: the `keyframes` map, `SetKeyframes` and undo, evaluation of number, integer, bool and OKLab color keys and of modulator `amount` keys, the pipeline resolving keys before modulation, and orphaned keys. No UI ([spec](features/keyframes.md#data-model))
- [x] `ui`: keying in the inspector: key button, ◀ ▶, ease row, auto-key and the value at the playhead, on number fields, color pickers, checkboxes and the mod editor's amount ([spec](features/keyframes.md#inspector))
- [x] `modulation`: keyed LFO and random `rate`: the phase integral with log-space interpolation, its seek-equivalence test, and the rate key button in the mod editor ([spec](features/keyframes.md#evaluation))
- [x] `timeline`: key rows in the strip: the layer expander, a row per keyed path, diamonds and value lines. Drawing only ([spec](features/keyframes.md#timeline-strip))
- [x] `timeline`: editing keys in the strip: select, box select, drag with snapping, replace on collision, Delete, double-click and the ease menu. Dragging key values goes to the graph editor ([spec](features/keyframes.md#timeline-strip))
- [x] `ui`: one **Add…** button with a layer type menu (Image…, Video…, Text, Script…) instead of a button per type ([spec](features/layer-list-inspector.md#1-layer-list))
- [x] `video`: Video clip layers: `source_in`, frame mapping by pts, decoding through ffmpeg with hardware decoding, and background proxies for the preview ([spec](features/video-layer.md))
- [x] `timeline`: body drag for every layer type, moving its keys (Shift: without them); left-edge trim that keeps a clip's picture in place; split for video layers ([spec](features/video-layer.md#timeline-trim-move-and-split))
- [x] `docs`: Document the implemented features: a short README (what mvs is, installing, development), with the user guide, command-line arguments and files in `docs/user/guide.md` and the keyboard shortcuts and gestures in `docs/user/shortcuts.md` (the user asked for a concise README, 2026-11-28)

## Phase 2: Effects

- [x] `script`: `text_line`, a built-in vector line font for scripts, from the user's PICO-8 line font: glyphs drawn as strokes, neat at any size, with its own call rather than `load_font`, `font` and `text` ([spec](features/script-drawing.md#text-and-images))
- [x] `script`: live param edits while paused: a changed draw input redraws the frame, persisted canvases redraw from the frame before, and `on_change = "restart"` params start the layer over ([spec](features/script-runtime.md#live-edits-while-paused))
- [x] `filters`: filter layers core: `content.type = "filter"`, the v3 migration dropping `effects`, `"below"` and `"layer"` scope with chains, pass-through and mix, the definition format with its prelude, and the **color adjust** filter. No UI ([spec](features/filter-layers.md))
- [x] `filters`: **kaleidoscope** and the `edge` modes of `sample_edge` ([spec](features/filter-layers.md#built-in-filters))
- [x] `filters`: **blur**, a native filter reusing `blur_plan` ([spec](features/filter-layers.md#built-in-filters))
- [x] `ui`: filter layers in the app: Add… → Filter, the Mix and Filter inspector sections, the ↳ marker, and Shift chain moves ([spec](features/filter-layers.md#ui))
- User authorable shaders, designed with the user on 2026-11-29 ([spec](features/filter-layers.md#user-shaders)):
  - [x] `filters`: format v1: the `pixel` entry point, the prelude named as the Lua API (`t`, `frame`, `fps`, `dt`, `seed`, `tempo`, `audio`, `input`), the audio buffer with `spectrum`, `spectrum_raw`, `waveform` and `band`, no `id` in user files, and "no `api` key is version 1". The built-ins move to it ([spec](features/filter-layers.md#the-prelude))
  - [x] `filters`: user shader files in the app: `source` on filters and the `"shader"` content type (schema bump), naga validation with mapped error lines, hot reload, missing and never-compiled files, export failing up front; Add… → Filter ▸ From file… and Add… → Shader…, the inspector's path row and errors, the type label
  - [x] `filters`: declared params through one path for scripts, filters and shader layers: one source of a layer's declarations, one validation, one inspector widget ([spec](features/declared-params.md))
  - [ ] `render`: device-loss recovery: the recovery file, exit, and reopening with the drawing user-shader layers disabled
  - [x] `docs`: `docs/scripting/SHADERS.md` and the two examples (written alongside the items above, which use the examples as fixtures), including that raw `uv` spans the clip-off margin, so a shader that places things on the canvas uses `uv_to_canvas` or `uv_to_units` (the user, 2026-11-29)

## Phase 3: Video enhancements

- [ ] `video`: Clip time-stretching

## Phase 4: Later

- [ ] `script`: Color helpers: `r, g, b, a = to_rgb(col)`, `h, s, v, a = to_hsv(col)`, and adjustments such as `brightness(col, factor)`, `saturation(col, factor)` and `hue(col, shift)`
- [ ] `script`: generated LuaLS definitions (`scripting/mvs.d.lua`) and the generated reference section of `docs/scripting/API.md` ([spec](features/script-runtime.md))
- [ ] `script`: example scripts (spectrum bars, oscilloscope, pixel-mode particles and feedback)
- [ ] Beat detection
- [ ] Tempo map (BPM changes over time)
- [ ] `script`: script library and per-project copies. Moved out of the MVP (2026-11-12): projects work without it, so the design waits until the MVP has been used on real projects. The draft in `script-runtime.md` → Library and project copies needs redesign first. Open questions: what the library is for (your own reusable sketches, starters shipped with mvs, or both); where a project lives (today a new project saves next to its audio, with no save dialog, so the "project dir" is the music folder); and what one script is, since its assets must sit in its own folder (`script-drawing.md` → Text and images), which a flat `<project>/scripts/` doesn't allow
- [ ] Adaptive preview resolution

## Future ideas

- UI for project-wide settings ([spec](features/project-settings.md)), in three stages:
  - [x] `ui`: the Project view: a Project row in the layer list, the info block, and the Output, Padding, Tempo and Analysis sections
  - [ ] `audio`: Audio Replace…, with undo and redo reloading the song
  - [ ] `timeline`: negative padding as a trim of the song's start or end
- Optional nearest-neighbour filtering per layer (for pixel art)
- Publish the project: GPL-3.0-or-later, `LICENSE`, `deny.toml` and the third-party notices are in place (2026-11-30). The tag-triggered release workflow, the license check in CI and the history rewrite to the noreply address came next (2026-11-30). Left: the first release, then the README's Getting started pointing to the releases instead of building from source, and making the repository public (decided by the user, 2026-11-28)
- Report export progress to the OS, so Windows shows it on the taskbar button
- A global option for the format of timing values (bars, timecode, seconds)
- Picking font files for text layers in the UI (the model and renderer already support them)
- Deepen project media, before Phase 3's video clips add another kind: `Project::media_paths` returns typed references (image, font, script, audio) instead of bare paths, and one media set loads them by kind, leniently and in the background for the preview and strictly up front for export, behind `MediaSource`. Today `crates/mvs-app/src/images.rs`, `crates/mvs-app/src/media.rs`, `crates/mvs-export/src/render.rs` and `crates/mvs-render/src/text_layer.rs` each match on `Content` again (architecture review, 2026-11-10). Script assets aren't part of it (`script-drawing.md` → Text and images)
- Opening an audio file (rather than a project) creates a text layer from the song's artist and title metadata, when both are present
- Adding several images at once, and dropping files onto the window to add layers
- Text layer letter spacing that can be changed and animated
- Multi-select in the layer list, with batch editing of the selected layers' parameters; picking layers on the canvas
- A tile fit mode for image and script layers, like a repeating CSS background: copies fill the visible area, with their scale set separately from the layer transform (which today would shrink the whole tiled field). Open: whether the tiled area can be limited instead of always covering the canvas
- A sprite model for image and script layers: today a sprite is `contain`-fitted into a canvas-sized layer texture and scaled back down to its own size, so a small sprite costs a full layer texture, and `blur_extend` and `mirror_extend` fill out to the canvas's aspect ratio, which means nothing for a sprite. Decide too whether fill-the-frame modes should fill the visible frame after the layer transform rather than the layer texture
- Feedback filters: mix in the previous frame (zoom, rotate, fade). Open: the use cases beyond what scripts can already do, and seek behavior, since the state needs warm-up like the script runtime's (left out of the first filters, 2026-11-29, `filter-layers.md`)
- User shaders and GPU hangs (`filter-layers.md` → User shaders → GPU hangs): an iteration budget injected into every loop through naga's IR (a per-pixel counter that breaks out past a budget, tunable per shader, with a warning), if hangs from half-typed loops turn out to be common; drawing heavy shaders in tiles submitted one by one, so no single submission nears the TDR limit, if 4K exports hit it; in-process device recovery, which needs eframe to recreate its device
- Autosave to `<project>.mvs.json.recovery` every few seconds while there are unsaved changes, covering panics and power loss as well as a lost GPU device
- Animated text (typewriter, per-letter motion)
- A built-in code editor
- Video clips: slip editing (Alt-drag shifts `source_in` and keeps the range), the clip's own audio mixed in, alpha video (ProRes 4444, WebM with alpha), and a per-layer override for a clip's color tags, for captures that are mistagged ([spec](features/video-layer.md))
- State snapshots for instant, accurate seeks in stateful scripts
- Timeline grid colors and opacities as app settings (not project settings)
- Color the timeline waveform by frequency content: lows red, mids green, highs blue
- Before the full release: review the inspector's and layer list's layout and write concrete rules for how a row's items are placed and how they give way when the sidebar is narrow (raised by the user, 2026-11-28, with screenshots). Seen so far:
  - the keyframe controls can overlap the color hex field, and at a narrower width the `fade` field, with no padding between a field and the keyframe controls
  - a script's path is cut short although there is room to its right
  - `reset` buttons move right as the panel narrows, while the keyframe and `mod` buttons stay put until the fields push them
  - in the layer list, a row's buttons are placed from the right, so when the row doesn't fit, its name and `hide` overlap at the left edge, where sideways scrolling can't reach
- A plan for the transport toolbar once its controls no longer fit a narrow window (wrapping, overflow, or moving some elsewhere); not a problem yet
- Vertical scrolling for the timeline's layer rows, and a vertically resizable bottom panel, so a project with many layers can still give the preview most of the window
- A shortcut that pauses and returns the playhead to where playback started, for homing in on a spot by previewing a longer stretch without losing the starting point
- A toggle that stops the timeline strip from following the playhead, so the view stays where it is during playback (today it pages while playing and scrolls to keep the playhead in view while paused, `timeline-strip.md` → Follow) (the user, 2026-11-30)
- A button near Play that rewinds the playhead to the start, like Home (the user, 2026-11-30)
