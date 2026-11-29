//! What draws into a layer texture: layer content and effects.
//!
//! The compositor clears a layer texture, lets the layer's [`LayerContent`]
//! draw into it, runs its [`Effect`] stack, and composites the result. Layer
//! textures hold premultiplied values, linear if linear blending is on (see
//! [`crate::color::prepare`]).

use wgpu::util::DeviceExt;

use crate::color;
use crate::filter::gpu::FilterPipelines;
use crate::geometry::LayerSpace;
use crate::image_layer::ImagePipeline;
use crate::text_layer::TextPipeline;
use crate::vector::VectorPipeline;

/// Layer textures: RGBA16F, premultiplied alpha.
pub const LAYER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// What content and effects get to draw with.
pub struct DrawContext<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    /// Whether layer textures hold linear values (see [`color::prepare`]).
    pub linear_blending: bool,
    pub fill: &'a FillPipeline,
    pub image: &'a ImagePipeline,
    pub text: &'a TextPipeline,
    pub vector: &'a VectorPipeline,
    pub filters: &'a FilterPipelines,
}

/// A layer texture to draw into, already cleared to transparent.
pub struct LayerTarget<'a> {
    pub view: &'a wgpu::TextureView,
    pub space: LayerSpace,
    /// The canvas size in render pixels.
    pub canvas: [u32; 2],
    /// Render pixels per unit.
    pub unit: f64,
}

impl LayerTarget<'_> {
    /// The texel position of a point in units (origin at the canvas center).
    pub fn texel_from_units(&self, x: f64, y: f64) -> [f64; 2] {
        self.space.texel_from_units(self.canvas, self.unit, x, y)
    }

    /// Texel position → normalized device coordinates for this target.
    pub fn ndc_from_texel(&self, [x, y]: [f64; 2]) -> [f32; 2] {
        let [w, h] = self.space.size.map(f64::from);
        [(x / w * 2.0 - 1.0) as f32, (1.0 - y / h * 2.0) as f32]
    }
}

/// A layer type's drawing code.
pub trait LayerContent {
    /// Records the commands that draw this frame's content into `target`.
    fn draw(&mut self, ctx: &DrawContext, encoder: &mut wgpu::CommandEncoder, target: &LayerTarget);
}

/// One filter: in a layer's effect stack (the chain of `"layer"` filter
/// layers above it), or on the accumulator (a `"below"` filter). Each
/// effect reads `src` and writes every pixel of `dst`, which is the same
/// size.
pub trait Effect {
    fn apply(
        &mut self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::TextureView,
        dst: &LayerTarget,
    );
}

/// An axis-aligned rectangle in units, with an sRGB, straight-alpha color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FillRect {
    /// Top-left corner, in units from the canvas center.
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub color: [f32; 4],
}

/// Content that fills rectangles with solid colors, drawn in order with
/// normal blending. Used for backgrounds and by the compositor's tests.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fill {
    pub rects: Vec<FillRect>,
}

impl LayerContent for Fill {
    fn draw(
        &mut self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        target: &LayerTarget,
    ) {
        let mut vertices = Vec::with_capacity(self.rects.len() * 6);
        for r in &self.rects {
            let color = color::prepare(r.color, ctx.linear_blending);
            let tl = target.ndc_from_texel(target.texel_from_units(r.x, r.y));
            let br = target.ndc_from_texel(target.texel_from_units(r.x + r.w, r.y + r.h));
            let (tr, bl) = ([br[0], tl[1]], [tl[0], br[1]]);
            for pos in [tl, bl, br, tl, br, tr] {
                vertices.push(FillVertex { pos, color });
            }
        }
        ctx.fill.draw(ctx.device, encoder, target.view, &vertices);
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FillVertex {
    /// Normalized device coordinates.
    pub pos: [f32; 2],
    /// Premultiplied, as written to the layer texture.
    pub color: [f32; 4],
}

/// Draws solid, premultiplied triangles into a layer texture.
pub struct FillPipeline {
    pipeline: wgpu::RenderPipeline,
}

impl FillPipeline {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/fill.wgsl"));
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fill"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fill"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<FillVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4],
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: LAYER_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline }
    }

    /// Draws `vertices` (a triangle list) over what `view` already holds.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        vertices: &[FillVertex],
    ) {
        if vertices.is_empty() {
            return;
        }
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fill vertices"),
            contents: bytemuck::cast_slice(vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("fill"),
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
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(0..vertices.len() as u32, 0..1);
    }
}
