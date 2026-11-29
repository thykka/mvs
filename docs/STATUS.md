# Status

_Last updated: 2026-11-29_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- Filter layers core, on Windows: the app has no UI to add a filter yet, so a filter layer has to be added to a project file by hand (as in `crates/mvs-core/tests/fixtures/project_v3.mvs.json`). It should show in the preview and the export, and an unknown `filter` id should show `error` in the layer list. Contact sheet row 11 was checked by eye in the cloud (lavapipe).
- Kaleidoscope, on Windows: likewise added by hand (`"filter": "kaleidoscope"`), it should mirror in preview and export alike, and an LFO on `content.params.angle` should animate it. Contact sheet row 12 was checked by eye in the cloud (lavapipe).

## In progress

- Nothing.

## Next up

- Filter layers (`docs/features/filter-layers.md`): the next Phase 2 items in `ROADMAP.md`, in order: blur, then the UI.

## Known issues

- Script params: the ↻ after the label of an `on_change = "restart"` param draws as a box, since egui's built-in fonts lack the glyph (`crates/mvs-app/src/inspector.rs`, `script-runtime.md` → Live edits while paused). The user would rather mark it with a different label color or italics, keeping the tooltip (2026-11-29).
- Video layers: rotated sources (phone videos) show unrotated (`-noautorotate`). Video frames have no mipmaps, so a source shown much smaller than its size can alias.
- Script text: `load_font(family, {weight = …})` with a weight the installed family doesn't have can draw in Inter instead of the family's nearest weight (seen on Windows, 2026-11-11; cause not yet found). Fine for the MVP.

## Open questions

- Minimum supported window width (raised by the user, 2026-11-28): the transport row is close to full, and in a window under about 1280 px wide its controls start to overflow. The user works at 1920 px.
- The preview doesn't set the watchdog's count hook, because it measured 65 % slower on compiled loops (`script-runtime.md` → Workers, 2026-11-10). That was measured while the JIT was in fact off. With it on, pixel-mode loops ran at about the same speed with and without the hook (2026-11-12). Worth measuring again before deciding whether the preview should use it, so a hung interpreted loop could stop.
