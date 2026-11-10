//! Vector-mode script drawing on the GPU (`features/script-drawing.md` →
//! Vector mode).
//!
//! [`build`] turns a [`DrawList`] into GPU-ready data without touching the
//! GPU, so its math is unit-tested: circles, lines and rectangles become
//! instanced quads with signed-distance anti-aliasing ([`Prim`]), filled
//! polygons are tessellated with `lyon`, and `cls` and `fade` become
//! full-target triangles. Consecutive commands that draw the same way share a
//! [`Batch`]. [`VectorPipeline`] draws the batches in one pass, in order.
//!
//! [`Vector`] is the layer content. With `meta.persist`, a layer's canvas
//! lives in a [`PersistCanvas`] between frames.

use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use mvs_script::draw::{Blend, DrawCmd, DrawList, Shape};
use wgpu::util::DeviceExt;

use crate::color;
use crate::compositor::{clear, create_texture};
use crate::content::{DrawContext, FillVertex, LAYER_FORMAT, LayerContent, LayerTarget};
use crate::geometry::Affine2;

/// One shape quad, as the vertex shader reads it (`shaders/vector.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Prim {
    /// `[a, b, tx, half_width]` of the local → clip-space map.
    pub m0: [f32; 4],
    /// `[c, d, ty, kind]`, with `kind` a [`Kind`] as a float.
    pub m1: [f32; 4],
    /// The quad in local coordinates: `x0, y0, x1, y1`.
    pub rect: [f32; 4],
    /// Shape parameters, per [`Kind`].
    pub shape: [f32; 4],
    /// Premultiplied, as written to the layer texture.
    pub color: [f32; 4],
}

/// The shape a [`Prim`] draws; its index matches the shader's `switch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `shape` = center x, y, radius.
    Circle = 0,
    /// `shape` = center x, y, radius; stroked.
    Ring = 1,
    /// `shape` = from x, y, to x, y; stroked, round caps.
    Line = 2,
    /// `shape` = min x, y, max x, y.
    Rect = 3,
    /// `shape` = min x, y, max x, y; stroked.
    RectLine = 4,
}

impl Prim {
    pub fn kind(&self) -> f32 {
        self.m1[3]
    }
}

/// How a triangle batch blends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriBlend {
    Shape(Blend),
    /// `cls`: replaces what's there.
    Replace,
    /// `fade`: multiplies what's there by `1 − alpha`.
    Fade,
}

/// What a batch draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchKind {
    /// Instances of [`Built::prims`].
    Shapes(Blend),
    /// Vertices of [`Built::vertices`] (a triangle list).
    Triangles(TriBlend),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Batch {
    pub kind: BatchKind,
    pub range: Range<u32>,
}

/// A draw list, ready for the GPU.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Built {
    pub prims: Vec<Prim>,
    pub vertices: Vec<FillVertex>,
    pub batches: Vec<Batch>,
}

impl Built {
    fn batch(&mut self, kind: BatchKind) {
        let end = match kind {
            BatchKind::Shapes(_) => self.prims.len(),
            BatchKind::Triangles(_) => self.vertices.len(),
        } as u32;
        if let Some(last) = self.batches.last_mut()
            && last.kind == kind
        {
            last.range.end = end;
            return;
        }
        // Earlier batches of the same buffer end where this one starts.
        let start = self
            .batches
            .iter()
            .rev()
            .find(|b| {
                matches!(
                    (b.kind, kind),
                    (BatchKind::Shapes(_), BatchKind::Shapes(_))
                        | (BatchKind::Triangles(_), BatchKind::Triangles(_))
                )
            })
            .map_or(0, |b| b.range.end);
        self.batches.push(Batch {
            kind,
            range: start..end,
        });
    }

    fn prim(&mut self, blend: Blend, prim: Prim) {
        self.prims.push(prim);
        self.batch(BatchKind::Shapes(blend));
    }

    fn triangles(&mut self, blend: TriBlend, vertices: impl IntoIterator<Item = FillVertex>) {
        let before = self.vertices.len();
        self.vertices.extend(vertices);
        if self.vertices.len() > before {
            self.batch(BatchKind::Triangles(blend));
        }
    }
}

