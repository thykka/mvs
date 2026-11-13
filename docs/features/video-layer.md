# Video layer

_Roadmap: Phase 1 / `video` (video clip layers), with parts of `timeline` (drag, trim, split) and `ui` (the Add menu)_

## Goal

Import video files and use them as clips: place them on the timeline, trim them within the source, move them along with their keys, and split them. Scrubbing must stay as smooth as it is today with typical footage: 1080p HEVC at about 60 fps, possibly variable frame rate, like a game or screen capture. Time-warping is Phase 3.

## Behavior

### Data model

Content in `.mvs.json`:

```json
"content": { "type": "video", "path": "vid/a.mp4", "source_in": 0.0, "fit": "cover", "blur": 40.0, "dim": 0.6 }
```

- **`path`** is media like an image: relative to the project.
- **`source_in`** is the source time, in seconds, shown at the layer's `timing.in`. At project time `t` the clip shows source time `source_in + (t - in)`. Seconds rather than frames, since source frame rates can be odd or variable.
- **`timing.out` is never `null`** for a video layer. Every command that sets timing clamps `out` to `in + (source_duration - source_in)`, and `source_in` to `[0, source_duration)`.
- **`fit`, `blur`, `dim`** are the image layer's (`compositor.md` → Image layer), through the same `fit_rect`.
- The source's duration, frame rate and size are probed with `ffprobe` at runtime and not saved.

### Frames

- **Mapping:** a project frame shows the latest source frame whose timestamp (pts) is at or before the source time. No blending (that goes with time-stretching, Phase 3). Variable frame rate files work the same way.
- **Color:** ffmpeg converts to sRGB RGBA, following the file's own matrix, transfer and range tags (the example capture is tagged BT.601 matrix, BT.709 transfer, limited range), and assuming BT.709 where tags are missing. Frames upload to an `*Srgb` texture, like images.
- **Opaque only:** alpha in the source is ignored in the MVP. HDR sources are out of scope.
- **Audio** in the video file is ignored. The project's only audio is the song.

### Decoding

There are two decoders behind one seam (a `VideoSource`-style trait), so the renderer doesn't know which one it gets:

