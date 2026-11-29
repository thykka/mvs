//! The blur filter (`features/filter-layers.md` → Built-in filters), a
//! native filter: a Gaussian of `radius` units, planned by [`blur_plan`] as
//! the `blur_extend` backdrop is. The input is halved until the plan's
//! downscale, blurred in two directions with the `edge` mode, then scaled
//! back up and mixed with the input as a shader filter's result is.

use mvs_core::project::BlendMode;
use wgpu::util::DeviceExt;

use super::edge::Edge;
use super::gpu::BLEND;
use crate::compositor::{
    blend_index, fullscreen_pass, fullscreen_pipeline, texture, texture_entry, uniform_entry,
};
use crate::content::{DrawContext, LAYER_FORMAT, LayerTarget};
use crate::fit::{BlurPlan, blur_plan};

const PASSES: &str = include_str!("blur.wgsl");

/// The blur's passes, by the function `fs_main` calls.
const ENTRIES: [&str; 3] = ["down", "blur", "up"];

/// The whole WGSL module for one pass: `"down"`, `"blur"` or `"up"`.
pub fn shader_source(entry: &str) -> String {
    format!(
        "{PASSES}\n{BLEND}\n@fragment\nfn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {{\n    return {entry}(pos);\n}}\n"
    )
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct PassUniform {
    dir: [i32; 2],
    radius: i32,
    sigma: f32,
    edge: u32,
    amount: f32,
    blend: u32,
    _pad: u32,
    scale: [f32; 2],
    _pad2: [f32; 2],
}

/// The blur's pipelines, compiled with the other filters'.
pub struct BlurPipelines {
    layout: wgpu::BindGroupLayout,
    /// In [`ENTRIES`] order.
    pipelines: [wgpu::RenderPipeline; 3],
    sampler: wgpu::Sampler,
}

impl BlurPipelines {
    pub fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blur filter"),
            entries: &[
                uniform_entry(0),
                texture_entry(1),
                texture_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipelines = ENTRIES.map(|entry| {
            let label = format!("blur filter {entry}");
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(&label),
                source: wgpu::ShaderSource::Wgsl(shader_source(entry).into()),
            });
            fullscreen_pipeline(device, &label, &shader, &layout, LAYER_FORMAT)
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("blur filter"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            layout,
            pipelines,
            sampler,
        }
    }

    /// One pass from `src` (and `input`, for up) into `dst`.
    #[allow(clippy::too_many_arguments)]
    fn pass(
        &self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        entry: usize,
        uniform: PassUniform,
        src: &wgpu::TextureView,
        input: &wgpu::TextureView,
        dst: &wgpu::TextureView,
    ) {
        let buffer = ctx
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("blur filter pass"),
                contents: bytemuck::bytes_of(&uniform),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bind_group = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blur filter"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(src),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(input),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        fullscreen_pass(
            encoder,
            ENTRIES[entry],
            dst,
            &self.pipelines[entry],
            &bind_group,
        );
    }
}

/// The work textures' sizes for an input of `size` pixels: one per
/// halving, the last being the size the Gaussian runs at. Empty when the
/// plan doesn't downscale.
pub fn halvings(plan: &BlurPlan, size: [u32; 2]) -> Vec<[u32; 2]> {
    let mut sizes = Vec::new();
    let mut s = size;
    let mut d = 1;
    while d < plan.downscale {
        s = s.map(|v| v.div_ceil(2).max(1));
        sizes.push(s);
        d *= 2;
    }
    sizes
}

/// The blur's resolved params, at one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blur {
    /// Units: the Gaussian's standard deviation.
    pub radius: f64,
    pub edge: Edge,
}

impl Blur {
    /// Blurs `src` into `dst`, mixed with `src` by `amount` and `blend`.
    pub fn apply(
        &self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::TextureView,
        dst: &LayerTarget,
        amount: f64,
        blend: BlendMode,
    ) {
        let pipes = &ctx.filters.blur;
        let size = dst.space.size;
        let plan = blur_plan(self.radius * dst.unit);
        let mut work = src.clone();
        let mut work_size = size;
        if plan.radius > 0 {
            for s in halvings(&plan, size) {
                let next = texture(ctx.device, "blur filter down", s, LAYER_FORMAT);
                pipes.pass(ctx, encoder, 0, PassUniform::default(), &work, src, &next);
                work = next;
                work_size = s;
            }
            for dir in [[1, 0], [0, 1]] {
                let next = texture(ctx.device, "blur filter", work_size, LAYER_FORMAT);
                let uniform = PassUniform {
                    dir,
                    radius: plan.radius as i32,
                    sigma: plan.sigma as f32,
                    edge: self.edge as u32,
                    ..PassUniform::default()
                };
                pipes.pass(ctx, encoder, 1, uniform, &work, src, &next);
                work = next;
            }
        }
        // A work texel covers `downscale` input pixels, from the top left,
        // so the last can reach past the input's edge.
        let d = if plan.radius > 0 { plan.downscale } else { 1 };
        let uniform = PassUniform {
            amount: amount.clamp(0.0, 1.0) as f32,
            blend: blend_index(blend),
            scale: work_size.map(|v| 1.0 / (v * d) as f32),
            ..PassUniform::default()
        };
        pipes.pass(ctx, encoder, 2, uniform, &work, src, dst.view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halvings_reach_the_plans_work_size() {
        for (sigma, size) in [(3.0, [64, 36]), (40.0, [1920, 1080]), (400.0, [1081, 7])] {
            let plan = blur_plan(sigma);
            let sizes = halvings(&plan, size);
            assert_eq!(1 << sizes.len(), plan.downscale);
            assert_eq!(sizes.last().copied().unwrap_or(size), plan.work_size(size));
        }
    }

    #[test]
    fn edge_modes_are_the_shaders_indices() {
        for (i, name) in Edge::NAMES.iter().enumerate() {
            let edge = Edge::from_index(i as f64).unwrap();
            assert_eq!(edge as u32, i as u32);
            assert_eq!(format!("{edge:?}").to_lowercase(), *name);
        }
    }
}