/// Texels → clip space for a target of `size` texels.
pub fn clip_from_texel(size: [u32; 2]) -> Affine2 {
    let [w, h] = size.map(f64::from);
    Affine2 {
        a: 2.0 / w,
        b: 0.0,
        c: 0.0,
        d: -2.0 / h,
        tx: -1.0,
        ty: 1.0,
    }
}

/// The smaller singular value of the map's linear part: how many texels the
/// shortest local unit spans.
fn min_scale(m: &Affine2) -> f64 {
    let t = m.a * m.a + m.b * m.b + m.c * m.c + m.d * m.d;
    let det = m.a * m.d - m.b * m.c;
    let disc = (t * t - 4.0 * det * det).max(0.0).sqrt();
    ((t - disc) / 2.0).max(0.0).sqrt()
}

fn finite(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite())
}

/// Two triangles covering the whole target.
fn full_target(color: [f32; 4]) -> [FillVertex; 6] {
    let v = |x: f32, y: f32| FillVertex { pos: [x, y], color };
    [
        v(-1.0, -1.0),
        v(1.0, -1.0),
        v(1.0, 1.0),
        v(-1.0, -1.0),
        v(1.0, 1.0),
        v(-1.0, 1.0),
    ]
}

/// Turns `list` into GPU data for a target of `size` texels. `texel_from_units`
/// places units (origin at the canvas center) in the target. Shapes that
/// can't be drawn (non-finite numbers, a collapsed transform, no alpha) are
/// skipped.
pub fn build(
    list: &DrawList,
    texel_from_units: &Affine2,
    size: [u32; 2],
    linear_blending: bool,
) -> Built {
    let clip_from_texel = clip_from_texel(size);
    let mut out = Built::default();
    for cmd in &list.cmds {
        match cmd {
            DrawCmd::Clear(c) => {
                let c = color::prepare(c.map(|v| v.clamp(0.0, 1.0)), linear_blending);
                out.triangles(TriBlend::Replace, full_target(c));
            }
            DrawCmd::Fade(a) => {
                if *a > 0.0 {
                    out.triangles(TriBlend::Fade, full_target([0.0, 0.0, 0.0, *a]));
                }
            }
            DrawCmd::Draw(d) => {
                let [a, b, c, dd, tx, ty] = d.xf.map(f64::from);
                let units_from_local = Affine2 {
                    a,
                    b,
                    c,
                    d: dd,
                    tx,
                    ty,
                };
                let texel_from_local = texel_from_units.then_after(&units_from_local);
                let texels_per_unit = min_scale(&texel_from_local);
                if !(texels_per_unit.is_finite() && texels_per_unit > 1e-9) {
                    continue;
                }
                let clip_from_local = clip_from_texel.then_after(&texel_from_local);
                let color = color::prepare(d.color.map(|v| v.clamp(0.0, 1.0)), linear_blending);
                if color[3] <= 0.0 {
                    continue;
                }
                let shape = Shaper {
                    out: &mut out,
                    m: clip_from_local,
                    pixel: (1.0 / texels_per_unit) as f32,
                    color,
                    blend: d.blend,
                };
                shape.draw(&d.shape);
            }
        }
    }
    out
}

/// Builds one shape.
struct Shaper<'a> {
    out: &'a mut Built,
    /// Local → clip space.
    m: Affine2,
    /// One texel, in local units (at the transform's shortest axis).
    pixel: f32,
    color: [f32; 4],
    blend: Blend,
}

