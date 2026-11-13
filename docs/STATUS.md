# Status

_Last updated: 2026-11-13_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- Keying in the inspector, in the running app: only its key-list logic is unit-tested (there are no UI tests). To try: on a text layer, click the diamond next to **mod** on Rotation, move the playhead, drag the field, and check the ◀ ▶ buttons, the ease row and that each drag is one undo step. Also the color picker and a checkbox, and a modulator's amount.

- Images in scripts on Windows: a script's `load_image` file saved in an editor reloads the layer (the folder watch and event paths were only exercised on Linux, in tests without a watcher).

## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order. Next is keyframes (`features/keyframes.md`): the core and the inspector's keying are done, so next is keyed rate, then the strip's key rows and key editing. One open decision: whether dragging key values in the strip is needed before a graph editor, settled while building the last item.
2. Parts of `project-model.md` that belong to the app shell (`ui`): app settings in `%APPDATA%/mvs/settings.json` (including the ffmpeg path, which export reads from PATH until then, the layer panel's width and split, and the loop scrub toggle and length) and the unsaved-changes prompt on close (also before Open replaces a dirty project).

## Known issues

- Script text: `load_font(family, {weight = …})` with a weight the installed family doesn't have can draw in Inter instead of the family's nearest weight (seen on Windows, 2026-11-11; cause not yet found). Fine for the MVP.

## Open questions

- Pixel font sizing (raised by the user, 2026-11-12; to design later): Quanta Strike Mono's size rule (`script-drawing.md` → Text and images) doesn't grow at every step. Sizes between strikes draw at the strike below (6 and 8 are identical), a doubled strike can look smaller than a larger strike (24, the 12 doubled, against 20), and from about 22 up it looks worse than Inter. The goal: each integer size slightly larger than, and distinct from, the one before. Inter and Quanta Strike cover the MVP meanwhile.
- The preview doesn't set the watchdog's count hook, because it measured 65 % slower on compiled loops (`script-runtime.md` → Workers, 2026-11-10). That was measured while the JIT was in fact off. With it on, pixel-mode loops ran at about the same speed with and without the hook (2026-11-12). Worth measuring again before deciding whether the preview should use it, so a hung interpreted loop could stop.
