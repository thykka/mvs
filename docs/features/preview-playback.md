# Preview and playback (app shell)

_Roadmap: Phase 1 / `ui` (app shell: preview canvas, play/pause/scrub, preview scale, frame skipping)_

## Goal

Play the project in real time, as well as the machine allows, in sync with the audio. Stateful content should behave as it will in export, and when the preview can't keep up, it skips frames instead of slowing down.

## Behavior

### Window layout

- The **preview canvas** is in the center, letterboxed to the project's aspect ratio.
- The **transport bar** sits under it: play/pause, time as `mm:ss.ff` plus the frame number, and a preview scale selector (1, ½, ¼).
- A **stats** readout shows rendered fps, frame ms and skipped frames.
- The layer list, inspector and timeline strip have their own ROADMAP lines and dock around the canvas.

### Fixed-step simulation

Stateful content (script `update` calls and modulation filters) always advances in fixed steps of `1/fps`, frame by frame, exactly as in export.

- **Playing:** each UI tick reads the audio clock and computes the target frame `n`. If the last simulated frame is `m < n`:
  - Step `update` for frames `m+1 … n` without drawing.
  - Then draw frame `n` once.
- **Catch-up cap:** at most 8 steps per tick. If more are needed, the remaining frames are skipped and state jumps forward. Preview state can then differ from export; the stats readout counts these "drift" events.
- **Paused:** stepping with `→`/`←` moves one frame. Forward steps simulate; backward steps count as a seek.
- **Seek** (scrubbing, clicking the timeline, `←`, Home): stateful layers follow their seek mode. Reset is the default; re-simulate is optional (see `script-runtime.md`). Modulation filters warm up (see `modulation.md`).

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

## Acceptance criteria

- A light project plays at the project fps with audio in sync, with less than one frame of visible offset.
- A heavy project keeps the audio smooth and visibly skips frames instead of stuttering the sound.
- Pausing and stepping forward frame by frame produces the same frames as export.
- Changing the preview scale takes effect immediately.

## Guardrails and tests

- **Unit tests** on a pure function `plan_tick(last_simulated, target, cap)` that returns the frames to step, the frame to draw, and any drift.
- **Equivalence:** stepping frames 0…N one at a time gives the same state hash as export's loop (shares #5's harness).
- No UI tests.

## Open decisions

The recommended choice is applied in this spec.

1. **Catch-up cap:** 8 steps per tick, then drift. *Alternative:* never drift, slowing playback instead. That breaks audio sync, so it's not recommended.
2. **Time display:** `mm:ss.ff` plus the frame number. *Alternative:* add bar:beat.
