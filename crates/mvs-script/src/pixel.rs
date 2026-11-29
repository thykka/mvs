//! Pixel mode (`features/script-drawing.md` → Pixel mode).
//!
//! The drawing calls are Lua (`pixel.lua`), so LuaJIT compiles them with
//! the script's own code. They write a [`PixelBuffer`] that Rust owns, through
//! the `ffi` module only that chunk holds. Rust adds what Lua can't do
//! cheaply: color parsing, `text` (glyphs rasterized without smoothing) and
//! `image` (copying decoded pixels). `text_line`'s font is a Lua table
//! (`line_font.lua`) that only the pixel chunk holds. After a `draw()`, [`PixelState::frame`]
//! copies the buffer out as the frame's [`Pixels`].
//!
//! Layout: without a palette the buffer is `W·H` words of `0xAARRGGBB`. In
//! palette mode the first 256 words are the palette (`0xAARRGGBB`), and the
//! `W·H` index bytes follow.

use std::collections::BTreeMap;
use std::rc::Rc;

use mlua::{Function, Lua, Table, Value};
use swash::scale::ScaleContext;

use crate::assets::ImageHandle;
use crate::color;
use crate::decl::{Edges, Origin};
use crate::draw::{DrawShared, Pixels};
use crate::fonts::{GlyphBitmap, GlyphKey, MAX_GLYPH_PX, rasterize};
use crate::hinting::Hinter;
use crate::pixel_buffer::PixelBuffer;

/// The most pixels a pixel-mode buffer may have.
pub const MAX_PIXELS: u64 = 8192 * 8192;

/// Palette entries.
const PALETTE: usize = 256;

/// Where the pixel API's `begin` and `finish` are kept in each state.
const BEGIN_KEY: &str = "mvs.pixel.begin";
const FINISH_KEY: &str = "mvs.pixel.finish";

/// How the buffer is laid out; a change starts from a clear buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape {
    size: [u32; 2],
    palette: bool,
}

/// Rasterized glyphs, by glyph and size.
#[derive(Default)]
struct Glyphs {
    context: ScaleContext,
    cache: BTreeMap<GlyphKey, Option<Rc<GlyphBitmap>>>,
}

/// The most glyphs kept rasterized; past it the cache starts over.
const MAX_CACHED_GLYPHS: usize = 4096;

/// The pixel buffer and how the running draw uses it.
#[derive(Default)]
pub struct PixelState {
    buffer: Option<(Shape, PixelBuffer)>,
    /// The buffer before the frame's first `draw()`, which a redraw of the
    /// same frame starts from (`features/script-runtime.md` → Live edits
    /// while paused).
    before: Option<(Shape, Vec<u32>)>,
    /// A pixel-mode `draw()` is running.
    active: bool,
    wrap: bool,
    glyphs: Glyphs,
}

impl std::fmt::Debug for PixelState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PixelState")
            .field("buffer", &self.buffer)
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

/// The default palette: xterm's 256 colors, with entry 0 transparent so
/// `cls()` clears to transparent in both modes.
pub fn default_palette() -> [u32; PALETTE] {
    const BASIC: [u32; 16] = [
        0x000000, 0x800000, 0x008000, 0x808000, 0x000080, 0x800080, 0x008080, 0xc0c0c0, 0x808080,
        0xff0000, 0x00ff00, 0xffff00, 0x0000ff, 0xff00ff, 0x00ffff, 0xffffff,
    ];
    const CUBE: [u32; 6] = [0, 95, 135, 175, 215, 255];
    let mut p = [0u32; PALETTE];
    for (i, rgb) in BASIC.iter().enumerate() {
        p[i] = 0xff00_0000 | rgb;
    }
    for i in 0..216 {
        let (r, g, b) = (CUBE[i / 36], CUBE[i / 6 % 6], CUBE[i % 6]);
        p[16 + i] = 0xff00_0000 | r << 16 | g << 8 | b;
    }
    for i in 0..24 {
        let v = 8 + 10 * i as u32;
        p[232 + i] = 0xff00_0000 | v << 16 | v << 8 | v;
    }
    p[0] = 0;
    p
}

