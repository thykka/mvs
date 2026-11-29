# Status

_Last updated: 2026-11-29_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- User shader files in the app (`filters/user-shader-files`): checked under Xvfb, not yet on Windows. To try: put `docs/scripting/examples/plasma.wgsl` and `spectrum_warp.wgsl` next to a project, add them with Add… → Shader… and Add… → Filter ▸ From file…, then edit and save one with a mistake (the error and its line show; the last good version keeps running) and fix it.

## In progress

- Nothing.

## Next up

- **First: declared params, one path** ([spec](features/declared-params.md), a handoff from the `filters/user-shader-files` session, 2026-11-29). Scripts, filters and shader layers handle their params through parallel copies, which caused two bugs found by the user that day. Ask the user whether to branch from `filters/user-shader-files` or from `main` after merging it.
- The rest of the user shader items in `ROADMAP.md` (designed 2026-11-29, `filter-layers.md` → User shaders): device-loss recovery, then `SHADERS.md` (the two examples exist already, in `docs/scripting/examples/`). Then Phase 3.

## Known issues

- Script params: the ↻ after the label of an `on_change = "restart"` param draws as a box, since egui's built-in fonts lack the glyph (`crates/mvs-app/src/inspector.rs`, `script-runtime.md` → Live edits while paused). The user would rather mark it with a different label color or italics, keeping the tooltip (2026-11-29).
- Video layers: rotated sources (phone videos) show unrotated (`-noautorotate`). Video frames have no mipmaps, so a source shown much smaller than its size can alias.
- Script text: `load_font(family, {weight = …})` with a weight the installed family doesn't have can draw in Inter instead of the family's nearest weight (seen on Windows, 2026-11-11; cause not yet found). Fine for the MVP.

## Open questions

- What a "unit" should be (raised by the user, 2026-11-29, "a deeper discussion to be had"): today 1 unit is 1 px at 1080p on the short side. In shaders the user thinks of the canvas as 1 wide (`uv_to_units(uv) / 1920`), so `uv_to_canvas` was added for now.
- Minimum supported window width (raised by the user, 2026-11-28): the transport row is close to full, and in a window under about 1280 px wide its controls start to overflow. The user works at 1920 px.
- The preview doesn't set the watchdog's count hook, because it measured 65 % slower on compiled loops (`script-runtime.md` → Workers, 2026-11-10). That was measured while the JIT was in fact off. With it on, pixel-mode loops ran at about the same speed with and without the hook (2026-11-12). Worth measuring again before deciding whether the preview should use it, so a hung interpreted loop could stop.
