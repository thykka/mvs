# Status

_Last updated: 2026-11-30_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- Project settings, stage 1 (`ui/project-settings`, 2026-11-30): checked under Xvfb, not yet on Windows. To try: click **Project settings** at the bottom of the layer list. Drag head padding with a layer placed on a bar (the layer stays on its bar, and one Ctrl+Z undoes the drag). Pick the vertical size preset, change fps with a stateful script in the project (it restarts once the edit ends), and drag a crossover (analysis reruns once, on release). The top bar no longer shows the project path; it's in the view's info block.

- Three small Future ideas (`ui/small-ideas`, 2026-11-30): unit and render tests pass and the preview size was checked under Xvfb; nothing yet on Windows. To try:
  - **Reverse saw:** a `mod` → LFO → shape `reverse saw` falls from 1 to 0 each period.
  - **Preview size** (top bar, left of Settings…): 1:1 shows the 1080p output pixel for pixel and scrolls (wheel, scrollbars, drag); ½ fits at half size; the choice is kept across restarts. Worth a look at 150 % display scaling, where 1:1 should still be one output pixel per screen pixel.
  - **Export frame…** (Ctrl+Shift+E): with a stateful script, export a frame well into the song and compare it with the same frame of an exported video. The save dialog's suggested name and folder weren't seen under Xvfb.
- Declared params through one path (`filters/declared-params`, on top of `filters/user-shader-files`): checked under Xvfb, not yet on Windows. To try: in a project with a script, a built-in filter, a user filter and a shader layer, open a modulated param's mod editor on each (the "now" row shows a value), change an unkeyed param (reset enables), and expand each layer's key rows in the strip (they follow the declaration order). Two small changes to check: a manifest integer with a `step` drags one step per pixel, like a script's, and a script's keyed rows follow its `params` order instead of names.
- User shader files in the app (`filters/user-shader-files`): checked under Xvfb, not yet on Windows. To try: put `docs/scripting/examples/plasma.wgsl` and `spectrum_warp.wgsl` next to a project, add them with Add… → Shader… and Add… → Filter ▸ From file…, then edit and save one with a mistake (the error and its line show; the last good version keeps running) and fix it.

## In progress

- Nothing.

## Next up

- The rest of the user shader items in `ROADMAP.md` (designed 2026-11-29, `filter-layers.md` → User shaders): device-loss recovery, which also updates `SHADERS.md` → GPU hangs (it says a lost device needs a restart today). Then Phase 3.

- Project settings stage 2, Audio Replace… (`project-settings.md`).

## Known issues

- Inspector number fields apply a typed value on every keystroke (egui's default), so typing `150` into a field makes three undo steps and passes through 1 and 15. The Project view's fields apply on commit instead (`project-settings.md` → Implementation notes); the inspector could do the same (found 2026-11-30).

- Top bar: in a narrow window, the preview controls at the right end (stats, preview scale, preview size, Settings…) draw over the buttons at the left (Open…, Export…, Export frame…). The user would rather the left buttons win and the right-hand controls give way (2026-11-30). Related: Open questions → minimum window width.
- Script params: the ↻ after the label of an `on_change = "restart"` param draws as a box, since egui's built-in fonts lack the glyph (`crates/mvs-app/src/inspector.rs`, `script-runtime.md` → Live edits while paused). The user would rather mark it with a different label color or italics, keeping the tooltip (2026-11-29).
- Video layers: rotated sources (phone videos) show unrotated (`-noautorotate`). Video frames have no mipmaps, so a source shown much smaller than its size can alias.
- Script text: `load_font(family, {weight = …})` with a weight the installed family doesn't have can draw in Inter instead of the family's nearest weight (seen on Windows, 2026-11-11; cause not yet found). Fine for the MVP.

## Open questions


- What a "unit" should be (raised by the user, 2026-11-29, "a deeper discussion to be had"): today 1 unit is 1 px at 1080p on the short side. In shaders the user thinks of the canvas as 1 wide (`uv_to_units(uv) / 1920`), so `uv_to_canvas` was added for now.
- Minimum supported window width (raised by the user, 2026-11-28): the transport row is close to full, and in a window under about 1280 px wide its controls start to overflow. The user works at 1920 px.
- The preview doesn't set the watchdog's count hook, because it measured 65 % slower on compiled loops (`script-runtime.md` → Workers, 2026-11-10). That was measured while the JIT was in fact off. With it on, pixel-mode loops ran at about the same speed with and without the hook (2026-11-12). Worth measuring again before deciding whether the preview should use it, so a hung interpreted loop could stop.