- **Original decoder:** an `ffmpeg` process per clip with `-hwaccel auto`, seeking with `-ss` and piping raw RGBA frames out (the reverse of export's pipe). It decodes forward to the exact frame. It restarts when the wanted frame is behind it or far ahead. A small cache of recent frames sits in front of it. Hardware decoding only, no toggle: where there's no GPU decoder (CI), ffmpeg falls back to software decoding by itself. ffmpeg's CPU scaler still does the conversion to RGB.
- **Proxy:** see below. It gives instant random access for the preview.

Which one is used where:

| Use | Decoder |
|---|---|
| Export | Original, always. Export never waits for proxies |
| Preview, scrubbing and playing | Proxy |
| Preview, paused for about 0.25 s | Original: the exact full-size frame replaces the proxy frame |
| Preview, before the proxy is ready | Original (works, with slow scrubbing) |

Why a proxy: long-GOP HEVC (a keyframe every 1–2 s in typical captures) means each scrub jump decodes up to 60–120 frames, plus the process start. That's about 0.1–0.5 s a jump, against today's instant scrubbing.

### Proxies

- **Format:** mvs's own frame store. ffmpeg decodes the source once (`-hwaccel auto`) at half the source size (960×540 for 1080p) and emits JPEG frames at quality about 85. mvs writes them into one file with an index of pts → offset. The preview decodes a frame in-process with a Rust JPEG decoder. About 300 MB per minute of 1080p60.
- **Location:** `%LOCALAPPDATA%/mvs/proxies/`, keyed by a hash of the source's absolute path, size and modification time. The project folder stays clean, and a changed source gets a new proxy.
- **Generation:** in the background, on import and on project open when a proxy is missing. Progress shows on the layer's bar in the timeline and in its list row.
- **Cap:** 20 GB by default (a constant until app settings exist, then a setting, with a "Clear proxy cache" action). The cap is soft. When a new proxy is made, proxies of other projects are removed, least recently used first. Proxies the open project uses are never removed. If they alone exceed the cap, they're kept and the app shows a one-time notice ("Proxies for this project use 34 GB, over the 20 GB cap").

### Timeline: trim, move and split

- **Left edge** changes `in` and `source_in` together, so the picture stays where it is in time. It stops at the source start. Other layer types keep today's behavior (only `in` changes).
- **Right edge** changes `out`, up to the source end.
- **Body drag** moves `in` and `out` together, for **every layer type**, snapping to frames (and to beats with Ctrl, as edges do). `source_in` stays. A layer whose `out` is `null` keeps `null`, and only its `in` moves.
- **Keys move with the layer:** a body drag of Δ seconds shifts all of that layer's keys by Δ × BPM / 60 beats, in the same undo step. The move snaps to whole frames, so every key's frame shifts by exactly the same number of frames. **Shift** while dragging moves the layer without its keys. Trimming never moves keys. Each of these gestures is one undo step.
- **Split:** **S**, or **Split** in the inspector's timing section, splits the selected **video** layer at the playhead. It does nothing (the button is disabled) unless the playhead is inside the layer's range, at least one frame from either edge.
  - The original keeps `in…t` with `fade_out = 0`. The copy gets `t…out`, `source_in += t - in` and `fade_in = 0`, and keeps `fade_out`.
  - The copy follows Duplicate (`layer-list-inspector.md`): a new ID, the same seed, a `clip` → `clip 2` name, directly above the original. It becomes the selection.
  - Both halves keep the full key set, so the picture is unchanged at every time. One undo step.

### Adding and replacing

- **Add…** opens the layer type menu (`layer-list-inspector.md` → Layer list). **Video…** opens the file dialog for `.mp4 .mov .mkv .webm .avi`, one file at a time. Cancelling adds nothing.
- The layer is named after the file stem. It starts at the playhead and runs for the whole source. Past the project end it simply isn't rendered. Fit is `cover`.
- `ffprobe` is found next to `ffmpeg` (PATH until app settings exist). When it's missing, Video… shows the same "ffmpeg not found" message as export.
- **Inspector:** fit, blur and dim, `source_in` as a read-only timing value, and the path with **Replace…** (one undo step; works for a missing file or a present one). On a shorter replacement, `out` is clamped to the new source end, and when `source_in` is at or past it, `source_in` resets to 0 first.
- **Failures:** as for images. The preview leaves the layer out until its first frame arrives. While a seek is pending, it holds the last decoded frame of that clip. A missing file shows `error` in the list row, and export fails, as it does when a needed frame can't be decoded.

### Keyable and modulatable

The common layer parameters, plus `blur` and `dim`. `source_in` isn't keyable or modulatable: animating it would be time-warping (Phase 3).

## Acceptance criteria

- The example capture (1080p HEVC, about 60 fps) imports, makes a proxy in the background, and once it's ready scrubs as smoothly as an image project.
- Paused, the preview shows the exact frame at full size. Export matches it.
- Trimming the left edge keeps the picture in place. Moving a clip moves its keys, and with Shift it doesn't. Splitting a clip changes nothing visible.
- A project with a missing video file opens, shows `error`, and refuses to export.
- Proxies don't appear in the project folder, and opening a project whose proxies were removed rebuilds them.

## Guardrails and tests

Implement these before the feature code:
- **#5 Determinism:** a video layer on a tiny clip generated by ffmpeg in the test (skipped when there's no ffmpeg), rendered twice through the export loop with identical frame hashes, and frame N from a fresh start.
- **Unit tests:** the source time math and the source frame lookup by pts (including variable frame rate); the clamping of `in`, `out` and `source_in` for each gesture and for Replace…; split (ranges, `source_in`, fades, the one-frame margin); the key shift being exact in frames; the proxy index lookup; the cap's choice of what to remove.
- Not tested: ffmpeg decoding itself, or JPEG quality.

## Open decisions

None. Decided with the user on 2026-11-13: proxies are needed (instead of on-demand decoding only) because of long-GOP HEVC; hardware decoding only; split only on video layers; keys move with a moved layer by default.
