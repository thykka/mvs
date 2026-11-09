# Script drawing API: vector and pixel modes

_Roadmap: Phase 1 / `script`: vector mode API, pixel mode API (palette, previous frame)_

## Goal

A small drawing API in the spirit of PICO-8, where the same calls work in both modes. Vector mode is fast and anti-aliased at full resolution. Pixel mode gives direct, poke-able pixel access.

## Behavior

### Coordinates and colors

- **Vector mode:** the canvas is in units (`compositor.md`), so 1920×1080 at a 16:9 1080p reference. `W`, `H` give the size, with top-left at `(0, 0)` and y pointing down.
- **Pixel mode:** coordinates are buffer pixels, with `W`, `H` = `meta.resolution`. Integer coordinates name pixels.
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
| `text(str, x, y, [col], [size])` | Text |
| `img = load_image(path)` | PNG or JPEG relative to the script's folder, cached |
| `image(img, x, y, [w, h], [rot])` | Draw an image |

Vector mode only:

| Call | Meaning |
|---|---|
| `stroke(width)` | Line width in units (default 1) |
| `blend(mode)` | `"normal"`, `"add"`, `"screen"` or `"multiply"`, for subsequent draws |
| `push()` / `pop()` / `translate(x, y)` / `rotate(a)` / `scale(sx, [sy])` | Transform stack |
| `fade(amount)` | Multiply the persisted canvas by `1 − amount` (for trails, see below) |

Pixel mode only:

| Call | Meaning |
|---|---|
| `pal(i, col)` / `pal()` | Set palette entry `i` / reset the palette (palette mode) |
| `buf` | Raw pixel array, `buf[y * W + x]` (0-based), packed `0xAARRGGBB`, or palette indices in palette mode. **Unchecked:** writing outside `0 … W*H−1` can crash the app. |

### Vector mode

- Draw calls append to a **draw list**, which is sent to the main thread and rendered on the GPU in one pass.
- **Rendering:**
  - Circles, lines and rectangles are instanced quads with signed-distance anti-aliasing.
  - Polygons are tessellated with `lyon`.
  - Text uses the app's text system, the same as text layers.
- Tens of thousands of primitives per frame should stay well within the frame budget.
- **Persistence:** by default the canvas clears every frame. With `meta.persist = true`, the canvas texture is kept between frames, and `fade(a)` gives cheap GPU trails.

### Pixel mode

- `buf` is a LuaJIT FFI array (`uint32_t[W*H]`, or `uint8_t` in palette mode).
- The primitives (`pset`, `line`, `circfill`…) are written **in Lua on top of `buf`**, so LuaJIT compiles them along with user code, which is fast. They're bounds-checked, with no anti-aliasing, PICO-8 style.
- The **`ffi` module itself is not exposed** to scripts. The runtime creates the buffer, then removes `ffi`, so scripts can't call C functions (sandbox #4 still holds).
- **The buffer persists between frames.** `cls()` clears it, so "previous frame" access is simply not clearing.
- **Upload:** each frame the buffer is copied into a texture and scaled to the canvas with `meta.filter` (nearest or smooth).
- **Palette mode** (`meta.palette = true`) uploads indices as an R8 texture plus a 256-entry palette texture, so `pal` swaps cost nothing per pixel.
- **`text()`** in pixel mode uses a built-in, original bitmap font (4×6 glyphs). `size` is an integer scale.
- **Reading the buffer from Rust** requires a small `unsafe` pointer read. It's confined to one module with `#[allow(unsafe_code)]` and a safety comment, and new guardrail #17 enforces that.

## Acceptance criteria

- The same script, using only shared calls, runs in both modes with the expected look: smooth in vector mode, crisp pixels in pixel mode.
- 20,000 vector circles per frame render at 60 fps at 1080p on the target PC.
- A 480×270 pixel-mode particle and feedback sketch runs comfortably at 60 fps.
- Palette cycling with `pal` in a loop works and is cheap.
- No script can reach `ffi`, `os` or `io`.

## Guardrails and tests

Implement these before the feature code:
- **New #17, contained unsafe:** `cargo xtask check` fails if `#[allow(unsafe_code)]` appears anywhere outside an allowlist in `xtask` (initially only the pixel-buffer module).
- **#6 Example scripts** cover both modes. Draw lists and pixel buffers are hashed for determinism.
- **Unit tests (our code only):**
  - Lua rasterizers (line endpoints and pixel counts, `circfill` symmetry, clipping at edges)
  - color parsing (all forms)
  - draw-list building and batching
  - the transform stack
  - palette upload mapping
- Not tested: lyon tessellation, or wgpu.

## Open decisions

The recommended choice is applied in this spec.

1. **API naming:** PICO-8-style terse names, shared across modes. *Alternative:* Canvas or p5 style (`fillCircle`, `beginPath`…).
2. **Raw `buf` access:** exposed, unchecked, with a documented crash risk, for maximum speed. *Alternative:* only the checked `pset` and `pget`, which are still JIT-fast but slightly slower.
3. **Pixel-mode text:** a built-in bitmap font only. *Alternative:* also allow loading TTF fonts, rasterized without anti-aliasing.
4. **Vector persistence:** opt-in through `meta.persist`. *Alternative:* always persist and require `cls()`, as in pixel mode, which makes the two modes more consistent.
