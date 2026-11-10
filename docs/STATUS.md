# Status

_Last updated: 2026-11-10_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- The rewritten hook-bypass guard under Git for Windows' gawk (its cases pass under mawk, gawk and gawk in POSIX mode on Linux): a commit from a Windows Claude Code session still goes through.
- Inspector core on Windows: the split, drag and picker undo steps, Add text's focus, Replace… for an image.
- Export: a YouTube upload, and the NVENC quality levels on busy content (needs modulation or scripts to animate anything beyond fades).
- Text: a WOFF2 file, and how long the first text frame takes on Windows. A first try on Windows once showed no text and wasn't reproduced; the cause is unknown (likely the playhead before the fade-in, or an older build), so look again if it recurs.

## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order. Next is the `ui` time fields, the third of the four sub-features in `docs/features/layer-list-inspector.md`: the Timing section (`TODO(ui)` in `inspector.rs`), and with `timing.out` the first nullable field, so the **clear** button. Then the text inspector, which is now only the font family dropdown.
2. Parts of `project-model.md` that belong to the app shell (`ui`): app settings in `%APPDATA%/mvs/settings.json` (including the ffmpeg path, which export reads from PATH until then, and the layer panel's width and split) and the unsaved-changes prompt on close (also before Open replaces a dirty project). The `*` in the title is done.
3. Modulation replaces the `Modulator` placeholder (plain JSON) with its typed struct, and must keep `project_v1.mvs.json` loading.
4. When modulation and the script runtime land, wire their tests into the #16 harness, and fill the `TODO(script)`/`TODO(modulation)` spots in `mvs_render::pipeline::FramePipeline` (`reset`, `step`, `draw`). Preview and export both drive it, so nothing else needs stepping code. Then extend `crates/mvs-render/tests/pipeline.rs` with the preview/export state-equivalence test from `preview-playback.md` (the planning half is `tick::tests::stepping_one_frame_at_a_time_matches_a_straight_run`).

## Known issues

- None.

## Open questions

- None.
