# Script drawing API: vector and pixel modes

_Roadmap: Phase 1 / `script`: vector mode API, pixel mode API (palette, previous frame)_

## Goal

A small drawing API in the spirit of PICO-8, where the same calls work in both modes. Vector mode is fast and anti-aliased at full resolution. Pixel mode gives direct pixel access. No script can crash the app. The scripting reference, `docs/scripting/API.md`, gathers this spec's calls with `script-runtime.md`'s declarations and globals; a change to the API updates it too.

## Behavior

### The buffer

- **Every script draws into a buffer of `meta.resolution` pixels**, in both modes. Unset, it's the project's output size.
  - **Vector mode:** the buffer is a GPU texture, and shapes are anti-aliased at its resolution.
  - **Pixel mode:** the buffer is the CPU array described under Pixel mode.
- **Coordinates are the buffer's pixels, 1:1.** `W`, `H` = `meta.resolution`. Stroke widths, font sizes and image sizes are in buffer pixels too. Script coordinates never depend on canvas units (`compositor.md`).
- **The buffer is then placed on the canvas** like an image layer's image (`compositor.md` → Image layer), in the layer texture, before the layer transform:
  - **`meta.fit`** (default `"stretch"`), with the image layer's meaning: `"stretch"` fills the canvas exactly, ignoring the aspect ratio; `"contain"` shows the whole buffer with transparent bars; `"cover"` fills the canvas and crops the overflow.
  - **`meta.filter`** scales it, in both modes: `"nearest"` keeps buffer pixels as sharp blocks, `"smooth"` interpolates. The default is `"smooth"` in vector mode, whose shapes are already anti-aliased, and `"nearest"` in pixel mode, whose point is crisp pixels. A buffer shrunk with `"smooth"` uses mipmaps, like image layers.
  - The filter applies only to this step, buffer → layer texture. Compositing the layer under its transform always samples smoothly (`compositor.md`), whatever the filter.
  - With `meta.resolution` unset, the buffer matches the canvas, so fit and filter change nothing.
- **Small buffers are cheap.** A 320×180 buffer costs a 320×180 texture or array, however large the project is.
- **Sprites:** a script drawn at its own pixel size on a larger canvas uses `contain` and a layer scale, the same as an image layer added at its native size (`layer-list-inspector.md`).
- **Preview scale:** with `meta.resolution` unset, a **vector** buffer renders at the preview size (Half preview: half the width and height), so the GPU shades fewer pixels. The script doesn't see it: `W`, `H` and all coordinates stay in project pixels, and the draw list is mapped onto the smaller texture. The Lua side costs the same at any preview scale. A change of preview scale clears a `meta.persist` buffer, because its texture changes size.
  - An explicit `meta.resolution` keeps its size at every preview scale, so a low-resolution look shows the same in preview and export.
  - Pixel mode always keeps its size, because its contents are script state.
- **Content outside the buffer is never drawn.** Turning the layer's clip toggle off keeps what's in the buffer whole under the layer transform, but nothing outside the buffer exists. Before this change, vector shapes past the canvas edge showed with clipping off.

### Coordinates and colors

- **The origin is the top-left corner** by default, with y pointing down. Coordinates run over `x ∈ [0, W)` and `y ∈ [0, H)`.
  - `meta.origin = "center"` puts `(0, 0)` at the buffer's center instead, with `x ∈ [−W/2, W/2)` and `y ∈ [−H/2, H/2)`. With an even resolution, pixel `(0, 0)` is the one just below and to the right of the exact center.
- **Pixel mode** rounds coordinates down to whole pixels. **Vector mode** keeps fractions: `x = 10.5` is half a pixel to the right of `x = 10`.
- **A pixel `(x, y)` is the cell from `(x, y)` to `(x + 1, y + 1)`**, in both modes, so `pset(x, y)` covers that 1×1 square.
- **Rectangles include both corners.** `rect` and `rectfill(x0, y0, x1, y1)` cover the pixels from `(x0, y0)` to `(x1, y1)` inclusive, so the width is `x1 − x0 + 1` and the height `y1 − y0 + 1`. The corners may be given in either order.
  - `rect(x, y, x, y)` is the single pixel `(x, y)`, the same as `pset(x, y)`.
  - `rect(0, 0, W − 1, H − 1)` covers the whole screen (with the top-left origin).
  - In vector mode the box is `[min(x0, x1), max(x0, x1) + 1) × [min(y0, y1), max(y0, y1) + 1)`.
- **Boxes take a size instead of a second corner.** `box` and `boxfill(x, y, w, h)` draw the same pixels as `rect` and `rectfill(x, y, x + w − 1, y + h − 1)`. `w` and `h` are counts of pixels. If either is below 1, or not a number like NaN, the call silently draws nothing.
- **Colors** can be given as:
  - a hex string: `"#ff0080"` or `"#ff008080"` (with alpha)
  - a number: `0xff0080`
  - `rgb(r, g, b, [a])` or `hsv(h, s, v, [a])`, with components in 0…1
  - in palette mode, a palette index, 0…255
