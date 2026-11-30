# Project model, time and undo

_Roadmap: Phase 1 / `project` (model, `.mvs.json`, undo), plus `timeline` (duration, tempo, beat math)_

## Goal

One plain-data project model that all other features read, saved as human-readable JSON. All changes go through commands, so undo/redo works everywhere from day one. Time and tempo are defined once here, and everything else uses these definitions.

## Behavior

### Time

- **Project time** `t` is in seconds, as `f64`. `t = 0` is the start of the head padding.
- **Audio time** is `t - padding.head`. The audio plays on audio time `[0, audio_len)`.
- **Project duration** is `padding.head + audio_len + padding.tail`.
- **Changing head padding** moves the song in project time. The beat grid and keyframes follow it on their own (`first_beat` is in audio time, keys are in beats); layer `in`/`out` are in project time, so the Project view shifts them in the same undo step (`project-settings.md` → Sections).
- **Frames:** frame `n` has time `t_n = n / fps`. There are `ceil(duration * fps)` frames. Rendering only ever samples time at `t_n`.
- **Stored times are seconds, not frames,** so changing fps keeps every timing.
- **Layer visibility:** a layer is visible on frame `n` if `in <= t_n < out`.
- **"Whole track":** `in = 0` and `out = null`, where `null` means the project end.
- **Fade factor:** `min(1, (t - in) / fade_in, (out - t) / fade_out)`, clamped to `[0, 1]`. A fade of 0 means no fade.

### Tempo

- `tempo = { bpm, first_beat, beats_per_bar }`.
  - `first_beat` is in audio time (seconds).
  - `beats_per_bar` defaults to 4 and has no UI in the MVP.
- `beat(t) = (t_audio - first_beat) * bpm / 60`. It's fractional, and negative before the first beat.
- `bar(t) = beat(t) / beats_per_bar`.
- Phases are the fractional parts of these.
- The tempo lives in its own struct behind a `Tempo` API (`beat_at`, `time_at_beat`), so it can become a tempo map later without touching callers.

### File format (`.mvs.json`)

```json
{
  "format": "mvs-project",
  "version": 2,
  "output": { "width": 1920, "height": 1080, "fps": 30, "linear_blending": true },
  "audio": { "path": "audio/track.flac" },
  "padding": { "head": 0.0, "tail": 0.0 },
  "tempo": { "bpm": 120.0, "first_beat": 0.0, "beats_per_bar": 4 },
  "analysis": { "bass_mid_hz": 250.0, "mid_treble_hz": 4000.0 },
  "export": { "encoder": "nvenc", "quality": "high" },
  "next_layer_id": 2,
  "layers": [
    {
      "id": 1,
      "name": "Background",
      "enabled": true,
      "seed": 2895234,
      "timing": { "in": 0.0, "out": null, "fade_in": 0.0, "fade_out": 0.0 },
      "compositing": {
        "opacity": 1.0, "blend": "normal", "clip": true,
        "transform": { "x": 0.0, "y": 0.0, "scale_x": 1.0, "scale_y": 1.0, "scale_linked": true, "rotation": 0.0, "anchor_x": 0.5, "anchor_y": 0.5 }
      },
      "effects": [],
      "modulation": {},
      "content": { "type": "image", "path": "img/bg.png", "fit": "blur_extend", "blur": 40.0, "dim": 0.6 }
    }
  ]
}
```

- **Layer order** is array order, bottom to top.
- **Scale** is per axis. While `scale_linked` is on, Y follows X, including X's modulation, and the stored `scale_y` (and any modulator on it) is ignored. The inspector's link toggle also sets `scale_y` to `scale_x`, in the same undo step, so unlinking doesn't make the layer jump.
- **Layer IDs** are a per-project counter. They're never reused, and commands and modulation refer to layers by ID.
  - The counter is saved as `next_layer_id`, so IDs stay unique across save and load. A file without it starts the counter above its highest ID.
  - Allocating an ID (`Project::alloc_layer_id`) isn't a command and isn't undone, which is what keeps undo from handing an ID out twice. `AddLayer` only accepts an allocated, unused ID.
- **`seed`** is chosen randomly when the layer is created, then stored. All of the layer's randomness derives from it, so determinism holds after save and load.
- **Parameter paths** are strings such as `compositing.opacity`, `content.blur` or `content.params.count`. Modulation and commands use them to name a parameter.
- **Media paths** are stored relative to the project file's folder, always with `/`. Absolute paths are accepted on load but rewritten to relative paths on save when possible.
  - "Save as" to another folder rebases relative paths onto the new folder (falling back to absolute paths across drives).
  - If saving rewrote any path, the undo history is cleared, because its commands hold the old paths.
