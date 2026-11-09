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
