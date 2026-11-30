# Status

_Last updated: 2026-11-30_

## Done

Phase 0 and the checked Phase 1 items in `ROADMAP.md`. How each is built, and what was checked, is in its spec's Implementation notes (`docs/features/`); the guardrails' state is in `docs/dev/GUARDRAILS.md`.

## Not yet checked

- The macOS release (`build/macos-release`, 2026-11-30): the release workflow's macOS job and `cargo xtask dist` making `mvs.app` only ran in CI, not on a Mac. To try: download the zip from a release (or a "Run workflow" run's artifacts), unzip, open `mvs.app` from the Finder (Privacy & Security → Open Anyway the first time), and check that it finds Homebrew's ffmpeg with Settings' ffmpeg path empty, and that a video layer and an export work.
- Project settings, stage 1 (`ui/project-settings`, 2026-11-30): checked under Xvfb, not yet on Windows. To try: click **Project settings** at the bottom of the layer list. Drag head padding with a layer placed on a bar (the layer stays on its bar, and one Ctrl+Z undoes the drag). Pick the vertical size preset, change fps with a stateful script in the project (it restarts once the edit ends), and drag a crossover (analysis reruns once, on release). The top bar no longer shows the project path; it's in the view's info block.

## In progress

- Nothing.

## Next up

- The first release, `v0.1.1` (2026-11-30): `v0.1.0`'s run built only Windows, since the macOS job came after its tag, so its draft is to be deleted and the tag left unreleased. Tag `main` as `v0.1.1` and push the tag (`WORKFLOW.md` → Releases); the macOS job then runs from a tag for the first time. Edit the draft's notes and publish it, point the README's Getting started at the releases, delete the leftover remote branches, and make the repository public.

- The rest of the user shader items in `ROADMAP.md` (designed 2026-11-29, `filter-layers.md` → User shaders): device-loss recovery, which also updates `SHADERS.md` → GPU hangs (it says a lost device needs a restart today). Then Phase 3.

- Project settings stage 2, Audio Replace… (`project-settings.md`).

## Known issues

- Inspector number fields apply a typed value on every keystroke (egui's default), so typing `150` into a field makes three undo steps and passes through 1 and 15. The Project view's fields apply on commit instead (`project-settings.md` → Implementation notes); the inspector could do the same (found 2026-11-30).
- Top bar: in a narrow window, the preview controls at the right end (stats, preview scale, preview size, Settings…) draw over the buttons at the left (Open…, Export…, Export frame…). The user would rather the left buttons win and the right-hand controls give way (2026-11-30). Less pressing since the project's file name left the top bar (the user, 2026-11-30). Related: Open questions → minimum window width.
- Video layers: rotated sources (phone videos) show unrotated (`-noautorotate`). Video frames have no mipmaps, so a source shown much smaller than its size can alias.
- Script text: `load_font(family, {weight = …})` with a weight the installed family doesn't have can draw in Inter instead of the family's nearest weight (seen on Windows, 2026-11-11; cause not yet found). Fine for the MVP.

## Open questions


- What a "unit" should be (raised by the user, 2026-11-29, "a deeper discussion to be had"): today 1 unit is 1 px at 1080p on the short side. In shaders the user thinks of the canvas as 1 wide (`uv_to_units(uv) / 1920`), so `uv_to_canvas` was added for now.
- Minimum supported window width (raised by the user, 2026-11-28): the transport row is close to full, and in a window under about 1280 px wide its controls start to overflow. The user works at 1920 px.
- The preview doesn't set the watchdog's count hook, because it measured 65 % slower on compiled loops (`script-runtime.md` → Workers, 2026-11-10). That was measured while the JIT was in fact off. With it on, pixel-mode loops ran at about the same speed with and without the hook (2026-11-12). Worth measuring again before deciding whether the preview should use it, so a hung interpreted loop could stop.
