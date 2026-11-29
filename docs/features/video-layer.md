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
- **Cap:** 20 GB by default, set in the Settings window, which also has a "Clear proxy cache" action (`project-model.md` → Settings window). The cap is soft. When a new proxy is made, proxies of other projects are removed, least recently used first. Proxies the open project uses are never removed. If they alone exceed the cap, they're kept and the app shows a one-time notice ("Proxies for this project use 34 GB, over the 20 GB cap").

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
- `ffprobe` is found next to `ffmpeg` (PATH, or the path set in the Settings window). When it's missing, Video… shows the same "ffmpeg not found" message as export.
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

## Implementation notes

Video clip layers (the `video` roadmap item), built 2026-11-13. The strip's body drag, left-edge trim and split (`timeline`) are in their own list after this one.

- **Model** (`mvs-core`): `Content::Video(VideoContent)`, with `fit` defaulting to `cover`. `Layer::validate` refuses a video layer without `timing.out`, and a negative or non-finite `source_in`. An added content type keeps schema v2. The pure math is in `mvs_core::video`: `source_time`, `frame_index` (the latest pts at or before a time, with a 1e-6 s tolerance so `n / fps` products don't land a frame early; the first frame before it), `clamp` and `replaced`. `blur` and `dim` share the image layer's parameter list, so they're keyable and modulatable. The undo property test (#7) generates video layers.
- **Clamping** happens in the app, because the core doesn't know a source's length: `App::timing_command` clamps every `SetTiming` the inspector or strip sends for a video layer, batched with a `source_in` change when one is needed. While the source isn't probed yet, a cleared out keeps the old out. Inspector **clear** on a video layer's Out therefore goes to the source end.
- **`mvs-video`** (new crate, no GPU): `probe` runs one ffprobe for the first video stream's size and color tags, the format start time and every packet's pts (sorted into presentation order, relative to the first frame). The duration is the last pts plus the last packet's duration (else the median frame gap). `decoder::Original` is the ffmpeg pipe: `-hwaccel auto -noautorotate`, `-ss` at the midpoint between the wanted frame's pts and the one before (`VideoInfo::seek_for`, plus the stream's offset from the file start), `-fps_mode passthrough`, then frames are counted off in pts order. Checked against decoding forward from frame 0 on an H.264 clip with B-frames (`tests/ffmpeg.rs`), and bit-identical. It reads ahead up to 90 frames before restarting, and caches the last 8 frames. Rotated phone videos aren't rotated (`-noautorotate`): not handled in the MVP.
- **Color:** `rgba_filter` maps ffprobe's `color_space` to swscale's matrix names (`smpte170m`/`bt470bg` → `bt601`, `bt2020nc` → `bt2020`), unknown or missing → `bt709`; range `pc` stays full, anything else is limited. The transfer is taken as sRGB's.
- **Proxies** (`mvs_video::proxy`, `cache`): ffmpeg writes MJPEG (`-q:v 3`) to `image2pipe`, after converting to RGB exactly as the original decoder does and then to JPEG's full-range BT.601, so a JPEG decoder gets the same RGB back. mvs splits the stream by walking JPEG markers (`jpeg_end`) and writes the frame store described in the module docs (header, frames, index at the end, footer), under `.part` until it's complete. A 40 s 1080p60 test pattern made a 68 MB proxy. The job runs in the background (`process::background_command`: below-normal priority on Windows, `nice -n 10` elsewhere) with half the cores for each of decoding, filtering and encoding: at normal priority it took most of the CPU, and playing while a proxy was made dropped the preview to a third of its frame rate (reported by the user, 2026-11-13). Measured under Xvfb on 4 cores, scrubbing while a proxy is made went from 11 to 16 fps (27 fps with the proxy ready, lavapipe-bound). The cache folder is `%LOCALAPPDATA%/mvs/proxies` (`$XDG_CACHE_HOME` or `~/.cache` elsewhere), the name an FNV-1a hash of absolute path, size and modification time. The cap (`cache::trim`) runs after each new proxy: unused proxies go, oldest modification time first; a proxy is touched when a clip opens it. The over-cap notice shows once per session.
- **Renderer:** `MediaSource::video(layer, path, source_time)` returns the frame texture, per layer so two clips of one file don't make each other seek; `MediaSource::video_error` is what export stops on. Frames upload without mipmaps (`ImageTexture::from_rgba`): the CPU mip chain costs more than a frame. The pipeline draws a video frame through the image layer's `Image` content, so fit, blur and dim match images exactly.
- **Export** (`LoadedMedia::load`, now given the ffmpeg path): probes each file once, up front, failing on a missing or broken one, and gives each video layer an `Original` decoder that decodes synchronously as the loop draws. A frame shown again (output fps above the source's) isn't decoded or uploaded again. Guardrail #5: `crates/mvs-export/tests/video.rs` exports two clips of one generated file twice with identical hashes, and frames 17 and 29 from a fresh start; it also checks that a missing file refuses to export. Both it and `mvs-video`'s tests skip without ffmpeg.
- **Preview** (`crates/mvs-app/src/videos.rs`, `VideoFiles`): probes run on threads; each clip has an original-decoder thread that decodes only the newest request. The proxy is read on the UI thread. `SETTLE` (0.25 s) is measured in egui time, from when `poll` first sees a new wanted frame. Video…, and Replace… on a video layer, probe the file first (`App::pending_video`) and add or replace once the length is known; a missing ffprobe shows export's "ffmpeg wasn't found on PATH" message. Replace… is one undo step (path, `source_in`, timing). Proxy progress shows as `proxy N%` in the list row and as an orange line along the bottom of the layer's strip bar.
- **Dev builds:** the user's video playback at under 9 fps came from `cargo run`'s unoptimized dev profile: a proxy frame took 102 ms to decode there against 2 ms in release. The workspace now builds dependencies with `opt-level = 3` in dev too (`[profile.dev.package."*"]`), and the user confirmed a decent frame rate with it. Release builds (`cargo xtask dist`) had no noticeable slowdown. That override was removed on 2026-11-29 because it doubled cold builds and CI, so `cargo run` plays video slowly again; test playback in a `dist` build.
- **Checked by eye under Xvfb** (2026-11-13, lavapipe, debug build) with a generated 1080p60 HEVC clip: the proxy made in the background; right after a seek the preview showed the half-size proxy frame, and after the settle the sharp original of the same frame (the burned-in timestamp matched `source_in + (t − in)`); an out-edge drag past the source end stopped at the source end; the `proxy N%` row and strip line; Video… enabled in the Add menu. Not checked: the file dialog (Video…, Replace…) and playback, whose keys didn't reach the window; hardware decoding (no GPU decoder here); the example capture on Windows. Those were covered by the user's real projects on Windows (reported 2026-11-28): the file dialog (Video…, Replace…), hardware decoding, proxy time and size, scrubbing once the proxy is ready, playback, and export matching the paused preview.

### Trim, move and split

Built 2026-11-13 (`timeline` roadmap item).

- **Math:** `mvs_core::video::trim_in` (in and `source_in` move together; in stops at the source start, at 0 and at out) and `split` (the halves' timings and the copy's `source_in`; `None` closer than a frame to either edge, with a 1e-9 s tolerance for `n / fps` products, or without an out). In the app, `timeline::body_delta` (the move in whole frames, keeping in inside `[0, end]`), `moved_timing` (a time on a frame lands exactly on the frame `delta` later; a null out stays null) and `key_edit::all_moved` (every key of a list, by exactly `delta` frames, through the key drag's `moved`). All unit tested; the key test uses 128 BPM at 30 fps with an offset first beat.
- **Strip** (`strip.rs`): a primary drag on a bar's body is a `BodyDrag` (it used to pan; empty parts of the rows still pan). It keeps the layer's timing and key lists from the drag's start and sends every step from those, so the move is exact; Shift is read on each step, so it can be pressed mid-drag. The selected keys of the moved layer follow, taken up on the next frame as for a key drag. An in-edge drag on a video layer keeps the clip's timing and `source_in` from its start and sends `StripAction::Trim`, which the app clamps through `App::clip_command` (`timing_command` given a new `source_in`). Each gesture is one undo step through `BeginGesture`/`EndGesture`.
- **Split** (`App::split_selected`): S, or **Split** under Source in in the inspector's Timing section (disabled with a hover reason when `split` gives `None`). One `Batch` of the original's `SetTiming` and the copy's `AddLayer` at the index above, so it's one undo step and the copy becomes the selection.
- **Checked by eye under Xvfb** (2026-11-13, debug build, a generated 640×360 clip with its timestamp burned in, in at 2 s, `source_in` 1 s, two opacity keys): a body drag moved bar and keys 2 s, also mid-gesture; a Shift body drag left the keys in place, and one Ctrl+Z undid it; a left-edge trim from 2 s to 4 s set Source in from 1 s to 3 s with the preview still at the same timestamp; S at 7 s made `clip 2` above, selected, in at 7 s, no fade-in, Source in 6 s, the picture unchanged and the frame before showing the original (no fade-out); Split disabled with the playhead on the copy's in; one Ctrl+Z undid the split. Not checked here: the Split button's click (the S key was used).
- **Checked by the user** in the running app, 2026-11-13: works well.
