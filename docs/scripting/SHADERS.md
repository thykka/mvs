# mvs shader API

A shader is one `.wgsl` file, written in [WGSL](https://www.w3.org/TR/WGSL/). mvs calls its `pixel` function once for every pixel of every frame, on the GPU. The same file works in two roles, and where you add it decides which:

- **As a filter** (Add… → **Filter ▸ From file…**): it changes the picture under it, like the built-in filters. Its input is everything below it, or only the layer directly below it, depending on its scope.
- **As a shader layer** (Add… → **Shader…**): it draws a layer of its own from nothing. Its input is transparent. The layer's transform, opacity, blend, fades and clip work as for any layer.

Its names match the [Lua API](API.md) where they can: `t`, `frame`, `audio.bass`, `tempo.beat` and the rest mean the same in both.

## Example shader file

```wgsl
/* mvs-filter
name = "Spectrum warp"

[[params]]
name = "amount"
type = "number"
unit = "units"
min = 0.0
max = 400.0
default = 40.0

[[params]]
name = "edge"
type = "choice"
choices = ["transparent", "clamp", "mirror", "repeat"]
default = "mirror"
*/

fn pixel(uv: vec2f) -> vec4f {
    // Shift each row sideways by the spectrum at its height.
    let shift = params.amount * spectrum(1.0 - uv.y) * input.px_per_unit / input.size.x;
    return sample_edge(uv - vec2f(shift, 0.0), params.edge);
}
```

Two complete examples are in [`examples/`](examples): [`spectrum_warp.wgsl`](examples/spectrum_warp.wgsl), a filter, and [`plasma.wgsl`](examples/plasma.wgsl), a shader layer.

## The manifest

The file starts with a block comment that opens with `mvs-filter`. Its contents are [TOML](https://toml.io), and `#` starts a comment in it.

| Key | Values | Default |
|---|---|---|
| `name` | string: the name the layer list and the inspector show | the file name without `.wgsl` |
| `[[params]]` | one table per param, below | none |

There's no other key: an unknown one is an error. A file without an `api` key is format version 1, which is this one. A later breaking change will add `api = 2`, and files without it keep working.

## `params`

Each `[[params]]` table declares one param, which shows as a field in the inspector and arrives in the shader as a field of `params`, such as `params.amount`.

| Key | Meaning |
|---|---|
| `name` | The field's name in `params`: ASCII letters, digits and `_`, not starting with a digit. The inspector shows it with `_` as spaces. |
| `type` | `"number"`, `"integer"`, `"bool"`, `"color"` or `"choice"` |
| `default` | The starting value |
| `min`, `max`, `step` | Numbers and integers: the range, and how far a drag moves the value per pixel |
| `unit` | Numbers: `"units"` for a distance or position, shown and dragged as `u`, or `"degrees"`, shown as `°` |
| `choices` | Choices: the list of options, such as `["soft", "hard"]` |

The rules for each type, and for `min`, `max` and `step`, are those of script params ([`params`](API.md#params)), with an explicit `type`. An integer's `min`, `max`, `default` and `step` must be whole. Shader params have no `text` type and no `on_change`: an edit always shows at once. There's no vector type: a point is a pair such as `center_x` and `center_y`.

What each type is in WGSL:

| `type` | WGSL | Notes |
|---|---|---|
| `number` | `f32` | A `units` param arrives in units and a `degrees` param in degrees: convert with `input.px_per_unit` and `radians()` |
| `integer` | `i32` | |
| `bool` | `u32` | 0 or 1, so test `params.flip != 0u` |
| `color` | `vec4f` | Straight (not premultiplied) RGBA, 0…1. Linear light when linear blending is on (see [Colors](#colors)) |
| `choice` | `u32` | The index of the chosen option in `choices`, from 0 |

- **Reading values:** `params.<name>` holds the effective value, with keyframes and modulation applied. Numbers and integers can be modulated, clamped to their range, and integers are rounded. Numbers, integers, bools and colors can be keyed; choices can't.
- **Editing the manifest** keeps the stored values of params whose names stay the same. A param that's removed keeps its value and keys in the project, unused, so restoring it brings them back.

## `pixel`

```wgsl
fn pixel(uv: vec2f) -> vec4f
```

- **`uv`** is the position of the pixel's center in the input, in texture coordinates: `(0, 0)` is the input's top-left corner and `(1, 1)` its bottom-right, with y down.
- **It returns straight color** (not premultiplied), RGBA 0…1. mvs premultiplies it, then mixes it with the input by the layer's opacity, fade and blend.
- **Values above 1 are kept** through the frame, so a later layer, blend or filter still sees them. They're clipped only in the finished frame.
- **One pass:** each pixel is computed on its own, from the input and the globals. A shader can't read what it wrote, or the previous frame.

## Globals

| Global | Meaning |
|---|---|
| `t` (`f32`) | Layer time in seconds: project time minus the layer's in point |
| `frame` (`u32`) | Frame number, counted from the layer's first frame |
| `fps` (`u32`), `dt` (`f32`) | The project's fps, and `1/fps` |
| `seed` (`u32`) | The layer's seed (its low 32 bits). WGSL has no random numbers; hash it with the pixel's position for noise that's the same in preview and export |
| `params` | The effective param values (see [`params`](#params)) |
| `audio` | The current frame's levels, below |
| `tempo` | The project tempo at `t`, below |
| `input` | The input's size and the canvas's place in it (see [Positions and units](#positions-and-units)) |
| `linear_blending` (`bool`) | Whether linear blending is on (see [Colors](#colors)) |
| `PI`, `TAU` | π and 2π |

`audio`:

| Field or call | Meaning |
|---|---|
| `audio.rms`, `audio.bass`, `audio.mid`, `audio.treble` | Loudness and three bands, 0…1. The band edges are project settings. |
| `spectrum(x)` | The spectrum in 128 bands, 0…1 |
| `spectrum_raw(x)` | The full-resolution spectrum, 1024 bins |
| `waveform(x)` | 1024 mono samples centered on the current frame |
| `band(lo_hz, hi_hz)` | The level between two frequencies, 0…1 |

- **`x` runs from 0 to 1** across the whole list, from its first entry to its last, interpolated between neighbours. WGSL has no tables, so these are functions instead of Lua's `audio.spectrum[i]`.
- **They're the scripts' values,** from the same analysis.
- **`spectrum_raw`, `waveform` and `band`** are computed on the CPU each frame, so mvs does it only for a shader whose code names them. The others are always there.
- **While the audio is still decoding or being analyzed,** these read silence.

`tempo`:

| Field | Meaning |
|---|---|
| `tempo.bpm` | Beats per minute |
| `tempo.beat`, `tempo.bar` | Beats and bars since the first beat, fractional (negative before the first beat) |
| `tempo.beat_phase`, `tempo.bar_phase` | Their fractional parts, 0…1 |

## Reading the input

| Call | Meaning |
|---|---|
| `sample_input(uv)` | The input at `uv` as straight color, filtered between pixels. Outside 0…1, the edge pixels repeat. |
| `sample_edge(uv, mode)` | The same, with `mode` saying what lies outside the input: `EDGE_TRANSPARENT` (nothing), `EDGE_CLAMP` (the edge pixels), `EDGE_MIRROR` (its reflection) or `EDGE_REPEAT` (the input again) |
| `unpremultiply(c)` | Straight color from a premultiplied one. `sample_input` already does this. |

- **An `edge` choice param** passes straight to `sample_edge` when its `choices` are `["transparent", "clamp", "mirror", "repeat"]`, in that order, as in the example above.
- **What the input is:**
  - **A filter with scope Everything below:** everything composited so far, the size of the canvas.
  - **A filter with scope Layer below:** the layer directly below, in its own space, before its transform. With that layer's clip off, its picture has a margin of half the canvas on each side, so content moved in from outside isn't cut off.
  - **A shader layer:** transparent. It's the size of the layer, with the same margin when its clip is off.

## Positions and units

`uv` covers the whole input, and the input isn't always the canvas. With clip off, a Layer below filter's input and a shader layer have a margin around the canvas, so `uv = (0.5, 0.5)` is still the canvas's center, but `uv = (0, 0)` is outside the canvas, beyond its top-left corner. A shader that places things on the canvas should go through these helpers rather than use `uv` directly; then it looks the same with clip on or off, at every output size and preview scale.

| Name | Meaning |
|---|---|
| `uv_to_units(uv)`, `units_to_uv(p)` | Between `uv` and units from the canvas center, y down. Units are those of the transform and of `units` params: 1 unit is 1 pixel of a 1080p output, on its short side. |
| `uv_to_canvas(uv)`, `canvas_to_uv(p)` | Between `uv` and a point from the canvas center, y down, where the canvas is 1 wide: x runs from −0.5 to 0.5 across it, and y by the same scale (−0.28…0.28 on a 16:9 canvas), so shapes keep their proportions |
| `input.size` (`vec2f`) | The input's size in pixels |
| `input.canvas` (`vec2f`) | The canvas's size in the input's pixels: the same as `input.size`, except with the clip-off margin, where it's smaller |
| `input.center` (`vec2f`) | The canvas center's position in the input, in pixels |
| `input.px_per_unit` (`f32`) | Pixels per unit, which changes with the output size and preview scale |

- **A distance in units** becomes a distance in `uv` by `d * input.px_per_unit / input.size`, as in the example's `shift`.
- **Pixel sizes change** with the preview scale. A shader that thinks in pixels (`uv * input.size`) looks different at ½ preview than in export; one that thinks in units or canvas widths doesn't.

## Colors

- **Colors are straight** (not premultiplied), both from `sample_input` and from `pixel`.
- **With linear blending on** (a project setting), colors are linear light: mixing, adding and blurring them behave like light. With it off, they're the sRGB-encoded numbers, as everywhere else in mvs. Color params follow the same setting.
- **`to_linear(rgb)` and `from_linear(rgb)`** convert to and from linear light whatever the setting, for math that needs it (a gamma or exposure change, say).
- **`linear_to_oklab(c)` and `oklab_to_linear(lab)`** convert linear light to and from [OKLab](https://bottosson.github.io/posts/oklab/), for perceptual changes such as hue and saturation.

## Reserved names

Every name above is the host's: `t`, `frame`, `fps`, `dt`, `seed`, `params`, `Params`, `audio`, `tempo`, `input`, `linear_blending`, the functions and the constants. So are names that start with `mvs_`, and types that start with `Mvs`. Declaring one again is an error, such as ``line 8: redefinition of `t` ``.

A shader can't declare bindings (`@group`, `@binding`) or `override`s of its own: the host owns the pipeline's layout.

## Hot reload and errors

- **Saving the file** reloads it in the preview: mvs watches its folder.
- **A version with an error** leaves the last version that compiled running. The layer list shows `error` on the layer's row, and the inspector shows the message with the line in your file: `line 38: no definition in scope for identifier: spectrumm`. Fixing the file clears it.
- **A file that has never compiled** passes its input through (a filter) or draws nothing (a shader layer), and so does a missing file. A missing file is also a warning when the project opens, and the layer is saved back unchanged.
- **In export,** every shader the project uses is read and checked before the export starts. If any is missing or doesn't compile, the export doesn't start, and the message lists each one with its error.

## GPU hangs

A shader runs on the GPU and can't be stopped once it's started. A loop that never ends, or a shader too slow for the output size, makes the GPU stop responding. After about 2 seconds, Windows resets the GPU, which its documentation calls Timeout Detection and Recovery (TDR). mvs loses its GPU device in the reset.

- **mvs can't recover from that yet:** expect it to stop drawing or to close, and unsaved changes to be lost. A recovery file is planned. Until then, save before trying a shader with loops.
- **Keep loops bounded** by a constant or a param with a `max`, never by a value that can grow without limit.
- **Think in export size:** `pixel` runs once per output pixel, so a shader that's fast in a ½-scale preview does 4 times the work in export, and 16 times at 4K. Keep the work per pixel modest.

## Starting points

- **The built-in filters** are written in the same format, so they're examples too: [`color_adjust.wgsl`](../../crates/mvs-render/src/filter/color_adjust.wgsl) and [`kaleidoscope.wgsl`](../../crates/mvs-render/src/filter/kaleidoscope.wgsl). Their manifests have an `id`, which only built-ins can have: remove it in a copy. Blur isn't a shader file: it's built into mvs.
- **The prelude**, [`prelude.wgsl`](../../crates/mvs-render/src/filter/prelude.wgsl), is the code mvs puts before every shader, with every name above.
