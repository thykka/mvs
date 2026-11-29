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

fn filter(uv: vec2f) -> vec4f { ... }
```

- **Param types:** `number` (with `min`, `max`, `default` and a `unit` of `"units"`, `"degrees"` or none), `integer`, `bool`, `color` (`#rrggbb[aa]`), `choice`. There's no vector type: a point is an `_x`/`_y` pair, as in the transform. Numbers and integers are modulatable. Numbers, integers, bools and colors are keyable, as for script params (`keyframes.md`); colors are keyed in OKLab. Choices aren't keyable, like script choice params (keyframes' Future work).
- **The manifest is checked when the definition loads.** An unknown key, a wrong type or a default outside its range is an error. For the built-ins that makes a test fail.
- **One pass:** the shader writes `fn filter(uv: vec2f) -> vec4f`, called once per output pixel, with `uv` in the input's texture coordinates. Multi-pass shader filters are designed in the user-authorable item.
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
