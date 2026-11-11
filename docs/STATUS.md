# Status

_Last updated: 2026-11-11_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- The rewritten hook-bypass guard end to end in a Windows Claude Code session: an allowed command runs, `--no-verify` is refused, a normal commit goes through. Its 46 cases pass under Git for Windows' bash and WSL (2026-11-10), so only the hook's launch is unchecked.
- Export: a YouTube upload, and the NVENC quality levels on busy content (modulation can animate it now).
- Time fields (the inspector's Timing section) on Windows: typing, playhead, clear and undo (Shift and Ctrl drags confirmed by the user). Ctrl-drag in steps of 10 on distance fields. Note that typed beats land on the beat's first frame, not the nearest (spec Implementation notes).
- Text: a WOFF2 file, and how long the first text frame takes on Windows. A first try on Windows once showed no text and wasn't reproduced; the cause is unknown (likely the playhead before the fade-in, or an older build), so look again if it recurs.
- Text inspector's font dropdown on Windows: how fast it opens and filters with the system's fonts, and a missing family's red name.
- Timeline strip on Windows, after the user's first pass: dragging out to the end now sets `null`, the grid over the waveform (#808080 at 50 %/30 %), and loop scrub on at 2 frames by default.
- Audio stall watchdog on Windows (`audio.md` → Implementation, "A stream that hangs instead"): open OBS Studio while mvs is paused, then press Play; also while playing. Expect an "Audio device reset; reopened …" message within about a second and playback working. The hang is inferred from the symptoms and cpal's code, not reproduced.
- Modulation on Windows: a first try by the user looked good (2026-11-10). Not yet gone through one by one: the acceptance criteria (opacity on the bass with a snappy attack and slow release, a pulse LFO on the beat grid, a bipolar sine on rotation, random steps and glide, a seek mid-track) and an export with audio modulators.
- Script runtime on Windows: nothing tried yet. To check: Add script; hot reload from a real editor (VS Code, Notepad++), including one that saves by replacing the file; a syntax error keeps the old version and shows `file:line`; fixing it resumes with state kept; `while true do end` in `draw` shows "hung" within 2 s and the UI recovers; params in the inspector (edit, reset, modulate, change a range in the script); resimulate's progress bar and Cancel; four heavy layers using several cores; an export stopping on a script error.
- Vector mode on Windows: nothing tried yet. To check: shapes look smooth at full and reduced preview scale; coordinates are output pixels at any project size (`boxfill(6, 11, 48, 1)` at 640×480 is one full row); `meta.resolution` smaller than the project with each `meta.fit` and both filters, and larger (smooth, no shimmer); `meta.origin = "center"` (top-left is now the default); `rect(0, 0, W - 1, H - 1)` outlining the screen's edge pixels; `blend("add")` and `"screen"`; `meta.persist` with `fade` trails while playing, while paused with a param edit (no extra fading), and after a seek; 20,000 circles per frame at 60 fps at 1080p (the spec's acceptance criterion; the cloud box measured only the CPU side, about 7 ms).

## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order. Next is text and images in scripts (`load_font`, `font`, `text`, `load_image`, `image`; `docs/features/script-drawing.md`). They need the app's media loading (`crates/mvs-app/src/media.rs`, which loads only what layers reference) to also load files a script asks for, relative to the script's folder, and export to wait for them. Then the pixel mode API, whose drawing goes in the `TODO(script)` spot in `mvs_render::pipeline::FramePipeline::content_for`.
2. Parts of `project-model.md` that belong to the app shell (`ui`): app settings in `%APPDATA%/mvs/settings.json` (including the ffmpeg path, which export reads from PATH until then, the layer panel's width and split, and the loop scrub toggle and length) and the unsaved-changes prompt on close (also before Open replaces a dirty project). The `*` in the title is done.

## Known issues

- Pixel mode isn't built (Next up), but `meta.mode = "pixel"` is accepted and draws through vector mode's buffer: the same pixel coordinates, but anti-aliased, without `pget`, `peek`, `poke`, `pal` or edges, and nearest-filtered by default.
- Script runtime: the preview waits for every script each tick, so a slow script slows the UI (`script-runtime.md` → Implementation notes, Workers). Fine for the MVP unless it shows in practice.

## Open questions

- None.
