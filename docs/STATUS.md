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
- Audio device recovery on Windows (`audio.md` → Implementation, "Losing the device"): open OBS Studio while mvs plays and while it's paused; playback should carry on (or resume) after a brief gap, with an "Audio device reset" message. Also switch the default output device mid-playback. The cause was diagnosed from cpal's WASAPI code, not reproduced, so if OBS still breaks it, run a debug build from a terminal to see the `audio output:` errors. The FL Studio ASIO message seen earlier is likely separate: mvs opens the device in shared mode, which shouldn't block another app; check whether it recurs.
- Modulation on Windows: a first try by the user looked good (2026-11-10). Not yet gone through one by one: the acceptance criteria (opacity on the bass with a snappy attack and slow release, a pulse LFO on the beat grid, a bipolar sine on rotation, random steps and glide, a seek mid-track) and an export with audio modulators.

## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order. Next is the script runtime (`docs/features/script-runtime.md`).
2. Parts of `project-model.md` that belong to the app shell (`ui`): app settings in `%APPDATA%/mvs/settings.json` (including the ffmpeg path, which export reads from PATH until then, the layer panel's width and split, and the loop scrub toggle and length) and the unsaved-changes prompt on close (also before Open replaces a dirty project). The `*` in the title is done.
3. When the script runtime lands, wire its tests into the #16 harness, fill the `TODO(script)` spots in `mvs_render::pipeline::FramePipeline` (`reset`, `step`, `draw`; modulation is already there, so scripts get effective params from `ModulationState`), make script params modulatable (`TODO(script)` in `modulation::params`), and extend `crates/mvs-render/tests/pipeline.rs` with the script half of the state-equivalence test from `preview-playback.md`.

## Known issues

- None.

## Open questions

- None.
