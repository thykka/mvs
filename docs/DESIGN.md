# Design

mvs (music visualizer studio) is a personal, native Windows tool for making audio-reactive music videos for YouTube. It aims to be quick to prototype in but stay maintainable: no abstraction for its own sake, and no spaghetti.

This document holds the agreed product and architecture decisions. Changes made after it was written go in `docs/decisions/` as ADRs. When an ADR replaces something here, this file is updated too.

## Docs map

| File | Purpose |
|---|---|
| `CLAUDE.md` | Minimal agent entry point. Changes need the user's approval. |
| `docs/DESIGN.md` | Product and architecture (this file) |
| `docs/ROADMAP.md` | Feature list by phase, with checkboxes, plus "Future ideas" |
| `docs/STATUS.md` | Current state: done, in progress, next up (the todo queue), known issues, open questions |
| `docs/decisions/NNNN-*.md` | Short ADRs for decisions made after this document |
| `docs/features/<name>.md` | Short specs, only for features that need design |
| `docs/dev/WORKFLOW.md` | Branches, commits, merging, testing, CI, session ritual |
| `docs/dev/GUARDRAILS.md` | Every guardrail: what it protects and how it's enforced |
| `docs/dev/LESSONS.md` | Mistake log feeding the CLAUDE.md and guardrail loop |
| `docs/dev/LESSONS-archive.md` | Resolved lessons, indexed at the end of `LESSONS.md` |
| `docs/user/*.md` | User docs (the guide, shortcuts and gestures), until the repository is public and they move to its wiki |
| `docs/scripting/API.md` | Lua scripting reference, gathered from `script-runtime.md` and `script-drawing.md`; the specs win where they differ |
| `docs/scripting/SHADERS.md` | WGSL shader reference, gathered from `filter-layers.md`; the spec wins where they differ |

## Stack

- **Host:** Rust
- **UI:** egui
- **GPU:** wgpu (DX12/Vulkan)
- **Scripting:** LuaJIT, embedded through `mlua`
- **Audio:** decoded with symphonia (MP3, FLAC) and played back with cpal
- **Video I/O:** `ffmpeg.exe` run as a subprocess, with raw frames piped in or out, so ffmpeg libraries are never linked. Video clips are decoded the same way, with `-hwaccel auto`. The app finds it on PATH or at a path set in settings (`winget install ffmpeg`, `brew install ffmpeg`), and doesn't bundle it. On macOS, when PATH has none, it tries Homebrew's prefixes (`/opt/homebrew/bin`, then `/usr/local/bin`), since an app opened from the Finder gets a PATH without them.
- **Target:** Windows first (i5-10600K, RTX 4060 Ti 16 GB). The stack is cross-platform, and development and CI run on Linux.

## Project model

- The project is a **layered timeline**, saved as a single `.mvs.json` file with a schema version. Media is referenced by **relative path**, so project folders stay portable.
- **Duration** is head padding + audio length + tail padding. Both paddings default to 0. Nothing else treats the audio file as the source of truth for time.
- **Output settings** are set per project: resolution (default 1920×1080) and fps (default 30, with 60 and others available).
- **Tempo:** one constant BPM and a first-beat offset per project, driving beat and bar gridlines and tempo LFOs. The tempo model should be able to grow into a tempo map later.
- **All edits go through a command layer**, which gives undo/redo from day one.

## Layers

Every layer has:
- opacity
- a blend mode: normal, add, screen, multiply or difference
- a transform: position, scale, rotation and anchor
- an in/out time range
- fade in/out

Every one of these parameters can be modulated.

**Filters are layers** too (Phase 2, `features/filter-layers.md`): a filter layer filters either everything below it or the layer directly below, so several filters above one layer chain into its effect stack.

### MVP layer types

- **Image:** fits as contain, cover (crop), stretch, blur-extend (a blurred, scaled-up copy fills the bars) or mirror-extend.
- **Text:**
  - text content
  - a system font or a loaded TTF/OTF/WOFF2 file
  - size, color and alignment
  - anchor plus offset
  - outline and drop shadow
  - a time range with a "whole track" option
  - fades
- **Script:** a Lua visualizer (see below).
- **Video:** a clip from a video file, trimmed within its source, moved and split on the timeline. The preview scrubs through background proxies, and export decodes the original (`features/video-layer.md`).

## Scripts

- **Lifecycle:** `init()`, `update(dt)` and `draw()`. State changes belong in `update`, and drawing belongs only in `draw`.
- **Parameters:** a `params` table declares them, and the inspector generates its UI from it. Every declared parameter can be modulated.
  ```lua
  params = {
    count = {200, min=1, max=5000},
    color = {"#ff0080", type="color"},
  }
  ```