- **Colors stick**, as in PICO-8: a color passed to a drawing call (`pset`, `line`, `rect`, `rectfill`, `box`, `boxfill`, `circ`, `circfill`, `poly`, `polyfill`, `text`) becomes the current color, as if `color(col)` had been called first, so later calls can omit it. `cls(col)` is the exception: its color is only the clear color. The current color starts white in every `draw()`.

### Shared API (both modes)

| Call | Meaning |
|---|---|
| `cls([col])` | Clear (default transparent) |
| `color(col)` | Set the current color, used when `col` is omitted. Passing `col` to any drawing call except `cls` also sets it (see Coordinates and colors). |
| `pset(x, y, [col])` / `pget(x, y, [alpha])` | Single pixel. `pget` is pixel mode only: it returns `0xrrggbb`, or with `alpha` true the color as `rgb()` returns it, so `pset(x, y, pget(x, y, true))` copies alpha too; in palette mode, the index. |
| `line(x0, y0, x1, y1, [col])` | Line |
| `rect` / `rectfill(x0, y0, x1, y1, [col])` | Rectangle outline / filled, both corners included (see Coordinates and colors) |
| `box` / `boxfill(x, y, w, h, [col])` | Rectangle outline / filled by size: the same as `rect` / `rectfill(x, y, x + w − 1, y + h − 1)`; nothing if `w` or `h` is below 1 |
| `circ` / `circfill(x, y, r, [col])` | Circle outline / filled |
| `poly` / `polyfill(points, [col])` | Polygon from `{x1, y1, x2, y2, …}` |
| `fnt = load_font(name, [{weight, italic}])` | A font file relative to the script's folder, else an installed family, else Inter (see Text and images). Top level only. |
| `font(fnt, [size])` | Set the current font and size in buffer pixels (default: Inter at 16 in vector mode, at 12 in pixel mode) |
| `w, h = text(str, x, y, [col])` | Text in the current font, `(x, y)` the top-left of the first line box; `\n` breaks lines. Returns the size drawn. |
| `w, h = text_size(str)` | The size `text` would draw, without drawing |
| `img = load_image(path)` | PNG or JPEG relative to the script's folder. Top level only. `img.w`, `img.h` are its size. |
| `spr = img:sprite(sx, sy, sw, sh)` | A handle to part of an image (sprite sheets), used like an image |
| `image(img, x, y, [w, h])` | Draw an image (or sprite) at its size, or stretched to `w × h`. Rotate with the transform stack. |
| `rnd()` / `rnd(n)` / `rnd(a, b)` | A random number in `[0, 1)`, between 0 and `n`, or between `a` and `b`. Never the upper bound. It draws from the same layer-seeded stream as `math.random` (`script-runtime.md`), and works in `init`, `update` and `draw`. |

Vector mode only:

| Call | Meaning |
|---|---|
| `stroke(width)` | Line width in buffer pixels (default 1) |
| `blend(mode)` | `"normal"`, `"add"` or `"screen"`, for subsequent draws (see Vector mode → Blending) |
| `push()` / `pop()` / `translate(x, y)` / `rotate(a)` / `scale(sx, [sy])` | Transform stack |
| `transform(a, b, c, d, tx, ty)` / `transform()` | Replace the current transform with `x' = a·x + b·y + tx`, `y' = c·x + d·y + ty`, or reset it to none. Relative to `meta.origin`; the stack is untouched, so `pop()` still restores what `push()` saved. Row by row, unlike the HTML canvas's `setTransform`, which is column by column. |
| `a, b, c, d, tx, ty = get_transform()` | The current transform, in `transform()`'s order |
| `fade(amount)` | Multiply the persisted canvas by `1 − amount` (for trails, see below) |

Pixel mode only:

| Call | Meaning |
|---|---|
| `peek(i)` / `poke(i, v)` | Read or write buffer element `i`, counted row by row from the top-left pixel (0-based, `0 … W*H−1`), regardless of `meta.origin`. Values are packed `0xAARRGGBB`, or palette indices in palette mode. |
| `pal(i, col)` / `pal()` | Set palette entry `i` / reset the palette (palette mode). The default palette is xterm's 256 colors, with entry 0 transparent. |

### Edge behavior (pixel mode)

`meta.edges` sets what happens outside the buffer. It applies to every pixel-mode call:
- **`"clip"` (default):** out-of-range pixels are skipped, and `pget` and `peek` return 0 (`pget(x, y, true)` the transparent color).
- **`"wrap"`:** coordinates wrap to the opposite edge, so a circle drawn half off the right side reappears on the left. `peek` and `poke` wrap the index modulo `W*H`.

**Out-of-range access is never an error and can never crash the app.**

### Text and images

