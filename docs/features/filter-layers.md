# Filter layers

_Roadmap: Phase 2 / `filters` (core and color adjust, kaleidoscope, blur), `ui` (filter layers in the list and inspector)_

## Goal

Shader filters that change the colors of a picture (color correction) or move its pixels (kaleidoscope, blur, lens effects), with params that keyframes and modulation drive like any other. A filter is a layer, so it has timing, fades, enable and a place in the stack like everything else.

Designed with the user on 2026-11-29. The built-ins are written in the definition format that user-authored filters will use later ("User authorable shader filters" in `ROADMAP.md`), so they are its first clients. That item's design is in User shaders below.

## Behavior

### Data model

A filter layer is an ordinary layer whose content is:

```json
"content": {
  "type": "filter",
  "filter": "kaleidoscope",
  "scope": "below",
  "params": { "segments": 6, "angle": 0.0, "center_x": 0.0, "center_y": 0.0, "zoom": 1.0, "edge": "mirror" }
}
```

- **`filter`** is the id of a filter definition. An id this build doesn't know loads with a warning and the layer passes its input through, like missing media.
- **`scope`** is `"below"` or `"layer"` (next section).
- **`params`** works like a script layer's: paths are `content.params.<name>` for modulation, keyframes and `SetParam`; a missing entry means the definition's default, and `null` removes one. A stored value that doesn't fit the declaration is ignored in favour of the default; numbers are clamped and integers rounded (as `script-runtime.md` → Declarations).
- **Layer fields on a filter:** `timing`, `enabled`, `name` and `seed` as usual. `compositing.opacity` and `compositing.blend` are the **mix** (below). `compositing.transform` and `compositing.clip` don't apply and aren't shown.
- The filter type can't be changed after the layer is added, like other layer types.
- **Schema v3** drops the per-layer `effects` array. It was a placeholder, always empty, that nothing read. The v2→v3 migration removes it from every layer.

### Scope and chains

Layers are still drawn bottom to top. A filter layer takes an **input** picture and produces an **output**:
- **`"below"`:** the input is everything composited so far (the accumulator). The output replaces it.
- **`"layer"`:** the input is the output of the layer **directly below**, whatever that layer is. That layer isn't composited on its own: the filter's output takes its place.

So filters chain. In `text → blur ("layer") → color adjust ("layer")`, blur takes the text, color adjust takes blur's output, and the chain's result is composited once, with the **bottom layer's** transform, opacity, fade and blend. The chain works in the bottom layer's own space, before its transform: a kaleidoscope on a rotated text layer rotates with it, and with clip off it sees the layer's 50 % margin.

- A `"layer"` filter above a `"below"` filter filters that filter's output, which is the whole frame so far, so it acts like a `"below"` filter. No special case.
- A `"layer"` filter at the bottom of the stack gets an empty, transparent input: the frame so far, so it runs as a `"below"` filter would. A user filter that draws without its input shows there.
- If the bottom layer of a chain isn't drawn at frame `t` (disabled, outside its in/out, zero opacity), the chain has nothing to filter.
- **Pass-through:** a filter that is disabled, outside its own in/out, or at mix 0 passes its input through unchanged. Its timing is independent of the layer it filters. Hiding the top filter of a chain shows the picture one step down the chain.

### Mix

- **Opacity × fade** is the wet/dry mix: 1 is fully filtered, 0 is the unfiltered input.
- **Blend** combines the filtered result (the source) with the input (the destination), using the compositor's formulas (`compositor.md` → Blend modes). Normal replaces the input. Add or screen over the unfiltered input turns blur into a glow or bloom.
- Both are modulatable and keyable as on any layer.

### Filter definitions

A definition has an id, a display name, a param table and an implementation:
- **Shader filters** are one `.wgsl` file each. The built-ins are embedded in the binary.
- **Native filters** are Rust code behind the same definition, for built-ins that need more than one pass (blur).

A shader filter starts with a TOML manifest in a block comment:

```wgsl
/* mvs-filter
id = "kaleidoscope"
name = "Kaleidoscope"

[[params]]
name = "segments"
type = "integer"
min = 1
max = 32
default = 6

[[params]]
name = "center_x"
type = "number"
unit = "units"
default = 0.0

[[params]]
name = "edge"
type = "choice"
choices = ["transparent", "clamp", "mirror", "repeat"]
default = "mirror"
*/

fn pixel(uv: vec2f) -> vec4f { ... }
```

