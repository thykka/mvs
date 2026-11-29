# Status

_Last updated: 2026-11-29_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- Declared params through one path (`filters/declared-params`, on top of `filters/user-shader-files`): checked under Xvfb, not yet on Windows. To try: in a project with a script, a built-in filter, a user filter and a shader layer, open a modulated param's mod editor on each (the "now" row shows a value), change an unkeyed param (reset enables), and expand each layer's key rows in the strip (they follow the declaration order). Two small changes to check: a manifest integer with a `step` drags one step per pixel, like a script's, and a script's keyed rows follow its `params` order instead of names.
- User shader files in the app (`filters/user-shader-files`): checked under Xvfb, not yet on Windows. To try: put `docs/scripting/examples/plasma.wgsl` and `spectrum_warp.wgsl` next to a project, add them with Add… → Shader… and Add… → Filter ▸ From file…, then edit and save one with a mistake (the error and its line show; the last good version keeps running) and fix it.

## In progress

- Nothing.

## Next up

- The rest of the user shader items in `ROADMAP.md` (designed 2026-11-29, `filter-layers.md` → User shaders): device-loss recovery, then `SHADERS.md` (the two examples exist already, in `docs/scripting/examples/`). Then Phase 3.

## Known issues

- Script params: the ↻ after the label of an `on_change = "restart"` param draws as a box, since egui's built-in fonts lack the glyph (`crates/mvs-app/src/inspector.rs`, `script-runtime.md` → Live edits while paused). The user would rather mark it with a different label color or italics, keeping the tooltip (2026-11-29).
- Video layers: rotated sources (phone videos) show unrotated (`-noautorotate`). Video frames have no mipmaps, so a source shown much smaller than its size can alias.
- Script text: `load_font(family, {weight = …})` with a weight the installed family doesn't have can draw in Inter instead of the family's nearest weight (seen on Windows, 2026-11-11; cause not yet found). Fine for the MVP.

## Open questions

- Code and spec disagree, from the Phase 2 review (2026-11-29), each awaiting the user's call on which is right:
  - A shader layer's `input.size` is its texture's size (`filter/gpu.rs`), where `filter-layers.md` → User shaders says "the canvas's".
  - A `"layer"` filter at the bottom of the stack is dropped (`frame.rs` `steps`), where `filter-layers.md` → Scope says it "gets an empty, transparent input". User filters can draw without their input, so the notes' reason no longer holds.
  - The declared-params work changed more than `declared-params.md` → Behavior allows: script key rows in declaration order, no implied `step = 1` for manifest integers, one step per pixel when dragging a manifest integer, and a script number's decimals following a fine step.
  - `filter-layers.md` no longer says choices aren't keyable; whether that changed in the code isn't checked.

- What a "unit" should be (raised by the user, 2026-11-29, "a deeper discussion to be had"): today 1 unit is 1 px at 1080p on the short side. In shaders the user thinks of the canvas as 1 wide (`uv_to_units(uv) / 1920`), so `uv_to_canvas` was added for now.
- Minimum supported window width (raised by the user, 2026-11-28): the transport row is close to full, and in a window under about 1280 px wide its controls start to overflow. The user works at 1920 px.
- The preview doesn't set the watchdog's count hook, because it measured 65 % slower on compiled loops (`script-runtime.md` → Workers, 2026-11-10). That was measured while the JIT was in fact off. With it on, pixel-mode loops ran at about the same speed with and without the hook (2026-11-12). Worth measuring again before deciding whether the preview should use it, so a hung interpreted loop could stop.
