# Shortcuts and gestures

The keyboard shortcuts and mouse gestures of mvs. This page moves to the repository's wiki once the repository is public.

## Keyboard

Shortcuts are off while a text field has focus or a dialog is open.

**Project**

| Keys | Action |
|---|---|
| Ctrl+O | Open a project or a song |
| Ctrl+S | Save |
| Ctrl+E | Export |
| Ctrl+Shift+E | Export the frame at the playhead as a PNG |
| Ctrl+Z | Undo |
| Ctrl+Shift+Z | Redo |
| Escape | Close the open dialog (not the export progress) |

**Playback**

| Keys | Action |
|---|---|
| Space | Play or pause |
| Home / End | Go to the first or last frame |
| ← / → | One frame back or forward. While paused, the frame's audio plays as a short snippet. |
| Shift+← / Shift+→ | To the previous or next beat |

**Layers**

| Keys | Action |
|---|---|
| Delete | Remove the selected keyframes, or else the selected layer |
| Ctrl+D | Duplicate the selected layer |
| S | Split the selected video layer at the playhead |
| Ctrl+↑ / Ctrl+↓ | Move the selected layer up or down |
| Ctrl+PgUp / Ctrl+PgDn | Move the selected layer to the top or bottom |
| Ctrl+Shift with the above | Move the selected layer together with the ↳ filters directly above it |
| Shift-drag a layer row | Move the layer together with the ↳ filters directly above it |

**In the inspector**

| Keys | Action |
|---|---|
| Ctrl+Enter | Commit the multi-line text field (Enter adds a new line) |
| Ctrl while dragging a distance | Steps of 10 |
| Drag a time field | One beat per step; Shift: one frame, Ctrl: one bar |
| Escape | Cancel typing in a field or a rename |

Double-click a layer's name in the list to rename it.

## Timeline

| Gesture | Action |
|---|---|
| Click or drag on the waveform | Seek, or scrub. Holding the playhead still loops the frame's audio, if **Loop scrub** is on. |
| Shift-drag on the waveform | Fine scrub from the current playhead, a quarter frame per pixel |
| Ctrl+wheel, or pinch | Zoom |
| Shift+wheel, middle-drag, or a drag on an empty row | Pan |
| Drag a layer bar's edge | Set its in or out point. A video's left edge trims the clip. |
| Drag a layer bar's body | Move the layer with its keyframes; with Shift, the keyframes stay |
| Click / Shift-click a keyframe | Select it / add it to the selection |
| Box drag on an empty part of a row | Select the keyframes inside; Shift adds |
| Drag keyframes | Move them |
| Double-click a keyframe | Put the playhead on it |
| Right-click a keyframe | Set the ease of the selected keyframes |

Drags snap to frames, or with Ctrl to beats. Each drag is one undo step.