impl Shaper<'_> {
    fn draw(self, shape: &Shape) {
        match shape {
            Shape::Circle { c, r } => {
                let rect = [c[0] - r, c[1] - r, c[0] + r, c[1] + r];
                self.prim(Kind::Circle, rect, [c[0], c[1], *r, 0.0], 0.0);
            }
            Shape::Ring { c, r, width } => {
                let o = r + width / 2.0;
                let rect = [c[0] - o, c[1] - o, c[0] + o, c[1] + o];
                self.prim(Kind::Ring, rect, [c[0], c[1], *r, 0.0], *width);
            }
            Shape::Line { a, b, width } => {
                let rect = [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[0].max(b[0]),
                    a[1].max(b[1]),
                ];
                self.prim(Kind::Line, rect, [a[0], a[1], b[0], b[1]], *width);
            }
            Shape::Rect { min, max } => {
                let s = [min[0], min[1], max[0], max[1]];
                self.prim(Kind::Rect, s, s, 0.0);
            }
            Shape::RectLine { min, max, width } => {
                let h = width / 2.0;
                let rect = [min[0] - h, min[1] - h, max[0] + h, max[1] + h];
                self.prim(
                    Kind::RectLine,
                    rect,
                    [min[0], min[1], max[0], max[1]],
                    *width,
                );
            }
            Shape::PolyLine { points, width } => {
                if points.len() < 2 || !points.iter().all(|p| finite(p)) {
                    return;
                }
                let n = points.len();
                let edges = if n == 2 { 1 } else { n };
                let Self {
                    out,
                    m,
                    pixel,
                    color,
                    blend,
                } = self;
                for i in 0..edges {
                    let (a, b) = (points[i], points[(i + 1) % n]);
                    let rect = [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[0].max(b[0]),
                        a[1].max(b[1]),
                    ];
                    let edge = Shaper {
                        out: &mut *out,
                        m,
                        pixel,
                        color,
                        blend,
                    };
                    edge.prim(Kind::Line, rect, [a[0], a[1], b[0], b[1]], *width);
                }
            }
            Shape::Poly { points } => self.polygon(points),
        }
    }

    /// Adds a quad. `rect` is the shape's extent before the stroke and the
    /// anti-aliasing margin, which this adds. A stroke thinner than a texel
    /// is drawn a texel wide with its alpha scaled down, which keeps
    /// hairlines even.
    fn prim(self, kind: Kind, rect: [f32; 4], shape: [f32; 4], width: f32) {
        let mut color = self.color;
        let mut half = width / 2.0;
        let stroked = matches!(kind, Kind::Ring | Kind::Line | Kind::RectLine);
        if stroked && width < self.pixel {
            let coverage = width / self.pixel;
            if coverage.is_nan() || coverage <= 0.0 {
                return;
            }
            color = color.map(|c| c * coverage);
            half = self.pixel / 2.0;
        }
        let margin = if stroked { half } else { 0.0 } + self.pixel;
        let rect = [
            rect[0] - margin,
            rect[1] - margin,
            rect[2] + margin,
            rect[3] + margin,
        ];
        if !(finite(&rect) && finite(&shape) && half.is_finite()) {
            return;
        }
        let m = &self.m;
        let prim = Prim {
            m0: [m.a as f32, m.b as f32, m.tx as f32, half],
            m1: [m.c as f32, m.d as f32, m.ty as f32, kind as u32 as f32],
            rect,
            shape,
            color,
        };
        if finite(&prim.m0) && finite(&prim.m1) {
            self.out.prim(self.blend, prim);
        }
    }

    /// A filled polygon, nonzero rule, tessellated by `lyon`. Not
    /// anti-aliased.
    fn polygon(self, points: &[[f32; 2]]) {
        if points.len() < 3 || !points.iter().all(|p| finite(p)) {
            return;
        }
        let Some(triangles) = tessellate(points) else {
            return;
        };
        let (m, color) = (self.m, self.color);
        // Any vertex out of range drops the whole polygon, so the rest stay
        // whole triangles.
        let vertices: Option<Vec<_>> = triangles
            .into_iter()
            .map(|p| {
                let [x, y] = m.apply([f64::from(p[0]), f64::from(p[1])]);
                let pos = [x as f32, y as f32];
                finite(&pos).then_some(FillVertex { pos, color })
            })
            .collect();
        if let Some(vertices) = vertices {
            self.out.triangles(TriBlend::Shape(self.blend), vertices);
        }
    }
}