/// The buffer's index bytes in palette mode, after the palette's words.
fn index_byte(words: &[u32], i: usize) -> u8 {
    words[PALETTE + i / 4].to_ne_bytes()[i % 4]
}

fn set_index_byte(words: &mut [u32], i: usize, v: u8) {
    let w = &mut words[PALETTE + i / 4];
    let mut bytes = w.to_ne_bytes();
    bytes[i % 4] = v;
    *w = u32::from_ne_bytes(bytes);
}

/// Writes pixels with the edge mode applied.
struct Target<'a> {
    words: &'a mut [u32],
    w: i64,
    h: i64,
    wrap: bool,
    palette: bool,
}

impl Target<'_> {
    fn put(&mut self, x: i64, y: i64, v: u32) {
        let (x, y) = if self.wrap {
            (x.rem_euclid(self.w), y.rem_euclid(self.h))
        } else {
            (x, y)
        };
        if !(0..self.w).contains(&x) || !(0..self.h).contains(&y) {
            return;
        }
        let i = (y * self.w + x) as usize;
        if self.palette {
            set_index_byte(self.words, i, v as u8);
        } else {
            self.words[i] = v;
        }
    }

    /// The offsets `0..count` from `at` worth drawing along an axis of
    /// `len` pixels: the ones landing inside when clipped, and the last
    /// `len` (which a wrapped run would draw over the earlier ones).
    fn steps(&self, at: i64, count: i64, len: i64) -> std::ops::Range<i64> {
        if self.wrap {
            (count - len).max(0)..count
        } else {
            (-at).clamp(0, count)..(len - at).clamp(0, count)
        }
    }
}

impl PixelState {
    /// Gets the buffer ready for a draw of `size` pixels: kept when its
    /// layout matches, else new and clear.
    fn prepare(&mut self, size: [u32; 2], palette: bool) -> Result<&PixelBuffer, String> {
        let shape = Shape { size, palette };
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        if pixels > MAX_PIXELS {
            return Err(format!(
                "a pixel-mode buffer of {}×{} is too large (the limit is {MAX_PIXELS} pixels)",
                size[0], size[1]
            ));
        }
        if self.buffer.as_ref().map(|(s, _)| *s) != Some(shape) {
            let len = if palette {
                PALETTE + (pixels as usize).div_ceil(4)
            } else {
                pixels as usize
            };
            let mut buffer = PixelBuffer::new(len);
            if palette {
                buffer.words_mut()[..PALETTE].copy_from_slice(&default_palette());
            }
            self.buffer = Some((shape, buffer));
        }
        Ok(&self.buffer.as_ref().expect("just made").1)
    }

    /// Before a draw: on a redraw, puts back the buffer from before the
    /// frame's first draw; otherwise keeps a copy of the buffer as it is.
    fn keep_or_restore(&mut self, redraw: bool) {
        let Some((shape, buffer)) = self.buffer.as_mut() else {
            return;
        };
        match &mut self.before {
            Some((kept, words)) if redraw && *kept == *shape => {
                buffer.words_mut().copy_from_slice(words);
            }
            Some((kept, words)) if *kept == *shape => {
                words.copy_from_slice(buffer.words());
            }
            _ => self.before = Some((*shape, buffer.words().to_vec())),
        }
    }

    /// Drops the buffer: the next draw starts from a clear one (a fresh
    /// start of the script).
    pub fn clear(&mut self) {
        debug_assert!(!self.active);
        self.buffer = None;
        self.before = None;
    }

