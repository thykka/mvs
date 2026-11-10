# Status

_Last updated: 2026-11-10_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- The rewritten hook-bypass guard end to end in a Windows Claude Code session: an allowed command runs, `--no-verify` is refused, a normal commit goes through. Its 46 cases pass under Git for Windows' bash and WSL (2026-11-10), so only the hook's launch is unchecked.
- Export: a YouTube upload, and the NVENC quality levels on busy content (modulation can animate it now).
- Time fields (the inspector's Timing section) on Windows: typing, playhead, clear and undo (Shift and Ctrl drags confirmed by the user). Ctrl-drag in steps of 10 on distance fields. Note that typed beats land on the beat's first frame, not the nearest (spec Implementation notes).
- Text: a WOFF2 file, and how long the first text frame takes on Windows. A first try on Windows once showed no text and wasn't reproduced; the cause is unknown (likely the playhead before the fade-in, or an older build), so look again if it recurs.
- Text inspector's font dropdown on Windows: how fast it opens and filters with the system's fonts, and a missing family's red name.
- Timeline strip on Windows, after the user's first pass: dragging out to the end now sets `null`, the grid over the waveform (#808080 at 50 %/30 %), and loop scrub on at 2 frames by default.
- Modulation on Windows: a first try by the user looked good (2026-11-10). Not yet gone through one by one: the acceptance criteria (opacity on the bass with a snappy attack and slow release, a pulse LFO on the beat grid, a bipolar sine on rotation, random steps and glide, a seek mid-track) and an export with audio modulators.
- Script runtime on Windows: nothing tried yet, and script layers draw nothing until the vector mode API (watch the inspector's log and state, and the overlay). To check: Add script; hot reload from a real editor (VS Code, Notepad++), including one that saves by replacing the file; a syntax error keeps the old version and shows `file:line`; fixing it resumes with state kept; `while true do end` in `draw` shows "hung" within 2 s and the UI recovers; params in the inspector (edit, reset, modulate, change a range in the script); resimulate's progress bar and Cancel; four heavy layers using several cores; an export stopping on a script error.

## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order. Next is the vector mode API (`docs/features/script-drawing.md`): the draw list's commands and their GPU rendering, in the `TODO(script)` spot in `mvs_render::pipeline::FramePipeline::content_for`. The runtime's phase guard (`mvs_script::draw::drawing_fn`) and `DrawList` are ready for it.
2. Parts of `project-model.md` that belong to the app shell (`ui`): app settings in `%APPDATA%/mvs/settings.json` (including the ffmpeg path, which export reads from PATH until then, the layer panel's width and split, and the loop scrub toggle and length) and the unsaved-changes prompt on close (also before Open replaces a dirty project). The `*` in the title is done.

## Known issues

- Script runtime: the preview waits for every script each tick, so a slow script slows the UI (`script-runtime.md` → Implementation notes, Workers). Fine for the MVP unless it shows in practice.

## Open questions

- None.
