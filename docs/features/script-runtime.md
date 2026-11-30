# Script runtime

_Roadmap: Phase 1 / `script`: Lua runtime; Phase 4: library and per-project copies, generated LuaLS definitions_

## Goal

Lua scripts are the main creative tool. They're quick to iterate on (hot reload, clear errors), safe to run (a hang or error never takes down the app), and deterministic. The drawing API is in `script-drawing.md`. For scripting, `docs/scripting/API.md` gathers both into one reference; a change to the API here or there updates it too.

## Behavior

### Script file

A script is a **single `.lua` file** in the MVP, with optional top-level declarations:

```lua
meta = {
  name = "Particles",
  mode = "pixel",                    -- "vector" (default) | "pixel"
  resolution = {480, 270},           -- the buffer in pixels, both modes; default = project size
  fit = "stretch",                   -- buffer on the canvas: "stretch" (default) | "contain" | "cover"
  filter = "nearest",                -- buffer scaling, both modes: "nearest" | "smooth" (default: smooth in vector mode, nearest in pixel mode)
  seek = "reset",                    -- "reset" (default) | "resimulate"
  origin = "topleft",                -- "topleft" (default) | "center"
  edges = "clip",                    -- pixel mode: "clip" (default) | "wrap"
  persist = false,                   -- vector mode: keep the canvas between frames
  palette = false,                   -- pixel mode: indexed colors
}
params = {
  count = {200, min = 1, max = 5000, on_change = "restart"}, -- number; integer if default and step are integers
  speed = {1.5, min = 0, max = 10, step = 0.1},
  color = {"#ff0080", type = "color"},
  trails = {true},                               -- bool
  shape = {"circle", choices = {"circle", "square"}},
  title = {"Night drive"},                      -- text (any string)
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
| `W`, `H` | The buffer size in pixels: `meta.resolution`, or the project size. The origin is the top-left by default (`script-drawing.md` → The buffer). |
| `params` | Read-only table of effective (modulated) parameter values |
| `audio` | `rms`, `bass`, `mid`, `treble`, `spectrum[1..128]`, `waveform[1..1024]`, `spectrum_raw[1..1024]`, `band(lo_hz, hi_hz)` |
| `tempo` | `bpm`, `beat` (fractional), `bar`, `beat_phase`, `bar_phase` |
| `math.random`, `rnd` | Seeded from the layer seed (sandbox, guardrail #4). `rnd` is `script-drawing.md`'s float helper; both draw from one stream. |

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

### Live edits while paused

_Specified 2026-11-29 with the user._

Editing a param (or anything else `draw()` reads) while paused shows at once, without playing or moving the playhead.

- **What redraws:** a layer whose **draw inputs** differ from those of its last draw at this frame: its resolved params (after declaration, clamping, keyframes and modulation), `tempo` and `audio`. Only `draw()` runs again, at the same frame; `update()` and `init()` don't, so state isn't stepped twice and the preview stays equal to export. Changes the compositor alone uses (transform, opacity, blend, timing that keeps the layer visible) never call Lua.
- **Once per tick:** the redraw happens in the preview's normal tick, with that tick's inputs, so a slider drag or fast typing gives at most one `draw()` per tick.
- **Persisted canvases:** a redraw starts from the canvas before this frame, so nothing applies twice. Vector `persist` already does this. In pixel mode the buffer from before the frame's first `draw()` is kept and copied back before each redraw.
- **`draw()` may run more than once per frame while paused.** State changed in `draw()` is changed again on each redraw, and the preview then differs from export. Scripts keep state changes in `update()`. This is documented, not enforced.
- **`on_change = "restart"`** on a param is for one that `init()` or `update()` reads (a particle count, say), whose edit `draw()` alone can't show. Editing it starts the layer over at the current frame:
  - **While paused**, following the seek mode: a reset, or a resimulation from the in point with the progress bar and Cancel.
  - **While playing**, always as a reset, even in resimulate mode, so playback never stalls behind a resimulation.
  - **Only the stored value triggers it:** an edit, undo or redo. Keyframes and modulation move the effective value without restarting; they change the draw inputs, so the layer redraws as for any param.
  - The default is `on_change = "draw"`. Any other value is a declaration error. The inspector shows restart params' labels in italics (tooltip: "Changing this restarts the layer").

### Library and project copies

_Post-MVP draft (ROADMAP Phase 4, 2026-11-12); needs redesign before it's built. A flat `scripts/` folder conflicts with assets living in the script's own folder._

- The **library folder** is set in app settings, defaulting to `Documents/mvs/library`.
- Adding a script layer from the library **copies** the file into `<project dir>/scripts/<name>.lua` (with a unique name). The layer references the copy, and records the library source path plus the content hash at copy time.
- Hot reload watches the **project copy**, which is the file you edit.
- **"Update from library"** overwrites the copy, after confirmation if the copy was edited. The inspector shows a badge when the library version differs from the recorded hash.
- **"Save to library"** copies the project version back into the library, asking before overwriting.

### Generated API definitions and docs

_Post-MVP (ROADMAP Phase 4, 2026-11-12). The MVP has a `docs/scripting/API.md` gathered from this spec and `script-drawing.md` instead._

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
- While paused, editing a text param that the script draws shows the new text at once, and stepping on plays as if the value had been there.
- While paused, editing an `on_change = "restart"` param shows the layer started over at the playhead.

## Guardrails and tests

Implement these before the feature code:
- **#4 Sandbox:** already active. Extend it with the `require`/`load` policy (no `require` in the MVP; `load` of text only).
- **#6 Example scripts:** each runs about 60 frames headless, with no errors and deterministic output.
- **#9 API definitions freshness:** `cargo xtask ci` regenerates the definitions and fails on differences.
- **#16 Seek equivalence**, shared with modulation: a script in resimulate mode, seeked to frame N, gives the same state and draw-list hash as a continuous run.
- **Unit and integration tests:**
  - lifecycle call order
  - draw-in-update raises an error
  - `params` parsing and type inference, including `on_change`
  - live edits while paused (`crates/mvs-render/tests/scripts.rs`): a param edit calls `draw()` once more at the frame and not `update()`; a transform-only change makes no Lua call; a tempo change redraws; several edits in one tick give one `draw()`; a pixel-mode script without `cls()` redrawn after an edit equals one draw over the buffer before the frame; a restart param edit gives a fresh reset's state at the frame (reset mode), a continuous run's (resimulate mode, #16) and a reset during playback; a modulated restart param doesn't restart as its value moves
  - hot-reload state preservation and param merging
  - error recovery
  - watchdog trips on an infinite loop (with the JIT off in the test, so it trips quickly)

## Implementation notes

Decided while building it (`crates/mvs-script`; the pipeline side in `mvs-render::scripts`; the app side in `crates/mvs-app/src/media.rs` and the inspector):
- **Sandbox (#4).** On top of the stub: `load` and `loadstring` take source text only (mode `"t"`, so a binary chunk is refused) and `string.dump` is gone, so no bytecode gets in. `jit` isn't exposed either: it's opened only because that turns LuaJIT's compiler on, which until 2026-11-12 never happened, so every script ran interpreted (`script-drawing.md` → Implementation notes, pixel mode). `ffi` is loaded the same way and kept out of scripts' reach for the pixel API.
- **Declarations** (`decl`). `meta` and `params` are read after the chunk runs; an unknown key, a wrong type or a default outside its range is a load error (the last good version keeps running), so typos show at once. A number param is an integer when its default and its step (if given) are whole numbers; without `min`/`max` its range is unbounded, and `min` can't be above `max`. `step` must be above 0: it sets the inspector's drag speed, one step per pixel (an integer's moves at least one per 5 pixels), and the decimals the field shows; values aren't snapped to it. Filter manifests use these types and rules (`filter-layers.md` → Filter definitions), through the same checks (`decl::number_param`, `color_param`, `choice_param`). A string default is a choice when it has `choices`, a color when it looks like one (`#rrggbb[aa]`), and plain text otherwise; an explicit `type` (`"number"`, `"bool"`, `"color"`, `"choice"`, `"text"`) overrides the inference, so `{"#ff0080", type = "text"}` is text. Text params show as a one-line text field. Param names must be identifiers, since they're path segments (`content.params.<name>`). Lua tables have no order, so the inspector lists params in the order their names first appear after `params =` in the source.
- **Values.** A stored value that doesn't fit the declaration (wrong type, not a choice) is ignored in favour of the default; numbers are clamped to the range and integer params rounded. `params` is a read-only proxy (writes raise an error). `pairs(params)` doesn't work on the proxy (LuaJIT has no `__pairs`).
- **Fresh starts.** A seek reset, a resimulation and the **Reset** button all start from a *fresh Lua state* running the last good version, then `init()`, rather than calling `init()` in the old state. So nothing a script left in globals survives, a reset at frame N matches a fresh start at N, and resimulate matches a continuous run exactly. `math.random` and `rnd` start from the layer seed in every fresh state. Hot reload is the only path that keeps state.
- **Drawing phase.** Drawing functions raise "`cls() draws, so it can only be called in draw(), not in update()`" outside `draw()`, including at the chunk's top level and in `init()`. The drawing API itself is in `script-drawing.md` → Implementation notes.
- **Errors.** Messages are `file:line: message` with the chunk named after the stored path, plus up to six traceback lines of the script's own frames. An error raised by a Rust callback (a drawing call in `update`) gets the calling line's position.
- **Workers.** One thread per script layer owns its state. The pipeline submits each frame's job to every visible layer, then waits for them in layer order. A job reports progress after every lifecycle call, and the watchdog (2 s preview, 10 s export) times each call, not the job, so a long resimulation chunk isn't hung. The wait is synchronous: the preview waits for every script each tick, so a slow script slows the UI (up to the watchdog's 2 s once, for a hang). A timed-out worker is dropped and its thread abandoned; `worker::abandoned()` counts abandoned threads still running and the inspector says so. A count hook could stop interpreted code, but it made JIT-compiled loops about 65 % slower (measured 2026-11-10, while the JIT was in fact off; to measure again, see STATUS → Open questions), so only tests use it, with the JIT off, so their stuck threads exit.
- **Seek modes.** `ScriptContent.seek` is `script` (follow `meta.seek`), `reset` or `resimulate`, shown in the inspector. Resimulation runs at most 240 frames per step; the preview calls `FramePipeline::settle` every tick to continue it and shows a progress bar with Cancel over the canvas. The layer isn't drawn until it's done. Cancel starts the layer fresh at the target, as reset does. Modulated params during resimulation come from a modulation state stepped along with the frames, so slew and average match a continuous run only within the modulation tolerance.
- **Hot reload.** `MediaSource::script` hands the pipeline each script's text; a different text is a new version. The app's `ScriptFiles` reads the files and watches their folders with `notify` (folders, since editors often save by replacing the file); any change in a watched folder re-reads every script, and only a real text change counts. A file briefly missing mid-save keeps the text already read. After a hang, only a different text starts a fresh worker. Files a script loads (`load_image`, `load_font`) are watched the same way and reload the scripts that use them (`script-drawing.md` → Implementation notes, Images in scripts).
- **Per-frame globals.** `frame` counts from the layer's first frame (the first at or after its in point); `t` is project time minus the in point. `W`, `H` is the buffer in pixels (`script-drawing.md` → The buffer), in both modes, so preview scale doesn't change what scripts see. `audio.spectrum_raw`, `audio.waveform` and `audio.band` are computed on first use in the call from the decoded samples (`mvs_audio::data::AudioData`, which `Scene` now carries), and read silence while the audio is decoding or analyzing. The export dialog waits for the analysis when the project has a script layer.
- **Live edits.** `ScriptLayers::draw` builds each layer's `FrameInputs` and calls `draw()` again when they differ from those of the layer's last draw (`drawn_with`), as well as on a new frame or a state change. Params and tempo compare by value, the audio by pointer (a new track or decode), so the compositor's fields never count. The app's inspector runs before the tick in the same egui pass, so an edit shows in that pass. A pixel-mode `Script` notes the frame its last `draw()` ran at (cleared by `init` and `update`); a draw at that frame again copies back the buffer kept before the frame's first draw, and any other draw keeps a new copy. So every pixel-mode frame copies its buffer once (about 0.5 MB at 480×270, 8 MB at 1080p), not only while paused, since the copy must be taken before anyone knows a redraw will come; it also makes a hot reload's redraw start from the frame before. `on_change` parses into `ParamDecl::on_change`. After every sync, `restart_on_edits` compares each layer's restart params' stored values (`ParamDecl::value_for`, so no keyframes or modulation) with the last seen; a param that's new or gone doesn't count. An edit clears the layer's progress, with `start_as` a reset while playing (`FramePipeline::set_playing`, set by the app every tick) and the layer's seek mode while paused. The inspector draws the label in italics (`Fields::label_italic`; an earlier ↻ marker drew as a box, since egui's built-in fonts lack the glyph), with the tooltip on the label (`Fields::label_hint`). Checked by the user on Windows (2026-11-29).
- **Modulation.** Any `content.params.<name>` path of a script layer can carry a modulator (`modulation::params::script_param`); the runtime applies it to declared number params, clamped to the declared range, and ignores it otherwise. The inspector's **mod** editor and meter work on number params as on built-in ones.
- **Inspector and list.** **Add script** picks a `.lua` file and references it in place (copying into the project comes with the library). The Content section shows the file, the seek mode, Reset and the state (running, resimulating, save didn't load, error frozen, hung), the error with its traceback, the declared params (reset removes the stored value, so the script's default applies) and the print log (the last 200 lines). The layer list shows `error` for an unreadable file, an error or a hang. Export stops with `script error in layer "name": file:line: message`.
- **Tests.** Unit: the sandbox, declarations and value resolution, lifecycle order, draw-in-update, errors, hot reload and declaration errors, restart, the worker and its watchdog. Integration (`crates/mvs-render/tests/scripts.rs`, no GPU): range and first frame, seek modes and the layer override, resimulate equivalence (#16) and cancel, hot reload while running and paused, freeze and recovery, hang and recovery, params with modulation, a missing file. Live edits: a param edit while paused redraws once without `update` and several edits in a tick draw once, compositor changes make no call and tempo redraws, a restart param in reset mode, resimulate mode (#16) and while playing, and modulation not restarting (`tests/scripts.rs`); `on_change` parsing (`decl`); a pixel-mode redraw over the buffer before the frame (`pixel/tests.rs`). `crates/mvs-render/tests/pipeline.rs` has #16 through `reset`, `step` and `settle`; `crates/mvs-export/tests/determinism.rs` has the export stopping on a script error.
