//! The vector-mode drawing API and the draw list it builds
//! (`features/script-drawing.md` → Shared API, Vector mode).
//!
//! Drawing is allowed in `draw()` alone, so `update` can be re-simulated
//! without drawing. Each call appends a [`DrawCmd`] with the shape in the
//! script's coordinates and the transform that maps them to buffer pixels
//! (origin at the buffer's top-left, y down); the renderer
//! (`mvs_render::vector`) draws the list into the buffer on the GPU.
//!
//! The pen (color, stroke, blend, transform stack) starts fresh in every
//! `draw()`, so a frame never depends on what an earlier one left set.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use mlua::{FromLuaMulti, IntoLuaMulti, Lua, Result, Table, Value, Variadic};

use crate::assets::{AssetCache, FontHandle, ImageAsset, ImageHandle};
use crate::color::{self, Rgba};
use crate::decl::Origin;
use crate::fonts::{GlyphRun, MAX_TEXT_BYTES, ScriptFont, Shaper};

/// Which lifecycle call is running.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Loading the chunk, or between calls.
    #[default]
    Load,
    Init,
    Update,
    Draw,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Load => "the script's top level",
            Phase::Init => "init()",
            Phase::Update => "update()",
            Phase::Draw => "draw()",
        }
    }
}

/// The most commands one `draw()` may add, so a runaway loop raises an error
/// instead of eating memory.
pub const MAX_COMMANDS: usize = 1_000_000;
/// The most points one polygon may have.
pub const MAX_POLY_POINTS: usize = 100_000;
/// The deepest `push()` nesting.
pub const MAX_PUSH_DEPTH: usize = 1024;

/// How a shape blends with what's under it (`blend()`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Blend {
    #[default]
    Normal,
    Add,
    Screen,
}

/// A 2D affine map from script coordinates to buffer pixels:
/// `x' = a·x + b·y + tx`, `y' = c·x + d·y + ty`, as `[a, b, c, d, tx, ty]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Xf(pub [f64; 6]);

impl Xf {
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub fn translate(x: f64, y: f64) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, x, y])
    }

    pub fn apply(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [a, b, c, d, tx, ty] = self.0;
        [a * x + b * y + tx, c * x + d * y + ty]
    }

    /// `self ∘ other`: `other` applies first, so a transform call affects the
    /// coordinates of the shapes drawn after it.
    pub fn then(&self, other: &Self) -> Self {
        let [a, b, c, d, tx, ty] = self.0;
        let [e, f, g, h, ux, uy] = other.0;
        Self([
            a * e + b * g,
            a * f + b * h,
            c * e + d * g,
            c * f + d * h,
            a * ux + b * uy + tx,
            c * ux + d * uy + ty,
        ])
    }

    fn to_f32(self) -> [f32; 6] {
        self.0.map(|v| v as f32)
    }
}

/// A shape in script coordinates. Widths are stroke widths.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// `circfill`
    Circle { c: [f32; 2], r: f32 },
    /// `circ`: the stroke is centered on the radius.
    Ring { c: [f32; 2], r: f32, width: f32 },
    /// `line`, with round caps.
    Line {
        a: [f32; 2],
        b: [f32; 2],
        width: f32,
    },
    /// `rectfill`, `boxfill` and `pset`, and `rect` or `box` when the
    /// stroke fills the whole box.
    Rect { min: [f32; 2], max: [f32; 2] },
    /// The stroke is centered on the edges. `rect` and `box` inset the edges
    /// by half the stroke, so the outline stays inside the box.
    RectLine {
        min: [f32; 2],
        max: [f32; 2],
        width: f32,
    },
    /// `polyfill`, nonzero fill.
    Poly { points: Vec<[f32; 2]> },
    /// `poly`: the closed outline.
    PolyLine { points: Vec<[f32; 2]>, width: f32 },
    /// `image`: the part `src` (`x, y, w, h` in the image's pixels) drawn
    /// from `at` to `at + size`. A negative size flips it.
    Image {
        image: Arc<ImageAsset>,
        src: [f32; 4],
        at: [f32; 2],
        size: [f32; 2],
    },
    /// `text`: glyphs laid out at `size` pixels, placed relative to `at`
    /// (the top-left of the first line box).
    Text {
        runs: Vec<GlyphRun>,
        at: [f32; 2],
        size: f32,
    },
}

/// One shape with its pen.
#[derive(Clone, Debug, PartialEq)]
pub struct Draw {
    pub shape: Shape,
    /// Script coordinates → buffer pixels, as `[a, b, c, d, tx, ty]`.
    pub xf: [f32; 6],
    pub color: Rgba,
    pub blend: Blend,
}

/// One drawing command.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawCmd {
    /// `cls([col])`: replace everything with a color (transparent by
    /// default).
    Clear(Rgba),
    /// `fade(amount)`: multiply everything drawn so far, including a
    /// persisted canvas, by `1 − amount`.
    Fade(f32),
    Draw(Draw),
}

/// A pixel-mode buffer as drawn: straight-alpha sRGB, `B, G, R, A` bytes per
/// pixel, rows top to bottom.
#[derive(Clone, PartialEq)]
pub struct Pixels {
    pub size: [u32; 2],
    pub bgra: Vec<u8>,
}

impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pixels({}×{})", self.size[0], self.size[1])
    }
}

/// What one `draw()` call drew.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DrawList {
    pub cmds: Vec<DrawCmd>,
    /// In pixel mode, the buffer after the draw; it replaces the whole
    /// canvas, and `cmds` is empty.
    pub pixels: Option<Arc<Pixels>>,
}

impl DrawList {
    /// The exact contents, for determinism hashing.
    pub fn write_bytes(&self, out: &mut Vec<u8>) {
        let floats = |out: &mut Vec<u8>, v: &[f32]| {
            for f in v {
                out.extend_from_slice(&f.to_bits().to_le_bytes());
            }
        };
        let points = |out: &mut Vec<u8>, p: &[[f32; 2]]| {
            out.extend_from_slice(&(p.len() as u64).to_le_bytes());
            p.iter().for_each(|p| floats(out, p));
        };
        if let Some(p) = &self.pixels {
            out.push(9);
            for v in p.size {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.extend_from_slice(&p.bgra);
        }
        for cmd in &self.cmds {
            match cmd {
                DrawCmd::Clear(c) => {
                    out.push(0);
                    floats(out, c);
                }
                DrawCmd::Fade(a) => {
                    out.push(1);
                    floats(out, &[*a]);
                }
                DrawCmd::Draw(d) => {
                    out.push(2);
                    floats(out, &d.xf);
                    floats(out, &d.color);
                    out.push(d.blend as u8);
                    match &d.shape {
                        Shape::Circle { c, r } => {
                            out.push(0);
                            floats(out, &[c[0], c[1], *r]);
                        }
                        Shape::Ring { c, r, width } => {
                            out.push(1);
                            floats(out, &[c[0], c[1], *r, *width]);
                        }
                        Shape::Line { a, b, width } => {
                            out.push(2);
                            floats(out, &[a[0], a[1], b[0], b[1], *width]);
                        }
                        Shape::Rect { min, max } => {
                            out.push(3);
                            floats(out, &[min[0], min[1], max[0], max[1]]);
                        }
                        Shape::RectLine { min, max, width } => {
                            out.push(4);
                            floats(out, &[min[0], min[1], max[0], max[1], *width]);
                        }
                        Shape::Poly { points: p } => {
                            out.push(5);
                            points(out, p);
                        }
                        Shape::PolyLine { points: p, width } => {
                            out.push(6);
                            points(out, p);
                            floats(out, &[*width]);
                        }
                        Shape::Image {
                            image,
                            src,
                            at,
                            size,
                        } => {
                            out.push(7);
                            out.extend_from_slice(&image.hash.to_le_bytes());
                            for v in image.size() {
                                out.extend_from_slice(&v.to_le_bytes());
                            }
                            floats(out, src);
                            floats(out, &[at[0], at[1], size[0], size[1]]);
                        }
                        Shape::Text { runs, at, size } => {
                            out.push(8);
                            floats(out, &[at[0], at[1], *size]);
                            out.extend_from_slice(&(runs.len() as u64).to_le_bytes());
                            for run in runs {
                                out.extend_from_slice(&run.face.key.to_le_bytes());
                                out.extend_from_slice(&run.weight.to_le_bytes());
                                out.push(u8::from(run.fake_italic));
                                out.extend_from_slice(&(run.glyphs.len() as u64).to_le_bytes());
                                for g in &run.glyphs {
                                    out.extend_from_slice(&g.id.to_le_bytes());
                                    floats(out, &[g.x, g.y]);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The pen's font size when a `draw()` starts, in vector mode.
pub const DEFAULT_FONT_SIZE: f64 = 16.0;
/// The pen's font size when a pixel-mode `draw()` starts.
pub const DEFAULT_PIXEL_FONT_SIZE: f64 = 12.0;

/// The pen's font and size when a `draw()` starts.
pub fn default_font(pixel: bool) -> (ScriptFont, f64) {
    let size = if pixel {
        DEFAULT_PIXEL_FONT_SIZE
    } else {
        DEFAULT_FONT_SIZE
    };
    (ScriptFont::default(), size)
}

/// The current color, stroke, blend, font and transform.
#[derive(Clone, Debug)]
struct Pen {
    color: Rgba,
    stroke: f64,
    font: ScriptFont,
    /// The font size in buffer pixels.
    size: f64,
    blend: Blend,
    xf: Xf,
    stack: Vec<Xf>,
    /// The origin's map (script coordinates → buffer pixels with no
    /// transform): `transform()` sets and `get_transform()` reads `xf`
    /// relative to it.
    base: Xf,
    /// `base`'s inverse; the origin is only ever a translation.
    unbase: Xf,
}

impl Pen {
    fn new(origin: [f64; 2], pixel: bool) -> Self {
        let base = Xf::translate(origin[0], origin[1]);
        let (font, size) = default_font(pixel);
        Self {
            color: [1.0; 4],
            stroke: 1.0,
            font,
            size,
            blend: Blend::Normal,
            xf: base,
            stack: Vec::new(),
            base,
            unbase: Xf::translate(-origin[0], -origin[1]),
        }
    }
}

/// What a `draw()` call builds: its list and the pen.
#[derive(Debug)]
pub struct Canvas {
    list: DrawList,
    pen: Pen,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            list: DrawList::default(),
            pen: Pen::new([0.0, 0.0], false),
        }
    }
}

impl Canvas {
    /// Starts a `draw()`: an empty list and a fresh pen (pixel mode's, if
    /// `pixel`). `size` is `W`, `H`.
    pub fn begin(&mut self, origin: Origin, size: [f64; 2], pixel: bool) {
        let origin = match origin {
            Origin::TopLeft => [0.0, 0.0],
            Origin::Center => [size[0] / 2.0, size[1] / 2.0],
        };
        self.list.cmds.clear();
        self.pen = Pen::new(origin, pixel);
    }

    /// Ends a `draw()`, returning what it drew.
    pub fn finish(&mut self) -> DrawList {
        std::mem::take(&mut self.list)
    }

    fn push(&mut self, cmd: DrawCmd) -> Result<()> {
        if self.list.cmds.len() >= MAX_COMMANDS {
            return Err(mlua::Error::runtime(format!(
                "too many drawing calls in one draw() (the limit is {MAX_COMMANDS})"
            )));
        }
        self.list.cmds.push(cmd);
        Ok(())
    }

    /// Appends a shape. A `col` given becomes the current color, as if
    /// `color(col)` came first (sticky colors).
    fn shape(&mut self, shape: Shape, col: &Value) -> Result<()> {
        if let Some(c) = color::from_lua(col)? {
            self.pen.color = c;
        }
        let color = self.pen.color;
        let draw = Draw {
            shape,
            xf: self.pen.xf.to_f32(),
            color,
            blend: self.pen.blend,
        };
        self.push(DrawCmd::Draw(draw))
    }

    fn width(&self) -> f32 {
        self.pen.stroke as f32
    }

    fn transform(&mut self, by: Xf) {
        self.pen.xf = self.pen.xf.then(&by);
    }

    /// `rectfill` and `boxfill`: the box from `min` to `max`.
    fn fill_box(&mut self, min: [f64; 2], max: [f64; 2], col: &Value) -> Result<()> {
        let (min, max) = (pt(min[0], min[1]), pt(max[0], max[1]));
        self.shape(Shape::Rect { min, max }, col)
    }

    /// `rect` and `box`: an outline of the stroke's width just inside the
    /// box, so a stroke of 1 covers the box's edge pixels, as in pixel mode.
    fn outline_box(&mut self, min: [f64; 2], max: [f64; 2], col: &Value) -> Result<()> {
        let w = self.pen.stroke;
        if max[0] - min[0] <= 2.0 * w || max[1] - min[1] <= 2.0 * w {
            // The stroke covers the whole box.
            return self.fill_box(min, max, col);
        }
        let h = w / 2.0;
        let shape = Shape::RectLine {
            min: pt(min[0] + h, min[1] + h),
            max: pt(max[0] - h, max[1] - h),
            width: w as f32,
        };
        self.shape(shape, col)
    }
}

/// The phase, the canvas and asset loading, shared by the drawing functions
/// and the script.
#[derive(Debug, Default)]
pub struct DrawShared {
    pub phase: Cell<Phase>,
    pub canvas: RefCell<Canvas>,
    /// The script's folder, which asset paths are relative to; `None` when
    /// the script has no file (assets can't load).
    pub dir: RefCell<Option<PathBuf>>,
    /// The asset files the running chunk tried to load.
    pub loaded: RefCell<BTreeSet<PathBuf>>,
    pub cache: AssetCache,
    /// Lays out text, for the worker's life.
    pub shaper: RefCell<Shaper>,
    /// Pixel mode's buffer (`crate::pixel`).
    pub pixels: RefCell<crate::pixel::PixelState>,
    /// The script is in pixel mode (its pen's default font differs).
    pub pixel_mode: Cell<bool>,
}

impl DrawShared {
    /// Raises the phase error unless `draw()` is running.
    fn check_draw(&self, name: &str) -> Result<()> {
        let now = self.phase.get();
        if now != Phase::Draw {
            return Err(mlua::Error::runtime(format!(
                "{name}() draws, so it can only be called in draw(), not in {}",
                now.name()
            )));
        }
        Ok(())
    }

    /// Lays out `text` in the pen's font and size: the current pen's in
    /// `draw()`, a fresh pen's (Inter, 16; 12 in pixel mode) elsewhere.
    pub(crate) fn layout_text(
        &self,
        name: &str,
        text: &mlua::LuaString,
    ) -> Result<crate::fonts::Layout> {
        let bytes = text.as_bytes();
        if bytes.len() > MAX_TEXT_BYTES {
            return Err(mlua::Error::runtime(format!(
                "{name}() got {} bytes of text (the limit is {MAX_TEXT_BYTES})",
                bytes.len()
            )));
        }
        let text = String::from_utf8_lossy(&bytes);
        let (font, size) = if self.phase.get() == Phase::Draw {
            let c = self.canvas.borrow();
            (c.pen.font.clone(), c.pen.size)
        } else {
            default_font(self.pixel_mode.get())
        };
        let pixel = self.pixel_mode.get();
        Ok(self
            .shaper
            .borrow_mut()
            .layout(&font, size as f32, &text, pixel))
    }
}

fn pt(x: f64, y: f64) -> [f32; 2] {
    [x as f32, y as f32]
}

/// The box `rect(x0, y0, x1, y1)` covers: both corners are inside it, so it's
/// `|x1 − x0| + 1` wide, and `rect(x, y, x, y)` is one pixel.
fn inclusive(x0: f64, y0: f64, x1: f64, y1: f64) -> ([f64; 2], [f64; 2]) {
    (
        [x0.min(x1), y0.min(y1)],
        [x0.max(x1) + 1.0, y0.max(y1) + 1.0],
    )
}

/// The box `box(x, y, w, h)` covers, or `None` (a no-op) unless `w` and `h`
/// are at least 1.
fn sized(x: f64, y: f64, w: f64, h: f64) -> Option<([f64; 2], [f64; 2])> {
    (w >= 1.0 && h >= 1.0).then_some(([x, y], [x + w, y + h]))
}

/// A polygon's points from `{x1, y1, x2, y2, …}`.
fn points(name: &str, t: &Table) -> Result<Vec<[f32; 2]>> {
    let n = t.raw_len();
    if !n.is_multiple_of(2) {
        return Err(mlua::Error::runtime(format!(
            "{name}() needs x, y pairs, got {n} numbers"
        )));
    }
    if n / 2 > MAX_POLY_POINTS {
        return Err(mlua::Error::runtime(format!(
            "{name}() got {} points (the limit is {MAX_POLY_POINTS})",
            n / 2
        )));
    }
    let mut out = Vec::with_capacity(n / 2);
    for i in (1..=n).step_by(2) {
        let x: f64 = t.raw_get(i)?;
        let y: f64 = t.raw_get(i + 1)?;
        out.push(pt(x, y));
    }
    Ok(out)
}

/// Registers a drawing function: it raises an error outside `draw()`.
fn register<A, R, F>(lua: &Lua, shared: &Rc<DrawShared>, name: &'static str, f: F) -> Result<()>
where
    A: FromLuaMulti,
    R: IntoLuaMulti,
    F: Fn(&mut Canvas, A) -> Result<R> + 'static,
{
    let s = shared.clone();
    let func = lua.create_function(move |_, args: A| {
        s.check_draw(name)?;
        f(&mut s.canvas.borrow_mut(), args)
    })?;
    lua.globals().set(name, func)
}

/// Installs the vector-mode API and the color helpers.
pub fn install(lua: &Lua, shared: &Rc<DrawShared>) -> Result<()> {
    let g = lua.globals();
    g.set(
        "rgb",
        lua.create_function(|_, (r, g, b, a): (f64, f64, f64, Option<f64>)| {
            Ok(color::pack([r, g, b, a.unwrap_or(1.0)].map(|v| v as f32)))
        })?,
    )?;
    g.set(
        "hsv",
        lua.create_function(|_, (h, s, v, a): (f64, f64, f64, Option<f64>)| {
            let [r, g, b] = color::hsv_to_rgb(h, s, v);
            Ok(color::pack([r, g, b, a.unwrap_or(1.0)].map(|v| v as f32)))
        })?,
    )?;

    register(lua, shared, "cls", |c, col: Value| {
        let color = color::from_lua(&col)?.unwrap_or([0.0; 4]);
        c.push(DrawCmd::Clear(color))
    })?;
    register(lua, shared, "color", |c, col: Value| {
        c.pen.color =
            color::from_lua(&col)?.ok_or_else(|| mlua::Error::runtime("color() needs a color"))?;
        Ok(())
    })?;
    register(lua, shared, "stroke", |c, w: f64| {
        c.pen.stroke = if w.is_nan() { 0.0 } else { w.max(0.0) };
        Ok(())
    })?;
    register(lua, shared, "blend", |c, mode: String| {
        c.pen.blend = match mode.as_str() {
            "normal" => Blend::Normal,
            "add" => Blend::Add,
            "screen" => Blend::Screen,
            other => {
                return Err(mlua::Error::runtime(format!(
                    "blend(\"{other}\"): expected \"normal\", \"add\" or \"screen\""
                )));
            }
        };
        Ok(())
    })?;
    register(lua, shared, "fade", |c, amount: f64| {
        let a = if amount.is_nan() {
            0.0
        } else {
            amount.clamp(0.0, 1.0)
        };
        c.push(DrawCmd::Fade(a as f32))
    })?;

    register(lua, shared, "push", |c, ()| {
        if c.pen.stack.len() >= MAX_PUSH_DEPTH {
            return Err(mlua::Error::runtime(format!(
                "push() nested more than {MAX_PUSH_DEPTH} deep"
            )));
        }
        c.pen.stack.push(c.pen.xf);
        Ok(())
    })?;
    register(lua, shared, "pop", |c, ()| {
        c.pen.xf = c
            .pen
            .stack
            .pop()
            .ok_or_else(|| mlua::Error::runtime("pop() without a matching push()"))?;
        Ok(())
    })?;
    register(lua, shared, "translate", |c, (x, y): (f64, f64)| {
        c.transform(Xf::translate(x, y));
        Ok(())
    })?;
    register(lua, shared, "rotate", |c, a: f64| {
        let (sin, cos) = a.sin_cos();
        c.transform(Xf([cos, -sin, sin, cos, 0.0, 0.0]));
        Ok(())
    })?;
    register(lua, shared, "scale", |c, (sx, sy): (f64, Option<f64>)| {
        c.transform(Xf([sx, 0.0, 0.0, sy.unwrap_or(sx), 0.0, 0.0]));
        Ok(())
    })?;
    // `x' = a·x + b·y + tx`, `y' = c·x + d·y + ty`, relative to the origin,
    // so `transform()` is the transform a `draw()` starts with. The stack
    // isn't touched.
    register(lua, shared, "transform", |c, m: Variadic<f64>| {
        let m = match m.as_slice() {
            [] => Xf::IDENTITY,
            &[a, b, cc, d, tx, ty] => Xf([a, b, cc, d, tx, ty]),
            other => {
                return Err(mlua::Error::runtime(format!(
                    "transform() takes a, b, c, d, tx, ty, or nothing to reset, got {} numbers",
                    other.len()
                )));
            }
        };
        c.pen.xf = c.pen.base.then(&m);
        Ok(())
    })?;
    register(lua, shared, "get_transform", |c, ()| {
        let [a, b, cc, d, tx, ty] = c.pen.unbase.then(&c.pen.xf).0;
        Ok((a, b, cc, d, tx, ty))
    })?;

    register(lua, shared, "pset", |c, (x, y, col): (f64, f64, Value)| {
        let (min, max) = inclusive(x, y, x, y);
        c.fill_box(min, max, &col)
    })?;
    for (name, what) in [
        ("pget", "pget() reads pixels"),
        ("peek", "peek() reads the pixel buffer"),
        ("poke", "poke() writes the pixel buffer"),
        ("pal", "pal() sets the palette"),
        ("text_line", "text_line() draws with pixel lines"),
        ("font_line", "font_line() sets text_line()'s glyphs"),
    ] {
        let message = format!("{what}, so it only works in pixel mode");
        register(lua, shared, name, move |_, _: mlua::MultiValue| {
            Err::<(), _>(mlua::Error::runtime(message.clone()))
        })?;
    }
    register(
        lua,
        shared,
        "line",
        |c, (x0, y0, x1, y1, col): (f64, f64, f64, f64, Value)| {
            let width = c.width();
            c.shape(
                Shape::Line {
                    a: pt(x0, y0),
                    b: pt(x1, y1),
                    width,
                },
                &col,
            )
        },
    )?;
    register(
        lua,
        shared,
        "rect",
        |c, (x0, y0, x1, y1, col): (f64, f64, f64, f64, Value)| {
            let (min, max) = inclusive(x0, y0, x1, y1);
            c.outline_box(min, max, &col)
        },
    )?;
    register(
        lua,
        shared,
        "rectfill",
        |c, (x0, y0, x1, y1, col): (f64, f64, f64, f64, Value)| {
            let (min, max) = inclusive(x0, y0, x1, y1);
            c.fill_box(min, max, &col)
        },
    )?;
    register(
        lua,
        shared,
        "box",
        |c, (x, y, w, h, col): (f64, f64, f64, f64, Value)| match sized(x, y, w, h) {
            Some((min, max)) => c.outline_box(min, max, &col),
            None => Ok(()),
        },
    )?;
    register(
        lua,
        shared,
        "boxfill",
        |c, (x, y, w, h, col): (f64, f64, f64, f64, Value)| match sized(x, y, w, h) {
            Some((min, max)) => c.fill_box(min, max, &col),
            None => Ok(()),
        },
    )?;
    register(
        lua,
        shared,
        "circ",
        |c, (x, y, r, col): (f64, f64, f64, Value)| {
            let width = c.width();
            c.shape(
                Shape::Ring {
                    c: pt(x, y),
                    r: r.abs() as f32,
                    width,
                },
                &col,
            )
        },
    )?;
    register(
        lua,
        shared,
        "circfill",
        |c, (x, y, r, col): (f64, f64, f64, Value)| {
            c.shape(
                Shape::Circle {
                    c: pt(x, y),
                    r: r.abs() as f32,
                },
                &col,
            )
        },
    )?;
    register(lua, shared, "poly", |c, (t, col): (Table, Value)| {
        let points = points("poly", &t)?;
        let width = c.width();
        c.shape(Shape::PolyLine { points, width }, &col)
    })?;
    register(lua, shared, "polyfill", |c, (t, col): (Table, Value)| {
        let points = points("polyfill", &t)?;
        c.shape(Shape::Poly { points }, &col)
    })?;
    register(
        lua,
        shared,
        "image",
        |c, (img, x, y, w, h): (Value, f64, f64, Option<f64>, Option<f64>)| {
            let handle = match &img {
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
            let shape = Shape::Image {
                image: handle.asset.clone(),
                src: [sx, sy, sw, sh].map(|v| v as f32),
                at: pt(x, y),
                size: pt(w, h),
            };
            // Images don't use the color, so they don't set it either.
            c.shape(shape, &Value::Nil)
        },
    )?;
    install_text(lua, shared)?;
    crate::assets::install(lua, shared)
}

/// `font`, `text` and `text_size`.
fn install_text(lua: &Lua, shared: &Rc<DrawShared>) -> Result<()> {
    register(
        lua,
        shared,
        "font",
        |c, (fnt, size): (Value, Option<f64>)| {
            match &fnt {
                Value::Nil => {}
                Value::UserData(ud) if ud.is::<FontHandle>() => {
                    c.pen.font = ud.borrow::<FontHandle>()?.0.clone();
                }
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "font() needs a font from load_font() (or nil to keep the current one), got a {}",
                        other.type_name()
                    )));
                }
            }
            if let Some(size) = size {
                c.pen.size = size;
            }
            Ok(())
        },
    )?;
    let s = shared.clone();
    let text = lua.create_function(
        move |_, (text, x, y, col): (mlua::LuaString, f64, f64, Value)| {
            s.check_draw("text")?;
            let layout = s.layout_text("text", &text)?;
            let mut c = s.canvas.borrow_mut();
            let size = layout.font_size;
            let [w, h] = layout.size;
            if layout.runs.is_empty() {
                // Nothing to draw, but the color still sticks.
                if let Some(col) = color::from_lua(&col)? {
                    c.pen.color = col;
                }
            } else {
                let shape = Shape::Text {
                    runs: layout.runs,
                    at: pt(x, y),
                    size,
                };
                c.shape(shape, &col)?;
            }
            Ok((f64::from(w), f64::from(h)))
        },
    )?;
    lua.globals().set("text", text)?;
    let s = shared.clone();
    let text_size = lua.create_function(move |_, text: mlua::LuaString| {
        let [w, h] = s.layout_text("text_size", &text)?.size;
        Ok((f64::from(w), f64::from(h)))
    })?;
    lua.globals().set("text_size", text_size)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `body` as a `draw()` and returns what it drew.
    fn drawn_with(origin: Origin, body: &str) -> Result<DrawList> {
        let lua = Lua::new();
        let shared = Rc::new(DrawShared::default());
        install(&lua, &shared)?;
        shared
            .canvas
            .borrow_mut()
            .begin(origin, [200.0, 100.0], false);
        shared.phase.set(Phase::Draw);
        lua.load(body).exec()?;
        Ok(shared.canvas.borrow_mut().finish())
    }

    fn drawn(body: &str) -> Vec<DrawCmd> {
        drawn_with(Origin::TopLeft, body).unwrap().cmds
    }

    fn only(body: &str) -> Draw {
        match drawn(body).as_slice() {
            [DrawCmd::Draw(d)] => d.clone(),
            other => panic!("{other:?}"),
        }
    }

    const WHITE: Rgba = [1.0; 4];
    const RED: Rgba = [1.0, 0.0, 0.0, 1.0];

    #[test]
    fn shapes_and_the_pen() {
        let d = only("circfill(1, 2, -3)");
        assert_eq!(
            d.shape,
            Shape::Circle {
                c: [1.0, 2.0],
                r: 3.0
            }
        );
        assert_eq!(d.color, WHITE);
        assert_eq!(d.blend, Blend::Normal);
        assert_eq!(d.xf, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

        let d = only("stroke(4) color('#ff0000') circ(0, 0, 10)");
        assert_eq!(
            d.shape,
            Shape::Ring {
                c: [0.0, 0.0],
                r: 10.0,
                width: 4.0
            }
        );
        assert_eq!(d.color, RED);

        let d = only("rect(10, 20, -10, 5, 0x00ff00)");
        assert_eq!(
            d.shape,
            Shape::RectLine {
                min: [-9.5, 5.5],
                max: [10.5, 20.5],
                width: 1.0
            }
        );
        assert_eq!(d.color, [0.0, 1.0, 0.0, 1.0]);

        let d = only("pset(3, 4)");
        assert_eq!(
            d.shape,
            Shape::Rect {
                min: [3.0, 4.0],
                max: [4.0, 5.0]
            }
        );

        let d = only("stroke(-2) line(0, 0, 5, 5)");
        assert_eq!(
            d.shape,
            Shape::Line {
                a: [0.0, 0.0],
                b: [5.0, 5.0],
                width: 0.0
            }
        );

        let d = only("blend('add') polyfill({0, 0, 10, 0, 0, 10}, rgb(1, 0, 0))");
        assert_eq!(
            d.shape,
            Shape::Poly {
                points: vec![[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]]
            }
        );
        assert_eq!((d.blend, d.color), (Blend::Add, RED));

        assert_eq!(
            drawn("cls() cls('#ff0000') fade(2) fade(0/0)"),
            [
                DrawCmd::Clear([0.0; 4]),
                DrawCmd::Clear(RED),
                DrawCmd::Fade(1.0),
                DrawCmd::Fade(0.0),
            ]
        );
    }

    #[test]
    fn colors_stick_except_for_cls() {
        let colors: Vec<Rgba> = drawn(
            "pset(0, 0) line(0, 0, 1, 1, '#ff0000') circfill(0, 0, 1) \
             cls('#00ff00') rect(0, 0, 1, 1) boxfill(0, 0, 1, 1, 0x0000ff) box(0, 0, 1, 1) \
             circ(0, 0, 1) poly({0, 0, 1, 0, 0, 1}, '#ffffff') polyfill({0, 0, 1, 0, 0, 1})",
        )
        .into_iter()
        .filter_map(|c| match c {
            DrawCmd::Draw(d) => Some(d.color),
            _ => None,
        })
        .collect();
        let blue = [0.0, 0.0, 1.0, 1.0];
        assert_eq!(
            colors,
            [WHITE, RED, RED, RED, blue, blue, blue, WHITE, WHITE]
        );
        // The color stays for the rest of the draw, but the pen starts white
        // in the next one (`pen_starts_fresh_each_draw`).
    }

    #[test]
    fn rect_corners_are_inclusive() {
        let one = Shape::Rect {
            min: [3.0, 4.0],
            max: [4.0, 5.0],
        };
        for body in [
            "rect(3, 4, 3, 4)",
            "rectfill(3, 4, 3, 4)",
            "box(3, 4, 1, 1)",
            "boxfill(3, 4, 1, 1)",
        ] {
            assert_eq!(only(body).shape, one, "{body}");
        }
        // W = 200, H = 100: rect(0, 0, W − 1, H − 1) covers the canvas.
        let full = Shape::Rect {
            min: [0.0, 0.0],
            max: [200.0, 100.0],
        };
        let body = "rectfill(0, 0, 199, 99)";
        assert_eq!(only(body).shape, full);
        assert_eq!(only("rectfill(199, 99, 0, 0)").shape, full);
        assert_eq!(only("boxfill(0, 0, 200, 100)").shape, full);
        // The outline stays inside the box, and fills it when the stroke is
        // too wide for a hole.
        let edge = Shape::RectLine {
            min: [2.0, 2.0],
            max: [198.0, 98.0],
            width: 4.0,
        };
        assert_eq!(only("stroke(4) rect(0, 0, 199, 99)").shape, edge);
        assert_eq!(only("stroke(4) box(0, 0, 200, 100)").shape, edge);
        let small = Shape::Rect {
            min: [0.0, 0.0],
            max: [8.0, 20.0],
        };
        assert_eq!(only("stroke(4) rect(0, 0, 7, 19)").shape, small);
    }

    #[test]
    fn box_matches_rect() {
        for (a, b) in [
            (
                "box(5, 6, 10, 3, '#ff0000')",
                "rect(5, 6, 14, 8, '#ff0000')",
            ),
            (
                "stroke(3) box(-5, 6, 10, 30)",
                "stroke(3) rect(-5, 6, 4, 35)",
            ),
            ("boxfill(5, 6, 10, 3)", "rectfill(5, 6, 14, 8)"),
            ("boxfill(0.5, 0, 2.5, 1)", "rectfill(0.5, 0, 2, 0)"),
        ] {
            assert_eq!(drawn(a), drawn(b), "{a} vs {b}");
        }
        // A size below 1 draws nothing, without an error.
        for body in [
            "box(0, 0, 0, 5)",
            "box(0, 0, 5, 0.5)",
            "box(0, 0, -3, 5)",
            "boxfill(0, 0, 5, -1)",
            "boxfill(0, 0, 0/0, 5)",
        ] {
            assert!(drawn(body).is_empty(), "{body}");
        }
    }

    #[test]
    fn transform_stack() {
        let cmds = drawn(
            "translate(10, 0) push() scale(2) rotate(math.pi / 2) pset(0, 0) pop() pset(0, 0)",
        );
        let [DrawCmd::Draw(inner), DrawCmd::Draw(outer)] = cmds.as_slice() else {
            panic!("{cmds:?}");
        };
        // Rotation by a quarter turn, then scale 2, then the translation:
        // (1, 0) → (0, 1) → (0, 2) → (10, 2).
        let xf = Xf(inner.xf.map(f64::from));
        let [x, y] = xf.apply([1.0, 0.0]);
        assert!((x - 10.0).abs() < 1e-5 && (y - 2.0).abs() < 1e-5, "{x} {y}");
        assert_eq!(outer.xf, [1.0, 0.0, 0.0, 1.0, 10.0, 0.0]);
        let e = drawn_with(Origin::Center, "pop()").unwrap_err();
        assert!(e.to_string().contains("without a matching push()"), "{e}");
        let e = drawn_with(Origin::Center, "for i = 1, 2000 do push() end").unwrap_err();
        assert!(e.to_string().contains("nested more than"), "{e}");
    }

    #[test]
    fn transform_sets_resets_and_reads() {
        let xf = |l: &DrawList, i: usize| match &l.cmds[i] {
            DrawCmd::Draw(d) => d.xf,
            other => panic!("{other:?}"),
        };
        let body = "translate(5, 6) transform(2, 0, 0, 3, 10, 20) pset(0, 0) \
                    push() transform() pset(0, 0) pop() pset(0, 0)";
        // Top-left: the matrix as given, and the identity on reset.
        let tl = drawn_with(Origin::TopLeft, body).unwrap();
        assert_eq!(xf(&tl, 0), [2.0, 0.0, 0.0, 3.0, 10.0, 20.0]);
        assert_eq!(xf(&tl, 1), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert_eq!(xf(&tl, 2), xf(&tl, 0), "pop() restores a set transform");
        // Center (W = 200, H = 100): relative to the origin.
        let c = drawn_with(Origin::Center, body).unwrap();
        assert_eq!(xf(&c, 0), [2.0, 0.0, 0.0, 3.0, 110.0, 70.0]);
        assert_eq!(xf(&c, 1), [1.0, 0.0, 0.0, 1.0, 100.0, 50.0]);

        // get_transform reads back what the calls built, in both origins.
        for origin in [Origin::TopLeft, Origin::Center] {
            let lua = Lua::new();
            let shared = Rc::new(DrawShared::default());
            install(&lua, &shared).unwrap();
            shared
                .canvas
                .borrow_mut()
                .begin(origin, [200.0, 100.0], false);
            shared.phase.set(Phase::Draw);
            let got: Vec<f64> = lua
                .load(
                    "local r = {get_transform()} \
                     translate(3, 4) scale(2, 5) \
                     local m = {get_transform()} \
                     transform(unpack(m)) \
                     local again = {get_transform()} \
                     for i = 1, 6 do assert(m[i] == again[i]) end \
                     for _, v in ipairs(m) do r[#r + 1] = v end \
                     return unpack(r)",
                )
                .eval::<Variadic<f64>>()
                .unwrap()
                .to_vec();
            assert_eq!(
                got,
                [1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 2.0, 0.0, 0.0, 5.0, 3.0, 4.0],
                "{origin:?}"
            );
        }
        let e = drawn_with(Origin::TopLeft, "transform(1, 2, 3)").unwrap_err();
        assert!(e.to_string().contains("got 3 numbers"), "{e}");
    }

    #[test]
    fn origins() {
        let center = drawn_with(Origin::Center, "circfill(0, 0, 1)").unwrap();
        let topleft = drawn_with(Origin::TopLeft, "circfill(0, 0, 1)").unwrap();
        let xf = |l: &DrawList| match &l.cmds[0] {
            DrawCmd::Draw(d) => Xf(d.xf.map(f64::from)),
            other => panic!("{other:?}"),
        };
        assert_eq!(xf(&topleft).apply([0.0, 0.0]), [0.0, 0.0]);
        // W = 200, H = 100: (0, 0) at the center is buffer pixel (100, 50).
        assert_eq!(xf(&center).apply([0.0, 0.0]), [100.0, 50.0]);
        assert_eq!(xf(&center).apply([-100.0, -50.0]), [0.0, 0.0]);
    }

    #[test]
    fn pen_starts_fresh_each_draw() {
        let lua = Lua::new();
        let shared = Rc::new(DrawShared::default());
        install(&lua, &shared).unwrap();
        let run = |body: &str| {
            shared
                .canvas
                .borrow_mut()
                .begin(Origin::TopLeft, [10.0, 10.0], false);
            shared.phase.set(Phase::Draw);
            lua.load(body).exec().unwrap();
            shared.canvas.borrow_mut().finish()
        };
        run("color('#ff0000') stroke(5) blend('screen') translate(3, 3) push()");
        let list = run("circ(0, 0, 1)");
        let DrawCmd::Draw(d) = &list.cmds[0] else {
            panic!()
        };
        assert_eq!((d.color, d.blend), (WHITE, Blend::Normal));
        assert_eq!(d.xf, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert!(matches!(d.shape, Shape::Ring { width: 1.0, .. }));
    }

    #[test]
    fn bad_arguments_are_errors_not_crashes() {
        for (body, says) in [
            ("blend('multiply')", "expected \"normal\""),
            ("color()", "needs a color"),
            ("color('nope')", "bad color"),
            ("poly({1, 2, 3})", "x, y pairs"),
            ("pget(0, 0)", "pixel mode"),
            ("circfill(0, 0)", "bad argument"),
            ("line(0, 0, 1, 1, {})", "bad color"),
        ] {
            let e = drawn_with(Origin::Center, body).unwrap_err();
            assert!(e.to_string().contains(says), "{body}: {e}");
        }
        // Huge and non-finite coordinates are recorded; the renderer skips
        // what it can't draw.
        assert_eq!(
            drawn("circfill(1e300, -1e300, 1/0) line(0/0, 0, 1, 1)").len(),
            2
        );
    }

    #[test]
    fn command_limit() {
        let e = drawn_with(
            Origin::Center,
            &format!("for i = 0, {MAX_COMMANDS} do pset(0, 0) end"),
        )
        .unwrap_err();
        assert!(e.to_string().contains("too many drawing calls"), "{e}");
    }

    #[test]
    fn bytes_tell_lists_apart() {
        let bytes = |body: &str| {
            let mut out = Vec::new();
            drawn_with(Origin::Center, body)
                .unwrap()
                .write_bytes(&mut out);
            out
        };
        let a = bytes("circfill(0, 0, 1) line(0, 0, 1, 1)");
        assert_eq!(a, bytes("circfill(0, 0, 1) line(0, 0, 1, 1)"));
        for other in [
            "circfill(0, 0, 2) line(0, 0, 1, 1)",
            "circ(0, 0, 1) line(0, 0, 1, 1)",
            "line(0, 0, 1, 1) circfill(0, 0, 1)",
            "blend('add') circfill(0, 0, 1) line(0, 0, 1, 1)",
            "circfill(0, 0, 1, '#ff0000') line(0, 0, 1, 1)",
        ] {
            assert_ne!(a, bytes(other), "{other}");
        }
    }
}
