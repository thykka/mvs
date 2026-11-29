# Filter layers

_Roadmap: Phase 2 / `filters` (core and color adjust, kaleidoscope, blur), `ui` (filter layers in the list and inspector)_

## Goal

Shader filters that change the colors of a picture (color correction) or move its pixels (kaleidoscope, blur, lens effects), with params that keyframes and modulation drive like any other. A filter is a layer, so it has timing, fades, enable and a place in the stack like everything else.

Designed with the user on 2026-11-29. The built-ins are written in the definition format that user-authored filters will use later ("User authorable shader filters" in `ROADMAP.md`), so they are its first clients. Until that item, the format is internal and may change.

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
- A `"layer"` filter at the bottom of the stack gets an empty, transparent input.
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

fn filter_pixel(uv: vec2f) -> vec4f { ... }
```

- **Param types:** `number` (with `min`, `max`, `default` and a `unit` of `"units"`, `"degrees"` or none), `integer`, `bool`, `color` (`#rrggbb[aa]`), `choice`. There's no vector type: a point is an `_x`/`_y` pair, as in the transform. Numbers and integers are modulatable. Numbers, integers, bools and colors are keyable, as for script params (`keyframes.md`); colors are keyed in OKLab. Choices aren't keyable, like script choice params (keyframes' Future work).
- **The manifest is checked when the definition loads.** An unknown key, a wrong type or a default outside its range is an error. For the built-ins that makes a test fail.
- **One pass:** the shader writes `fn filter_pixel(uv: vec2f) -> vec4f`, called once per output pixel, with `uv` in the input's texture coordinates. (Not `filter`: WGSL reserves it.) Multi-pass shader filters are designed in the user-authorable item.
- **The host prepends** a generated `Params` struct (one field per param in manifest order; a choice is its index, a color is a `vec4f` prepared like other colors) and a prelude with:
  - the frame uniforms: the input size in pixels, pixels per unit, the canvas center's position in the input (it differs for a `"layer"` input with clip off), and `time`, `beat`, `bar`, `beat_phase`, `bar_phase`, `frame` and the layer `seed`, with the same meanings as the script globals (`API.md`). The phases are computed in f64 on the CPU before they're uploaded.
  - `sample_edge(uv, mode)`, sampling the input with one of the edge modes `transparent`, `clamp`, `mirror` or `repeat`, in shader math, since hardware clamp-to-border isn't on every device.
  - helpers converting between `uv`, pixels and units from the canvas center.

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

## Implementation notes

Filter layers core (`filters/core`, 2026-11-29):
- **Model** (`mvs-core`): `Content::Filter(FilterContent { filter, scope, params })`, with `FilterScope::{Below, Layer}`, `below` by default. Schema v3 (`v2_to_v3`) drops `effects`; the v3 fixture adds a `"layer"` color adjust with a modulated and a keyed param. In the core, a filter's `content.params.<name>` paths are modulatable and keyable like a script's (`params::script_param`), with their type and range left to the renderer, so the core needs no filter definitions. A filter's only other modulatable number is `compositing.opacity`: it has no transform.
- **Definitions** (`mvs_render::filter`): the manifest is parsed with the `toml` crate into the script param types (`mvs_script::decl::ParamDecl`), plus a unit per param. The built-ins are `include_str!`ed and parsed once; `filter::find(id)` looks one up. `layout` and `pack` write the `Params` uniform (f32 for numbers, i32 for integers, u32 for bools and a choice's index, `vec4f` for colors, 16-byte aligned), and `params_struct` generates its WGSL. The prelude's helpers so far: `sample_input(uv)` (clamped), `unpremultiply`, `uv_to_units` and `units_to_uv`, `to_linear` and `from_linear`, `linear_to_oklab` and `oklab_to_linear`, and `sample_edge` (below). The frame uniform also carries `linear` (1 when linear blending is on), which color math needs.
- **Values:** `scripts::declared_values` resolves stored values, keys and modulation for both scripts and filters, so a filter param keys and modulates exactly as a script param does.
- **Chains:** `frame::steps` turns the shown layers into steps: a layer with its chain, or a `"below"` filter. It's pure and unit-tested. A `"layer"` filter with no layer below it is left out, since no built-in draws from nothing. An unknown filter id gets no effect, which is the same as passing through.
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
- **Layer list:** the type label is the filter's name in lower case (`filter` for an unknown id). The **↳** is painted with line segments, since egui's built-in fonts lack the glyph (as with the restart marker's ↻). The type label is no longer selectable, so a drag that starts on it moves the row.
- **Chain moves:** `layer_list::chain_at`, `chain_move_target`, `chain_drop_start` and `chain_moves` are pure and unit-tested; the app turns the moves into one `Batch` of `MoveLayer`s. Ctrl+Shift+↑/↓ pass one layer (a chain can land between a layer and its own chain; nothing prevents that). Shift is read during the drag: the rows that move along are outlined, and the drop line is the single-layer one.
- **Inspector:** a filter shows **Mix** (opacity, blend) and **Filter** in place of Compositing and Content, both open. Params come from the definition through the script param plumbing (`fill_declared_params`, `declared_param`); number params use the manifest's unit (`units` → the `u` drag field with Ctrl steps of 10, `degrees` → `°`). Reset removes the stored value, as for scripts. An unknown filter shows an error row and the stored params as plain text.
- **Timeline strip:** filter layers needed nothing new; their keyed params' rows follow the manifest's order (`key_rows::order`).
- Checked under Xvfb in the cloud: adding filters with and without a selection, the inspector, Ctrl+Shift+↓, Shift-drag with its outline, undo of both in one step, and an unknown id.
- The acceptance criteria, for all three filters and the UI, were checked on Windows by the user (2026-11-29).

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
