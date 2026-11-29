# Status

_Last updated: 2026-11-29_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- Live script param edits while paused (`script-runtime.md` → Live edits while paused, 2026-11-29): tested headless only. To check on Windows: pause on a script layer, type in a text param and drag a number param, and the preview follows; an `on_change = "restart"` param shows ↻ and restarts the layer (in resimulate mode, with the progress bar when paused, at once when playing); a pixel-mode trail script doesn't smear when a param is dragged while paused.

## In progress

- Nothing.

## Next up

- Nothing queued: Phase 1 is done. Pick the next items from `ROADMAP.md`.

## Known issues

- Video layers: rotated sources (phone videos) show unrotated (`-noautorotate`). Video frames have no mipmaps, so a source shown much smaller than its size can alias.
- Script text: `load_font(family, {weight = …})` with a weight the installed family doesn't have can draw in Inter instead of the family's nearest weight (seen on Windows, 2026-11-11; cause not yet found). Fine for the MVP.

## Open questions

- Minimum supported window width (raised by the user, 2026-11-28): the transport row is close to full, and in a window under about 1280 px wide its controls start to overflow. The user works at 1920 px.
- The preview doesn't set the watchdog's count hook, because it measured 65 % slower on compiled loops (`script-runtime.md` → Workers, 2026-11-10). That was measured while the JIT was in fact off. With it on, pixel-mode loops ran at about the same speed with and without the hook (2026-11-12). Worth measuring again before deciding whether the preview should use it, so a hung interpreted loop could stop.
