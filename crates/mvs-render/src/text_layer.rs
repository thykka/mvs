//! The text layer on the GPU: [`TextRenderer`] rasterizes text layers'
//! content (`text`) and keeps the masks as textures between frames, and
//! [`Text`] is the [`LayerContent`] that colors one and places it by its
//! anchor and offset.

use std::collections::BTreeMap;
use std::sync::Arc;

use mvs_core::project::{FontRef, TextAnchor, TextContent};
use wgpu::util::DeviceExt;

use crate::color;
use crate::compositor::{texture_entry, uniform_entry};
use crate::content::{DrawContext, LAYER_FORMAT, LayerContent, LayerTarget};
use crate::text::{Fonts, TextMask, rasterize};

/// A rasterized text block on the GPU.
pub struct TextTexture {
    view: wgpu::TextureView,
    size: [u32; 2],
    /// See [`TextMask::origin`].
    origin: [i32; 2],
    /// See [`TextMask::block`].
    block: [f64; 2],
}

impl TextTexture {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, mask: &TextMask) -> Self {
        let [w, h] = mask.size;
        let texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("text mask"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&mask.pixels),
        );
        Self {
            view: texture.create_view(&Default::default()),
            size: mask.size,
            origin: mask.origin,
            block: mask.block,
        }
    }
}

/// Rasterized text layers by what they look like, plus the fonts. One per
/// preview or export: export starts a fresh one.
#[derive(Default)]
pub struct TextRenderer {
    fonts: Fonts,
    /// By [`raster_key`]; the flag marks entries used this frame. `None`
    /// caches "nothing to draw".
    cache: BTreeMap<String, (bool, Option<Arc<TextTexture>>)>,
}

/// What a text mask depends on: the content without its placement and
/// colors, the pixel scale and the size limit.
fn raster_key(content: &TextContent, unit: f64, max_size: u32) -> String {
    let shape = TextContent {
        anchor: TextAnchor::Center,
        offset_x: 0.0,
        offset_y: 0.0,
        color: String::new(),
        outline: mvs_core::project::Outline {
            color: String::new(),
            ..content.outline.clone()
        },
        shadow: mvs_core::project::Shadow {
            color: String::new(),
            ..content.shadow.clone()
        },
        ..content.clone()
    };
    let json = serde_json::to_string(&shape).unwrap_or_default();
    format!("{:016x} {max_size} {json}", unit.to_bits())
}

impl TextRenderer {
    pub fn begin_frame(&mut self) {
        for (used, _) in self.cache.values_mut() {
            *used = false;
        }
    }

    /// Drops masks no layer used this frame, and font files no layer uses.
    pub fn end_frame(&mut self, project: &mvs_core::project::Project) {
        self.cache.retain(|_, (used, _)| *used);
        let files: Vec<&str> = project
            .layers
            .iter()
            .filter_map(|l| match &l.content {
                mvs_core::project::Content::Text(TextContent {
                    font: FontRef::File(path),
                    ..
                }) => Some(path.as_str()),
                _ => None,
            })
            .collect();
        self.fonts.retain_files(|path| files.contains(&path));
    }

    /// The mask texture for `content` at `unit` pixels per unit, rasterized
    /// if it isn't cached. `font_file` gives a font file's decoded bytes by
    /// stored path; `None` (not loaded) leaves the layer out.
    pub fn texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        content: &TextContent,
        unit: f64,
        font_file: &dyn Fn(&str) -> Option<Arc<Vec<u8>>>,
    ) -> Option<Arc<TextTexture>> {
        if let FontRef::File(path) = &content.font {
            self.fonts.add_file(path, &font_file(path)?);
        }
        let max_size = device.limits().max_texture_dimension_2d;
        let key = raster_key(content, unit, max_size);
        if let Some((used, texture)) = self.cache.get_mut(&key) {
            *used = true;
            return texture.clone();
        }
        let texture = rasterize(&mut self.fonts, content, unit, max_size)
            .map(|mask| Arc::new(TextTexture::new(device, queue, &mask)));
        self.cache.insert(key, (true, texture.clone()));
        texture
    }

    /// Whether a font family is installed or bundled.
    pub fn has_family(&mut self, name: &str) -> bool {
        self.fonts.has_family(name)
    }
}

/// A text layer's content for one frame.
pub struct Text {
    pub texture: Arc<TextTexture>,
    /// sRGB, straight alpha. Transparent for a disabled outline or shadow.
    pub fill: [f32; 4],
    pub outline: [f32; 4],
    pub shadow: [f32; 4],
    pub anchor: TextAnchor,
    /// In units.
    pub offset: [f64; 2],
}

