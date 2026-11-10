# Status

_Last updated: 2026-11-10_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- Layer list on Windows: Add image's file dialog and the native-size scale of a second image, and the font family `error` against real installed fonts. Under Xvfb, select, Ctrl+↑, Ctrl+D, drag reorder, rename and undo were checked by eye.

- Export: a YouTube upload, and the NVENC quality levels on busy content (needs modulation or scripts to animate anything beyond fades).
- Text: a WOFF2 file, and how long the first text frame takes on Windows. A first try on Windows once showed no text and wasn't reproduced; the cause is unknown (likely the playhead before the fade-in, or an older build), so look again if it recurs.

## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order. Next is the `ui` inspector core, the second of the four sub-features in `docs/features/layer-list-inspector.md`. It adds the draggable list/inspector split, and Add text then focuses the inspector's text field (`TODO(ui)` in `App::list_action`).
2. Parts of `project-model.md` that belong to the app shell (`ui`): app settings in `%APPDATA%/mvs/settings.json` (including the ffmpeg path, which export reads from PATH until then, and the layer panel's width and split) and the unsaved-changes prompt on close (also before Open replaces a dirty project). The `*` in the title is done.
3. Modulation replaces the `Modulator` placeholder (plain JSON) with its typed struct, and must keep `project_v1.mvs.json` loading.
4. When modulation and the script runtime land, wire their tests into the #16 harness, and fill the `TODO(script)`/`TODO(modulation)` spots in `mvs_render::pipeline::FramePipeline` (`reset`, `step`, `draw`). Preview and export both drive it, so nothing else needs stepping code. Then extend `crates/mvs-render/tests/pipeline.rs` with the preview/export state-equivalence test from `preview-playback.md` (the planning half is `tick::tests::stepping_one_frame_at_a_time_matches_a_straight_run`).

## Known issues

- None.

## Open questions

- None.
