// Vector-mode shapes as instanced quads with signed-distance anti-aliasing
// (`vector::Prim`). Each instance is a quad in the shape's own coordinates,
// mapped to clip space by an affine matrix; the fragment shader measures the
// distance to the shape there and turns it into coverage, one pixel wide.

struct Prim {
    // [a, b, tx, half_width]
    @location(0) m0: vec4<f32>,
    // [c, d, ty, kind]
    @location(1) m1: vec4<f32>,
    // The quad in local coordinates: x0, y0, x1, y1.
    @location(2) rect: vec4<f32>,
    // Shape parameters (see `vector::Kind`).
    @location(3) shape: vec4<f32>,
    // Premultiplied.
    @location(4) color: vec4<f32>,
}

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) shape: vec4<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
    @location(3) @interpolate(flat) extra: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, p: Prim) -> VertexOut {
    // Two triangles: corners 0, 1, 2 and 0, 2, 3 of the quad.
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let k = corners[vi];
    let local = mix(p.rect.xy, p.rect.zw, k);
    let clip = vec2<f32>(
        p.m0.x * local.x + p.m0.y * local.y + p.m0.z,
        p.m1.x * local.x + p.m1.y * local.y + p.m1.z,
    );
    var out: VertexOut;
    out.pos = vec4<f32>(clip, 0.0, 1.0);
    out.local = local;
    out.shape = p.shape;
    out.color = p.color;
    out.extra = vec2<f32>(p.m0.w, p.m1.w);
    return out;
}

fn box_distance(p: vec2<f32>, lo: vec2<f32>, hi: vec2<f32>) -> f32 {
    let c = (lo + hi) * 0.5;
    let q = abs(p - c) - (hi - lo) * 0.5;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0);
}

@fragment
fn fs_main(v: VertexOut) -> @location(0) vec4<f32> {
    let p = v.local;
    let s = v.shape;
    let half_width = v.extra.x;
    let kind = u32(v.extra.y + 0.5);
    var d: f32;
    switch kind {
        // Filled circle: center, radius.
        case 0u: { d = length(p - s.xy) - s.z; }
        // Ring: center, radius; the stroke is centered on the radius.
        case 1u: { d = abs(length(p - s.xy) - s.z) - half_width; }
        // Line with round caps: from s.xy to s.zw.
        case 2u: {
            let pa = p - s.xy;
            let ba = s.zw - s.xy;
            let len2 = dot(ba, ba);
            var h = 0.0;
            if (len2 > 0.0) { h = clamp(dot(pa, ba) / len2, 0.0, 1.0); }
            d = length(pa - ba * h) - half_width;
        }
        // Filled rectangle: min, max.
        case 3u: { d = box_distance(p, s.xy, s.zw); }
        // Rectangle outline, centered on the edges.
        default: { d = abs(box_distance(p, s.xy, s.zw)) - half_width; }
    }
    // The distance's change per pixel, so the edge is one pixel wide at any
    // transform.
    let per_pixel = max(length(vec2<f32>(dpdx(d), dpdy(d))), 1e-6);
    let coverage = clamp(0.5 - d / per_pixel, 0.0, 1.0);
    return v.color * coverage;
}