- **Coordinates:** the origin is the canvas's top-left by default, the classic setup, with y pointing down. `meta.origin = "center"` matches layer transforms.
- **Each layer picks one of two drawing modes:**
  - **Vector mode** draws GPU-batched, instanced primitives: lines, shapes, polylines, sprites, images, text, blend modes and transforms. It stays fast at full resolution.
  - **Pixel mode** draws into a CPU framebuffer, PICO-8 style:
    - `pget`/`pset`, plus `peek`/`poke` by buffer index
    - an edge mode for out-of-range access: clip (default) or wrap. Out-of-range access is never an error.
    - software-drawn primitives (`line`, `circfill`, `rectfill`, `image`…), and TTF text without smoothing, hinted to the pixel grid
    - a per-layer resolution, scaled up with nearest or smooth filtering
    - an optional palette (indexed colors with palette swapping)
    - read access to the previous frame
    - buffers are 8-bit RGBA or palette indices, converted when composited
- **On seek**, a per-layer toggle chooses between **reset**, the default (state starts fresh from the seek point), and **re-simulate**, which runs `update` from the layer's start without drawing and shows progress with a cancel option. A script may declare its preferred default, for example `seek = "resimulate"`.
- **Determinism:** randomness is seeded, and wall-clock time is not available (see the Lua sandbox in GUARDRAILS).
- **Workflow:**
  - Scripts are written in an external editor and hot-reloaded on save. A built-in editor is a future idea.
  - The repo ships Lua Language Server type definitions, generated from the Rust API registration.
  - Errors appear as an overlay with file and line, while the layer keeps running its last working version.
  - A watchdog disables a script call that hangs.
- **Library:** scripts and presets live in a shared library folder. A project stores its **own copy** of every script it uses, and an "update from library" action pulls in changes.
- **Effect authoring tiers:**
  1. Lua scripts, the main tool
  2. Shader filters, shipped mostly as parameterized presets
  3. Native modules in Rust for very heavy work, such as GPU particle simulations or Milkdrop-style warp meshes

## Audio analysis and modulation

- **Analysis:**
  - an FFT spectrum, both raw and log-frequency smoothed
  - the waveform
  - RMS
  - bass, mid and treble band energies

  It's computed for an exact frame time, so preview and export see the same data.
- **Modulation sources:**
  - audio features, including a chosen FFT bin range
  - tempo LFOs (sine, saw, square, a pulse on each beat)
  - **seeded random** at a tempo-based rate (1/16 … 4 bars), as sample-and-hold or smooth glide, with a seed per modulator
- **Modulation chain**, where every stage is optional with sensible defaults:
  **source → slew (attack/release) → moving average (window) → input range, easing, invert → unipolar or bipolar → amount → added to the base value**
- Parameters without modulation cost nothing.

## Rendering

- Layers composite in **16-bit float** buffers.
- A **project-level "Linear blending" toggle**, on by default, composites in linear light. Turned off, it gives the classic sRGB blending look.
- Colors are always written as sRGB values in the UI and in scripts.
- **Preview** plays in real time on a best-effort basis and skips frames when it can't keep up. The audio clock is the master. The preview scale is set manually (full, ½ or ¼); adaptive resolution is a future idea.
- **Export is offline and deterministic.** It simulates from frame 0 with a fixed timestep and is never tied to wall-clock time, so it can run faster or slower than real time without affecting the output.

## Export

- **Video:** H.264 on the GPU (NVENC) by default, or x264 on the CPU. A quality setting (Standard, High, Maximum) picks a constant-quality target, capped at 60 Mbps (90 Mbps above 30 fps), so simple content stays small. It replaced a fixed ~40 Mbps target, which made huge files for still images (decided 2026-11-10).
- **Audio:** MP3 sources are copied into the MP4 unchanged. FLAC sources are encoded as AAC-LC at 384 kbps.

## MVP UI

- A preview canvas with play/pause, scrubbing and preview scale
- A timeline strip showing the audio waveform, with draggable in/out bars for each layer and a beat/bar grid
- A layer list for adding, removing, duplicating, reordering and toggling layers
- An inspector for the selected layer's parameters and modulation, with timing values in `bar:beat.ff` (`features/layer-list-inspector.md`)
- **No icon glyphs:** controls and states use text labels and color (`hide`, `reset`, `error`, a red name). Icons, if they ever come, will be dedicated graphics, not font glyphs (egui's bundled UI font doesn't have most of them anyway).
- **Dialogs** (Settings, and export's dialog, progress and result) share one look, decided with the user on 2026-11-28. Each is an `egui::Modal`, so it's centered and blocks the app behind a dimmed backdrop. Its first row is a title bar: the title, then a close button at the right, painted as an X like egui's window close button (not a glyph), with a separator below. The X and Escape close the dialog, unless a dialog says otherwise. A click on the backdrop does nothing. The unsaved-changes prompt keeps its plain look: its three buttons are the answer.
- **The right-hand panel can be narrower than its contents:** they scroll sideways instead of widening the panel. Before, the panel followed a drag below its contents' width and then snapped wider on release, because egui stores the panel's actual width (decided with the user, 2026-11-28).

## Decided by the implementer

These are implementation choices, recorded in ADRs if they turn out to matter:
- Crate layout
- Text rendering (cosmic-text/glyphon)
- FFT size and smoothing defaults
- UI layout and keyboard shortcuts
- Test structure
