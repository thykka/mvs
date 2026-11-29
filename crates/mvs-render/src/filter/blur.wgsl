// The blur filter's passes (`blur.rs`). Premultiplied in and out. The host
// appends an `fs_main` that calls one of `down`, `blur` or `up`, and
// `mvs_blend`.

struct Pass {
    // blur: the direction, (1, 0) or (0, 1), and the taps on each side.
    dir: vec2i,
    radius: i32,
    sigma: f32,
    // blur: the edge mode, as `sample_edge`'s.
    edge: u32,
    // up: the mix with the input, as a shader filter's.
    amount: f32,
    blend: u32,
    _pad: u32,
    // up: an input pixel position → texture coordinates in `src`.
    scale: vec2f,
    _pad2: vec2f,
}

@group(0) @binding(0) var<uniform> pass_: Pass;
// down and blur: what they read. up: the blurred work texture.
@group(0) @binding(1) var src: texture_2d<f32>;
// up: the filter's input.
@group(0) @binding(2) var input: texture_2d<f32>;
@group(0) @binding(3) var linear_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(uv * 2.0 - 1.0, 0.0, 1.0);
}

// Half the size: the average of a 2×2 block, its edge texels repeated past
// an odd size.
fn down(pos: vec4f) -> vec4f {
    let last = vec2i(textureDimensions(src)) - vec2i(1);
    let p = vec2i(pos.xy) * 2;
    var sum = vec4f(0.0);
    for (var y = 0; y < 2; y++) {
        for (var x = 0; x < 2; x++) {
            sum += textureLoad(src, min(p + vec2i(x, y), last), 0);
        }
    }
    return sum * 0.25;
}

// A texel index of a row of `n` → the texel read, or −1 for transparent.
// The CPU copy is `Edge::texel` in `edge.rs`.
fn blur_edge_texel(i: i32, n: i32, mode: u32) -> i32 {
    switch mode {
        case 0u: { return select(i, -1, i < 0 || i >= n); }
        case 2u: {
            let m = ((i % (2 * n)) + 2 * n) % (2 * n);
            return select(m, 2 * n - 1 - m, m >= n);
        }
        case 3u: { return ((i % n) + n) % n; }
        default: { return clamp(i, 0, n - 1); }
    }
}

// One direction of the separable Gaussian. Transparent taps count with
// their weight, so the picture fades out toward its edge.
fn blur(pos: vec4f) -> vec4f {
    let n = vec2i(textureDimensions(src));
    let p = vec2i(pos.xy);
    let k = -0.5 / (pass_.sigma * pass_.sigma);
    var sum = vec4f(0.0);
    var weight = 0.0;
    for (var d = -pass_.radius; d <= pass_.radius; d++) {
        let w = exp(f32(d * d) * k);
        let q = p + pass_.dir * d;
        let x = blur_edge_texel(q.x, n.x, pass_.edge);
        let y = blur_edge_texel(q.y, n.y, pass_.edge);
        if x >= 0 && y >= 0 {
            sum += textureLoad(src, vec2i(x, y), 0) * w;
        }
        weight += w;
    }
    return sum / weight;
}

// The blurred picture, scaled back up, mixed with the input.
fn up(pos: vec4f) -> vec4f {
    let d = textureLoad(input, vec2i(pos.xy), 0);
    let s = textureSampleLevel(src, linear_sampler, pos.xy * pass_.scale, 0.0);
    return mix(d, mvs_blend(s, d, pass_.blend), pass_.amount);
}
