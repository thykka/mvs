# Export

_Roadmap: Phase 1 / `export` (offline deterministic render piped to ffmpeg)_

## Goal

Render the whole project, frame by frame, into an MP4 ready for YouTube. The result is deterministic: it doesn't depend on machine speed or on anything the preview has done.

## Behavior

### Export dialog

- **Output path:** defaults to `<project name>.mp4` next to the project file.
- **Encoder:**
  - NVENC (default when available)
  - x264 "max quality"
- **Info:** resolution and fps (from the project), duration, and the planned audio handling.
- **ffmpeg is detected at startup** from settings or PATH, with `ffmpeg -encoders` checked for `h264_nvenc`. If NVENC isn't available, x264 is preselected and the dialog says why.

### Render

- **The project is cloned when export starts.** The user can keep editing; the export uses the snapshot.
- Export uses **fresh state** for everything: new script runtimes, new modulation filters, and a new layer texture pool. It runs on a background thread with its own wgpu device queue submission, separate from the preview.
- It renders frames `0 … N−1` with the frame-exact times from `project-model.md`, at full resolution and with no catch-up cap or skipping.
- Each frame is read back as RGBA8 (double-buffered) and written to ffmpeg's stdin.
- **Progress:** a frame counter, an ETA and the current speed (×realtime).
- **Cancel** stops ffmpeg and deletes the partial file.
- **Script errors** abort the export and show the layer, file and line. **ffmpeg failures** show the last 20 lines of its stderr.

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

- **Encoders:**
  - NVENC: `-c:v h264_nvenc -preset p7 -tune hq -rc vbr -b:v 40M -maxrate 60M -bufsize 80M -profile:v high`, using 60M/90M/120M at fps > 30.
  - x264: `-c:v libx264 -preset slow -crf 16 -profile:v high`.
- **Audio**, using `-map` so ffmpeg never guesses:
  - **MP3 source with no head padding:** `-i track.mp3 -c:a copy`. The original stream is copied unchanged.
  - **FLAC source, or any source with head padding:** `-c:a aac -b:a 384k`, plus an `adelay={head_ms}:all=1` filter for padding. Padding forces a re-encode because a copied stream can't be shifted reliably.
  - Tail padding needs nothing extra: the video is longer than the audio, and players play silence.
- The output is exactly `N` frames long, and the audio stream is never longer than the video.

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

## Open decisions

The recommended choice is applied in this spec.

1. **Editing during export:** allowed, because export renders a snapshot. *Alternative:* lock the project while exporting.
2. **Head padding with MP3:** forces an AAC re-encode. *Alternative:* an edit-list offset, which keeps the copy but has uncertain support across players and YouTube.
3. **Export range:** whole project only in the MVP. *Alternative:* in/out range export for quick tests.
