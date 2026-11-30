# mvs Lua API

For WGSL shaders (filters and shader layers), see [SHADERS.md](SHADERS.md).

## Example script file

A script is one `.lua` file. Everything at its top level is optional:

```lua
meta = {
  mode = "pixel",
  resolution = {480, 270}
}
params = {
  count = {200, min = 1, max = 5000}
}

-- assets must be loaded at the top level
local img = load_image("sprites/ship.png")
local fnt = load_font("Inter", {weight = 700})

function init() end
function update(dt) end
function draw() end
```

## `meta` settings

| Key | Values | Default |
|---|---|---|
| `name` | string | |
| `mode` | `"vector"`, `"pixel"` | `"vector"` | |
| `resolution` | `{w, h}`, the buffer in pixels | the project's output size |
| `fit` | `"stretch"`, `"contain"`, `"cover"`: how the buffer is placed on the canvas, as for an image layer | `"stretch"` |
| `filter` | `"nearest"`, `"smooth"`: how the buffer is scaled onto the canvas | `"smooth"` in vector mode, `"nearest"` in pixel mode |
| `seek` | `"reset"`, `"resimulate"` (see [Seek modes](#seek-modes)) | `"reset"` |
| `origin` | `"topleft"`, `"center"` | `"topleft"` |

### Vector mode `meta` settings
| Key | Values | Default |
|---|---|---|
| `persist` | `true` keeps the canvas between frames | `false` |

### Pixel mode `meta` settings
| Key | Values | Default |
|---|---|---|
| `edges` | `"clip"`, `"wrap"` (see [Edges](#edges)) | `"clip"` |
| `palette` | `true` stores palette indices instead of colors | `false` |


## `params`

Each entry is `name = {default, options…}` and shows as a field in the inspector:

```lua
params = {
  count  = {200, min = 1, max = 5000, on_change = "restart"}, -- integer: whole default (and step)
  speed  = {1.5, min = 0, max = 10, step = 0.1},       -- number
  color  = {"#ff0080"},                                -- color: #rrggbb[aa]
  trails = {true},                                     -- boolean
  shape  = {"circle", choices = {"circle", "square"}}, -- dropdown menu
  title  = {"Night drive"},                            -- text
  label  = {"#1", type = "text"},                      -- an explicit type overrides inference
}
```

- **Types** are inferred from the default:
  - A number is an **integer** param when its default, and its step if given, are whole numbers. Without `min` and `max` its range is unbounded.
  - A string with `choices` is a **choice**.
  - A string that looks like a hex color is a **color**.
  - Any other string is **text**.
- **`type`** forces the type: `"number"`, `"bool"`, `"color"`, `"choice"` or `"text"`.
- **`step`** (a number above 0) is how far a drag in the inspector moves the value per pixel, and sets how many decimals the field shows. Values aren't snapped to it.
- **`on_change`** says what an edit does in the preview. With `"draw"` (the default), `draw()` runs again at the frame, so a param only `draw()` reads shows at once, even while paused. With `"restart"`, the layer starts over at the playhead, for a param that `init()` or `update()` reads. Paused, it follows the seek mode; playing, it's always a reset. Keyframes and modulation never restart. The inspector shows such params' labels in italics.
- **Reading values:** `params.<name>` holds the effective value. Number params can be modulated, so the value includes modulation, clamped to the declared range and rounded for integers.
- `params` is read-only, and `pairs(params)` doesn't work on it.

- **Editing the declaration** keeps the values of params whose names stay the same. New params start at their defaults.

## Globals

| Global | Meaning |
|---|---|
| `t` | Layer time in seconds: project time minus the layer's in point |
| `frame` | Frame number, counted from the layer's first frame |
| `fps`, `dt` | The project's fps, and `1/fps` |
| `W`, `H` | The buffer size in pixels: `meta.resolution`, or the project size. Preview scale never changes them. |
| `params` | The effective param values (see [`params`](#params)) |
| `audio` | The current frame's audio, below |
| `tempo` | The project tempo at `t`, below |

`audio`:

| Field | Meaning |
|---|---|
| `rms`, `bass`, `mid`, `treble` | Loudness and three bands. The band edges are project settings. |
| `spectrum[1..128]` | The spectrum in 128 bins |
| `spectrum_raw[1..1024]` | The full-resolution spectrum, computed on first use in a call |
| `waveform[1..1024]` | Mono samples centered on the current frame, computed on first use in a call |
| `band(lo_hz, hi_hz)` | The level between two frequencies |

While the audio is still decoding or being analyzed, these read silence.

`tempo`:

| Field | Meaning |
|---|---|
| `bpm` | Beats per minute |
| `beat`, `bar` | Beats and bars since the first beat, fractional (negative before the first beat) |
| `beat_phase`, `bar_phase` | Their fractional parts, 0…1 |

## Shared calls (both modes)

These work the same way in both modes, apart from the [pixel mode differences](#how-shared-calls-behave-in-pixel-mode).

### Drawing state

| Call | Meaning |
|---|---|
| `cls([col])` | Clear the buffer. Default: transparent. |
| `color(col)` | Set the current color |

### Shapes

| Call | Meaning |
|---|---|
| `pset(x, y, [col])` | One pixel |
| `line(x0, y0, x1, y1, [col])` | A line, both endpoints included |
| `rect(x0, y0, x1, y1, [col])` / `rectfill(…)` | Rectangle outline / filled, both corners included |
| `box(x, y, w, h, [col])` / `boxfill(…)` | Rectangle outline / filled, by size |
| `circ(x, y, r, [col])` / `circfill(…)` | Circle outline / filled |
| `poly(points, [col])` / `polyfill(…)` | Polygon outline / filled, from `{x1, y1, x2, y2, …}`. The fill uses the nonzero rule. |

### Text

| Call | Meaning |
|---|---|
| `fnt = load_font(name, [{weight = 400, italic = false}])` | Top level only. `name` is tried as a font file relative to the script's folder (TTF, OTF, WOFF, WOFF2), then as an installed family (case-insensitive), then falls back to Inter with one line in the log. `weight` is 100…900. `tostring(fnt)` names the font. |
| `font(fnt, [size])` | Set the current font and size, in buffer pixels. `font(nil, 32)` only changes the size. A size of 0 or less draws nothing. |
| `w, h = text(str, x, y, [col])` | Draw text with `(x, y)` at the top-left of the first line. `\n` breaks lines. Returns the size drawn. |
| `w, h = text_size(str)` | The size `text` would draw, without drawing. Works anywhere: outside `draw()` it measures in the mode's default font. |

- **Default fonts:** the pen starts at Inter 16 in vector mode, and Inter 12 in pixel mode.
- **Layout:** the line height is 1.2 × the size. Text isn't wrapped. One call takes at most 100,000 bytes.
- **Bundled font:** `load_font("Inter")` is bundled with mvs.
- **Pixel mode hints text** so its strokes land on whole pixels. Sizes round to whole pixels, and every size draws at its own size. Below about 7 pixels, text is hard to read in any font.

### Images

| Call | Meaning |
|---|---|
| `img = load_image(path)` | Top level only. A PNG or JPEG, relative to the script's folder. `img.w`, `img.h` are its size, and `tostring(img)` names the file. |
| `spr = img:sprite(sx, sy, sw, sh)` | Part of an image, used like an image. Relative to `img`'s own part, so sprites of sprites work. The rectangle must lie inside it. |
| `image(img, x, y, [w, h])` | Draw an image or sprite at its size, or stretched to `w × h` (give both or neither). A negative `w` or `h` flips it. |

- **Paths** must stay inside the script's folder: an absolute path or `..` is an error.
- **A missing or broken file** is an error: `couldn't load image sprites/ship.png: …`.
- **`image` ignores the current color**, and doesn't set it.
- **Rotating an image:** use the transform stack (`push`, `translate`, `rotate`), in vector mode only.

### Helpers

| Call | Meaning |
|---|---|
| `rgb(r, g, b, [a])`, `hsv(h, s, v, [a])` | Build a color (see [Coordinates and colors](#coordinates-and-colors)) |
| `rnd()` / `rnd(n)` / `rnd(a, b)` | A random number in `[0, 1)`, between 0 and `n`, or between `a` and `b`. Never the upper bound. The arguments can be in either order: `rnd(-4)` is in `[−4, 0)`. |

## Vector mode only

The default mode. Shapes are anti-aliased at the buffer's resolution, and are drawn on the GPU.

| Call | Meaning |
|---|---|
| `stroke(width)` | Line width in buffer pixels (default 1) |
| `blend(mode)` | `"normal"`, `"add"` or `"screen"`, for the draws that follow. The layer itself still composites with any of the layer blend modes. |
| `push()` / `pop()` | Save / restore the current transform |
| `translate(x, y)` | Move the origin |
| `rotate(a)` | Rotate by `a` radians, clockwise on screen |
| `scale(sx, [sy])` | Scale. `sy` defaults to `sx`. |
| `transform(a, b, c, d, tx, ty)` / `transform()` | Replace the current transform with `x' = a·x + b·y + tx`, `y' = c·x + d·y + ty`, or reset it to none. It's relative to `meta.origin`, and leaves the stack alone. Note the row-by-row order, unlike the HTML canvas's `setTransform`. |
| `a, b, c, d, tx, ty = get_transform()` | The current transform, in `transform()`'s order |
| `fade(amount)` | Multiply the persisted canvas by `1 − amount`, for trails (with `meta.persist`) |

- **Outlines:**
  - `rect` and `box` outlines lie inside the box, so a stroke of 1 covers exactly its edge pixels.
  - `circ` and `poly` strokes are centered on the outline.
  - `line` and `poly` have round caps.
- **Anti-aliasing:** `polyfill` isn't anti-aliased; everything else is.
- **Text and images** follow the transform stack and `blend()`. Text scaled up with `scale()` goes soft.
- **Persistence:** the buffer clears every frame, unless `meta.persist = true`. A persisted canvas is cleared on a fresh start, and when the preview scale changes with `meta.resolution` unset. The preview draws only the frames it shows, so its trails can be shorter than export's.
- **`pget`** raises "only works in pixel mode".

## Pixel mode only

`meta.mode = "pixel"`. The buffer is an array of pixels in memory, and the API writes into it directly.

| Call | Meaning |
|---|---|
| `pget(x, y, [alpha])` | Read a pixel: `0xrrggbb`, or with `alpha` true, the color as `rgb()` returns it, so `pset(x, y, pget(x, y, true))` copies alpha too. In palette mode, the index. |
| `peek(i)` / `poke(i, v)` | Read or write buffer element `i`, counted row by row from the top-left pixel (0-based, `0 … W*H−1`), whatever `meta.origin` is. Values are packed `0xAARRGGBB`, or palette indices in palette mode, so `poke(i, peek(i))` changes nothing. `poke` wraps its value modulo 2^32 (256 in palette mode). |
| `pal(i, col)` / `pal()` | Palette mode: set entry `i`, or reset the whole palette |
| `w, h = text_line(str, x, y, [size], [col], [opts])` | Text in the built-in line font, drawn with lines, so it scales smoothly to any `size` (the letter height in pixels, default 8; fractions work). Capitals only: lowercase draws as capitals. Legible from size 4. `\n` breaks lines. `opts` sets `spacing` (between letters, default `size / 8`, at least 1), `line_spacing` (between lines, default `size / 2`, at least 2) and `wrap` (a width in pixels; letters past it start a new line; off by default, for scrollers). Returns the box drawn. |
| `font_line([glyphs])` | Set `text_line()`'s glyphs for the rest of this `draw()`, or with no argument (or `nil`) go back to the built-in ones; every `draw()` starts with the built-in ones. `glyphs` maps a character to a list of lines, each a flat list of `x, y` pairs in a 1 × 1 cell (x right, y down): `{ a = {{0,1, 1/2,0, 1,1}, {1/4,2/3, 3/4,2/3}} }`. A number key is its digit (`[7]` is `"7"`). The table is copied, so changing it later changes nothing. A character missing from the set tries its lowercase, then leaves a gap. |

### How shared calls behave in pixel mode

- **The buffer persists between frames.** `cls()` clears it, so reading the previous frame is just not clearing. It starts clear on every fresh start, and when the size or `meta.palette` changes. A hot reload keeps it.
- **No blending:** every call writes its color as it is, alpha included, replacing what was there.
- **Rounding:** coordinates round down to whole pixels, and `r` rounds down too. `circfill` covers pixels whose distance from the center is below `r + ½`, and `r = 0` is one pixel.
- **Lines** include both endpoints: `max(|dx|, |dy|) + 1` pixels.
- **`polyfill`** fills the pixels whose centers are inside.
- **`text`** has no anti-aliasing: a pixel is set where a glyph covers at least half of it.
- **`image`** scales by the nearest pixel. Pixels at least half opaque are written opaque, and the rest are skipped. It's an error in palette mode.
- **Not available:** the vector-only calls raise `stroke() only works in vector mode` and the like.

### Edges

`meta.edges` applies to every pixel-mode call. Out-of-range access is never an error.
- **`"clip"` (default):** pixels outside the buffer are skipped, and `pget` and `peek` return 0 (`pget(x, y, true)` returns transparent).
- **`"wrap"`:** coordinates wrap to the opposite edge, and `peek` and `poke` wrap the index modulo `W*H`.

### Palette mode

With `meta.palette = true`, the buffer holds one index per pixel, 0…255, and a 256-entry palette maps indices to colors as the frame is shown. So changing an entry with `pal` recolors every pixel using it at no cost, which makes palette cycling cheap.
- **The default palette** is xterm's 256 colors, with entry 0 transparent.
- **The starting color** is index 15, which is white in the default palette.

---

## Lifecycle

- **The order of calls:**
  - **`init()`** runs on the layer's first visible frame, and on every reset.
  - **`update(dt)`, then `draw()`,** run on each visible frame. `dt` is always `1/fps`.
  - **Outside the layer's in/out range**, nothing is called and state is kept.
- **Phases:**
  - **Drawing calls work only inside `draw()`.** Calling one at the top level, in `init()` or in `update()` raises `cls() draws, so it can only be called in draw(), not in update()`. Setting the pen (`color`, `font`, `stroke`, `blend`, `push`…) counts as drawing.
  - **`load_image` and `load_font` work only at the top level.** A script that picks an asset by a param loads every choice up front.
  - **Helpers that don't draw work anywhere:** `rgb`, `hsv`, `rnd`, `text_size`, `img.w`, `img.h` and `img:sprite`.
- **`draw()` can run more than once per frame:** while paused, editing a param redraws the frame. Keep state changes in `init()` and `update()`, or the preview drifts from export.
- **The pen resets at the start of every `draw()`:** white, stroke 1, normal blending, an empty transform stack, and the mode's default font. So a frame never depends on what an earlier frame left set.

### Seek modes

- **`"reset"` (default):** after a seek, the script starts fresh at the seek time and runs `init()` there.
- **`"resimulate"`:** after a seek, the script starts fresh at the layer's in point, then `update(dt)` steps every frame up to the target without drawing. The steps run in chunks, with a progress bar and Cancel, and Cancel falls back to reset. The result matches playing continuously to that point.
- **A fresh start is a new Lua state** running the script, then `init()`. Nothing left in globals survives, and `math.random` and `rnd` restart from the layer's seed. The **Reset** button in the inspector does the same.

### Hot reload

- **Saving the script** compiles it again:
  - If it doesn't compile, or its declarations are invalid, the last good version keeps running and the error shows.
  - Otherwise the chunk runs again **in the same Lua state**. Functions are replaced and state is kept. `init()` isn't called again, so press Reset to start over.
- **Saving a file the script loads** (an image or font) reloads the script the same way, so its top-level loads read the new file.

## The Lua environment

- **Language:** scripts run on LuaJIT (Lua 5.1), with the JIT compiler on.
- **Available:** the base functions, plus `string`, `table`, `math`, `bit` and `coroutine`.
- **Removed:** `os`, `io`, `package` and `require`, `debug`, `jit`, `ffi`, `dofile`, `loadfile` and `string.dump`. `load` and `loadstring` accept source text only, never bytecode.
- **`print`** writes to the layer's log. The inspector shows the last 200 lines.
- **Randomness:** `math.random`, `math.randomseed` and `rnd` all draw from one stream, seeded from the layer's seed. So output is the same on every run, in preview and export.

## Coordinates and colors

- **The buffer:** coordinates are buffer pixels, 1:1, and so are stroke widths, font sizes and image sizes.
- **The origin:**
  - **Top-left (default):** y points down, with `x ∈ [0, W)` and `y ∈ [0, H)`.
  - **`meta.origin = "center"`:** `(0, 0)` is the middle, with `x ∈ [−W/2, W/2)` and `y ∈ [−H/2, H/2)`. With an even size, pixel `(0, 0)` is the one just below and to the right of the exact center.
- **Pixels:** pixel `(x, y)` is the cell from `(x, y)` to `(x + 1, y + 1)`. Pixel mode rounds coordinates down; vector mode keeps fractions.
- **Rectangles include both corners:**
  - `rect(x0, y0, x1, y1)` is `x1 − x0 + 1` pixels wide, and the corners may come in either order.
  - `rect(x, y, x, y)` is one pixel, and `rect(0, 0, W − 1, H − 1)` is the whole buffer.
- **Boxes take a size:** `box(x, y, w, h)` is `rect(x, y, x + w − 1, y + h − 1)`. A `w` or `h` below 1, or NaN, draws nothing.
- **Content outside the buffer is never drawn.**

**Colors** (`col` below) can be given as:
- a hex string, `"#ff0080"`, or with alpha, `"#ff008080"`
- a number, `0xff0080` (always opaque)
- `rgb(r, g, b, [a])` or `hsv(h, s, v, [a])`, with components 0…1. `hsv`'s hue wraps. These return a number that carries alpha.
- in palette mode, a palette index, a whole number 0…255

**Colors stick**, as in PICO-8: a `col` passed to a drawing call sets the current color, so later calls can leave it out. `cls(col)` is the exception, since its color is only the clear color. The color starts white in every `draw()`.

## Errors and limits

- **Error messages** read `file:line: message`, with up to six traceback lines from the script.
- **A runtime error in `update` or `draw` freezes the layer.** Its last good frame stays, with the error shown over it, until a save fixes it.
- **In export,** any script error stops the export: `script error in layer "name": file:line: message`.
- **The watchdog:** a call that runs longer than 2 s in preview, or 10 s in export, marks the layer **hung**. Its thread is abandoned and keeps using one CPU core until the app restarts. Saving a new version starts a fresh one.
- **Vector mode limits:** each `draw()` takes at most 1,000,000 drawing calls, a polygon at most 100,000 points, and the transform stack at most 1,024 nested `push()`es.
  - Going past a limit is an error. So are a bad color, an odd number of polygon coordinates, an unknown blend mode and `pop()` without `push()`.
  - Non-finite or huge numbers aren't errors: what can't be drawn is skipped.
- **Pixel mode** never errors on coordinates or indices, whatever their values: NaN and infinite coordinates draw nothing.
