# Script runtime

_Roadmap: Phase 1 / `script`: Lua runtime, library and per-project copies, generated LuaLS definitions and API.md_

## Goal

Lua scripts are the main creative tool. They're quick to iterate on (hot reload, clear errors), safe to run (a hang or error never takes down the app), and deterministic. The drawing API is in `script-drawing.md`.

## Behavior

### Script file

A script is a **single `.lua` file** in the MVP, with optional top-level declarations:

```lua
meta = {
  name = "Particles",
  mode = "pixel",                    -- "vector" (default) | "pixel"
  resolution = {480, 270},           -- pixel mode only; default = canvas
  filter = "nearest",                -- pixel mode upscale: "nearest" | "smooth"
  seek = "reset",                    -- "reset" (default) | "resimulate"
}
params = {
  count = {200, min = 1, max = 5000},           -- number; integer if default and step are integers
  speed = {1.5, min = 0, max = 10, step = 0.1},
  color = {"#ff0080", type = "color"},
  trails = {true},                               -- bool
  shape = {"circle", choices = {"circle", "square"}},
}

function init() end        -- state setup
function update(dt) end    -- advance state; no drawing
function draw() end        -- drawing only
```

### Lifecycle

- `init()` runs on the first frame the layer is visible, and on every reset.
- On each visible frame, `update(dt)` runs, then `draw()`. `dt` is always `1/fps`.
- Outside the layer's in/out range, nothing is called and state is kept. Re-entering the range after a seek follows the seek mode.
- **Draw calls inside `update` raise an error**, which keeps re-simulation possible.

### Globals provided to scripts

| Global | Meaning |
|---|---|
| `t` | Layer time in seconds (project time − layer in) |
| `frame` | Frame number since the layer's in point |
| `fps`, `dt` | Project fps, and `1/fps` |
| `W`, `H` | Canvas size in drawing coordinates (`script-drawing.md`) |
| `params` | Read-only table of effective (modulated) parameter values |
| `audio` | `rms`, `bass`, `mid`, `treble`, `spectrum[1..128]`, `waveform[1..1024]`, `spectrum_raw[1..1024]`, `band(lo_hz, hi_hz)` |
| `tempo` | `bpm`, `beat` (fractional), `bar`, `beat_phase`, `bar_phase` |
| `math.random` | Seeded from the layer seed (sandbox, guardrail #4) |

`waveform` and `spectrum_raw` are computed lazily the first time a script reads them in a frame.

### Execution model

- **Each script layer runs on its own worker thread**, which owns its Lua state.
- Each frame, the main thread sends that frame's inputs (time, params, audio, tempo) to every script worker. The workers run in parallel and return a **draw list** (vector mode) or a **pixel buffer** (pixel mode).
- This uses all CPU cores, and keeps a slow script from blocking the UI.
- Results are collected in layer order, so parallelism can't affect output.

### Hot reload

- A file watcher (the `notify` crate) observes each script layer's file. When it's saved:
  1. The new code is compiled. If that fails, the **last good version keeps running** and an error overlay is shown.
  2. Otherwise, the chunk is re-run **in the same Lua state**. Functions are replaced and existing state stays, PICO-8 live-coding style. `init()` is not called again.
  3. If the `params` declaration changed, the inspector updates. Values are kept for parameters with the same name, and new parameters get their defaults.
- A **Reset** button in the inspector calls `init()` again on demand.

### Errors

- A runtime error in `update` or `draw` **freezes the layer**: its last good frame stays on screen with an overlay showing `file:line: message` and a short traceback. The next successful reload clears it.
- In export, any script error aborts the export with the same message.
- `print` output goes to a per-layer log, viewable in the inspector.

### Watchdog

- If a call doesn't return within **2 s in preview** or **10 s in export**, the layer is marked **hung**.
- Its worker thread is abandoned, because a LuaJIT trace can't be interrupted safely. The layer shows "hung, fix the script and save". The next reload starts a fresh worker.
- The abandoned thread keeps burning one core until the app restarts, and the UI says so.

### Seek modes

- **Reset (default):** on seek, `init()` runs at the seek time, so state starts fresh from there.
- **Resimulate:** on seek, `init()` runs at the layer's in point, then `update(dt)` steps every frame up to the target **without drawing**, in chunks, with a progress bar and Cancel. Cancel falls back to reset.

### Library and project copies

- The **library folder** is set in app settings, defaulting to `Documents/mvs/library`.
- Adding a script layer from the library **copies** the file into `<project dir>/scripts/<name>.lua` (with a unique name). The layer references the copy, and records the library source path plus the content hash at copy time.
- Hot reload watches the **project copy**, which is the file you edit.
- **"Update from library"** overwrites the copy, after confirmation if the copy was edited. The inspector shows a badge when the library version differs from the recorded hash.
- **"Save to library"** copies the project version back into the library, asking before overwriting.

### Generated API definitions and docs

- Every Rust function exposed to Lua is registered with metadata: name, parameters, return values and a doc string.
- `cargo xtask gen-api` generates:
  - `scripting/mvs.d.lua`, a LuaLS `---@meta` definitions file, committed
  - the reference section of `docs/scripting/API.md`
- Point your editor's Lua Language Server at `scripting/` to get autocomplete.

## Acceptance criteria

- Saving a script with a syntax error keeps the previous version running and shows the error with its line.
- Fixing the error and saving resumes immediately, with state preserved.
- `while true do end` in `draw` marks the layer hung within 2 s, and the UI stays responsive.
- Four heavy script layers use several CPU cores.
- Resimulate mode after a seek gives the same frame as playing continuously to that point.
- Editing a parameter's range in the script updates the inspector without losing other values.

## Guardrails and tests

Implement these before the feature code:
- **#4 Sandbox:** already active. Extend it with the `require`/`load` policy (no `require` in the MVP; `load` of text only).
- **#6 Example scripts:** each runs about 60 frames headless, with no errors and deterministic output.
- **#9 API definitions freshness:** `cargo xtask ci` regenerates the definitions and fails on differences.
- **#16 Seek equivalence**, shared with modulation: a script in resimulate mode, seeked to frame N, gives the same state and draw-list hash as a continuous run.
- **Unit and integration tests:**
  - lifecycle call order
  - draw-in-update raises an error
  - `params` parsing and type inference
  - hot-reload state preservation and param merging
  - error recovery
  - watchdog trips on an infinite loop (with the JIT off in the test, so it trips quickly)

## Open decisions

The recommended choice is applied in this spec.

1. **Hot reload semantics:** keep state and replace functions (live coding), with a Reset button. *Alternative:* full reset on every save.
2. **Multi-file scripts:** single file only in the MVP. *Alternative:* a sandboxed `require` limited to the library folder.
3. **Library workflow:** edit the project copy, with explicit "Update from library" and "Save to library" actions. *Alternative:* projects reference library files directly (no copies), which the design ruled out.
4. **Watchdog limits:** 2 s in preview, 10 s in export.