- **Missing media doesn't stop loading.** The layer renders a placeholder and the UI shows a warning.
- **Versioning:**
  - A newer `version` than the app knows is refused with a clear message.
  - Older versions load through a chain of migration functions, `v1→v2→…`.
  - v2 split the transform's `scale` into linked `scale_x` and `scale_y`; a modulator on `compositing.transform.scale` moves to `scale_x`.
  - v3 drops each layer's `effects` array, an always-empty placeholder; filters are layers instead (`filter-layers.md`).
  - v4 adds user shaders: a filter's `source` and the `"shader"` content type (`filter-layers.md` → User shaders). A v3 file needs no change; the bump keeps older builds from loading a file whose user shaders they'd drop.
  - Unknown fields produce a **warning** that lists them, and the project still loads. The warning says that saving will drop those fields.

### Commands and undo

- The project changes only through `Project::apply(Command)`, which returns the inverse command. The history is a pair of stacks, undo and redo.
- **Command set (MVP):**
  - `SetParam { layer, path, value }`
  - `AddLayer { index, layer }` and `RemoveLayer { id }`
  - `MoveLayer { id, to_index }`
  - `SetTiming { id, timing }`
  - `SetModulation { layer, path, Option<Modulator> }`
  - `SetKeyframes { layer, path, Option<Vec<Key>> }`, and its inverse `RestoreKeyframes` (`keyframes.md`)
  - `SetProjectSetting { path, value }`
  - `Batch(Vec<Command>)`, all or nothing: if one command fails, the earlier ones are rolled back.
