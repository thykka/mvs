# Export

_Roadmap: Phase 1 / `export` (offline deterministic render piped to ffmpeg)_

## Goal

Render the whole project, frame by frame, into an MP4 ready for YouTube. The result is deterministic: it doesn't depend on machine speed or on anything the preview has done.

## Behavior

### Export dialog

- **Output path:** defaults to `<project name>.mp4` next to the project file.
- **Encoder:**
  - NVENC (default when available)
  - x264 (CPU, slower)
- **Quality:** Standard, High (default) or Maximum, a constant-quality target for either encoder. Still or simple content stays small, and busy content gets more bits, up to a cap.
- **Info:** resolution and fps (from the project), duration, and the planned audio handling.
- **ffmpeg is detected at startup** from settings or PATH, with `ffmpeg -encoders` checked for `h264_nvenc`. If NVENC isn't available, x264 is preselected and the dialog says why.
- **Title bar:** "Export video" with a × that closes the dialog, as Escape does. The × replaces the old Cancel button, so Export is the only button at the bottom. A click on the backdrop does nothing, so a typed path isn't lost to a stray click. The progress and result dialogs share this title bar (`DESIGN.md` → Dialogs).

### Render

- **Export is modal.** Editing is blocked and the preview pauses until export finishes or is cancelled.
- Export uses **fresh state** for everything: new script runtimes, new modulation filters, and a new layer texture pool. It runs on a background thread, so the progress dialog stays responsive.
- It renders frames `0 … N−1` with the frame-exact times from `project-model.md`, at full resolution and with no catch-up cap or skipping.
- Each frame is read back as RGBA8 (double-buffered) and written to ffmpeg's stdin.
- **Progress:** a frame counter, an ETA and the current speed (×realtime).
- **Cancel**, or the progress dialog's ×, stops ffmpeg and deletes the partial file. Escape doesn't, so one key press can't throw away a long render.
- **The result dialog** closes with OK, its × or Escape.
- **Script errors** abort the export and show the layer, file and line. **ffmpeg failures** show the last 20 lines of its stderr.

### Single frame

**Export frame…** (Ctrl+Shift+E), next to Export…, saves the frame at the playhead as a PNG, for a thumbnail (added 2026-11-30, from Future ideas; checked by the user on Windows the same day).

- A save dialog picks the file; it suggests `<project name> frame <n>.png` next to the project. There are no other settings.
- It goes through the same render as a video (`render::render_frames` with the range `n..n+1`, `job::Target::Still`): fresh state, full resolution, and frames `0 … n−1` stepped without drawing first, so stateful scripts and modulation filters show what the video shows at that frame rather than a fresh start. A frame past the end exports the last frame.
- The PNG is RGB: alpha is dropped, as ffmpeg drops it for the video.
- It waits for the audio and its analysis like the video export, with a Cancel. Progress counts the simulated frames. ffmpeg is needed only to decode video layers.
- **Cancel** or a failure leaves an existing file there unchanged; the file is written only once the frame is rendered.

### ffmpeg command

Built by a pure function, `ffmpeg_args(settings) -> Vec<String>`:

```
-f rawvideo -pix_fmt rgba -s {W}x{H} -r {fps} -i -        # video from stdin
{audio input, see below}
-vf scale=out_color_matrix=bt709:out_range=tv,format=yuv420p
-colorspace bt709 -color_primaries bt709 -color_trc bt709
{encoder}
-g {fps/2} -bf 2 -movflags +faststart
```

- **Encoders**, where `{q}` comes from the quality setting:
  - NVENC: `-c:v h264_nvenc -preset p7 -tune hq -rc vbr -cq {q} -b:v 0 -maxrate 60M -bufsize 80M -profile:v high`, capped at 90M/120M at fps > 30. `-b:v 0` removes the default average-bitrate target, so only the quality target and the cap apply.
  - x264: `-c:v libx264 -preset slow -crf {q} -profile:v high`.
- **Quality levels:**

  | Quality | NVENC `-cq` | x264 `-crf` |
  |---|---|---|
  | Standard | 23 | 20 |
  | High (default) | 19 | 18 |
  | Maximum | 15 | 16 |

  Measured with x264 at 1080p30: a still image takes about 0.3–0.4 Mbit/s at any level (21 MB for 8 minutes at High), and busy generated content (`testsrc2`) takes 8.4 / 9.9 / 11.3 Mbit/s. This replaced a fixed 40 Mbit/s average target, which spent about 0.5 GB on an 8-minute still image.