/// A polygon's fill as a triangle list, or `None` if `lyon` can't fill it.
fn tessellate(points: &[[f32; 2]]) -> Option<Vec<[f32; 2]>> {
    use lyon_tessellation::geom::point;
    use lyon_tessellation::path::Path;
    use lyon_tessellation::{
        BuffersBuilder, FillOptions, FillRule, FillTessellator, FillVertex as LyonVertex,
        VertexBuffers,
    };

    // `lyon` is third-party code fed with script input: a panic in it must
    // not take the app down, so it's caught and the polygon skipped.
    std::panic::catch_unwind(|| {
        let mut builder = Path::builder();
        builder.begin(point(points[0][0], points[0][1]));
        for p in &points[1..] {
            builder.line_to(point(p[0], p[1]));
        }
        builder.end(true);
        let path = builder.build();
        let mut buffers: VertexBuffers<[f32; 2], u32> = VertexBuffers::new();
        FillTessellator::new()
            .tessellate_path(
                &path,
                &FillOptions::default().with_fill_rule(FillRule::NonZero),
                &mut BuffersBuilder::new(&mut buffers, |v: LyonVertex| v.position().to_array()),
            )
            .ok()?;
        buffers
            .indices
            .iter()
            .map(|&i| buffers.vertices.get(i as usize).copied())
            .collect()
    })
    .ok()
    .flatten()
}

/// The blend state of each way of drawing, for premultiplied colors.
fn blend_state(kind: TriBlend) -> Option<wgpu::BlendState> {
    use wgpu::{BlendComponent as C, BlendFactor as F, BlendOperation as Op, BlendState};
    let comp = |src, dst| C {
        src_factor: src,
        dst_factor: dst,
        operation: Op::Add,
    };
    let over = comp(F::One, F::OneMinusSrcAlpha);
    match kind {
        TriBlend::Shape(Blend::Normal) => Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        TriBlend::Shape(Blend::Add) => Some(BlendState {
            color: comp(F::One, F::One),
            alpha: over,
        }),
        // Premultiplied screen: s + d − s·d.
        TriBlend::Shape(Blend::Screen) => Some(BlendState {
            color: comp(F::One, F::OneMinusSrc),
            alpha: over,
        }),
        TriBlend::Replace => None,
        TriBlend::Fade => {
            let keep = comp(F::Zero, F::OneMinusSrcAlpha);
            Some(BlendState {
                color: keep,
                alpha: keep,
            })
        }
    }
}

const BLENDS: [Blend; 3] = [Blend::Normal, Blend::Add, Blend::Screen];
const TRI_BLENDS: [TriBlend; 5] = [
    TriBlend::Shape(Blend::Normal),
    TriBlend::Shape(Blend::Add),
    TriBlend::Shape(Blend::Screen),
    TriBlend::Replace,
    TriBlend::Fade,
];

/// The render pipelines vector drawing uses: shapes and triangles, one per
/// way of blending.
pub struct VectorPipeline {
    shapes: [wgpu::RenderPipeline; 3],
    triangles: [wgpu::RenderPipeline; 5],
}

impl VectorPipeline {
    pub fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vector"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let vector = device.create_shader_module(wgpu::include_wgsl!("shaders/vector.wgsl"));
        let fill = device.create_shader_module(wgpu::include_wgsl!("shaders/fill.wgsl"));
        let pipeline = |label: &str,
                        shader: &wgpu::ShaderModule,
                        buffer: wgpu::VertexBufferLayout,
                        blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(buffer)],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: LAYER_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let prim_attrs = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4
        ];
        let fill_attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4];
        Self {
            shapes: BLENDS.map(|b| {
                let buffer = wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Prim>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &prim_attrs,
                };
                pipeline(
                    "vector shapes",
                    &vector,
                    buffer,
                    blend_state(TriBlend::Shape(b)),
                )
            }),
            triangles: TRI_BLENDS.map(|b| {
                let buffer = wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<FillVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &fill_attrs,
                };
                pipeline("vector triangles", &fill, buffer, blend_state(b))
            }),
        }
    }

    /// Draws `built` over what `view` holds, batch by batch.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        built: &Built,
    ) {
        if built.batches.is_empty() {
            return;
        }
        let buffer = |label, contents: &[u8]| {
            (!contents.is_empty()).then(|| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage: wgpu::BufferUsages::VERTEX,
                })
            })
        };
        let prims = buffer("vector shapes", bytemuck::cast_slice(&built.prims));
        let vertices = buffer("vector triangles", bytemuck::cast_slice(&built.vertices));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("vector"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        for batch in &built.batches {
            match (batch.kind, &prims, &vertices) {
                (BatchKind::Shapes(b), Some(prims), _) => {
                    let i = BLENDS.iter().position(|x| *x == b).unwrap_or(0);
                    pass.set_pipeline(&self.shapes[i]);
                    pass.set_vertex_buffer(0, prims.slice(..));
                    pass.draw(0..6, batch.range.clone());
                }
                (BatchKind::Triangles(b), _, Some(vertices)) => {
                    let i = TRI_BLENDS.iter().position(|x| *x == b).unwrap_or(0);
                    pass.set_pipeline(&self.triangles[i]);
                    pass.set_vertex_buffer(0, vertices.slice(..));
                    pass.draw(batch.range.clone(), 0..1);
                }
                _ => {}
            }
        }
    }
}

