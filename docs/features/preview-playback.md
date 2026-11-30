# Preview and playback (app shell)

_Roadmap: Phase 1 / `ui` (app shell: preview canvas, play/pause/scrub, preview scale, frame skipping)_

## Goal

Play the project in real time, as well as the machine allows, in sync with the audio. Stateful content should behave as it will in export, and when the preview can't keep up, it skips frames instead of slowing down.

## Behavior

### Window layout

- The **preview canvas** is in the center, letterboxed to the project's aspect ratio.
- The **transport bar** sits under it, with:
  - play/pause
  - the position as **bar:beat** (primary, for example `17:3`, 1-based from the first beat; there is no bar 0, so the beat before `1:1` is `-1:4` in 4/4), `mm:ss.ff`, and the frame number
  - the tempo: an editable BPM field (a drag is one undo step) and **Beat 1 here**, which sets `tempo.first_beat` to the playhead, so the frame shown becomes the start of a bar
- An **Open…** button (Ctrl+O) above the canvas picks a `.mvs.json` project, or an MP3/FLAC to start a new project, with the OS file dialog (`rfd`).
- The **top bar's right end** holds the preview's own controls, once a song is loaded, then **Settings…**: the stats readout, the preview scale selector (1, ½, ¼) and the preview size (Preview size, below). They moved there from the transport bar on 2026-11-30, at the user's suggestion, to group the preview's controls. The project's path, once shown before them, is in the Project view's info block since 2026-11-30 (`project-settings.md`); the window title names the file.
- A **stats** readout shows rendered fps, frame ms and skipped frames. Clicking it opens the **Profile** window (`stats::Profile`, added 2026-11-13 to find a video playback slowdown): per one-second window, the calls, average and max ms of each part of the UI pass (videos poll, pipeline step, preview render on the CPU, the whole pass), the gap between passes and the time outside the pass (egui's painting, the present, GPU waits), how long after submission the GPU finished preview frames (an upper bound), the video counters (proxy decodes, uploads, original frames, decoder requests, held frames), and each video layer's source and proxy state. **Copy** puts the text on the clipboard.
- **Until a song is loaded** (a new window, or a project with neither a song nor layers), only Open shows (the top bar's `No song loaded` went with the path label), and the transport and timeline, Export and the layer panel are hidden.
- The layer list, inspector and timeline strip have their own ROADMAP lines and dock around the canvas.

### Preview size

**Preview size** (Fit, 1:1, ½), in the top bar before Settings…, is an app setting (added 2026-11-30, from Future ideas; checked by the user on Windows the same day).

- **Fit** (the default) letterboxes the frame into the canvas, as before.
- **1:1** shows one output pixel per screen pixel, and **½** one per half a screen pixel. The size counts screen pixels, not egui points, so display scaling doesn't change it. The frame's corner sits on a whole screen pixel, so at 1:1 a Full-scale render isn't resampled.
- A fixed size smaller than the canvas is centered. A larger one scrolls: the scrollbars, the mouse wheel or a drag pan it. The pixel-size readout and script errors stay in the visible part.
- The size is independent of the preview scale: at 1:1 with scale ½, the half-size render is stretched to the output's size.

### Fixed-step simulation

Stateful content (script `update` calls and modulation filters) always advances in fixed steps of `1/fps`, frame by frame, exactly as in export.

- **Playing:** each UI tick reads the audio clock and computes the target frame `n`. If the last simulated frame is `m < n`:
  - Step `update` for frames `m+1 … n` without drawing.
  - Then draw frame `n` once.
- **Catch-up cap:** at most 8 steps per tick. If more are needed, the remaining frames are skipped and state jumps forward. Preview state can then differ from export; the stats readout counts these "drift" events.
- **Paused:** stepping with `→`/`←` moves one frame. Forward steps simulate; backward steps count as a seek.
- **Seek** (scrubbing, clicking the timeline, `←`, Home): dragging plays scrub audio snippets (`audio.md`), and so do frame and beat steps with the arrow keys, so the playhead can be placed by ear. A plain drag on the timeline strip (`timeline-strip.md`) starts at the pointer, for rough positioning. A **Shift**-drag starts at the playhead wherever it is (no jump to the pointer) and moves it a quarter frame per pixel, whatever the project length; a Shift-click does nothing. After the start, a drag is relative, so Shift can change mid-drag. Stateful layers follow their seek mode. Reset is the default; re-simulate is optional (see `script-runtime.md`). Modulation filters warm up (see `modulation.md`).

### Scheduling

- egui repaints continuously while playing, and only on input while paused.
- Rendering happens on the UI thread's wgpu device. Script layers run on their own worker threads (see `script-runtime.md`), so one tick fans out to all script layers in parallel.
- This module is the whitelisted wall-clock user (guardrail #3), for frame timing stats only. The time being rendered always comes from the audio clock.

### Keyboard shortcuts (MVP)

| Key | Action |
|---|---|
| Space | Play/pause |
| Home / End | Go to start / end |
| ← / → | Step one frame |
| Shift+← / Shift+→ | Step one beat |
| Ctrl+Z / Ctrl+Shift+Z | Undo / redo |
| Ctrl+S | Save |
| Ctrl+O | Open (file dialog) |
| Ctrl+E | Export (dialog) |
| Ctrl+Shift+E | Export the frame at the playhead (`export.md` → Single frame) |

Until there's a Save As dialog, Ctrl+S on a project opened from an audio file saves `<audio name>.mvs.json` next to the audio, and refuses if that file exists.

A seek made while playing reaches the audio clock only on the next audio callback. Until the clock arrives within the catch-up cap of the seek target, the preview shows the target frame, so the stale clock doesn't cause a reset at the old position followed by a drift event.

## Implementation notes

Built in `crates/mvs-app` (a library plus a thin `main.rs`, so its unit tests run in Tier 0):
- `preview` runs a `FramePipeline` on eframe's wgpu device and shows its output as an egui texture; colors were checked to reach the screen unchanged.
- `tick::plan_tick` is the fixed-step planning. `App::tick` applies the plan to the pipeline (reset, then step, then draw), and the pipeline keeps the last simulated frame. Frames render only when the frame, preview scale, project or project end changes.
- `position` formats bar:beat and timecode and computes beat steps (`beat_step`). Arrow-key steps play a scrub snippet.
- The shell keeps the engine's padding in sync and stores the analysis track for modulation. The title shows `*` for unsaved changes. Ctrl+E opens the export dialog.
- A new project starts at 120 BPM with the first beat at 0 s.
- File dialogs (Open, Add image, Add script, Replace…, export Browse…) are async (`file_dialog.rs`): a blocking `rfd` dialog runs its own modal loop inside the frame, and on macOS resizing it crashed mvs (winit 0.30 panics on an event handled inside another). A dialog is opened at the end of the frame with the main window as its parent (a sheet on macOS, an owned dialog on Windows) and its path arrives in a later frame. Checked by the user on macOS and Windows (2026-11-11): no crash on resize, paths returned, no regressions.
- Checked by the user on Windows: play, scrubbing (including Shift fine-drag), stepping, the Open dialog, the tempo controls and the preview scale. Checked again after the move to `FramePipeline` (ADR 0001).

## Acceptance criteria

- A light project plays at the project fps with audio in sync, with less than one frame of visible offset.
- A heavy project keeps the audio smooth and visibly skips frames instead of stuttering the sound.
- Pausing and stepping forward frame by frame produces the same frames as export.
- Changing the preview scale takes effect immediately.

## Guardrails and tests

- **Unit tests:**
  - a pure function `plan_tick(last_simulated, target, cap)` that returns the frames to step, the frame to draw, and any drift (cap = 8)
  - bar:beat formatting, including before the first beat
- **Equivalence:** stepping frames 0…N one at a time gives the same state hash as export's loop (shares #5's harness). Two halves are in place: `tick::tests::stepping_one_frame_at_a_time_matches_a_straight_run` for the planning, and `crates/mvs-render/tests/pipeline.rs` for the pipeline: drawing only some frames gives the same frames as drawing every frame, and a modulated project seeked with a reset and one step draws what a straight run draws.
- No UI tests.
