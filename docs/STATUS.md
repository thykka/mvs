# Status

_Last updated: 2026-11-11_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- Nothing.

## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order. Next are the two script items designed 2026-11-11 (`script-drawing.md` → Text and images), vector mode only:
   1. Sticky colors (its own small commit first), then asset loading and images: the shared cache, path rules, top-level-only loads, workers reporting loaded paths for hot reload, and `load_image`/`image`/`img:sprite` with a textured-quad path in the vector pass. The worker loads assets itself, so the app's media loading and export aren't involved.
   2. Text: the font database and cosmic-text moved down for the worker, the font fallback chain, shaping on the worker, and a glyph atlas drawn with item 1's textured quads.

   Then the pixel mode API, whose drawing goes in the `TODO(script)` spot in `mvs_render::pipeline::FramePipeline::content_for`.
2. Parts of `project-model.md` that belong to the app shell (`ui`): app settings in `%APPDATA%/mvs/settings.json` (including the ffmpeg path, which export reads from PATH until then, the layer panel's width and split, and the loop scrub toggle and length) and the unsaved-changes prompt on close (also before Open replaces a dirty project). The `*` in the title is done.

## Known issues

- Pixel mode isn't built (Next up), but `meta.mode = "pixel"` is accepted and draws through vector mode's buffer: the same pixel coordinates, but anti-aliased, without `pget`, `peek`, `poke`, `pal` or edges, and nearest-filtered by default.
- Script runtime: the preview waits for every script each tick, so a slow script slows the UI (`script-runtime.md` → Implementation notes, Workers). Fine for the MVP unless it shows in practice.

## Open questions

- None.