- **Param types:** the script param types and their rules (`script-runtime.md` → Script file and Implementation notes → Declarations), as `[[params]]` tables with `name`, `type` and `default`. `type` is `number`, `integer` (a number whose `min`, `max`, `default` and `step` must be whole), `bool`, `color` or `choice` (with `choices`); a number or an integer can have `min`, `max` and `step`, and a number a `unit` of `"units"` or `"degrees"`. Filters have no `text` type and no `on_change`. There's no vector type: a point is an `_x`/`_y` pair, as in the transform. Modulation and keys work as for script params (`keyframes.md`).
- **The manifest is checked when the definition loads.** An unknown key, a wrong type or a default outside its range is an error. For the built-ins that makes a test fail.
- **One pass:** the shader writes `fn pixel(uv: vec2f) -> vec4f`, called once per output pixel, with `uv` in the input's texture coordinates. Multi-pass shaders are left for later (User shaders → Scope).
- **The host prepends** a generated `Params` struct (one field per param in manifest order; a choice is its index, a color is a `vec4f` prepared like other colors) and the prelude (next section).

### The prelude

Format v1. Its names match the Lua API (`API.md`), with the same meanings. Every name below is reserved: a shader that declares one again gets naga's redefinition error.

| Name | Meaning |
|---|---|
| `t` | Layer time in seconds: project time minus the layer's in point |
| `frame` (`u32`) | Frame number, counted from the layer's first frame |
| `fps` (`u32`), `dt` | The project's fps, and `1/fps` |
| `seed` (`u32`) | The layer's seed (its low 32 bits) |
| `tempo.bpm`, `tempo.beat`, `tempo.bar`, `tempo.beat_phase`, `tempo.bar_phase` | As in Lua. The phases are computed in f64 on the CPU before they're uploaded. |
| `audio.rms`, `audio.bass`, `audio.mid`, `audio.treble` | As in Lua |
| `spectrum(x)`, `spectrum_raw(x)`, `waveform(x)` | Lua's `audio.spectrum`, `audio.spectrum_raw` and `audio.waveform`, with `x` from 0 (the first entry) to 1 (the last), interpolated linearly. WGSL has no methods, so they're plain functions. |
| `band(lo_hz, hi_hz)` | Lua's `audio.band` |
| `input.size`, `input.center`, `input.px_per_unit` | The input's size in pixels, the canvas center's position in it (it differs for a `"layer"` input with clip off), and pixels per unit |
| `sample_input(uv)`, `sample_edge(uv, mode)`, `EDGE_TRANSPARENT` … `EDGE_REPEAT` | The input as straight color: clamped, or with one of the edge modes `transparent`, `clamp`, `mirror` or `repeat`, in shader math, since hardware clamp-to-border isn't on every device |
| `uv_to_units(uv)`, `units_to_uv(p)` | Between `uv` and units from the canvas center, y down |
| `input.canvas`, `uv_to_canvas(uv)`, `canvas_to_uv(p)` | The canvas's size in the input's pixels (smaller than `input.size` only for a `"layer"` input or shader layer with clip off, whose texture has a margin around the canvas), and between `uv` and a point from the canvas center, y down, where the canvas is 1 wide and y has the same scale (added 2026-11-29 at the user's request: `uv_to_units(uv) / 1920` was how they used units) |
| `linear_blending` (`bool`) | Whether linear blending is on: colors are linear light when true, sRGB-encoded numbers when false |
| `to_linear(rgb)`, `from_linear(rgb)`, `linear_to_oklab(c)`, `oklab_to_linear(lab)`, `unpremultiply(c)`, `PI`, `TAU` | Color helpers and constants |
| `Params`, `params` | The generated struct and its uniform |

The host's own names start with `mvs_` (`Mvs` for its types, such as `MvsAudio`), and are reserved too. The values are copied from the uniforms into private globals before `pixel` is called, so they cost nothing to read. The audio comes from the same analysis as the scripts'; `spectrum_raw`, `band` and `waveform` are computed on the CPU only for a shader whose code names them.

### Color and units

- **Spatial params are in units** (`compositor.md` → Spatial units), and points are relative to the canvas center with y down, like the transform. Filters therefore look the same at every preview scale and output size.
- **The shader sees un-premultiplied color.** The host divides by alpha before calling `filter` and premultiplies what it returns. With linear blending on, colors are linear light. With it off, they're the sRGB-encoded numbers, as everywhere else in the pipeline.
- Filters that want perceptual math (hue, saturation) convert to OKLab themselves.

### Built-in filters

| Filter | Params (range, default) |
|---|---|
| **Color adjust** (`color_adjust`) | `exposure`: stops, −5…5, 0. Multiplies by 2^exposure. · `contrast`: 0…3, 1, around mid-grey (0.18 in linear light, 0.5 with linear blending off). · `saturation`: 0…3, 1, scales OKLCh chroma. · `hue`: degrees, −180…180, 0, rotates OKLCh hue. · `gamma`: 0.2…5, 1, `c^(1/gamma)`. · `tint`: color, white. · `tint_amount`: 0…1, 0, mixes toward the color multiplied by the tint. |
| **Kaleidoscope** (`kaleidoscope`) | `segments`: integer, 1…32, 6. · `angle`: degrees, 0. · `center_x`, `center_y`: units, 0. · `zoom`: 0.1…10, 1. · `edge`: choice, `mirror`. |
| **Blur** (`blur`, native) | `radius`: units, 0…500, 20. The Gaussian's standard deviation, like `content.blur` on images. Reuses `blur_plan`. · `edge`: choice, `clamp`, which avoids a dark rim. |

### UI

- **Add… → Filter ▸** lists the built-ins (Color adjust, Kaleidoscope, Blur). The new layer goes directly above the selected layer with scope `"layer"`, or at the top with scope `"below"` when nothing is selected. It's named after the filter, covers the whole track and becomes the selection.
- **Layer list:**
  - The row's type label is the filter's name in lower case, such as `blur`.
  - A `"layer"` filter's row starts with a small **↳**, saying it consumes the row below.
  - Rows stay independent: an ordinary drag moves one row.
  - **Shift-drag**, and **Ctrl+Shift+↑/↓/PgUp/PgDn**, move a layer together with its chain: the contiguous run of `"layer"` filters directly above it, computed at the time, never stored. On a filter row they move that filter and the filters above it in the chain. The move is one `Batch` of `MoveLayer`s, so one undo step.
- **Inspector:**
  - **Layer** and **Timing** sections as usual.
  - **Mix** in place of Compositing: opacity and blend.
  - **Filter** in place of Content: the **Scope** dropdown (Everything below / Layer below), then the params from the definition, using the script param widgets (drag fields with mod buttons, checkboxes, color swatches, a dropdown for choice).
  - An unknown filter id shows `error` with the id, and the stored params read-only.
- **Timeline strip:** filter layers show like other layers, with in/out, fades and key rows.

## User shaders

Designed with the user on 2026-11-29 ("User authorable shader filters" in `ROADMAP.md`).

### Scope

- One `.wgsl` format (the one above), used two ways. **Where you add the file decides its role**; the file has no `kind`:
  - **as a filter**: `content.type = "filter"`, its input from the scope, replace + mix, as for the built-ins;
  - **as a shader layer**: `content.type = "shader"`, a generator, composited like a script layer (transform, opacity, blend, fades, clip). Its input reads transparent, and `input.size` is its layer texture's: the canvas with clip on, the canvas and its margin with clip off, so the `uv` helpers place points right either way (`input.canvas` is the canvas's; decided with the user, 2026-11-29). It draws at the output size × the preview scale; there's no low resolution option (that waits for nearest-neighbour filtering, in Future ideas).
