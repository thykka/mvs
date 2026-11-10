# Script drawing API: vector and pixel modes

_Roadmap: Phase 1 / `script`: vector mode API, pixel mode API (palette, previous frame)_

## Goal

A small drawing API in the spirit of PICO-8, where the same calls work in both modes. Vector mode is fast and anti-aliased at full resolution. Pixel mode gives direct pixel access. No script can crash the app.

## Behavior

### Coordinates and colors

- **The origin is the canvas center** by default, with y pointing down, the same as layer transforms (`compositor.md`). Coordinates run over `x ∈ [−W/2, W/2)` and `y ∈ [−H/2, H/2)`.
  - `meta.origin = "topleft"` switches a script to `(0, 0)` at the top-left, with `x ∈ [0, W)`.
- **Vector mode:** `W`, `H` is the canvas size in units (`compositor.md`): 1920×1080 at 16:9, or 1080×1920 vertical.
- **Pixel mode:** `W`, `H` = `meta.resolution`, in buffer pixels. Coordinates are rounded down to whole pixels. With an even resolution, pixel `(0, 0)` is the one just below and to the right of the exact center.
- **Colors** can be given as:
  - a hex string: `"#ff0080"` or `"#ff008080"` (with alpha)
  - a number: `0xff0080`
  - `rgb(r, g, b, [a])` or `hsv(h, s, v, [a])`, with components in 0…1
  - in palette mode, a palette index, 0…255

### Shared API (both modes)