/// Which draw a persisted canvas holds: draws are applied once each, and a
/// new epoch (a fresh start of the script) starts from a clear canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawId {
    /// Changes whenever the script starts fresh.
    pub epoch: u64,
    /// The frame drawn.
    pub frame: u64,
    /// Unique per `draw()` call.
    pub serial: u64,
}

/// A `meta.persist` layer's canvas between frames. It keeps two textures:
/// the canvas after the latest frame, and before it, so drawing the same
/// frame again (the preview redraws after a parameter edit) replaces that
/// frame's drawing instead of adding to it.
#[derive(Default)]
pub struct PersistCanvas {
    textures: Option<([wgpu::Texture; 2], [u32; 2])>,
    /// The texture holding the canvas after `last`.
    current: usize,
    last: Option<DrawId>,
}

/// A persisted layer's canvas and the draw to show on it.
pub struct Persist {
    pub canvas: Arc<Mutex<PersistCanvas>>,
    pub id: DrawId,
}

/// A vector-mode script layer's content: its latest draw list.
pub struct Vector {
    pub list: Arc<DrawList>,
    /// `Some` with `meta.persist`.
    pub persist: Option<Persist>,
}

impl Vector {
    fn build(&self, ctx: &DrawContext, target: &LayerTarget) -> Built {
        let place = Affine2 {
            a: target.unit,
            b: 0.0,
            c: 0.0,
            d: target.unit,
            tx: 0.0,
            ty: 0.0,
        };
        let [ox, oy] = target.texel_from_units(0.0, 0.0);
        let texel_from_units = Affine2::translate(ox, oy).then_after(&place);
        build(
            &self.list,
            &texel_from_units,
            target.space.size,
            ctx.linear_blending,
        )
    }
}

impl LayerContent for Vector {
    fn draw(
        &mut self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        target: &LayerTarget,
    ) {
        let Some(persist) = &self.persist else {
            let built = self.build(ctx, target);
            ctx.vector.draw(ctx.device, encoder, target.view, &built);
            return;
        };
        let mut canvas = persist
            .canvas
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let size = target.space.size;
        if canvas.textures.as_ref().is_none_or(|(_, s)| *s != size) {
            let textures =
                [0, 1].map(|_| create_texture(ctx.device, "persist", size, LAYER_FORMAT));
            canvas.textures = Some((textures, size));
            canvas.last = None;
        }
        let id = persist.id;
        if canvas.last != Some(id) {
            let base = match canvas.last {
                // The same frame again: start from the canvas before it.
                Some(l) if l.epoch == id.epoch && l.frame == id.frame => Some(1 - canvas.current),
                Some(l) if l.epoch == id.epoch => Some(canvas.current),
                _ => None,
            };
            let dst = match base {
                Some(b) => 1 - b,
                None => 1 - canvas.current,
            };
            let built = self.build(ctx, target);
            let Some((textures, _)) = &canvas.textures else {
                return;
            };
            match base {
                Some(b) => copy(encoder, &textures[b], &textures[dst], size),
                None => clear(encoder, &textures[dst].create_view(&Default::default())),
            }
            let view = textures[dst].create_view(&Default::default());
            ctx.vector.draw(ctx.device, encoder, &view, &built);
            canvas.current = dst;
            canvas.last = Some(id);
        }
        if let Some((textures, _)) = &canvas.textures {
            copy(
                encoder,
                &textures[canvas.current],
                target.view.texture(),
                size,
            );
        }
    }
}

