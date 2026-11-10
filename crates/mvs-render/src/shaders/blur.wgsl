// One direction of a separable Gaussian blur (`image_layer`, the
// `blur_extend` backdrop). Premultiplied in, premultiplied out; edge pixels
// repeat past the border.

struct Params {
    dir: vec2<i32>,
    radius: i32,
    sigma: f32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var src_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let last = vec2<i32>(textureDimensions(src_tex)) - vec2<i32>(1);
    let p = vec2<i32>(pos.xy);
    let k = -0.5 / (params.sigma * params.sigma);
    var sum = vec4<f32>(0.0);
    var weight = 0.0;
    for (var d = -params.radius; d <= params.radius; d++) {
        let w = exp(f32(d * d) * k);
        let q = clamp(p + params.dir * d, vec2<i32>(0), last);
        sum += textureLoad(src_tex, q, 0) * w;
        weight += w;
    }
    return sum / weight;
}