- **A command that fails changes nothing** and returns an error. `SetParam` only sets paths that exist, and the result must still be a valid layer. Under `content.params` it may add a missing entry, and `null` removes one (back to the script's default). Timing, modulation and keyframes have their own commands, and `SetProjectSetting` can't touch `layers` or `next_layer_id`.
- **Coalescing:** the UI marks a gesture's start and end, for example a slider drag. All commands inside one gesture become a single undo step.
- **Only project data is undoable.** Selection, playhead, preview scale and panel layout aren't.
- A new command clears the redo stack. History is capped at 1000 steps.
- The **dirty flag** is set by any command and cleared on save. The title bar shows `*`, and closing with unsaved changes asks first.

### App settings (not part of the project)

`%APPDATA%/mvs/settings.json` holds:
- the ffmpeg path
- the proxy cache cap (`video-layer.md` → Proxies)
- the layer panel's width and split
- the loop scrub toggle and length

Decided with the user on 2026-11-28:
- **Later, not in the MVP:** recent projects, and window layout (what it would hold isn't defined yet).
- **Out with the script library** (moved out of the MVP on 2026-11-12): the script library folder.
- **The ffmpeg path is set in a Settings window.** The export window alone wouldn't do, since video layers in the preview also probe, decode and make proxies with ffmpeg. App settings stay out of the inspector's planned Project view, so they don't mix with settings that save with the project (`project-settings.md`). One window for a single field is a lot, but more settings will get fields there later.

The file is written when a setting changes (not during a drag) and on exit. It goes to a temporary file first, so a failed write leaves the old one whole. A missing file gives the defaults. An unreadable one gives the defaults and a message. Unknown fields are ignored, missing ones take their defaults, and hand-edited values out of range are brought back in range.

#### Settings window

- **Opens from a Settings… button at the right end of the top bar.** The file path label stops before it. The button is there whether or not a song is loaded.
- **Modal and centered**, with the shared dialog title bar (`DESIGN.md` → Dialogs): "Settings", and a × that closes it, as Escape does. Changed from a movable window after the user tried it (2026-11-28), to match the export dialog.
- **Sections by topic**, so later settings each get their own:
  - **ffmpeg:** a path field, Browse… (a file dialog, `.exe` only on Windows) and Use PATH.
    - A blank field means `ffmpeg` on PATH. The hint text says so.
    - Surrounding quotes are dropped, so a path from Explorer's "Copy as path" pastes as is.
    - A typed path applies on Enter or when the field loses focus.
    - A status line says "Looking for ffmpeg…", "Found <path>" (with whether NVENC is available), or "Not found", with the error and the `winget install ffmpeg` hint.
    - ffprobe is looked for next to ffmpeg.
    - A change runs the detection again and makes video layers probe their files again, so files that failed for want of ffmpeg recover.
  - **Video proxies:**
    - The cap in GB (1–1000, default 20). A lower cap applies the next time a proxy is made, as the cap always has.
    - What the cache uses now, read when the window opens and after a clear.
    - **Clear proxy cache:** removes every proxy the open project doesn't use. The ones it uses are being read, and would only be made again at once. The size readout updates after it.
- **No fields for** the panel width and split (set by dragging) or the loop scrub toggle and length (in the transport row). The user decided against repeating loop scrub in the window (2026-11-28): two places for one setting would mostly confuse.
- **Messages about a missing ffmpeg** (the export dialog, Video…) say to set its path in Settings….

### Unsaved changes

With the dirty flag set, closing the window and Open (the button and Ctrl+O) first ask: **Save**, **Don't save** or **Cancel**. Open asks before its file dialog. If Save fails (for a new project, `<audio name>.mvs.json` already exists), nothing closes or opens and the message says why.

## Implementation notes

Built in `crates/mvs-core`:
- `project` holds the model; `project::file` saves and loads with versioning, migrations, unknown-field and missing-media warnings; `media_path` relativizes paths, with Windows drive and UNC handling.
- `project::command` applies commands and returns inverses; `project::history` has the `Document` with undo/redo, gesture coalescing, the 1000-step cap and the dirty flag.
- `time` has the frame, visibility and fade math; `tempo` the `Tempo` API.
- The fixtures are `crates/mvs-core/tests/fixtures/project_v<N>.mvs.json`; v2 is the current one, which the Tier 1 tests use as their sample project.

The unsaved-changes prompt is in `crates/mvs-app` (2026-11-28):
- `unsaved::UnsavedPrompt` holds what waits on the prompt (Close or Open) and shows it as an egui `Modal`. Escape or a click outside counts as Cancel.
- A close request with the dirty flag set is held with `ViewportCommand::CancelClose`. Once the answer allows it, the app sends `ViewportCommand::Close`, and a flag lets that request through.
- Save calls the app's own save, then goes ahead only if the project is clean afterwards.
- Shortcuts are off while the prompt is open.
- Unit tests cover the decisions. The user checked the prompt on Windows (2026-11-28).

App settings and the Settings window are in `crates/mvs-app` (2026-11-28):
- `settings` loads and saves `Settings` with serde (`#[serde(default)]`, so missing fields take their defaults). On Linux the file is under `XDG_CONFIG_HOME`, or `~/.config`. Unit tests cover a missing, partial and broken file, a round trip, and bringing values back in range.
- `settings_ui::SettingsWindow` draws the dialog and returns actions for the app to apply. `dialog::show` is the shared dialog: a `Modal` with a fixed width, so the right-aligned close button can't stretch it, and Escape consumed only when `Escape::Closes`.
- The app saves when the settings differ from the last write and no pointer button is down, and once more in `on_exit`.
- The panel sizes are read back from each panel's rect after it's drawn, and passed in as `default_size` at start. egui stores a panel's drawn size, not the size it was given, so the sidebar's contents fill its width and the list fills its height. Without that, a project with no layers shrank the panel to 200 px on its first frame, and a short list shrank the split, and both were saved. It was also the cause of the snap on release: contents wider than the dragged size widened the panel. Now the inspector and the list scroll both ways instead.
- `ExportUi::new` and `redetect` take the ffmpeg path. `VideoFiles::set_ffmpeg` drops every source and clip when the path changes, so they're probed again with the new one. `set_proxy_cap` replaces the old 20 GB constant, and `clear_cache` is `cache::enforce` with a cap of 0.
- Checked under Xvfb (2026-11-28), with scratch config and cache folders:
  - the button at the right end of the top bar, with no song loaded
  - the window opening
  - a wrong typed path showing "Not found" and being saved
  - Use PATH finding ffmpeg again
  - the cap set to 50 GB and saved
  - 0.5 GB of dummy proxies showing as in use, and Clear removing them
  - with the dialog helper, the Settings, export, progress and result dialogs all centered with the same title bar. Escape closes Settings. The result's X closes it, and the progress dialog's X cancels the export and deletes the partial file.
  - a fresh start with no layers keeping 360 px, and a one-layer list keeping 240 px
  - a drag below the contents' width staying at 200 px mid-drag and after release, with the inspector's fields cut at the edge
- Checked by the user on Windows (2026-11-28): settings kept across restarts, the ffmpeg path and proxy cap, the dialogs, and the sidebar.

## Acceptance criteria

- Save → load → save produces byte-identical JSON.
- Every UI edit can be undone and redone, and a slider drag is one undo step.
- Changing fps from 30 to 60 keeps all layer timings in seconds.
- Moving the project folder to another drive still finds all media.
- Opening a file from a newer version shows an error and changes nothing.
- A file with an unknown field opens with a warning that names the field.

## Guardrails and tests

Implement these before the feature code:
- **#7 Undo round-trip:** a property test applies N random commands, then undoes all of them, and checks the project equals the original. It also checks that redoing everything equals the state before undo. Capped at 200 cases.
- **#8 Project round-trip:** save → load → save gives equal output, and the schema version is present.
- **New #15, old-version fixtures:** `crates/mvs-core/tests/fixtures/project_v<N>.mvs.json` is committed for every schema version, and each one must keep loading through the migrations. Adding a version means adding a fixture.
- **Unit tests:**
  - frame time and frame count math
  - the visibility boundaries (`in`, `out`, `null`)
  - the fade factor
  - `beat_at`/`time_at_beat` inverses
  - path relativization, including Windows drive letters and `..`
