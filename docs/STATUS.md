# Status

_Last updated: 2026-11-28_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- The shared dialogs on Windows (2026-11-28): Settings, export, progress and result dialogs centered with the same title bar, and the X and Escape behaving per `DESIGN.md` → Dialogs. The sidebar no longer snaps after a narrow drag.
- App settings on Windows (2026-11-28): `%APPDATA%/mvs/settings.json` is written, and the panel width and split, loop scrub, ffmpeg path and proxy cap come back after a restart. Browse… for `ffmpeg.exe`, then export and a video layer with that path. With a wrong path, a video layer and Video… show the "set its path in Settings…" message, and setting it right recovers the layer.
- Images in scripts on Windows: a script's `load_image` file saved in an editor reloads the layer (the folder watch and event paths were only exercised on Linux, in tests without a watcher).
- Video layers on Windows with the example capture (1080p HEVC, about 60 fps, variable frame rate): Video… and Replace… through the file dialog, hardware decoding, proxy time and size, smooth scrubbing once the proxy is ready, playback, and export matching the paused preview. Under Xvfb only the parts listed in `video-layer.md` → Implementation notes were checked.

## In progress

- Nothing.

## Next up

1. `docs`: document the implemented features in README.md, with keyboard shortcuts and command-line arguments (the last Phase 1 item in ROADMAP).

## Known issues

- The layer list at a narrow sidebar width: a row's buttons are placed from the right, so when the row doesn't fit, its name and `hide` overlap at the left edge, where sideways scrolling can't reach (seen under Xvfb at 200 px, 2026-11-28).
- Video layers: rotated sources (phone videos) show unrotated (`-noautorotate`). Video frames have no mipmaps, so a source shown much smaller than its size can alias.
- Script text: `load_font(family, {weight = …})` with a weight the installed family doesn't have can draw in Inter instead of the family's nearest weight (seen on Windows, 2026-11-11; cause not yet found). Fine for the MVP.

## Open questions

- Minimum supported window width (raised by the user, 2026-11-28): the transport row is close to full, and in a window under about 1280 px wide its controls start to overflow. The user works at 1920 px.
- Pixel font sizing (raised by the user, 2026-11-12; to design later): Quanta Strike Mono's size rule (`script-drawing.md` → Text and images) doesn't grow at every step. Sizes between strikes draw at the strike below (6 and 8 are identical), a doubled strike can look smaller than a larger strike (24, the 12 doubled, against 20), and from about 22 up it looks worse than Inter. The goal: each integer size slightly larger than, and distinct from, the one before. Inter and Quanta Strike cover the MVP meanwhile.
- The preview doesn't set the watchdog's count hook, because it measured 65 % slower on compiled loops (`script-runtime.md` → Workers, 2026-11-10). That was measured while the JIT was in fact off. With it on, pixel-mode loops ran at about the same speed with and without the hook (2026-11-12). Worth measuring again before deciding whether the preview should use it, so a hung interpreted loop could stop.