- Not in this item: multi-pass shaders, feedback (Future ideas), image inputs and inputs from other layers.

### Files and the model

- **A user shader is a project-relative path** in `source`, like a script's: `"source": "shaders/warp.wgsl"`. A filter has `filter` (a built-in's id) or `source`, never both. A `"shader"` layer has `source` and `params`. Both need a schema bump.
- **The manifest in a user file:** `id` is an error ("only built-ins have ids"), and `name` is optional, defaulting to the file name without its extension. Params as for built-ins.
- **Versioning:** there's no `api` key yet. A file without one is format version 1, so the first breaking change adds `api = 2` and older files stay valid.

### Loading, errors and hot reload

- **Checked when loaded:** the manifest is parsed, and the whole module (params, prelude, the file, the host's code) is validated with naga before wgpu sees it. Errors give the line in the user's file, mapped back past the prepended code.
- **Hot reload** as for scripts: the file's folder is watched, and a save reloads it. A version with an error leaves the last good one running, and the error shows in the layer list (`error`) and the inspector, with its line.
- **A file that has never compiled** passes its input through (a filter), or draws nothing (a shader layer). **A missing file** follows the missing-media rule: a warning, the same no-op, and the layer saved back unchanged.
- **Params that change** in a reload: values and keys of a param that's gone are orphaned, as for scripts, not deleted.
- **Export fails up front**, before ffmpeg starts, when a shader it uses is missing or doesn't compile, listing them all with their errors.

### GPU hangs

A shader can't be stopped once it's running. A loop that never ends, or a shader too slow for the output size, runs until Windows' TDR resets the GPU (about 2 s), and the wgpu device is lost. eframe can't recreate its device (egui-wgpu 0.37 recovers a lost surface, not a lost device), and the preview and export share it. So:
- **Documented** in `SHADERS.md`: what TDR is, and keeping loop bounds sane at export size.
- **Device loss:** a device-lost callback writes the document to `<project>.mvs.json.recovery`, with the ids of the user-shader layers that were drawing, shows a message and exits. On the next launch, mvs offers to open the recovery file with those layers disabled.
- Left for later (Future ideas): an iteration budget injected into loops, autosave, tiled drawing, and in-process device recovery.

### UI

- **Add…** → **Filter ▸** gains **From file…**, and **Shader…** adds a shader layer, both through a file dialog.
- **Inspector:** the path with **Replace…**, as for scripts, then the errors, then the params.
- **Layer list:** the type label is the shader's name in lower case, or `error` for a missing file or one that has never compiled.

### Docs and examples

- `docs/scripting/SHADERS.md`: the manifest, `pixel`, the prelude, the audio functions, the two roles, errors, and GPU hangs. It links the built-ins' sources in the repository as starting points. It gathers this spec for shader authors, as `API.md` does for scripts; a change to the format here updates it too.
- Two examples, a spectrum warp (filter) and a plasma (shader layer), which double as test fixtures: parsed, validated with naga and rendered in the GPU tests.

## Implementation notes

Filter layers core (`filters/core`, 2026-11-29):
- **Model** (`mvs-core`): `Content::Filter(FilterContent { filter, scope, params })`, with `FilterScope::{Below, Layer}`, `below` by default. Schema v3 (`v2_to_v3`) drops `effects`; the v3 fixture adds a `"layer"` color adjust with a modulated and a keyed param. In the core, a filter's `content.params.<name>` paths are modulatable and keyable like a script's (`params::script_param`), with their type and range left to the renderer, so the core needs no filter definitions. A filter's only other modulatable number is `compositing.opacity`: it has no transform.
- **Definitions** (`mvs_render::filter`): the manifest is parsed with the `toml` crate into the script param types (`mvs_script::decl::ParamDecl`), plus a unit per param. The built-ins are `include_str!`ed and parsed once; `filter::find(id)` looks one up. `layout` and `pack` write the `Params` uniform (f32 for numbers, i32 for integers, u32 for bools and a choice's index, `vec4f` for colors, 16-byte aligned), and `params_struct` generates its WGSL. The prelude's helpers so far: `sample_input(uv)` (clamped), `unpremultiply`, `uv_to_units` and `units_to_uv`, `to_linear` and `from_linear`, `linear_to_oklab` and `oklab_to_linear`, and `sample_edge` (below). The frame uniform also carries `linear` (1 when linear blending is on), which color math needs. (Format v1 renamed and extended these; see its notes below.)
- **Values:** `scripts::declared_values` resolves stored values, keys and modulation for both scripts and filters, so a filter param keys and modulates exactly as a script param does.
- **Chains:** `frame::steps` turns the shown layers into steps: a layer with its chain, or a `"below"` filter. It's pure and unit-tested. A `"layer"` filter with no layer below it becomes a `"below"` step on the empty frame (`filter_target`), as is a `"layer"` filter over a `"below"` one; until 2026-11-29 it was left out, which hid user filters that draw without their input. An unknown filter id gets no effect, which is the same as passing through.
- **Drawing:** the compositor takes `FrameItem`s: `Layer` (the layer's content, then its chain through the existing ping-pong `Effect` plumbing, then the composite) or `Filter` (an effect from one accumulator into the other). `ShaderFilter` is the `Effect`: one full-target pass whose `fs_main` calls `filter_pixel`, premultiplies, and mixes with the input pixel: `mix(d, B(s, d), opacity × fade)`, where `B` is the compositor's blend formula, except that normal is `s`. All built-in pipelines are compiled when the compositor is made.
- **Unknown filter warning:** the core doesn't know the built-ins, so the warning shows in the app rather than at load: the layer list row shows `error`, saying the layer passes its input through. The rest of the filter UI is the `ui` item; until then a filter's inspector says it isn't editable there yet.
- **Tests:** CPU reference for color adjust (`filter::color_adjust`), manifest parsing and errors, the uniform layout, every built-in shader parsed and validated with naga (no GPU needed), `frame::steps`; GPU tests in `crates/mvs-render/tests/filters.rs` (chain order and transform, `"below"` scope, pass-through, the 50 % mix, add blend, keyed params, unknown ids, color adjust against its CPU reference with linear blending on, and #5); the v2→v3 migration and the canonical v3 fixture in `mvs-core`. Contact sheet row 11 shows color adjust in a chain, as `"below"`, at a 50 % mix and with add blend.

Kaleidoscope and edge modes (`filters/kaleidoscope`, 2026-11-29):
- **`sample_edge(uv, mode)`** in the prelude: transparent returns 0 outside 0…1; clamp, mirror (period 2, no seam) and repeat (`fract`) map the coordinate, then sample through the clamping sampler. The prelude names the modes `EDGE_TRANSPARENT` … `EDGE_REPEAT`. A filter's `edge` choice must list them in that order (`["transparent", "clamp", "mirror", "repeat"]`), since the shader gets a choice's index; a unit test checks every built-in's. The CPU copy is `filter::edge::Edge::map`.
- **Kaleidoscope mapping** (`kaleidoscope.wgsl`, CPU reference `filter::kaleidoscope::Kaleidoscope::source`): angles are clockwise from up. The circle around the center is cut into `segments` wedges, each mirrored about its middle, so neighbours meet without a seam for any count, odd ones included, and 1 segment is a left/right mirror. At angle 0 and zoom 1, the half-wedge clockwise from straight up shows the input unchanged. **`angle` turns the part of the input that's sampled, under mirrors that stay put**: an LFO on it makes the pattern evolve, as turning a kaleidoscope's object cell does, rather than spinning the whole picture (rotate a `"layer"` chain's bottom layer for that). Zoom above 1 magnifies (the sampled radius is divided by it).
- **Tests:** the edge and kaleidoscope CPU references; GPU tests for one segment mirroring a red/blue split image, a half turn, and each edge mode at zoom 0.1; the kaleidoscope joins the determinism scene. Contact sheet row 12 shows the defaults, a `"layer"` kaleidoscope on a rotated image, and the four edge modes at zoom 0.4.


Blur (`filters/blur`, 2026-11-29):
- **Native filters:** `FilterDef::kind` is `Shader` or `Native`. A native built-in's manifest is a `.toml` file of its own (`blur.toml`), with the same keys; there's no way for a filter file to declare itself native. `FilterEffect` (formerly `ShaderFilter`) runs either: a native filter reads its resolved params back from the packed `Params` bytes (`filter::unpack`) and dispatches on its id. A unit test keeps the list of native ids in step with the dispatch.
- **Passes** (`filter/blur.rs`, `blur.wgsl`): `blur_plan(radius × unit)` as for the `blur_extend` backdrop; the input is halved (2×2 averages) until the plan's downscale, so large blurs don't alias; then the separable Gaussian, with the edge mode applied to whole texels (`Edge::texel`, mirror repeating the edge texel; transparent taps count with their weight, so the picture fades toward its edge); then an up pass samples the work texture bilinearly and mixes with the input exactly as a shader filter does (the `BLEND` WGSL is shared). A radius under the plan's ¼ pixel skips straight to the mix.
- **Tests:** the texel edge mapping (agreeing with the coordinate mapping at texel centers), the halvings reaching the plan's work size, the blur manifest and packed params; GPU tests: a `"layer"` blur spreading a scaled, unclipped image in its own space, blend add as a glow, the same blur at two output sizes through both the direct and the downscaled path, and the four edge modes at the frame's edge; the blur joins the determinism scene. Contact sheet row 13 shows clamp and transparent edges, a blur → tint chain on a rotated layer, a glow, and ½ preview scale.

Filter layers in the app (`ui/filter-layers`, 2026-11-29):
- **Add… → Filter ▸** lists `filter::builtins()` in their order (Color adjust, Kaleidoscope, Blur). `ListAction::AddFilter(id)`; the app picks the scope from whether a layer is selected, and `add_layer` inserts it as for other layers.
- **Layer list:** the type label is the filter's name in lower case (`filter` for an unknown id). The **↳** is painted with line segments, since egui's built-in fonts lack the glyph (which is why the restart marker is italics instead of ↻). The type label is no longer selectable, so a drag that starts on it moves the row.
- **Chain moves:** `layer_list::chain_at`, `chain_move_target`, `chain_drop_start` and `chain_moves` are pure and unit-tested; the app turns the moves into one `Batch` of `MoveLayer`s. Ctrl+Shift+↑/↓ pass one layer (a chain can land between a layer and its own chain; nothing prevents that). Shift is read during the drag: the rows that move along are outlined, and the drop line is the single-layer one.
- **Inspector:** a filter shows **Mix** (opacity, blend) and **Filter** in place of Compositing and Content, both open. Params come from the definition through the script param plumbing (`fill_declared_params`, `declared_param`); number params use the manifest's unit (`units` → the `u` drag field with Ctrl steps of 10, `degrees` → `°`). Reset removes the stored value, as for scripts. An unknown filter shows an error row and the stored params as plain text.
- **Timeline strip:** filter layers needed nothing new; their keyed params' rows follow the manifest's order (`key_rows::order`).
- Checked under Xvfb in the cloud: adding filters with and without a selection, the inspector, Ctrl+Shift+↓, Shift-drag with its outline, undo of both in one step, and an unknown id.
- The acceptance criteria, for all three filters and the UI, were checked on Windows by the user (2026-11-29).

Format v1 (`filters/format-v1`, 2026-11-29):
- **Prelude** (`prelude.wgsl`): the host uploads one `MvsGlobals` uniform; `mvs_init()`, called first in `fs_main`, copies it into the private globals `t`, `frame`, `fps`, `dt`, `seed`, `tempo`, `audio`, `input` and `linear_blending`. `linear_blending` was added in this item so the built-ins, which the user docs offer as starting points, use no `mvs_` names. The entry point is `pixel`; `parse` checks for `fn pixel` as words.
- **Values** (`pipeline::filter_clock`): `t` and `frame` count from the layer's in point (`frame_count(in, fps)`, as `scripts::first_frame`), and the tempo is the project's at `t`. Before, filters saw project time.
- **Audio** (`gpu::FilterAudio`): binding 5 is a read-only storage buffer of `AUDIO_LEN` f32s, the spectrum, raw spectrum and waveform of project frame `n`, from `AudioData` as the scripts' are. `FilterDef::audio` (`AudioUse`) records whether the shader's code names `spectrum_raw` or `band` (the raw spectrum) or `waveform`, as whole words; the others stay zero, so the FFT runs only for such a shader. The `x` lookup interpolates between neighbouring entries. `band` is a port of `mvs_audio::analysis::band` (bin sum with the Hann ENBW, or interpolation when no bin center is in the band, then −80…0 dB → 0…1).
- **User files** (`filter::parse_user(source, stem)`): an `id` is an error, and `name` defaults to the stem. An `api` key is an unknown key, so a future `api = 2` file is refused by this build. The definition's `id` is empty.
- **Pipelines** are cached by their whole WGSL module, the built-ins' compiled with the compositor and any other on first use (a `Mutex`, as `Effect::apply` has a shared `DrawContext`). Item 2 validates a user file with naga before it gets here.
- **Tests:** a naga-validated user shader reading every v1 name; the Rust `GlobalsUniform` against naga's layout of `MvsGlobals`, member by member; user manifests (`id`, default name, `api`, no `pixel`); `AudioUse`; `filter_clock` counting from the in point; a GPU test of a user shader writing the globals, the levels, `spectrum`, `band` (against the CPU `band` on a 1 kHz sine), `spectrum_raw`, `waveform` and `seed` into pixels.

User shader files in the app (`filters/user-shader-files`, 2026-11-29):
- **Model** (`mvs-core`, schema v4): `FilterContent::source` (empty for a built-in; `filter` and `source` are each left out of the file when empty, and a layer with both is invalid) and `Content::Shader(ShaderContent { source, params })`. `v3_to_v4` changes nothing: both are new. Shader sources are media paths, so a missing one is a `MissingMedia` warning and is rebased on save like a script's. A shader layer's `content.params.<name>` modulate and key as a script's, and it has the common transform params. The v4 fixture adds a shader layer with a keyed param and a user filter with a modulated one.
- **Checking** (`filter::user::load`): `parse_user`, then the whole module (`gpu::shader_module`, which also gives the line the user's code starts on) is validated with naga. `FilterDef::first_line` is the file's line where the code after the manifest starts. A parse error's labels, or a validation error's spans from the innermost out, give the first line inside the user's code, mapped back to the file (`line 9: …`); an error in the host's code (a wrong `pixel` signature) has no line. A binding the prelude doesn't have, and an `override`, are refused, since the host's pipeline layout and pipeline wouldn't match them and wgpu would panic.
- **Hot reload** (`filter::user::UserShaders`, owned by `FramePipeline`): synced at every draw from `MediaSource::shader`; a file is checked again only when its text changes. A broken version records its error and keeps `running`, the last good definition. `FilterEffect::def` is an `Arc<FilterDef>` (the built-ins are `Arc`s too), so a definition is shared, not copied, per frame. In the app, shader files are read and watched by `ScriptFiles` along with scripts (`wanted_scripts` includes them), and its version, already in the preview's redraw key, covers a save.
- **Drawing:** a user filter runs exactly as a built-in shader filter. A shader layer is a `ShaderLayer`, a `LayerContent` that runs its `FilterEffect` (mix 1, normal) from a transparent 1×1 input into the layer texture; the layer is then composited like any other, and `"layer"` filters above it chain onto it. Its `input.size` is the layer texture's: the canvas with clip on, the larger texture with clip off (this keeps `uv_to_units` right in both; the spec said the canvas's until the user chose this, 2026-11-29).
- **Export** (`mvs_export::render::load_shaders`): `LoadedMedia::load` reads and checks every shader the project uses before ffmpeg starts, and fails listing each unreadable or failing file with its error. A user shader layer or filter makes export wait for the audio analysis, as scripts do (`needs_analysis`).
- **UI:** Add… → Filter ▸ **From file…** and Add… → **Shader…** pick a `.wgsl` file; the layer is named after the file, gets a fresh seed and, for a filter, the scope a built-in gets. Replace… on either picks a new `.wgsl` into `content.source` (`Content::file_param`, also for a shader layer with no file yet). `Content::user_shader` in `mvs-core` is the one answer to "is this a user shader file?": media paths, `user::sources`, `declarations::running_def`, the type label and export all ask it. The app's `shader_statuses` gives each file's status (none until the preview has drawn it; a read error from `ScriptFiles` overrides it). The layer list's type label is the running version's name in lower case (`filter`/`shader` until one runs), and `error` shows a read or compile error, or "hasn't compiled yet". The inspector shows the file row with Replace… and the error in full, "The last version that compiled keeps running." when that's so, then the running version's params with their units. Reset keeps the source.
- **Readings:** the modulation editor's "now" row reads `scripts::declared_reading`, which takes a layer's declarations and stored values (a script's, a built-in or user filter's, a shader layer's); before, only scripts had one, so built-in filters' modulated params showed no value either (found by the user).
- **Follow-ups from the user's first try (2026-11-29):**
  - `step` in the manifest for numbers and integers (it was an unknown key before). As for script params it sets the drag speed, one step per pixel (an integer's, one per 5 pixels), and the field shows the step's decimals; values aren't snapped to it.
  - `input.canvas` (`MvsGlobals::canvas`, from `LayerTarget::canvas`) and `uv_to_canvas`/`canvas_to_uv`. GPU test: the same values at a pixel with clip on and off.
  - Reset of a shader layer's param was never enabled: the inspector's stored-value check matched scripts and filters only. `Content::declared_params` now gives any content's stored param values, and the inspector's reset, `App::readings` and `params::script_param` use it.
- **Not done:** the timeline strip's key rows ordered a user shader's params by name rather than manifest order. Fixed in `declared-params.md`.
- **Tests:** `filter::user` (a file's lines past the manifest and prelude, parse and validation errors, a redefinition of `t`, own bindings and overrides, a wrong `pixel` signature, the last good version through a broken save, a rename, dropping unused files); GPU tests in `tests/filters.rs` (a user filter, missing and broken files passing through, a shader layer with opacity and a `"layer"` filter over it, and both examples validated and drawn); `load_shaders` listing every problem; the v4 fixture and the `filter`/`source` rule; the app's type label and errors, shader files read with scripts, and `needs_analysis`.
- **Examples:** `docs/scripting/examples/spectrum_warp.wgsl` (a filter) and `plasma.wgsl` (a shader layer), the item 4 examples, written here as test fixtures.
- Checked under Xvfb in the cloud: a plasma shader layer drawing, a spectrum warp filter's params with units, a missing file and a broken file with `error` and their messages (`line 38: no definition in scope for identifier: spectrumm`), a broken save of the plasma showing `line 55: expected ';', found "let"` while the last version kept drawing, the fix clearing it, and the new Add… menu entries. The file dialogs weren't driven. Then checked by the user on Windows (2026-11-30).

## Acceptance criteria

- A blur and then a color adjust, both `"layer"`, on a rotated text layer give blurred, recolored text that rotates as one; the text isn't also drawn unfiltered.
- A `"below"` kaleidoscope over an image and a text layer mirrors both. A text layer added above it isn't mirrored.
- A filter at mix 50 % shows halfway between filtered and unfiltered. Outside its in/out, or disabled, it shows the unfiltered input.
- A blur on a `"layer"` filter with blend `add` over its text gives a glow around the text.
- An LFO on the kaleidoscope's `angle` and a keyed `exposure` animate in preview and export alike.
- A blur of 40 units looks the same at 1080p, at 4K and at ½ preview scale.
- A project with an unknown filter id opens with a warning, renders as if the filter weren't there, and saves the layer back unchanged.
- A v2 project opens with its `effects` arrays gone, and saves as v3.
- Shift-drag on a text layer with two `"layer"` filters above it moves all three, and one undo puts them back.

## Guardrails and tests

Implement these before the feature code:
- **#15 Migrations:** a v2 fixture with `effects: []` on its layers loads as v3 without them; the v3 fixture round-trips byte-identically.
- **Unit tests:**
  - CPU reference functions for color adjust (each param at fixed points, including OKLCh hue and chroma) and for the kaleidoscope's coordinate mapping.
  - `sample_edge`'s mapping for the four modes, through a CPU copy of its math.
  - Each built-in's manifest parses, and its defaults are within range.
  - Manifest errors: unknown key, wrong type, default out of range.
  - Chain resolution: which layers are composited and which filters take which input, for stacks of mixed scopes, a `"layer"` filter at the bottom, and pass-through outside in/out.
  - The chain a Shift move takes.
- **GPU tests** on lavapipe (`crates/mvs-render/tests/`, sharing one device, guardrail #18). They check pixel values, not reference images (guardrail #10 keeps those to blend modes):
  - two chained `"layer"` filters
  - a `"below"` filter, with a layer above it left unfiltered
  - pass-through outside the filter's in/out
  - a 50 % mix
  - an unknown filter id as a no-op
- **#5 Determinism, render level:** a scene with all three filters renders to identical hashes twice.
- **Contact sheet:** a row with each built-in, and a chain, for a check by eye.

## Open decisions

None. Feedback filters (mixing in the previous frame) were left out of this batch: they need seek warm-up like the script runtime's, the use cases are unclear, and scripts can already do some feedback. They're listed under Future ideas.