    /// The buffer as a frame: straight-alpha sRGB, B, G, R, A per pixel.
    pub fn frame(&self) -> Option<Pixels> {
        let (shape, buffer) = self.buffer.as_ref()?;
        let words = buffer.words();
        let n = (shape.size[0] as usize) * (shape.size[1] as usize);
        let mut bgra = Vec::with_capacity(n * 4);
        if shape.palette {
            let palette = &words[..PALETTE];
            for i in 0..n {
                let v = palette[usize::from(index_byte(words, i))];
                bgra.extend_from_slice(&v.to_le_bytes());
            }
        } else {
            for v in &words[..n] {
                bgra.extend_from_slice(&v.to_le_bytes());
            }
        }
        Some(Pixels {
            size: shape.size,
            bgra,
        })
    }

    fn target(&mut self) -> mlua::Result<Target<'_>> {
        let wrap = self.wrap;
        match (self.active, self.buffer.as_mut()) {
            (true, Some((shape, buffer))) => Ok(Target {
                w: i64::from(shape.size[0]),
                h: i64::from(shape.size[1]),
                wrap,
                palette: shape.palette,
                words: buffer.words_mut(),
            }),
            _ => Err(mlua::Error::runtime("no pixel-mode draw() is running")),
        }
    }

    /// A glyph hinted for 1-bit output, or unhinted when its face can't be
    /// hinted (color and bitmap glyphs).
    fn glyph(
        &mut self,
        face: &crate::fonts::Face,
        key: GlyphKey,
        hinter: &mut Hinter,
    ) -> Option<Rc<GlyphBitmap>> {
        let glyphs = &mut self.glyphs;
        if glyphs.cache.len() >= MAX_CACHED_GLYPHS {
            glyphs.cache.clear();
        }
        glyphs
            .cache
            .entry(key)
            .or_insert_with(|| {
                hinter
                    .rasterize(face, &key)
                    .or_else(|| rasterize(&mut glyphs.context, face, &key))
                    .map(Rc::new)
            })
            .clone()
    }
}

/// How a draw uses the buffer.
pub struct Begin {
    /// `W`, `H`.
    pub size: [u32; 2],
    pub palette: bool,
    pub edges: Edges,
    pub origin: Origin,
    /// The frame was drawn already: start from the buffer before its first
    /// draw instead of keeping a new copy of it.
    pub redraw: bool,
}

/// Starts a pixel-mode draw: readies the buffer and binds it to the state's
/// pixel API. On an error the state must not run again (its API may hold a
/// stale buffer).
pub fn begin(lua: &Lua, shared: &DrawShared, how: &Begin) -> mlua::Result<()> {
    let mut state = shared.pixels.borrow_mut();
    state.active = false;
    state.wrap = how.edges == Edges::Wrap;
    state
        .prepare(how.size, how.palette)
        .map_err(mlua::Error::runtime)?;
    state.keep_or_restore(how.redraw);
    let ptr = state
        .buffer
        .as_ref()
        .expect("just prepared")
        .1
        .lua_pointer();
    let [w, h] = how.size;
    let (ox, oy) = match how.origin {
        Origin::TopLeft => (0, 0),
        Origin::Center => (w / 2, h / 2),
    };
    let begin: Function = lua.named_registry_value(BEGIN_KEY)?;
    // The state isn't borrowed while Lua runs.
    drop(state);
    begin.call::<()>((ptr, w, h, how.palette, how.edges == Edges::Wrap, ox, oy))?;
    shared.pixels.borrow_mut().active = true;
    Ok(())
}

/// Ends a pixel-mode draw. On an error the state must not run again.
pub fn finish(lua: &Lua, shared: &DrawShared) -> mlua::Result<()> {
    shared.pixels.borrow_mut().active = false;
    let finish: Function = lua.named_registry_value(FINISH_KEY)?;
    finish.call::<()>(())
}

