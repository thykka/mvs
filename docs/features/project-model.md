# Project model, time and undo

_Roadmap: Phase 1 / `project` (model, `.mvs.json`, undo), plus `timeline` (duration, tempo, beat math)_

## Goal

One plain-data project model that all other features read, saved as human-readable JSON. All changes go through commands, so undo/redo works everywhere from day one. Time and tempo are defined once here, and everything else uses these definitions.

## Behavior

### Time

- **Project time** `t` is in seconds, as `f64`. `t = 0` is the start of the head padding.
- **Audio time** is `t - padding.head`. The audio plays on audio time `[0, audio_len)`.
- **Project duration** is `padding.head + audio_len + padding.tail`.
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
  "version": 1,
  "output": { "width": 1920, "height": 1080, "fps": 30, "linear_blending": true },
  "audio": { "path": "audio/track.flac" },
  "padding": { "head": 0.0, "tail": 0.0 },
  "tempo": { "bpm": 120.0, "first_beat": 0.0, "beats_per_bar": 4 },
  "export": { "encoder": "nvenc" },
  "layers": [
    {
      "id": 1,
      "name": "Background",
      "enabled": true,
      "seed": 2895234,
      "timing": { "in": 0.0, "out": null, "fade_in": 0.0, "fade_out": 0.0 },
      "compositing": {
        "opacity": 1.0, "blend": "normal",
        "transform": { "x": 0.0, "y": 0.0, "scale": 1.0, "rotation": 0.0, "anchor_x": 0.5, "anchor_y": 0.5 }
      },
      "effects": [],
      "modulation": {},
      "content": { "type": "image", "path": "img/bg.png", "fit": "blur_extend", "blur": 40.0, "dim": 0.6 }
    }
  ]
}
```

- **Layer order** is array order, bottom to top.
- **Layer IDs** are a per-project counter. They're never reused, and commands and modulation refer to layers by ID.
- **`seed`** is chosen randomly when the layer is created, then stored. All of the layer's randomness derives from it, so determinism holds after save and load.
- **Parameter paths** are strings such as `compositing.opacity`, `content.blur` or `content.params.count`. Modulation and commands use them to name a parameter.
- **Media paths** are stored relative to the project file's folder, always with `/`. Absolute paths are accepted on load but rewritten to relative paths on save when possible.
- **Missing media doesn't stop loading.** The layer renders a placeholder and the UI shows a warning.
- **Versioning:**
  - A newer `version` than the app knows is refused with a clear message.
  - Older versions load through a chain of migration functions, `v1→v2→…`.
  - Unknown fields are an error, not silently dropped, so data is never lost without notice.

### Commands and undo

- The project changes only through `Project::apply(Command)`, which returns the inverse command. The history is a pair of stacks, undo and redo.
- **Command set (MVP):**
  - `SetParam { layer, path, value }`
  - `AddLayer { index, layer }` and `RemoveLayer { id }`
  - `MoveLayer { id, to_index }`
  - `SetTiming { id, timing }`
  - `SetModulation { layer, path, Option<Modulator> }`
  - `SetProjectSetting { path, value }`
  - `Batch(Vec<Command>)`
- **Coalescing:** the UI marks a gesture's start and end, for example a slider drag. All commands inside one gesture become a single undo step.
- **Only project data is undoable.** Selection, playhead, preview scale and panel layout aren't.
- A new command clears the redo stack. History is capped at 1000 steps.
- The **dirty flag** is set by any command and cleared on save. The title bar shows `*`, and closing with unsaved changes asks first.

### App settings (not part of the project)

`%APPDATA%/mvs/settings.json` holds:
- the ffmpeg path
- the script library folder
- recent projects
- window layout

## Acceptance criteria

- Save → load → save produces byte-identical JSON.
- Every UI edit can be undone and redone, and a slider drag is one undo step.
- Changing fps from 30 to 60 keeps all layer timings in seconds.
- Moving the project folder to another drive still finds all media.
- Opening a file from a newer version shows an error and changes nothing.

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

## Open decisions

The recommended choice is applied in this spec.

1. **Autosave:** none in the MVP. Instead, when the project is dirty, a recovery copy `<name>.mvs.json.autosave` is written every 2 minutes and offered on the next open if it's newer than the project. *Alternative:* real autosave, or nothing at all.
2. **Unknown fields on load:** an error, which is strict. *Alternative:* ignore them with a warning.
