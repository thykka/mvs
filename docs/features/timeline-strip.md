# Timeline strip

_Roadmap: Phase 1 / `timeline` (waveform strip with zoom, draggable in/out bars, beat/bar grid, looping scrub snippet). Built after the layer list and inspector._

## Goal

Place the playhead, the first beat and layer in/out points precisely, even in an hour-long mix, by eye and by ear.

## Behavior

### Waveform and zoom

- The strip shows the audio's waveform across project time, head and tail padding included. It replaces the app shell's stand-in scrub bar.
- **The mouse wheel zooms** around the pointer, without a modifier. (If the strip later needs vertical scrolling, the binding is revisited.)
- Zoomed out, the whole project fits the strip. Zoomed in, the limit is **16 px per frame**.
- When zoomed in, the strip scrolls horizontally. While playing, the view follows the playhead.
- Open: how to pan without playing (drag on an empty area, horizontal wheel, a scrollbar).

### Beat and bar grid

- Gridlines from the project tempo (`project-model.md` → Tempo): bar lines stronger than beat lines. Bar lines carry small bar-number labels; those labels follow the transport's counting (no bar 0).
- Lines that would be closer than a few pixels are hidden: beats first, then bars, keeping every 2nd, 4th, … bar.

### Playhead

- Click to seek; drag to scrub, with scrub snippets (`audio.md`).
- **Shift-drag** fine-tunes from the playhead's current position, without jumping to the pointer, at a quarter frame per pixel (already in the app shell's scrub bar).
- Clicks and drags snap to frames.

### Looping scrub snippet

- A **toggle** (off by default, kept in app settings): while the mouse button is held on the playhead and the pointer doesn't move to a new frame, the audio of the current frame repeats, with no gap between repeats.
- **Loop length is one frame** (`1/fps`) by default, configurable in app settings.
- Not on arrow keys: key repeat already steps frames.
- Open: a one-frame loop at 60 fps is about 17 ms, and the 5 ms fades the engine uses for snippets would cover most of it. The seam needs a short crossfade instead of fade-out/fade-in, or a minimum length. To be settled when the engine side is designed (`audio.md` → Playback).

### In/out bars

- Each layer's in/out range shows as a bar in its own row; dragging the edges sets `timing.in_`/`timing.out` through `SetTiming`, as one undo step per drag. Snaps to frames, and to beats with a modifier (open: which).

## Acceptance criteria

- In a 2-hour mix, zooming in lets a click land on any chosen frame.
- The first beat can be lined up against a visible transient using the grid, then confirmed by ear with the looping snippet.
- Dragging a layer's in/out edge is one undo step.

## Guardrails and tests

- **Unit tests:** pixel ↔ time mapping at each zoom level, zoom around the pointer keeping the time under it fixed, grid thinning, frame snapping.
- **Engine tests** (`mvs-audio`, device-free): the looping snippet repeats the same samples, has no discontinuity at the seam, and stops cleanly on release.
- No UI tests.