/// The vector API's functions the pixel API falls back to, by name.
const SHARED: &[&str] = &[
    "cls",
    "color",
    "pset",
    "pget",
    "peek",
    "poke",
    "pal",
    "line",
    "rect",
    "rectfill",
    "box",
    "boxfill",
    "circ",
    "circfill",
    "poly",
    "polyfill",
    "text",
    "text_line",
    "font_line",
    "image",
    "stroke",
    "blend",
    "fade",
    "push",
    "pop",
    "translate",
    "rotate",
    "scale",
    "transform",
    "get_transform",
];

/// Installs the pixel API over the vector API's globals (which must be
/// installed first).
pub fn install(lua: &Lua, shared: &Rc<DrawShared>) -> mlua::Result<()> {
    let g = lua.globals();
    let vector = lua.create_table()?;
    for name in SHARED {
        vector.set(*name, g.get::<Value>(*name)?)?;
    }
    let ffi: Value = lua.named_registry_value(crate::sandbox::FFI_KEY)?;
    let raise = lua.create_function(|_, msg: String| Err::<(), _>(mlua::Error::runtime(msg)))?;
    let argb = lua.create_function(|_, c: Value| {
        let rgba = color::from_lua(&c)?.ok_or_else(|| mlua::Error::runtime("missing color"))?;
        Ok(f64::from(argb_of(rgba)))
    })?;
    let s = shared.clone();
    let ptext = lua.create_function(
        move |_, (text, x, y, v): (mlua::LuaString, f64, f64, f64)| draw_text(&s, &text, x, y, v),
    )?;
    let s = shared.clone();
    let pimage = lua.create_function(
        move |_, (img, x, y, w, h): (Value, f64, f64, Option<f64>, Option<f64>)| {
            draw_image(&s, &img, x, y, w, h)
        },
    )?;
    let s = shared.clone();
    let reset_palette = lua.create_function(move |_, ()| {
        let mut state = s.pixels.borrow_mut();
        let t = state.target()?;
        if t.palette {
            t.words[..PALETTE].copy_from_slice(&default_palette());
        }
        Ok(())
    })?;
    let line_font: Table = lua
        .load(include_str!("line_font.lua"))
        .set_name("=[mvs]")
        .call(())?;
    let (api, begin, finish): (Table, Function, Function) = lua
        .load(include_str!("pixel.lua"))
        .set_name("=[mvs]")
        .call((
            ffi,
            vector,
            raise,
            argb,
            ptext,
            pimage,
            reset_palette,
            line_font,
        ))?;
    for pair in api.pairs::<String, Function>() {
        let (name, f) = pair?;
        g.set(name, f)?;
    }
    lua.set_named_registry_value(BEGIN_KEY, begin)?;
    lua.set_named_registry_value(FINISH_KEY, finish)
}

/// A color as packed `0xAARRGGBB`.
pub fn argb_of(rgba: color::Rgba) -> u32 {
    let [r, g, b, a] = rgba.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u32);
    a << 24 | r << 16 | g << 8 | b
}

/// A finite coordinate as a whole pixel. Kept within ±2^50, so adding a
/// step can't overflow; that far out, it's off the buffer anyway (and
/// wraps somewhere).
fn whole(v: f64) -> i64 {
    const FAR: f64 = (1u64 << 50) as f64;
    v.floor().clamp(-FAR, FAR) as i64
}

