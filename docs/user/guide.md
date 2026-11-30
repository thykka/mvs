# User guide

How to make a video with mvs. This page moves to the repository's wiki once the repository is public. Keys and mouse gestures are in [shortcuts](shortcuts.md).

## Making a video

1. **Open a song:** Open… (Ctrl+O) takes an MP3 or FLAC and starts a new project around it.
2. **Set the tempo:** type the BPM in the transport row, then put the playhead on the first downbeat and click **Beat 1 here**. The timeline's beat and bar grid, beat snapping and tempo-synced modulation all follow it.
   The project's own settings are under **Project settings** at the bottom of the layer list: output size and frame rate, silence before and after the song (padding, where layers move with the song), the tempo and beats per bar, and the bass/mid/treble crossovers.
3. **Add layers** with **Add…** above the layer list. A new layer goes above the selected one.
4. **Edit the selected layer** in the inspector, below the list. Most values can be keyframed with the key button next to a field, and numbers can be **modulated** with `mod`.
5. **Save** with Ctrl+S. A new project is saved next to its song as `<song name>.mvs.json`. The window title shows `*` while there are unsaved changes, and closing or opening another project asks first.
6. **Export** (Ctrl+E) renders the project to MP4 with ffmpeg, using NVENC on an NVIDIA GPU or x264 otherwise. **Export frame…** (Ctrl+Shift+E) saves the frame at the playhead as a PNG, for a thumbnail.

mvs finds ffmpeg on PATH, and on a Mac also where Homebrew installs it. If it's installed somewhere else, set its path in **Settings…** (top right).

## Layers

| Type | What it is |
|---|---|
| Image | A PNG or JPEG, fitted to the canvas in one of several modes. |
| Text | Text in any installed font, with outline and shadow. |
| Video | A clip from an MP4, MOV, MKV, WebM or AVI file. It plays at the source's own speed, and can be trimmed, moved and split. mvs makes a smaller proxy of each file in the background, so scrubbing stays smooth. |
| Script | A Lua file that draws each frame, with the audio analysis and its own parameters as input. The API is in [`docs/scripting/API.md`](../scripting/API.md). A script reloads when its file is saved. |
| Filter | Changes the picture under it: **Color adjust** (exposure, contrast, saturation, hue, gamma, tint), **Kaleidoscope** or **Blur**. With **Layer below** as its scope (the default when a layer is selected as it's added), it filters just the layer directly under it, marked ↳ in the list, and filters stack into a chain. With **Everything below** (when nothing is selected), it filters the whole frame so far. Its opacity is the mix with the unfiltered picture, and its blend combines the two: a blur with blend add makes a glow. **Filter ▸ From file…** adds a filter from a `.wgsl` shader file of your own ([`docs/scripting/SHADERS.md`](../scripting/SHADERS.md)). |
| Shader | A `.wgsl` shader file of your own that draws the layer, with the audio analysis and its own parameters as input (Add… → **Shader…**). The API is in [`docs/scripting/SHADERS.md`](../scripting/SHADERS.md), and the examples in [`docs/scripting/examples`](../scripting/examples) are starting points. A shader file, as a filter or a layer, reloads when it's saved; a save with an error shows the error and its line, and the last version that worked keeps running. |

Every layer has timing (in and out points and fades), opacity, a blend mode (normal, add, screen, multiply or difference), a transform (position, scale, rotation and anchor) and a seed for randomness. Filters have no transform: a chain is drawn with its bottom layer's.

## Modulation

Modulation adds a moving value to a parameter's base value. Its source is one of:
- an audio feature: loudness (RMS), the bass, mid and treble bands, or a range of the spectrum
- a tempo LFO: sine, saw, square, or a pulse on each beat
- seeded random, at a tempo-based rate

Each modulation can smooth, shape, invert and scale its source.

## Command line

```
mvs [project.mvs.json | song.mp3 | song.flac]
```

With a project file, mvs opens it. With a song, it starts a new project around it. With nothing, it starts empty.

## Files

- **Projects** are single `.mvs.json` files. Media is stored by path relative to the project file, so a project folder can move as a whole.
- **Exports** go to `<project name>.mp4` next to the project by default.
- **App settings:** the ffmpeg path, the proxy cache cap, the sidebar's size and the loop scrub setting. They're kept in `%APPDATA%\mvs\settings.json` on Windows, and `~/.config/mvs/settings.json` elsewhere.
- **Video proxies** are kept in `%LOCALAPPDATA%\mvs\proxies\` on Windows, and `~/.cache/mvs/proxies/` elsewhere. Settings… shows their size, changes the 20 GB cap, and clears the ones the open project doesn't use.
