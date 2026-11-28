# Status

_Last updated: 2026-11-28_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- The unsaved-changes prompt (2026-11-28), on Windows: with unsaved changes, closing the window and Open (button and Ctrl+O) ask Save / Don't save / Cancel. Save on a new project whose `<audio name>.mvs.json` already exists stays open with the message. Without changes, both go ahead without asking.
- Images in scripts on Windows: a script's `load_image` file saved in an editor reloads the layer (the folder watch and event paths were only exercised on Linux, in tests without a watcher).
- Video layers on Windows with the example capture (1080p HEVC, about 60 fps, variable frame rate): Video… and Replace… through the file dialog, hardware decoding, proxy time and size, smooth scrubbing once the proxy is ready, playback, and export matching the paused preview. Under Xvfb only the parts listed in `video-layer.md` → Implementation notes were checked.

## In progress

- Nothing.

## Next up

1. `ui`: app settings in `%APPDATA%/mvs/settings.json`: the ffmpeg path (export and video layers read it from PATH until then), the layer panel's width and split, and the loop scrub toggle and length. Recent projects and window layout wait until after the MVP (`project-model.md` → App settings).
2. `docs`: document the implemented features in README.md, with keyboard shortcuts and command-line arguments (the last Phase 1 item in ROADMAP).

## Known issues

- Video layers: rotated sources (phone videos) show unrotated (`-noautorotate`). Video frames have no mipmaps, so a source shown much smaller than its size can alias.
- Script text: `load_font(family, {weight = …})` with a weight the installed family doesn't have can draw in Inter instead of the family's nearest weight (seen on Windows, 2026-11-11; cause not yet found). Fine for the MVP.

## Open questions

- Where the ffmpeg path is set (2026-11-28): the user suggested the export window, but video layers in the preview use ffmpeg too (`project-model.md` → App settings).
- Pixel font sizing (raised by the user, 2026-11-12; to design later): Quanta Strike Mono's size rule (`script-drawing.md` → Text and images) doesn't grow at every step. Sizes between strikes draw at the strike below (6 and 8 are identical), a doubled strike can look smaller than a larger strike (24, the 12 doubled, against 20), and from about 22 up it looks worse than Inter. The goal: each integer size slightly larger than, and distinct from, the one before. Inter and Quanta Strike cover the MVP meanwhile.
- The preview doesn't set the watchdog's count hook, because it measured 65 % slower on compiled loops (`script-runtime.md` → Workers, 2026-11-10). That was measured while the JIT was in fact off. With it on, pixel-mode loops ran at about the same speed with and without the hook (2026-11-12). Worth measuring again before deciding whether the preview should use it, so a hung interpreted loop could stop.