impl Text {
    /// The content of a text layer, colored as `content` says.
    pub fn new(texture: Arc<TextTexture>, content: &TextContent) -> Self {
        let parse = |c: &str| color::parse_hex(c).unwrap_or([0.0; 4]);
        let outline_on = content.outline.enabled && content.outline.width > 0.0;
        Self {
            texture,
            fill: parse(&content.color),
            outline: if outline_on {
                parse(&content.outline.color)
            } else {
                [0.0; 4]
            },
            shadow: if content.shadow.enabled {
                parse(&content.shadow.color)
            } else {
                [0.0; 4]
            },
            anchor: content.anchor,
            offset: [content.offset_x, content.offset_y],
        }
    }
}

/// The text block's top-left corner, in units from the canvas center: its
/// anchor point sits on the same point of the canvas, moved by `offset`.
pub fn block_top_left(
    canvas: [f64; 2],
    block: [f64; 2],
    anchor: TextAnchor,
    offset: [f64; 2],
) -> [f64; 2] {
    let [fx, fy] = anchor.fractions();
    [
        (fx - 0.5) * canvas[0] + offset[0] - fx * block[0],
        (fy - 0.5) * canvas[1] + offset[1] - fy * block[1],
    ]
}

impl LayerContent for Text {
    fn draw(
        &mut self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        target: &LayerTarget,
    ) {
        let t = &self.texture;
        let canvas = target.canvas.map(|v| f64::from(v) / target.unit);
        let block = t.block.map(|v| v / target.unit);
        let [x, y] = block_top_left(canvas, block, self.anchor, self.offset);
        // Whole texels, so the mask is read 1:1 and stays crisp.
        let [bx, by] = target.texel_from_units(x, y).map(f64::round);
        let x0 = bx + f64::from(t.origin[0]);
        let y0 = by + f64::from(t.origin[1]);
        let [w, h] = t.size.map(f64::from);
        let [nx0, ny0] = target.ndc_from_texel([x0, y0]);
        let [nx1, ny1] = target.ndc_from_texel([x0 + w, y0 + h]);
        let prep = |c| color::prepare(c, ctx.linear_blending);
        let params = TextParams {
            fill: prep(self.fill),
            outline: prep(self.outline),
            shadow: prep(self.shadow),
        };
        let (w, h) = (w as f32, h as f32);
        let v = |pos, texel| TextVertex { pos, texel };
        let (tl, tr) = (v([nx0, ny0], [0.0, 0.0]), v([nx1, ny0], [w, 0.0]));
        let (bl, br) = (v([nx0, ny1], [0.0, h]), v([nx1, ny1], [w, h]));
        ctx.text.draw(
            ctx.device,
            encoder,
            target.view,
            &t.view,
            &params,
            &[tl, bl, br, tl, br, tr],
        );
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct TextParams {
    fill: [f32; 4],
    outline: [f32; 4],
    shadow: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct TextVertex {
    pos: [f32; 2],
    texel: [f32; 2],
}

/// Draws colored text masks into layer textures.
pub struct TextPipeline {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

impl TextPipeline {
    pub fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("text"),
            entries: &[uniform_entry(0), texture_entry(1)],
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/text.wgsl"));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("text"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("text"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<TextVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2],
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
        Self { layout, pipeline }
    }

    fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        mask: &wgpu::TextureView,
        params: &TextParams,
        vertices: &[TextVertex; 6],
    ) {
        let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("text params"),
            contents: bytemuck::bytes_of(params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("text"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(mask),
                },
            ],
        });
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("text vertices"),
            contents: bytemuck::cast_slice(vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("text"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
        pass.set_bind_group(0, &bind_group, &[]);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(0..6, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_put_the_block_on_the_canvas_point() {
        let canvas = [1920.0, 1080.0];
        let block = [200.0, 100.0];
        let at = |anchor, offset| block_top_left(canvas, block, anchor, offset);
        assert_eq!(at(TextAnchor::Center, [0.0, 0.0]), [-100.0, -50.0]);
        assert_eq!(at(TextAnchor::TopLeft, [0.0, 0.0]), [-960.0, -540.0]);
        assert_eq!(at(TextAnchor::BottomRight, [0.0, 0.0]), [760.0, 440.0]);
        assert_eq!(at(TextAnchor::BottomLeft, [40.0, -40.0]), [-920.0, 400.0]);
        assert_eq!(at(TextAnchor::Top, [0.0, 10.0]), [-100.0, -530.0]);
    }

    #[test]
    fn raster_key_ignores_placement_and_colors() {
        let a = TextContent::default();
        let moved = TextContent {
            anchor: TextAnchor::TopLeft,
            offset_x: 12.0,
            color: "#ff0000".into(),
            ..a.clone()
        };
        assert_eq!(raster_key(&a, 1.0, 8192), raster_key(&moved, 1.0, 8192));
        let bigger = TextContent {
            size: 97.0,
            ..a.clone()
        };
        assert_ne!(raster_key(&a, 1.0, 8192), raster_key(&bigger, 1.0, 8192));
        assert_ne!(raster_key(&a, 1.0, 8192), raster_key(&a, 0.5, 8192));
    }
}
