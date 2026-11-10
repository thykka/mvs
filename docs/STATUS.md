# Status

_Last updated: 2026-11-10_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- The rewritten hook-bypass guard end to end in a Windows Claude Code session: an allowed command runs, `--no-verify` is refused, a normal commit goes through. Its 46 cases pass under Git for Windows' bash and WSL (2026-11-10), so only the hook's launch is unchecked.
- Export: a YouTube upload, and the NVENC quality levels on busy content (needs modulation or scripts to animate anything beyond fades).
- Time fields (the inspector's Timing section) on Windows: typing, playhead, clear and undo (Shift and Ctrl drags confirmed by the user). Ctrl-drag in steps of 10 on distance fields. Note that typed beats land on the beat's first frame, not the nearest (spec Implementation notes).
- Text: a WOFF2 file, and how long the first text frame takes on Windows. A first try on Windows once showed no text and wasn't reproduced; the cause is unknown (likely the playhead before the fade-in, or an older build), so look again if it recurs.
- Text inspector's font dropdown on Windows: how fast it opens and filters with the system's fonts, and a missing family's red name.
- Timeline strip on Windows: the looping scrub snippet by ear (no audio device under Xvfb; the engine tests cover the samples), how a mouse wheel notch zooms, Shift+wheel and middle-drag panning, following the playhead while playing, and an in/out drag with Ctrl. Also the acceptance check: in a 2-hour mix, zoom in and land a click on a chosen frame.

## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order. Next is modulation (`docs/features/modulation.md`).
2. Parts of `project-model.md` that belong to the app shell (`ui`): app settings in `%APPDATA%/mvs/settings.json` (including the ffmpeg path, which export reads from PATH until then, the layer panel's width and split, and the loop scrub toggle and length) and the unsaved-changes prompt on close (also before Open replaces a dirty project). The `*` in the title is done.
3. Modulation replaces the `Modulator` placeholder (plain JSON) with its typed struct, and must keep `project_v1.mvs.json` loading.
4. When modulation and the script runtime land, wire their tests into the #16 harness, and fill the `TODO(script)`/`TODO(modulation)` spots in `mvs_render::pipeline::FramePipeline` (`reset`, `step`, `draw`). Preview and export both drive it, so nothing else needs stepping code. Then extend `crates/mvs-render/tests/pipeline.rs` with the preview/export state-equivalence test from `preview-playback.md` (the planning half is `tick::tests::stepping_one_frame_at_a_time_matches_a_straight_run`).

## Known issues

- None.

## Open questions

- None.
