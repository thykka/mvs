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
- **Panning** without playing: Shift+wheel (or a horizontal wheel), a middle-button drag anywhere on the strip, or a drag on an empty part of the layer rows. (A drag on a bar's body moves the layer: `video-layer.md` → Timeline.) Ctrl+wheel and a pinch zoom too. No scrollbar.

### Beat and bar grid

- Gridlines from the project tempo (`project-model.md` → Tempo): bar lines stronger than beat lines. Bar lines carry small bar-number labels; those labels follow the transport's counting (no bar 0).
- Lines that would be closer than a few pixels are hidden: beats first, then bars, keeping every 2nd, 4th, … bar.

### Playhead

- Click to seek; drag to scrub, with scrub snippets (`audio.md`).
- **Shift-drag** fine-tunes from the playhead's current position, without jumping to the pointer, at a quarter frame per pixel (already in the app shell's scrub bar).
- Clicks and drags snap to frames.

### Looping scrub snippet

- A **toggle** (on by default, kept in app settings): while the mouse button is held on the playhead and the pointer doesn't move to a new frame, the audio of the current frame repeats, with no gap between repeats.
- **Loop length is two frames** (`2/fps`) by default, configurable in app settings. The toggle is **on** by default (changed from off and one frame after the user tried it, 2026-11-10).
- Not on arrow keys: key repeat already steps frames.
- **The seam is a crossfade:** the loop's first 5 ms (or half the loop, if shorter) are crossfaded, equal power, with the audio just after its end, so the last frame leads straight into the first. The 5 ms fades only start and end the loop as a whole.

### In/out bars

- Each layer's in/out range shows as a bar in its own row; dragging the edges sets `timing.in_`/`timing.out` through `SetTiming`, as one undo step per drag. Snaps to the nearest frame, and with **Ctrl** to the nearest beat's first frame (as typed beats land in the time fields). Dragging out to the project end or past it makes it the end (`null`): within the 4 px grab distance of the end, the edge lands on the end itself, since the end is rarely on a frame.

## Acceptance criteria

- In a 2-hour mix, zooming in lets a click land on any chosen frame.
- The first beat can be lined up against a visible transient using the grid, then confirmed by ear with the looping snippet.
- Dragging a layer's in/out edge is one undo step.

## Guardrails and tests

- **Unit tests:** pixel ↔ time mapping at each zoom level, zoom around the pointer keeping the time under it fixed, grid thinning, frame snapping.
- **Engine tests** (`mvs-audio`, device-free): the looping snippet repeats the same samples, has no discontinuity at the seam, and stops cleanly on release.
- No UI tests.

## Implementation notes

- **Math** (`mvs-app/src/timeline.rs`, unit tested): `View` (the time at the left edge and seconds per pixel) with fit, zoom around a point, pan, clamping and following the playhead; `grid_lines` with thinning; `nearest_frame_time`, `nearest_beat_time`, `edge_at` and `drag_edge`.
- **Widget** (`mvs-app/src/strip.rs`): draws the strip and returns `StripAction`s, which `App::strip` turns into seeks, loops, selection and `SetTiming` gestures. It sits under the transport row in the bottom panel: a 64 px waveform, then one 16 px row per layer, topmost first like the layer list. Every layer shows; the rows don't scroll yet (`TODO(timeline)`). A layer with keys has an expander for its key rows (`keyframes.md` → Implementation notes).
- Zoom is kept while zoomed in; zoomed all the way out, the fit follows the window width and the project length. A wheel notch (about 50 points) zooms by about 1.19×.
- **Follow:** while playing, the view pages (the playhead lands 5 % from the left edge). While paused, it scrolls just enough when the playhead moves (scrubbing past an edge, arrow keys), so a pan away from a still playhead sticks.
- **Grid:** beats show while they're at least 6 px apart, then bars only, every 2nd, 4th, … bar from bar 1 (so 1, 5, 9 at a 4-bar stride). Bar labels thin the same way at 40 px. Lines and numbers are drawn over the waveform: lines in mid-gray (#808080) at 50 % opacity for bars and 30 % for beats, numbers opaque (gray 210) on a small dark backing. Lines under the waveform didn't show against it, and opaque light-gray lines were harsh on the layer rows (user, 2026-11-10). The head and tail padding are shaded.
- **Waveform** columns come from `PeakOverview::range`, so zoomed in past a peak block (256 samples, about 5 ms) neighbouring columns show the same block.
- **Playhead:** a press seeks at once (before, the scrub bar seeked on release); dragging onto a new frame scrubs. A Shift press starts at the playhead without seeking. A click whose press and release land in one UI frame counts as a press and a release.
- **Bars:** fades show as diagonals at the bar's ends; a hidden layer's bar is dimmed. A press within 4 px of an edge grabs it (the nearer one on a very short layer), with a resize cursor and a highlighted edge.
- **Looping scrub snippet** (`mvs_audio::engine::LoopBuf`, `Command::Loop`/`StopLoop`): the UI thread builds the loop at the device rate (linear interpolation, enough for a few milliseconds of preview) with its seam crossfaded, and the engine repeats it, fading in and out over 5 ms. A new loop fades the old one out first. While playing, a loop acts as a seek. The toggle (**Loop scrub**, on by default) and the length in frames (1–30, default 2) sit in the transport row and aren't kept yet (`TODO(ui)`, app settings).
- Engine tests: the loop repeats the same samples, the seam has no step (a sine whose period doesn't divide the loop, resampled 44.1→48 kHz), release fades out to silence, a new loop replaces the old, and a loop while playing seeks.
- Checked by the user on Windows (2026-11-10): the listed features, and zooming in a 5-hour mix. They found that dragging out to the end didn't make it `null` (snapped to the frame before the end); fixed, and checked under Xvfb.
- Checked by eye under Xvfb (2026-11-10, no audio device): zoom around the pointer, Shift+wheel pans, click to seek, an out-edge drag as one undo step, Ctrl snapping it to `19:3.00`, and a click on a bar selecting its layer.