| Call | Meaning |
|---|---|
| `cls([col])` | Clear (default transparent) |
| `color(col)` | Set the current color, used when `col` is omitted |
| `pset(x, y, [col])` / `pget(x, y)` | Single pixel (`pget` is pixel mode only) |
| `line(x0, y0, x1, y1, [col])` | Line |
| `rect` / `rectfill(x0, y0, x1, y1, [col])` | Rectangle outline / filled |
| `circ` / `circfill(x, y, r, [col])` | Circle outline / filled |
| `poly` / `polyfill(points, [col])` | Polygon from `{x1, y1, x2, y2, …}` |
| `fnt = load_font(path, size)` | TTF or OTF relative to the script's folder, cached. Size is in units (vector) or pixels (pixel mode). |
| `font(fnt)` | Set the current font (the default is the app's UI font) |
| `text(str, x, y, [col])` | Text in the current font |
| `img = load_image(path)` | PNG or JPEG relative to the script's folder, cached |
| `image(img, x, y, [w, h], [rot])` | Draw an image |

Vector mode only:

| Call | Meaning |
|---|---|
| `stroke(width)` | Line width in units (default 1) |
| `blend(mode)` | `"normal"`, `"add"` or `"screen"`, for subsequent draws (see Vector mode → Blending) |
| `push()` / `pop()` / `translate(x, y)` / `rotate(a)` / `scale(sx, [sy])` | Transform stack |
| `fade(amount)` | Multiply the persisted canvas by `1 − amount` (for trails, see below) |

Pixel mode only:

| Call | Meaning |
|---|---|
| `peek(i)` / `poke(i, v)` | Read or write buffer element `i`, counted row by row from the top-left pixel (0-based, `0 … W*H−1`), regardless of `meta.origin`. Values are packed `0xAARRGGBB`, or palette indices in palette mode. |
| `pal(i, col)` / `pal()` | Set palette entry `i` / reset the palette (palette mode) |

### Edge behavior (pixel mode)

`meta.edges` sets what happens outside the buffer. It applies to every pixel-mode call:
- **`"wrap"` (default):** coordinates wrap to the opposite edge, so a circle drawn half off the right side reappears on the left. `peek` and `poke` wrap the index modulo `W*H`.
- **`"clip"`:** out-of-range pixels are skipped, and `pget` and `peek` return 0.

**Out-of-range access is never an error and can never crash the app.**

### Vector mode

- Draw calls append to a **draw list**, which is sent to the main thread and rendered on the GPU in one pass.
- **Rendering:**
  - Circles, lines and rectangles are instanced quads with signed-distance anti-aliasing.
  - Polygons are tessellated with `lyon`.
  - Text uses the app's text system, the same as text layers.
- Tens of thousands of primitives per frame should stay well within the frame budget.
- Vector mode has no edges setting: content outside the canvas is simply not visible, subject to the layer's clip toggle.
- **Blending:** `blend()` offers only the modes the GPU's built-in blending does exactly: normal, add and screen. Multiply and difference need the destination's alpha in a way built-in blending can't express, and drawing them exactly would mean grouping shapes into extra passes. The layer itself still composites with any layer blend mode (`compositor.md`). More draw-level modes can be designed later if needed.
- **Persistence:** by default the canvas clears every frame. With `meta.persist = true`, the canvas texture is kept between frames, and `fade(a)` gives cheap GPU trails.

### Pixel mode

- The buffer is a LuaJIT FFI array (`uint32_t[W*H]`, or `uint8_t` in palette mode) held privately by the runtime.
- All pixel-mode calls (`pset`, `line`, `circfill`, `peek`…) are written **in Lua** on top of the buffer, with the edge mode applied, so LuaJIT compiles them along with user code, which is fast.
- The **`ffi` module itself is not exposed**, and neither is the buffer object (sandbox #4 still holds).
- **The buffer persists between frames.** `cls()` clears it, so "previous frame" access is simply not clearing.
- **Upload:** each frame the buffer is copied into a texture and scaled to the canvas with `meta.filter` (nearest or smooth).
- **Palette mode** (`meta.palette = true`) uploads indices as an R8 texture plus a 256-entry palette texture, so `pal` swaps cost nothing per pixel.
- **`text()`** rasterizes TTF and OTF glyphs **without smoothing** (alpha threshold at 50%), at buffer resolution, so text looks crisp and pixel-exact when scaled up.
- **Reading the buffer from Rust** for upload requires a small `unsafe` pointer read. It's confined to one module with `#[allow(unsafe_code)]` and a safety comment, and guardrail #17 enforces that.

## Acceptance criteria

- The same script, using only shared calls, runs in both modes with the expected look: smooth in vector mode, crisp pixels in pixel mode.
- With the default center origin, `circfill(0, 0, 50)` is centered in both modes.
- 20,000 vector circles per frame render at 60 fps at 1080p on the target PC.
- A 480×270 pixel-mode particle and feedback sketch runs comfortably at 60 fps.
- In wrap mode, a shape crossing an edge reappears on the opposite side. In clip mode it's cut off. Neither mode can raise an error, whatever the coordinates or indices.
- Palette cycling with `pal` in a loop works and is cheap.
- No script can reach `ffi`, `os`, `io` or the raw buffer.

## Guardrails and tests

Implement these before the feature code:
- **#17 Contained unsafe:** `cargo xtask check` fails if `#[allow(unsafe_code)]` appears anywhere outside an allowlist in `xtask` (initially only the pixel-buffer module).
- **#6 Example scripts** cover both modes. Draw lists and pixel buffers are hashed for determinism.
- **Unit tests (our code only):**
  - Lua rasterizers (line endpoints and pixel counts, `circfill` symmetry)
  - wrap and clip at every edge, plus huge and negative coordinates and indices
  - center vs. top-left origin mapping
  - color parsing (all forms)
  - draw-list building and batching
  - the transform stack
  - palette upload mapping
- Not tested: lyon tessellation, font rasterization, or wgpu.

## Implementation notes

Vector mode, decided while building it (`crates/mvs-script/src/draw.rs` and `color.rs`; the GPU side in `crates/mvs-render/src/vector.rs` and `shaders/vector.wgsl`). Text and images (`load_font`, `font`, `text`, `load_image`, `image`) aren't in yet: they need the app to load files a script asks for, which is its own roadmap item.
- **Draw list.** Each call appends a command holding the shape in the script's own coordinates, the current transform (script coordinates → units, including the origin), the color and the blend mode. The renderer maps it to the layer texture, so the list doesn't depend on preview scale.
- **The pen starts fresh in every `draw()`**: white, stroke 1, normal blending, an empty transform stack. So a frame never depends on what an earlier one left set. Setting it (`color`, `stroke`, `blend`, `push`…) counts as drawing, so it raises the phase error outside `draw()`.
- **Colors.** Hex strings and numbers as specified. A Lua number can't tell `0x0000ff` from an alpha-carrying value, so `rgb()` and `hsv()` return `2^32 + 0xrrggbbaa`: numbers below `2^24` are opaque `0xrrggbb`, numbers in `[2^32, 2^33)` carry alpha, anything else is an error. Components are 8-bit, as in hex strings. `hsv`'s hue runs 0…1 and wraps.
- **Shapes.** `pset(x, y)` is a 1×1-unit square from `(x, y)`. `circ`, `rect` and `poly` strokes are centered on the outline; `line` and `poly` edges have round caps. `polyfill` uses the nonzero rule and is **not anti-aliased** (lyon's triangles); everything else is. A stroke thinner than a texel is drawn a texel wide with its alpha scaled down, so hairlines stay even. `rotate(a)` takes radians, clockwise on screen (y points down). `pget` raises "only works in pixel mode".
- **Limits, never a crash.** At most 1,000,000 commands per `draw()`, 100,000 points per polygon and 1,024 nested `push()`es; past them, or on a bad color, an odd point count, an unknown blend mode or `pop()` without `push()`, the call raises a Lua error (the layer freezes as usual). Non-finite or huge numbers are recorded; the renderer skips what it can't draw (non-finite values, a transform that collapses the plane, zero alpha), and a panic inside lyon is caught and skips the polygon.
- **GPU.** Circles, rings, lines and rectangles are instanced quads; the fragment shader measures the signed distance in the shape's own coordinates and turns it into one pixel of coverage via its screen-space derivative, so edges stay one pixel wide under any transform. Consecutive commands that draw the same way (shapes or triangles, same blend) share one draw call, all in one render pass. `cls(col)` is a full-target triangle pair that replaces; `fade(a)` one that multiplies by `1 − a` (blend factors zero, one-minus-source-alpha). Blending is on premultiplied colors: add is `s + d` for color, screen `s + d − s·d`, and alpha is `over` for all three.
- **Persist.** A `meta.persist` layer's canvas lives in the frame pipeline as two textures (after the latest frame, and before it), copied into the layer texture each render. Each draw has an id (frame, serial, and an epoch that changes on every fresh start of the script), so a draw is applied once, drawing the same frame again (a hot reload or a param edit while paused) starts from the canvas before that frame instead of fading twice, and a seek reset, a resimulation or Reset starts from a clear canvas. A change of texture size (preview scale, the layer's clip toggle) also clears it. The preview draws only the frames it shows, so with frame skipping its trails are shorter than export's, which draws every frame.
- **Speed.** On the cloud box (release build), 20,000 `circfill` calls with a string color take about 6 ms of Lua per frame on the layer's thread, and building their GPU data about 0.9 ms. The 60 fps target on the target PC isn't measured yet.
- **Tests.** Unit: color parsing in all forms, each call's command, the transform stack and its limits, both origins, the pen reset, bad arguments, the command limit, draw-list bytes (`mvs-script`); batching, clip-space mapping, hairlines, transformed margins, skipping undrawable shapes, huge coordinates, polylines, nonzero fill, clear and fade colors (`vector`). GPU (`crates/mvs-render/tests/vector.rs`): a centered circle in both origins and its symmetry, lines, rectangles and polygons, the three blend modes, persist with fade, redrawing a frame on a persisted canvas, determinism.