_Designed 2026-11-11. Built in both modes (pixel mode's text and images under Pixel mode)._

- **Loading happens only at the chunk's top level**, as the script loads: `local img = load_image("sprites/ship.png")`. `load_font` and `load_image` raise an error in `init`, `update` and `draw`. A script that picks an asset by param loads every choice up front.
- **The worker loads the file itself**, synchronously, through a cache shared by all layers and keyed by resolved path. Lua gets a handle; the draw list carries it. So export never waits for files, and a reset, a resimulation or a hot reload doesn't decode again. A cache entry is dropped when the file changes or no layer uses it any more.
- **Paths are relative to the script's folder**, and must stay inside it or its subfolders: an absolute path or `..` is an error. So the script library can copy a script's folder as a unit.
- **A missing or broken file is a Lua error**, `file:line: couldn't load image sprites/ship.png: …`: the layer freezes, and export stops, like any script error.
- **Fonts resolve by fallback:** `load_font(name)` tries `name` as a font file (TTF, OTF, WOFF, WOFF2), then as an installed family, then uses Inter (bundled) and writes one line to the print log: `no font file or installed family "name"; using Inter`. A file that exists but can't be decoded is an error. The optional table picks `weight` (100…900, default 400) and `italic` (default false), from a family, a variable font or a collection.
- **The size is pen state:** `font(fnt, [size])` sets the face and the size in buffer pixels. The pen starts every `draw()` white, with Inter at 16 in vector mode and at 12 in pixel mode.
- **Pixel-mode text is hinted** for 1-bit output: the font's own hints, or an autohinter for a font without them (Inter), move each glyph's strokes onto whole pixels, so thin strokes don't break up. The size rounds to whole pixels, glyphs sit on whole pixels, their hinted widths apart, and each size draws at its own size, so text grows with the size (a short word can keep its width for one step, but never narrows). Below about 7 pixels no outline font stays legible. `load_font("Inter")` is the bundled Inter (its family is named "Inter Variable").
- **Helpers that don't draw work anywhere:** `text_size`, `img.w`, `img.h` and `img:sprite`. `font`, `text` and `image` are drawing calls.
- **Text and images follow the transform stack and `blend()`**, like shapes. `image()` draws at the image's size unless `w, h` are given; rotation is `push()`/`translate()`/`rotate()`, which makes the pivot explicit.
- **Images** sample by `meta.filter`: nearest, or smooth with mipmaps when shrunk. Their colors are handled as image layers' are (`compositor.md`).
- **Hot reload covers assets:** each worker reports the paths its chunk loaded, and the app watches their folders as it does the script's (`script-runtime.md` → Hot reload). Saving an asset drops its cache entry and counts as a new version of the script, so the chunk runs again in the same state and its top-level loads read the new file.
- **Code moves:** image decoding and the font database move from `mvs-render` down to where the worker can use them (`mvs-script`, or a small module both share). Script assets bypass `MediaSource` and the project's media list.
- **Later, not in the MVP:** text wrapping, tinting images with a color, and glyphs rasterized at their size after the transform.

### Vector mode

- Draw calls append to a **draw list**, which is sent to the main thread and rendered on the GPU in one pass, into the buffer texture.
- **Rendering:**
  - Circles, lines and rectangles are instanced quads with signed-distance anti-aliasing.
  - Polygons are tessellated with `lyon`.
  - Text is shaped on the worker with cosmic-text, the text layers' system, and the draw list carries positioned glyphs. The renderer rasterizes them into a glyph atlas at the pen size, rounded to whole pixels, times the buffer → texture ratio (½ in a Half preview with `meta.resolution` unset, else 1), and draws them as quads. The script's `scale()` scales the quads, so text scaled up goes soft. Glyphs always sample smoothly, whatever `meta.filter`.
- Tens of thousands of primitives per frame should stay well within the frame budget.
- Vector mode has no edges setting: content outside the buffer is simply not drawn.
- **Blending:** `blend()` offers only the modes the GPU's built-in blending does exactly: normal, add and screen. Multiply and difference need the destination's alpha in a way built-in blending can't express, and drawing them exactly would mean grouping shapes into extra passes. The layer itself still composites with any layer blend mode (`compositor.md`). More draw-level modes can be designed later if needed.
- **Persistence:** by default the buffer clears every frame. With `meta.persist = true`, the buffer texture is kept between frames, and `fade(a)` gives cheap GPU trails.

### Pixel mode

- The buffer is a block of memory Rust owns (`uint32_t` colors, or `uint8_t` indices and a palette in palette mode), which the pixel API's Lua code writes through LuaJIT's FFI, held privately by the runtime.
- All pixel-mode calls (`pset`, `line`, `circfill`, `peek`…) are written **in Lua** on top of the buffer, with the edge mode applied, so LuaJIT compiles them along with user code, which is fast.
- The **`ffi` module itself is not exposed**, and neither is the buffer object (sandbox #4 still holds).
- **The buffer persists between frames.** `cls()` clears it, so "previous frame" access is simply not clearing.
- **Upload:** each frame the buffer is copied into a texture, then placed on the canvas with `meta.fit` and `meta.filter` like a vector buffer (The buffer).
- **Palette mode** (`meta.palette = true`) stores indices, one byte per pixel, and a 256-entry palette. `pal` changes one entry, so palette swaps cost nothing per pixel in Lua; the indices go through the palette as the buffer is copied out for upload (Implementation notes).
- **`text()`** rasterizes TTF and OTF glyphs **without smoothing** (alpha threshold at 50%), at buffer resolution, so text looks crisp and pixel-exact when scaled up. It uses the same shaping and fonts as vector mode, rasterized on the worker.
- **`image()`** copies the decoded pixels the worker already holds (Text and images) into the buffer, with the edge mode applied: scaled by nearest pixel, pixels at least half opaque written opaque, the rest skipped. It's an error in palette mode, whose buffer holds indices.
- **No blending:** every pixel-mode call writes its color as it is, alpha included, replacing what was there.
- **Reading the buffer from Rust** for upload requires a small `unsafe` pointer read. It's confined to one module with `#[allow(unsafe_code)]` and a safety comment, and guardrail #17 enforces that (`crates/mvs-script/src/pixel_buffer.rs`).

## Acceptance criteria

- The same script, using only shared calls, runs in both modes with the expected look: smooth in vector mode, crisp pixels in pixel mode.
- With `meta.origin = "center"`, `circfill(0, 0, 50)` is centered in both modes.
- With the default top-left origin, `rectfill(0, 0, W − 1, H − 1)` covers the whole canvas and `rect(x, y, x, y)` is one pixel, in both modes.
- At any project size with `meta.resolution` unset, `boxfill(x, y, w, 1)` at whole coordinates is exactly one output pixel tall at row `y`, and `pset(x, y)` lights output pixel `(x, y)`.
- With `meta.resolution = {320, 180}` on a 1920×1080 project, `stretch`, `contain` and `cover` place the buffer as they place an image of that size, and `filter = "nearest"` shows each buffer pixel as a sharp 6×6 block in both modes.
- 20,000 vector circles per frame render at 60 fps at 1080p on the target PC.
- A 480×270 pixel-mode particle and feedback sketch runs comfortably at 60 fps.
- In wrap mode, a shape crossing an edge reappears on the opposite side. In clip mode it's cut off. Neither mode can raise an error, whatever the coordinates or indices.
- Palette cycling with `pal` in a loop works and is cheap.
- No script can reach `ffi`, `os`, `io` or the raw buffer.
- A top-level `load_image` and `load_font` work in preview and export alike, and export output is the same whether or not the preview loaded the files first. Saving an image the script uses updates the layer without a restart.
- `load_font("Arial")` uses the installed family; an unknown name draws in Inter and logs one line. A path outside the script's folder, or a load in `init`, `update` or `draw`, is an error.

## Guardrails and tests

Implement these before the feature code:
- **#17 Contained unsafe:** `cargo xtask check` fails if `#[allow(unsafe_code)]` appears anywhere outside an allowlist in `xtask` (only the pixel-buffer module, `crates/mvs-script/src/pixel_buffer.rs`).
- **#6 Example scripts** cover both modes. Draw lists and pixel buffers are hashed for determinism.
- **Unit tests (our code only):**
  - Lua rasterizers (line endpoints and pixel counts, `circfill` symmetry)
  - wrap and clip at every edge, plus huge and negative coordinates and indices
  - center vs. top-left origin mapping
  - buffer size from `meta.resolution` and the project size, and its placement for each fit mode (reusing `fit_rect`)
  - inclusive `rect` corners, and `box` matching `rect`
  - color parsing (all forms)
  - draw-list building and batching
  - the transform stack
  - palette upload mapping
  - sticky colors (and `cls` not sticking)
  - asset path confinement, top-level-only loading, the font fallback chain, the shared cache (one decode across fresh states, dropped on change or disuse)
  - `text` and `text_size` agreeing, line breaks, `img:sprite` bounds, glyph size rounding and the buffer → texture ratio
- Not tested: lyon tessellation, font rasterization, or wgpu.

## Implementation notes

Vector mode, decided while building it (`crates/mvs-script/src/draw.rs` and `color.rs`; the GPU side in `crates/mvs-render/src/vector.rs` and `shaders/vector.wgsl`). Images and text are in (below). Sticky colors are in: a `col` argument sets the pen's color before the shape is recorded (`Canvas::shape`), and `cls` reads its color without touching the pen.
- **Draw list.** Each call appends a command holding the shape in the script's own coordinates, the current transform (script coordinates → buffer pixels, including the origin), the color and the blend mode. The renderer maps buffer pixels to the buffer texture's texels, so the list doesn't depend on preview scale.
- **The buffer** (`Vector` and `VectorCanvas` in `crates/mvs-render/src/vector.rs`). Every vector layer draws into its own RGBA16F buffer texture, kept in the frame pipeline between renders: the buffer's size (`meta.resolution`), or the canvas's render size when it's unset, so the preview scale applies. A draw is applied once, so a repaint without a new draw (the preview redrawing while paused) only places the buffer again. The buffer is then drawn into the layer texture as one quad with the image layer's code (`fit_rect` and its quad drawer), with premultiplied alpha, sampled nearest or smooth by `meta.filter()` (the mode's default when unset). A smooth buffer shown smaller than its texture gets mip levels, enough that the last is no larger than shown, regenerated after each draw by halving each level from the one before. The textures are rebuilt, from a clear buffer, when their size, mip count, persist or linear blending changes.
- **The pen starts fresh in every `draw()`**: white, stroke 1, normal blending, an empty transform stack. So a frame never depends on what an earlier one left set. Setting it (`color`, `stroke`, `blend`, `push`…) counts as drawing, so it raises the phase error outside `draw()`.
- **Colors.** Hex strings and numbers as specified. A Lua number can't tell `0x0000ff` from an alpha-carrying value, so `rgb()` and `hsv()` return `2^32 + 0xrrggbbaa`: numbers below `2^24` are opaque `0xrrggbb`, numbers in `[2^32, 2^33)` carry alpha, anything else is an error. Components are 8-bit, as in hex strings. `hsv`'s hue runs 0…1 and wraps.
- **Shapes.** `pset(x, y)` is a 1×1-pixel square from `(x, y)`, and `rect`, `rectfill`, `box` and `boxfill` turn into the box they cover (Coordinates and colors). The `rect` and `box` outline lies **inside** that box, so a stroke of 1 covers exactly its edge pixels, like pixel mode, and a stroke wider than the box fills it (drawn as a filled rectangle when the stroke reaches half the box's width or height). `circ` and `poly` strokes are centered on the outline; `line` and `poly` edges have round caps. `polyfill` uses the nonzero rule and is **not anti-aliased** (lyon's triangles); everything else is. A stroke thinner than a texel is drawn a texel wide with its alpha scaled down, so hairlines stay even. `rotate(a)` takes radians, clockwise on screen (y points down). `pget` raises "only works in pixel mode".
- **Limits, never a crash.** At most 1,000,000 commands per `draw()`, 100,000 points per polygon and 1,024 nested `push()`es; past them, or on a bad color, an odd point count, an unknown blend mode or `pop()` without `push()`, the call raises a Lua error (the layer freezes as usual). Non-finite or huge numbers are recorded; the renderer skips what it can't draw (non-finite values, a transform that collapses the plane, zero alpha), and a panic inside lyon is caught and skips the polygon.
- **GPU.** Circles, rings, lines and rectangles are instanced quads; the fragment shader measures the signed distance in the shape's own coordinates and turns it into one pixel of coverage, so edges stay one pixel wide under any transform. The edge width is the distance's change per pixel, taken from the shape's own gradient direction and the exact screen derivative of the local coordinates, not from `dpdx`/`dpdy` of the distance: those are differences across a 2×2 pixel block, which fold over a shape thinner than about two pixels (in units, a 1-unit `boxfill` at 640×480, 0.44 pixels tall, drew nothing when it fell between two pixel centers of one block; in pixels, the same happens to any shape under a Half preview or a shrinking transform) and smear inner corners. Consecutive commands that draw the same way (shapes or triangles, same blend) share one draw call, all in one render pass. `cls(col)` is a full-target triangle pair that replaces; `fade(a)` one that multiplies by `1 − a` (blend factors zero, one-minus-source-alpha). Blending is on premultiplied colors: add is `s + d` for color, screen `s + d − s·d`, and alpha is `over` for all three.
- **Persist.** A `meta.persist` layer's buffer is two textures (after the latest frame, and before it); without persist it's one, cleared for every draw. Each draw has an id (frame, serial, and an epoch that changes on every fresh start of the script), so a draw is applied once, drawing the same frame again (a hot reload or a param edit while paused) starts from the canvas before that frame instead of fading twice, and a seek reset, a resimulation or Reset starts from a clear canvas. A change of buffer texture size (the preview scale, with `meta.resolution` unset) also clears it. The preview draws only the frames it shows, so with frame skipping its trails are shorter than export's, which draws every frame.
- **Speed.** On the cloud box (release build), 20,000 `circfill` calls with a string color take about 6 ms of Lua per frame on the layer's thread, and building their GPU data about 0.9 ms. The 60 fps target on the target PC isn't measured yet.
- **`transform` and `get_transform`** work relative to the origin: the pen keeps the origin's translation and its inverse, so `transform()` gives the transform a `draw()` starts with in either origin, and `get_transform()` returns what `transform()` would take to rebuild the current one. Like the other pen calls, both work in `draw()` only. `transform` takes six numbers or none; any other count is an error. A collapsed or non-finite matrix is recorded, and the renderer skips what it can't draw.
- **`rnd`** lives in the sandbox next to `math.random` (`crates/mvs-script/src/sandbox.rs`) and takes one number from the same stream per call. Its arguments can be in either order (`rnd(-4)` is in `[−4, 0)`); a value that rounding would push onto the upper bound is moved just below it, and an empty interval (`rnd(3, 3)`) gives its one value.
- **Tests.** Unit: color parsing in all forms, each call's command, inclusive rectangles and `box`, the transform stack and its limits, `transform` and `get_transform` in both origins and under `push()`/`pop()`, both origins, the pen reset, bad arguments, the command limit, draw-list bytes (`mvs-script`); batching, clip-space mapping, hairlines, transformed margins, skipping undrawable shapes, huge coordinates, polylines, nonzero fill, clear and fade colors, mip levels (`vector`); `fit` and the filter's default by mode (`decl`). GPU (`crates/mvs-render/tests/vector.rs`, on a 64×36 project): a centered circle in both origins and its symmetry, coordinates as output pixels at 640×480 and 64×64 (the 1-pixel `boxfill` that once vanished), `rect(0, 0, W − 1, H − 1)` outlining the canvas's edge pixels, a third-of-a-pixel line at every offset against the 2×2 blocks, a smaller buffer stretched with nearest blocks and smooth interpolation, each fit mode, Half preview with and without `meta.resolution`, a larger smooth buffer averaged by its mipmaps (it fails without them), lines, rectangles and polygons, the three blend modes, persist with fade, redrawing a frame on a persisted canvas, determinism.

Images in scripts, decided while building them (`crates/mvs-script/src/assets.rs`; the GPU side in `vector.rs` and `vector.wgsl`'s `vs_image`/`fs_image`):
- **Code moves.** Image decoding and mips (`image.rs`) moved from `mvs-render` to `mvs-script`, which `mvs-render` re-exports as `mvs_render::image`; the sRGB transfer functions moved to `mvs_core::color`. Fonts moved with text (below).
- **The cache** (`AssetCache`) travels in `Options::assets`, so every worker a `ScriptLayers` spawns shares it, and each export (a fresh `Options`) has its own. It holds weak references keyed by resolved path, so an entry lives while a Lua handle or a draw list holds it: a fresh state, a resimulation or a hot reload reuses the decode, and an unused image is freed. Each entry also keeps the file's size and modification time, and a changed file decodes again on its next load even without `forget`. Decoding runs outside the lock; two workers racing on one file keep the first decode.
- **Paths** (`assets::resolve`) split on `/` and `\` on every platform. An absolute path, a drive letter or a `..` is an error, so is a path naming no file. The script's folder comes from `MediaSource::script_dir` (the app's `ScriptFiles::dir`, export's `LoadedMedia`); without one, `load_image` raises "the script has no folder".
- **Handles.** `load_image` returns a userdata `ImageHandle` (the image and the part shown). `img.w`, `img.h` are that part's size, and `tostring(img)` names the file. `img:sprite(sx, sy, sw, sh)` is relative to the handle's own part (so sprites of sprites work), may use fractions, and raises an error unless the rectangle lies inside the part with a size above 0. `image(img, x, y, w)` with only one of `w`, `h` is an error. A negative `w` or `h` flips the image. `image` ignores the pen's color and doesn't set it.
- **Hot reload.** A `Load` reply carries the files the script loads: the running version's plus any a failed newer version tried, so creating a missing file reloads it. `ScriptLayers::assets_changed` forgets those cache entries and resends the script to every layer that loads one (a hung layer gets a new worker, as for a new version). The app's `ScriptFiles` watches the assets' folders too, keeps the event paths that are assets, and hands them to the pipeline in `sync_media`. Checked by the user on Windows (2026-11-28) with a `load_image` script: an image edited and saved in place, resized, replaced by copying over it in Explorer, and deleted then restored each reloaded the layer.
- **GPU.** Each image is an instanced quad (`ImagePrim`) with a texel's margin; the fragment shader samples the part shown (clamped to its edges) and fades the margin with the shapes' box coverage, so image edges are anti-aliased under any transform and exact at whole pixels. Consecutive images of the same image and blend share a batch. `VectorPipeline` uploads each image once, as an image layer's `ImageTexture` (sRGB, straight alpha, mipmaps; premultiplied in the shader), and drops textures no draw list holds. `meta.filter` picks the sampler: linear with mipmaps, or the full-size level's nearest texel. A smooth sprite can bleed its sheet's neighboring pixels at its edges.
- **Determinism.** The draw-list bytes carry a hash of the file's bytes (FNV-1a) and the image's size, not a pointer.
- **Tests.** Unit: path confinement, the cache (one decode while in use, freed when unused, dropped on `forget` and on a changed file), top-level-only loading, handles and sprite bounds, error messages with `file:line`, the reported asset set including a failed version's (`mvs-script`); image batching, flipped sprites' coordinates, zero and non-finite sizes (`vector`); the app's changed-asset bookkeeping (`media`). GPU (`tests/vector.rs`): an image at its pixels, a sprite, stretched, flipped, under rotation and scale with add blending, and a saved file reloading the script.

Text in scripts, decided while building it (`crates/mvs-script/src/fonts.rs`, `load_font` in `assets.rs`, `font`/`text`/`text_size` in `draw.rs`; the GPU side in `crates/mvs-render/src/glyphs.rs`, `vector.rs` and `vector.wgsl`'s `vs_glyph`/`fs_glyph`):
- **Code moves.** The bundled Inter (`crates/mvs-script/fonts/`), font decoding (`decode_font`, `load_font_file`), the family list and the base font database moved from `mvs_render::text` to `mvs_script::fonts`; `mvs_render::text` re-exports the functions the app and export use. The base database (bundled plus installed) is scanned once per process (`base_db`), and text layers and script workers clone it.
- **`load_font`** follows Behavior → Text and images. A name that resolves inside the script's folder and names a file loads it through the shared cache (`AssetCache::font`, like images: weak entries keyed by path, stamped by size and modification time); otherwise it's a family, matched case-insensitively, or Inter with the log line. The resolved path is reported as loaded even when it's not a file, so creating `fonts/x.ttf` later reloads the script; a family name like `"Arial"` adds a harmless watch on `<folder>/Arial`. Without a folder, an absolute path is still an error and other names are families. Weight outside 100…900 is an error. `tostring(fnt)` names the file or family, weight and style. The log line goes through the state's print log (`sandbox::log_line`), so it repeats on every reload.
- **Pen.** `font(fnt, [size])` sets the face, the size or both: `nil` keeps the current face, so `font(nil, 32)` only resizes. A size that isn't above 0 draws nothing and measures 0 × 0. `text_size` works anywhere, with the pen's font in `draw()` and the mode's default font elsewhere, since the pen only exists in `draw()`. `text` returns the same size as `text_size` and sets the sticky color even when there's nothing to draw. The line height is 1.2 × the size (the text layer's default), and the box is the widest line by the line count times the line height; empty text is 0 × 0. At most 100,000 bytes per call, else an error.
- **Shaping** (`fonts::Shaper`, one per script, kept across fresh states): a font system over the base database, and one per font file holding the file's faces as the only ones of their family (as text layers do), both built on first use. cosmic-text lays the text out unwrapped and left-aligned, unhinted positions in floats; consecutive glyphs of one face, weight and synthesis form a `GlyphRun` carrying the face (`cosmic_text::Font`) and a key: a hash of the face's PostScript and family names, index, weight, style, data length and, for a file, the file's hash. The key stands for the face in the draw-list bytes and the atlas, so hashing never reads font data.
- **Rasterizing** (`glyphs.rs`). The raster size is the pen size times the buffer → texture ratio (the square root of the texel-per-buffer-pixel map's determinant: ½ in a Half preview with `meta.resolution` unset), rounded to whole pixels, at most 1,024 (larger text scales its quads up); text rounding to 0 is skipped. swash draws each glyph unhinted, at the weight a variable font's `wght` axis asks for, with cosmic-text's 14° skew for synthesized italic; color glyphs keep only their alpha. When a glyph's pixel lands on exactly one texel (no rotation or `scale()`), its origin snaps to a whole texel, so the common case is crisp; otherwise quads take the transform and sample smoothly.
- **Atlas.** One R8 atlas per `VectorPipeline`, 1,024² at first, packed in shelves with a clear texel around each glyph, kept between frames. When a draw's glyphs don't fit, it starts over in a new texture (doubling up to 4,096²) holding only that draw's glyphs, so passes already encoded keep sampling the old one; glyphs that still don't fit are left out. Glyph quads batch by blend mode like shapes and draw from the atlas with the smooth sampler, whatever `meta.filter`.
- **Tests.** Unit: font decoding, the family list, layout (line boxes, empty text and sizes, the same layout twice, weight changing the key) (`fonts`); `load_font`'s fallback chain, the log line, handles, `text` and `text_size` agreeing in and out of `draw()`, sticky color on empty text, one decode across a restart, and the errors (path confinement, a bad file, a bad weight, loading outside the top level, drawing outside `draw()`, a non-font to `font`) (`script`); raster size rounding and the ratio, glyph rasterization by size and weight, shelf packing, quad and UV placement (`glyphs`); snapping, batching and the Half-preview raster size (`vector`). GPU (`tests/vector.rs`): text inside the box `text` returns at Full and Half preview, a weight-900 file font, `scale()` on 8-pixel text, and text in the determinism test.

Pixel mode, decided while building it (`crates/mvs-script/src/pixel.lua`, `pixel.rs` and `pixel_buffer.rs`; the GPU side in `vector.rs`'s `draw_pixels`):
- **The buffer is Rust's.** `PixelBuffer` (the allowlisted `unsafe` module) allocates the words, zeroed, and frees them; the Lua chunk gets their address as a light userdata and casts it with `ffi`. Without a palette it's `W·H` words of `0xAARRGGBB`; in palette mode, 256 palette words and then `W·H` index bytes. So `text` and `image`, written in Rust, draw straight into it, and copying it out needs no Lua. The same module builds the Lua state with `ffi` (mlua allows that only through `unsafe`); the sandbox moves `ffi` from the globals into the registry before anything else runs, and only the pixel chunk gets it.
- **The API is one Lua chunk** (`pixel.lua`, named `[mvs]`, so error positions and tracebacks skip it), run in every state before the script. It wraps the vector API's globals: each shared call draws into the buffer while a pixel-mode `draw()` runs, and calls the vector version otherwise, which raises the phase error outside `draw()` or draws in vector mode. The pointer is bound by `begin` just before a pixel-mode `draw()` and dropped by `finish` right after, so it's used only then: a coroutine started in `draw()` can't draw later. If `begin` or `finish` fails (only the watchdog's cancel can do that), the state is dropped, since it might hold a stale pointer; Reset or a new version starts fresh. Everything the chunk calls is captured as a local before the script runs, so replacing `math.floor` or `string.format` changes nothing.
- **Never out of bounds, never a long loop.** Every write checks its index against the buffer after the edge mode (NaN and infinite coordinates fail the check and draw nothing). Loops count from 0 to a bound no larger than the buffer, never from a coordinate, since past 2^53 adding 1 to a float doesn't change it. In wrap mode a span, rectangle or filled circle larger than the buffer covers it exactly; a line draws at most `W·H` steps, a `polyfill` taller than the buffer its last `H` rows, and a `circ` with a radius over `2·(W + H)` is drawn at that radius.
- **Shapes.** Coordinates round down, then the origin (`W/2`, `H/2` rounded down) is added. `line` steps along the longer axis, rounding the other half up, so both endpoints are drawn and there are `max(|dx|, |dy|) + 1` pixels. A pixel `(dx, dy)` from a circle's center is inside radius `r` (rounded down) when `dx² + dy² ≤ r² + r`, its distance below `r + ½`; `circ` is the ring between `r − ½` and `r + ½`, and `r = 0` is one pixel. `polyfill` fills the pixels whose centers are inside, by the nonzero rule, as vector mode does; `poly` is lines between the points, closed.
- **Colors.** Numbers below 2^24 become `0xff000000 + n` in Lua; strings and `rgb()`/`hsv()` values go through the vector mode's parser. `pget` returns `0xrrggbb` (alpha dropped, so the value works as an opaque color), and `pget(x, y, true)` `rgb()`'s form, so `pset(x, y, pget(x, y, true))` round-trips. `peek` and `poke` take and return the raw words (or indices), so `poke(i, peek(i))` changes nothing. The current color starts white, or index 15 (white in the default palette). A palette index must be a whole number 0…255, else it's an error; `poke` reduces its value modulo 2^32 (or 256).
- **Persistence.** The buffer lives for the state: every fresh start (Reset, a seek reset, a resimulation) starts from a clear one, with the default palette, and so does a change of size or of `meta.palette`. A hot reload keeps it. `meta.persist` doesn't apply.
- **Pixel text is hinted** (decided 2026-11-28, replacing the bundled pixel font Quanta Strike of 2026-11-12, whose hand-drawn sizes 6, 10, 12 … 20 couldn't grow at every size and looked worse doubled). Unhinted outlines lose thin strokes at 50 % coverage, and swash hints only in a light mode for anti-aliased text, which ignores most horizontal hints. So `hinting.rs` hints with skrifa (the library swash reads fonts with) in its 1-bit mode (`Target::Mono`, `Engine::AutoFallback`: the font's TrueType or CFF hints, else the autohinter), at the variable font's weight, sheared 14° for synthesized italic, and fills the outline with zeno. A glyph skrifa can't draw (color or bitmap) falls back to swash, unhinted. The `Hinter` lives in the worker's `Shaper` and keeps 8 hinting setups and the hinted advances. Layout in pixel mode (`Shaper::layout(…, pixel)`) rounds the size, then places each line's glyphs left to right at whole pixels, each the previous one's hinted advance (whole pixels) plus any kerning (rounded) on, and measures the line by them, so `text_size` matches what's drawn. Past 1,024 pixels the unhinted advances stay. In a mono-hinted font, stems snap from one pixel wide to two at some size (about 17 for Inter), so text looks bolder from there. Checked by eye at 6 to 20 pixels in Inter, bold and italic, and in Liberation Sans and DejaVu Sans, which use their own hints.
- **Text** is laid out and rasterized hinted (above), and coverage of at least 50 % sets the pixel. The worker keeps up to 4,096 rasterized glyphs.
- **Upload.** After each pixel-mode `draw()`, the buffer is copied out as BGRA8 bytes (`Pixels`), through the palette in palette mode, and carried in `DrawList::pixels`; `write_bytes` hashes it. The renderer uploads it to a `Bgra8UnormSrgb` texture kept with the layer's canvas and draws it over the cleared buffer texture, nearest, texel for texel, then places the buffer like a vector one. A pixel buffer never follows the preview scale.
- **Speed** (cloud box, release build, with the watchdog's hook set): `peek` and `poke` over every pixel of 480×270 take about 0.3 ms each, and a sketch that fades every pixel that way, moves 2,000 particles and draws a circle, a line and text takes about 1 ms per frame. 20,000 `pset`s at 1920×1080, with the copy-out, take about 3 ms.
- **The JIT was off until now.** LuaJIT only turns its compiler on when the `jit` library is opened, and the sandbox opened it only to turn it off, so every script ran in the interpreter. It's opened now and removed from the globals at once; a test checks the compiler is on. The vector figure above (20,000 `circfill`s) is now about 4.2 ms.
- **Edges default to clip** (changed from wrap after trying it, 2026-11-12): wrap is the specialized case.
- **Tests.** Unit (`crates/mvs-script/src/pixel/tests.rs`): each color form, `pget` with and without alpha, `poke(i, peek(i))`, sticky colors and `cls`, inclusive rectangles and `box`, line endpoints and counts, circle symmetry in both origins, polygons, wrap and clip at the edges, every call with huge, infinite and NaN coordinates in both edge modes, `peek`/`poke` indexing, persistence and fresh starts, palette mode and the default palette, error positions, vector-only calls, the phase error, scripts that replace globals or keep a coroutine, crisp text, the default font and text never narrowing as the size grows, images (scaled, flipped, sprites), hashing. GPU (`tests/vector.rs`): coordinates as output pixels with no anti-aliasing, a 16×9 buffer as 4×4 blocks at Full and Half preview, persistence, palette swaps, determinism.
- **Hinting tests.** Unit: hinted stems never break up from 7 to 16 pixels, hinted advances are whole pixels and grow with the size, synthesized italic leans (`hinting`); pixel layout on whole pixels, the size rounding, and a sentence growing at every size from 7 to 40 (`fonts`).