fn copy(
    encoder: &mut wgpu::CommandEncoder,
    src: &wgpu::Texture,
    dst: &wgpu::Texture,
    size: [u32; 2],
) {
    encoder.copy_texture_to_texture(
        src.as_image_copy(),
        dst.as_image_copy(),
        wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
    );
}

#[cfg(test)]
mod tests {
    use mvs_script::draw::Draw;

    use super::*;

    const SIZE: [u32; 2] = [200, 100];

    /// Units → texels for a 200×100 target at one texel per unit.
    fn place() -> Affine2 {
        Affine2::translate(100.0, 50.0)
    }

    fn draw(shape: Shape, blend: Blend) -> DrawCmd {
        DrawCmd::Draw(Draw {
            shape,
            xf: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            color: [1.0, 0.0, 0.0, 1.0],
            blend,
        })
    }

    fn circle(r: f32) -> Shape {
        Shape::Circle { c: [0.0, 0.0], r }
    }

    fn built(cmds: Vec<DrawCmd>) -> Built {
        build(&DrawList { cmds }, &place(), SIZE, false)
    }

    #[test]
    fn consecutive_alike_commands_share_a_batch() {
        let tri = Shape::Poly {
            points: vec![[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]],
        };
        let b = built(vec![
            draw(circle(1.0), Blend::Normal),
            draw(circle(2.0), Blend::Normal),
            draw(circle(3.0), Blend::Add),
            draw(tri.clone(), Blend::Add),
            draw(tri, Blend::Add),
            DrawCmd::Fade(0.5),
            draw(circle(4.0), Blend::Add),
            DrawCmd::Clear([0.0; 4]),
        ]);
        let kinds: Vec<_> = b
            .batches
            .iter()
            .map(|b| (b.kind, b.range.clone()))
            .collect();
        assert_eq!(
            kinds,
            [
                (BatchKind::Shapes(Blend::Normal), 0..2),
                (BatchKind::Shapes(Blend::Add), 2..3),
                (BatchKind::Triangles(TriBlend::Shape(Blend::Add)), 0..6),
                (BatchKind::Triangles(TriBlend::Fade), 6..12),
                (BatchKind::Shapes(Blend::Add), 3..4),
                (BatchKind::Triangles(TriBlend::Replace), 12..18),
            ]
        );
        assert_eq!(b.prims.len(), 4);
        assert_eq!(b.vertices.len(), 18);
    }