/// `text()` in pixel mode: the pen's font at its size in whole pixels,
/// glyph pixels at least half covered set to `v`. `(x, y)` is the
/// top-left of the first line box, in buffer pixels.
fn draw_text(
    s: &DrawShared,
    text: &mlua::LuaString,
    x: f64,
    y: f64,
    v: f64,
) -> mlua::Result<(f64, f64)> {
    let layout = s.layout_text("text", text)?;
    let [w, h] = layout.size.map(f64::from);
    let size = f64::from(layout.font_size);
    let px = size.round();
    if !(x.is_finite() && y.is_finite() && px >= 1.0) {
        return Ok((w, h));
    }
    let px = (px as u32).min(MAX_GLYPH_PX);
    let scale = f64::from(px) / size;
    let v = v as u32;
    let mut state = s.pixels.borrow_mut();
    let mut shaper = s.shaper.borrow_mut();
    let hinter = shaper.hinter();
    for run in &layout.runs {
        for g in &run.glyphs {
            let key = GlyphKey {
                face: run.face.key,
                glyph: g.id,
                px,
                weight: run.weight,
                fake_italic: run.fake_italic,
            };
            let Some(bitmap) = state.glyph(&run.face, key, hinter) else {
                continue;
            };
            let gx = whole(x + (f64::from(g.x) * scale).round()) + i64::from(bitmap.left);
            let gy = whole(y + (f64::from(g.y) * scale).round()) - i64::from(bitmap.top);
            let mut t = state.target()?;
            let (bw, bh) = (i64::from(bitmap.w), i64::from(bitmap.h));
            for row in t.steps(gy, bh, t.h) {
                for col in t.steps(gx, bw, t.w) {
                    if bitmap.coverage[(row * bw + col) as usize] >= 128 {
                        t.put(gx + col, gy + row, v);
                    }
                }
            }
        }
    }
    Ok((w, h))
}

/// `image()` in pixel mode: copies the image's pixels, scaled to `w × h`
/// (nearest pixel, a negative size flips). Pixels at least half opaque are
/// written opaque; the rest are skipped.
fn draw_image(
    s: &DrawShared,
    img: &Value,
    x: f64,
    y: f64,
    w: Option<f64>,
    h: Option<f64>,
) -> mlua::Result<()> {
    let handle = match img {
        Value::UserData(ud) => ud.borrow::<ImageHandle>().ok(),
        _ => None,
    }
    .ok_or_else(|| {
        mlua::Error::runtime(format!(
            "image() needs an image from load_image(), got a {}",
            img.type_name()
        ))
    })?;
    let [sx, sy, sw, sh] = handle.src;
    let (w, h) = match (w, h) {
        (None, None) => (sw, sh),
        (Some(w), Some(h)) => (w, h),
        _ => {
            return Err(mlua::Error::runtime(
                "image() needs both w and h, or neither",
            ));
        }
    };
    let mut state = s.pixels.borrow_mut();
    let mut t = state.target()?;
    if t.palette {
        return Err(mlua::Error::runtime(
            "image() can't draw into a palette buffer (it holds indices, not colors)",
        ));
    }
    let (cols, rows) = (w.abs().round(), h.abs().round());
    if !(x.is_finite() && y.is_finite() && cols >= 1.0 && rows >= 1.0) {
        return Ok(());
    }
    let level = &handle.asset.data.levels[0];
    let [iw, ih] = level.size.map(i64::from);
    // `cols` and `rows` can be huge; `steps` keeps the loops to the buffer.
    let (cols, rows) = (cols.min(1e15) as i64, rows.min(1e15) as i64);
    let (x0, y0) = (whole(x), whole(y));
    // The source pixel for a destination step, within the part shown.
    let source = |step: i64, count: i64, flip: bool, start: f64, len: f64, size: i64| {
        let mut u = (step as f64 + 0.5) / count as f64;
        if flip {
            u = 1.0 - u;
        }
        let lo = start.floor().max(0.0) as i64;
        let hi = ((start + len).ceil() as i64 - 1).min(size - 1);
        ((start + u * len).floor() as i64).clamp(lo, hi.max(lo))
    };
    for row in t.steps(y0, rows, t.h) {
        let py = source(row, rows, h < 0.0, sy, sh, ih);
        for col in t.steps(x0, cols, t.w) {
            let px = source(col, cols, w < 0.0, sx, sw, iw);
            let i = ((py * iw + px) * 4) as usize;
            let [r, g, b, a] = [0, 1, 2, 3].map(|k| u32::from(level.pixels[i + k]));
            if a >= 128 {
                t.put(x0 + col, y0 + row, 0xff00_0000 | r << 16 | g << 8 | b);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
