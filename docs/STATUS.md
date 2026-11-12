# Status

_Last updated: 2026-11-12_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- The Lua API reference, `docs/scripting/API.md` (gathered 2026-11-12): the user's review and edits.
- Images in scripts on Windows: a script's `load_image` file saved in an editor reloads the layer (the folder watch and event paths were only exercised on Linux, in tests without a watcher).
- Pixel mode on the target PC: a 480×270 particle and feedback sketch at 60 fps. Tried on Windows and Mac by the user (2026-11-12): drawing, `pget`/`peek`/`poke` and existing scripts work.
- Pixel mode's default font (Quanta Strike Mono at 10) and the strike choice by size, on Windows.

## In progress

- Nothing.

## Next up

1. MVP implementation in ROADMAP order. Next is copy and paste in the UI. The script library, LuaLS definitions and example scripts moved out of the MVP (2026-11-12).
2. Parts of `project-model.md` that belong to the app shell (`ui`): app settings in `%APPDATA%/mvs/settings.json` (including the ffmpeg path, which export reads from PATH until then, the layer panel's width and split, and the loop scrub toggle and length) and the unsaved-changes prompt on close (also before Open replaces a dirty project). The `*` in the title is done.

## Known issues

- Script text: `load_font(family, {weight = …})` with a weight the installed family doesn't have can draw in Inter instead of the family's nearest weight (seen on Windows, 2026-11-11; cause not yet found). Fine for the MVP.
- Script runtime: the preview waits for every script each tick, so a slow script slows the UI (`script-runtime.md` → Implementation notes, Workers). Fine for the MVP unless it shows in practice.

## Open questions

- Pixel font sizing (raised by the user, 2026-11-12; to design later): Quanta Strike Mono's size rule (`script-drawing.md` → Text and images) doesn't grow at every step. Sizes between strikes draw at the strike below (6 and 8 are identical), a doubled strike can look smaller than a larger strike (24, the 12 doubled, against 20), and from about 22 up it looks worse than Inter. The goal: each integer size slightly larger than, and distinct from, the one before. Inter and Quanta Strike cover the MVP meanwhile.
- The preview doesn't set the watchdog's count hook, because it measured 65 % slower on compiled loops (`script-runtime.md` → Workers, 2026-11-10). That was measured while the JIT was in fact off. With it on, pixel-mode loops ran at about the same speed with and without the hook (2026-11-12). Worth measuring again before deciding whether the preview should use it, so a hung interpreted loop could stop.