- **Audio**, using `-map` so ffmpeg never guesses:
  - **MP3 source with no head padding:** `-i track.mp3 -c:a copy`. The original stream is copied unchanged.
  - **FLAC source, or any source with head padding:** `-c:a aac -b:a 384k`, plus an `adelay={head_ms}:all=1` filter for padding. Padding forces a re-encode because a copied stream can't be shifted reliably.
  - Tail padding needs nothing extra: the video is longer than the audio, and players play silence.
- The output is exactly `N` frames long, and the audio stream is never longer than the video.

## Implementation notes

Decided while building it (`crates/mvs-export`, the dialog in `crates/mvs-app/src/export_ui.rs`):
- **Preview and export render through one module,** `mvs_render::FramePipeline` (reset, step, draw; see `decisions/0001-frame-pipeline.md`), with media from a `MediaSource`: the preview's `ImageCache` and `FontFiles`, or export's `LoadedMedia`, which loads every image and font file before the first frame. The export loop steps and draws every frame on a fresh pipeline. A missing or broken image fails the export instead of leaving the layer out.
- **No `-frames:v`:** the render loop writes exactly `N` frames, which sets the video's length. `-frames:v` would also end the file as soon as the video is done, which drops the last packet of a copied MP3.
- **A copied MP3 isn't cut with `-t`,** so it stays bit-identical. Its last packet (the end of the song plus encoder padding) can outlast the video by up to one MP3 frame (26 ms at 44.1 kHz). Encoded audio is cut with `-t N/fps`.
- **NVENC detection also test-encodes:** ffmpeg builds list `h264_nvenc` without an NVIDIA GPU or driver, so `ffmpeg -encoders` alone isn't enough. A 0.1 s encode of a generated image decides.
- **A failed export also deletes its partial file,** like Cancel.
- **The encoder and quality are saved in the project** (`export.encoder`, `export.quality`, one undo step) when export starts; x264 forced by missing NVENC isn't saved.
- **ffmpeg comes from PATH**, or from the path set in the Settings window (`project-model.md` → Settings window).
- The export runs on the app's wgpu device, with its own compositor; the preview stops rendering meanwhile.
- Checked in the cloud box with x264 (frame counts, BT.709 tags, bit-identical MP3 copy, head delay, Cancel), and by the user on Windows with NVENC: over 7.67× realtime, and an 8-minute still-image project at Standard quality under 178 MB.
- `cargo run --release -p mvs-export --example export -- project.mvs.json out.mp4 [x264|nvenc]` exports without the app.

## Acceptance criteria

- A 4-minute 1080p30 project exports with NVENC faster than real time on the target PC, for light content.
- The MP4 uploads to YouTube without warnings, and colors match the preview (BT.709, no washed-out look).
- An MP3 source with no padding is carried over bit-identical, so ffprobe shows the same audio stream.
- Exporting the same project twice produces identical video frames. The encoded file may differ.
- Cancelling leaves no partial file behind.

## Guardrails and tests

Implement these before the feature code:
- **#5 Determinism, export level:** run the export render loop twice on a test project at 160×90 for about 30 frames, with a raw frame sink instead of ffmpeg, and check identical frame hashes. Also render frame N from a fresh start and compare. ffmpeg isn't needed in tests.
- **Unit tests for `ffmpeg_args`:**
  - MP3 copy vs AAC re-encode selection
  - padding produces `adelay`
  - bitrate scaling with fps
  - encoder flags
- Not tested: ffmpeg's encoding.

Built: `crates/mvs-export/tests/determinism.rs` (two runs of 30 frames at 160×90 with image layers, a fade, a transform and screen blending; frame 17 from a fresh start; and cancel), and the `ffmpeg_args` unit tests. Checked by hand in the cloud box with ffmpeg 6.1 and x264: exact frame counts, BT.709 tags, the copied MP3's packets hash the same as the source's, a 1.5 s head delay is silent, and Cancel deletes the file.
