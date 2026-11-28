# mvs: music visualizer studio

A personal Windows tool for building audio-reactive music videos and rendering them to MP4. You load a song, stack layers of images, text, video clips and Lua scripts on a timeline, make their parameters move with the music, and export.

The design is in [`docs/DESIGN.md`](docs/DESIGN.md), and the current state in [`docs/STATUS.md`](docs/STATUS.md).

## Getting started

1. **Open a song:** Open… (Ctrl+O) takes an MP3 or FLAC and starts a new project around it. Or pass the file on the command line.
2. **Set the tempo:** type the BPM in the transport row, and put the playhead on the first downbeat and click **Beat 1 here**. The timeline's beat and bar grid, beat snapping and tempo-synced modulation all follow it.
3. **Add layers** with **Add…** above the layer list. A new layer goes above the selected one.
4. **Edit the selected layer** in the inspector, below the list. Most values can be keyframed with the key button next to a field, and numbers can be **modulated** with `mod`.
5. **Save** with Ctrl+S. A new project is saved next to its song as `<song name>.mvs.json`. The window title shows `*` while there are unsaved changes, and closing or opening another project asks first.
6. **Export** (Ctrl+E) renders the project to MP4 with ffmpeg, using NVENC on an NVIDIA GPU or x264 otherwise.

ffmpeg must be installed (`winget install ffmpeg`). It's found on PATH, or set its path in **Settings…** (top right).

## Layers

| Type | What it is |
|---|---|
| Image | A PNG or JPEG, fitted to the canvas in one of several modes. |
| Text | Text in any installed font, with outline and shadow. |
| Video | A clip from an MP4, MOV, MKV, WebM or AVI file. It plays at the source's own speed, and can be trimmed, moved and split. mvs makes a smaller proxy of each file in the background, so scrubbing stays smooth. |
| Script | A Lua file that draws each frame, with the audio analysis and its own parameters as input. The API is in [`docs/scripting/API.md`](docs/scripting/API.md). A script reloads when its file is saved. |

Every layer has timing (in and out points and fades), opacity, a blend mode (normal, add, screen, multiply or difference), a transform (position, scale, rotation and anchor) and a seed for randomness.

**Modulation** adds a moving value to a parameter's base value. Its source is an audio feature (RMS, the bass, mid and treble bands, or an FFT bin range), a tempo LFO (sine, saw, square or a pulse on each beat), or seeded random at a tempo-based rate. Each modulation can smooth, shape, invert and scale its source.

## Keyboard shortcuts

Shortcuts are off while a text field has focus or a dialog is open.

**Project**

| Keys | Action |
|---|---|
| Ctrl+O | Open a project or a song |
| Ctrl+S | Save |
| Ctrl+E | Export |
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

## Command line

```
mvs [project.mvs.json | song.mp3 | song.flac]
```

With a project file, mvs opens it. With a song, it starts a new project around it. With nothing, it starts empty.

## Files

- **Projects** are single `.mvs.json` files. Media is stored by path relative to the project file, so a project folder can move as a whole.
- **Exports** go to `<project name>.mp4` next to the project by default.
- **App settings** are in `%APPDATA%\mvs\settings.json`: the ffmpeg path, the proxy cache cap, the sidebar's size and the loop scrub setting.
- **Video proxies** are in `%LOCALAPPDATA%\mvs\proxies\`, capped at 20 GB by default. Settings… shows their size, changes the cap, and can clear the ones the open project doesn't use.

## Development

### Setup (Windows)

1. Install [Rust](https://rustup.rs) and the Visual Studio Build Tools (C++ workload). The Rust version is pinned in `rust-toolchain.toml`, and rustup installs it on the first build.
2. Install ffmpeg: `winget install ffmpeg`
3. Install the git hooks: `cargo xtask install-hooks`

### Commands

| Command | What it does |
|---|---|
| `cargo run -p mvs-app` | Run the app |
| `cargo xtask dist` | Release build into `dist/` |
| `cargo xtask check` | Tier 0 checks (pre-commit hook) |
| `cargo xtask ci` | Tier 1 checks (pre-push hook, CI) |

CI runs both check tiers on every push. Windows builds are local only. How work is done in this repo is in [`docs/dev/WORKFLOW.md`](docs/dev/WORKFLOW.md).