    #[test]
    fn circle_quad_maps_to_clip_space() {
        let b = built(vec![draw(circle(10.0), Blend::Normal)]);
        let p = b.prims[0];
        assert_eq!(p.kind(), Kind::Circle as u32 as f32);
        assert_eq!(p.shape, [0.0, 0.0, 10.0, 0.0]);
        // One texel of margin for the anti-aliased edge.
        assert_eq!(p.rect, [-11.0, -11.0, 11.0, 11.0]);
        // The center of the canvas is the center of clip space; y flips.
        let m = Affine2 {
            a: f64::from(p.m0[0]),
            b: f64::from(p.m0[1]),
            tx: f64::from(p.m0[2]),
            c: f64::from(p.m1[0]),
            d: f64::from(p.m1[1]),
            ty: f64::from(p.m1[2]),
        };
        assert_eq!(m.apply([0.0, 0.0]), [0.0, 0.0]);
        let [x, y] = m.apply([100.0, 50.0]);
        assert!((x - 1.0).abs() < 1e-6 && (y + 1.0).abs() < 1e-6, "{x} {y}");
        assert_eq!(p.color, [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn hairlines_are_a_texel_wide_and_fainter() {
        let b = built(vec![draw(
            Shape::Line {
                a: [0.0, 0.0],
                b: [10.0, 0.0],
                width: 0.25,
            },
            Blend::Normal,
        )]);
        let p = b.prims[0];
        assert_eq!(p.m0[3], 0.5, "half a texel");
        assert_eq!(p.color, [0.25, 0.0, 0.0, 0.25]);
        let none = built(vec![draw(
            Shape::Ring {
                c: [0.0, 0.0],
                r: 5.0,
                width: 0.0,
            },
            Blend::Normal,
        )]);
        assert!(none.prims.is_empty());
    }

    #[test]
    fn transforms_scale_the_margin() {
        let mut cmd = draw(circle(10.0), Blend::Normal);
        if let DrawCmd::Draw(d) = &mut cmd {
            d.xf = [4.0, 0.0, 0.0, 4.0, 0.0, 0.0];
        }
        let p = built(vec![cmd]).prims[0];
        // One texel is a quarter of a local unit.
        assert_eq!(p.rect, [-10.25, -10.25, 10.25, 10.25]);
    }

    #[test]
    fn undrawable_shapes_are_skipped() {
        let mut collapsed = draw(circle(10.0), Blend::Normal);
        if let DrawCmd::Draw(d) = &mut collapsed {
            d.xf = [0.0; 6];
        }
        let mut transparent = draw(circle(10.0), Blend::Normal);
        if let DrawCmd::Draw(d) = &mut transparent {
            d.color[3] = 0.0;
        }
        let b = built(vec![
            collapsed,
            transparent,
            draw(circle(f32::INFINITY), Blend::Normal),
            draw(
                Shape::Line {
                    a: [f32::NAN, 0.0],
                    b: [1.0, 1.0],
                    width: 1.0,
                },
                Blend::Normal,
            ),
            draw(
                Shape::Poly {
                    points: vec![[0.0, 0.0], [f32::NAN, 1.0], [1.0, 0.0]],
                },
                Blend::Normal,
            ),
            draw(
                Shape::Poly {
                    points: vec![[0.0, 0.0], [1.0, 1.0]],
                },
                Blend::Normal,
            ),
            draw(
                Shape::PolyLine {
                    points: vec![[0.0, 0.0]],
                    width: 1.0,
                },
                Blend::Normal,
            ),
            DrawCmd::Fade(0.0),
        ]);
        assert_eq!(b, Built::default());
    }

    #[test]
    fn huge_coordinates_dont_panic() {
        let b = built(vec![
            draw(
                Shape::Poly {
                    points: vec![[-3e38, -3e38], [3e38, -3e38], [0.0, 3e38], [1e-38, 0.0]],
                },
                Blend::Normal,
            ),
            draw(circle(3e38), Blend::Normal),
        ]);
        assert!(b.vertices.len().is_multiple_of(3));
    }

    #[test]
    fn polylines_are_closed_line_runs() {
        let b = built(vec![draw(
            Shape::PolyLine {
                points: vec![[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]],
                width: 2.0,
            },
            Blend::Screen,
        )]);
        let shapes: Vec<_> = b.prims.iter().map(|p| p.shape).collect();
        assert_eq!(
            shapes,
            [
                [0.0, 0.0, 10.0, 0.0],
                [10.0, 0.0, 0.0, 10.0],
                [0.0, 10.0, 0.0, 0.0],
            ]
        );
        assert_eq!(b.batches.len(), 1);
    }

    #[test]
    fn polygon_fill_is_nonzero() {
        // A square traced twice the same way: still one square, so the
        // triangles cover its area once.
        let sq = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let mut points = sq.to_vec();
        points.extend(sq);
        let tris = tessellate(&points).unwrap();
        let area: f32 = tris
            .chunks(3)
            .map(|t| {
                let [a, b, c] = [t[0], t[1], t[2]];
                ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
            })
            .sum();
        assert!((area - 100.0).abs() < 1e-3, "{area}");
    }

    #[test]
    fn clear_and_fade_colors() {
        let b = build(
            &DrawList {
                cmds: vec![DrawCmd::Clear([1.0, 1.0, 1.0, 0.5]), DrawCmd::Fade(0.25)],
            },
            &place(),
            SIZE,
            true,
        );
        assert_eq!(b.vertices[0].color, [0.5, 0.5, 0.5, 0.5]);
        assert_eq!(b.vertices[6].color, [0.0, 0.0, 0.0, 0.25]);
    }
}
