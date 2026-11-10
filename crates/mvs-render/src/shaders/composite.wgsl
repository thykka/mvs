// Composites one layer texture onto the accumulator (`features/compositor.md`).
// Reads the accumulator `dst`, writes `dst ⊕ layer` into the other
// accumulator. Everything is premultiplied alpha.

struct Params {
    // Canvas pixel → layer texel: x' = m0.x·x + m0.y·y + m0.z, y' likewise with m1.
    m0: vec4<f32>,
    m1: vec4<f32>,
    layer_size: vec2<f32>,
    // Output pixels per layer texel along the layer's x and y axes, for edge
    // antialiasing.
    edge_scale: vec2<f32>,
    // Opacity × fade.
    alpha: f32,
    // 0 normal, 1 add, 2 screen, 3 multiply, 4 difference.
    mode: u32,
    _pad0: u32,
    _pad1: u32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var dst_tex: texture_2d<f32>;
@group(0) @binding(2) var layer_tex: texture_2d<f32>;
@group(0) @binding(3) var layer_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // One triangle that covers the whole target.
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

fn blend(s: vec4<f32>, d: vec4<f32>, mode: u32) -> vec4<f32> {
    let a = s.a + d.a * (1.0 - s.a);
    var rgb: vec3<f32>;
    switch mode {
        case 1u: { rgb = s.rgb + d.rgb; }
        case 2u: { rgb = s.rgb + d.rgb - s.rgb * d.rgb; }
        case 3u: { rgb = s.rgb * d.rgb + s.rgb * (1.0 - d.a) + d.rgb * (1.0 - s.a); }
        case 4u: { rgb = s.rgb + d.rgb - 2.0 * min(s.rgb * d.a, d.rgb * s.a); }
        default: { rgb = s.rgb + d.rgb * (1.0 - s.a); }
    }
    return vec4<f32>(rgb, a);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let d = textureLoad(dst_tex, vec2<i32>(pos.xy), 0);
    let t = vec2<f32>(
        dot(params.m0.xy, pos.xy) + params.m0.z,
        dot(params.m1.xy, pos.xy) + params.m1.z,
    );
    // Distance to the layer texture's edge, in output pixels: 0.5 at the
    // center of a pixel on the edge gives full coverage.
    let edge_x = min(t.x, params.layer_size.x - t.x) * params.edge_scale.x;
    let edge_y = min(t.y, params.layer_size.y - t.y) * params.edge_scale.y;
    let coverage = clamp(min(edge_x, edge_y) + 0.5, 0.0, 1.0);
    if coverage <= 0.0 {
        return d;
    }
    let s = textureSampleLevel(layer_tex, layer_sampler, t / params.layer_size, 0.0)
        * (params.alpha * coverage);
    return blend(s, d, params.mode);
}
