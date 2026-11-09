// Converts the accumulator to the RGBA8 output (`features/compositor.md`,
// step 3). The frame is composited over opaque black, which is what export
// encodes; values are clamped to [0, 1] and, with linear blending on, encoded
// to sRGB.

struct Params {
    linear_blending: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var acc_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// Must match `color::linear_to_srgb`.
fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3<f32>(0.0031308));
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let acc = textureLoad(acc_tex, vec2<i32>(pos.xy), 0);
    var rgb = clamp(acc.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    if params.linear_blending != 0u {
        rgb = linear_to_srgb(rgb);
    }
    return vec4<f32>(rgb, 1.0);
}
