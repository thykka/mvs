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

// A distance and the direction it changes fastest in (up to sign), in local
// coordinates.
struct Dist {
    d: f32,
    dir: vec2<f32>,
}

// `v` as a unit vector, or any unit vector when `v` is zero (where the
// direction doesn't matter: deep inside a shape).
fn unit(v: vec2<f32>) -> vec2<f32> {
    let l = length(v);
    if (l > 0.0) { return v / l; }
    return vec2<f32>(1.0, 0.0);
}

fn box_distance(p: vec2<f32>, lo: vec2<f32>, hi: vec2<f32>) -> Dist {
    let w = p - (lo + hi) * 0.5;
    let q = abs(w) - (hi - lo) * 0.5;
    let outside = max(q, vec2<f32>(0.0));
    if (outside.x > 0.0 || outside.y > 0.0) {
        return Dist(length(outside), outside * sign(w) / length(outside));
    }
    // Inside: the nearest edge's axis.
    if (q.x > q.y) { return Dist(q.x, vec2<f32>(1.0, 0.0)); }
    return Dist(q.y, vec2<f32>(0.0, 1.0));
}

@fragment
fn fs_main(v: VertexOut) -> @location(0) vec4<f32> {
    let p = v.local;
    let s = v.shape;
    let half_width = v.extra.x;
    let kind = u32(v.extra.y + 0.5);
    // Local units per pixel, exact everywhere because the map is affine.
    let px = dpdx(p);
    let py = dpdy(p);
    var r: Dist;
    switch kind {
        // Filled circle: center, radius.
        case 0u: { r = Dist(length(p - s.xy) - s.z, unit(p - s.xy)); }
        // Ring: center, radius; the stroke is centered on the radius.
        case 1u: { r = Dist(abs(length(p - s.xy) - s.z) - half_width, unit(p - s.xy)); }
        // Line with round caps: from s.xy to s.zw.
        case 2u: {
            let pa = p - s.xy;
            let ba = s.zw - s.xy;
            let len2 = dot(ba, ba);
            var h = 0.0;
            if (len2 > 0.0) { h = clamp(dot(pa, ba) / len2, 0.0, 1.0); }
            let off = pa - ba * h;
            var dir = unit(off);
            // On the segment itself, across it.
            if (dot(off, off) == 0.0 && len2 > 0.0) { dir = unit(vec2<f32>(-ba.y, ba.x)); }
            r = Dist(length(off) - half_width, dir);
        }
        // Filled rectangle: min, max.
        case 3u: { r = box_distance(p, s.xy, s.zw); }
        // Rectangle outline, centered on the edges.
        default: {
            let b = box_distance(p, s.xy, s.zw);
            r = Dist(abs(b.d) - half_width, b.dir);
        }
    }
    // How fast the distance changes per pixel, from the shape's own gradient
    // and the exact map, so the edge is one pixel wide at any transform. The
    // GPU's dpdx(distance) would mix the 2×2 pixels it's computed over, which
    // breaks wherever the gradient turns: thin shapes and inner corners.
    let per_pixel = max(length(vec2<f32>(dot(r.dir, px), dot(r.dir, py))), 1e-6);
    let coverage = clamp(0.5 - r.d / per_pixel, 0.0, 1.0);
    return v.color * coverage;
}

// Images (`vector::ImagePrim`): a textured quad in the image's local
// coordinates, anti-aliased at its edges with the same coverage as shapes.

@group(0) @binding(0) var image_texture: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;

struct ImagePrim {
    // [a, b, tx, 0]
    @location(0) m0: vec4<f32>,
    // [c, d, ty, 0]
    @location(1) m1: vec4<f32>,
    // The quad in local coordinates, with the margin: x0, y0, x1, y1.
    @location(2) rect: vec4<f32>,
    // Where the image's corners go: x0, y0, x1, y1 (flipped when x1 < x0).
    @location(3) dst: vec4<f32>,
    // The part of the texture shown: u0, v0, u1, v1.
    @location(4) uv: vec4<f32>,
}

struct ImageOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) dst: vec4<f32>,
    @location(2) @interpolate(flat) uv: vec4<f32>,
}

@vertex
fn vs_image(@builtin(vertex_index) vi: u32, p: ImagePrim) -> ImageOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let local = mix(p.rect.xy, p.rect.zw, corners[vi]);
    var out: ImageOut;
    out.pos = vec4<f32>(
        p.m0.x * local.x + p.m0.y * local.y + p.m0.z,
        p.m1.x * local.x + p.m1.y * local.y + p.m1.z,
        0.0,
        1.0,
    );
    out.local = local;
    out.dst = p.dst;
    out.uv = p.uv;
    return out;
}

@fragment
fn fs_image(v: ImageOut) -> @location(0) vec4<f32> {
    let p = v.local;
    // The margin repeats the edge texels; coverage fades them out.
    let t = clamp((p - v.dst.xy) / (v.dst.zw - v.dst.xy), vec2<f32>(0.0), vec2<f32>(1.0));
    // Straight alpha, sRGB-decoded or not by the view (as image layers).
    let c = textureSample(image_texture, image_sampler, mix(v.uv.xy, v.uv.zw, t));
    let r = box_distance(p, min(v.dst.xy, v.dst.zw), max(v.dst.xy, v.dst.zw));
    let per_pixel = max(length(vec2<f32>(dot(r.dir, dpdx(p)), dot(r.dir, dpdy(p)))), 1e-6);
    let coverage = clamp(0.5 - r.d / per_pixel, 0.0, 1.0);
    return vec4<f32>(c.rgb * c.a, c.a) * coverage;
}

// Glyphs (`glyphs::GlyphPrim`): textured quads from the glyph atlas, whose
// red channel is coverage, colored with the pen's premultiplied color. The
// atlas leaves a clear texel around each glyph, so smooth sampling fades out
// at the quad's edge.

struct GlyphPrim {
    // [a, b, tx, 0]
    @location(0) m0: vec4<f32>,
    // [c, d, ty, 0]
    @location(1) m1: vec4<f32>,
    // The quad in local coordinates: x0, y0, x1, y1.
    @location(2) rect: vec4<f32>,
    // The part of the atlas shown: u0, v0, u1, v1.
    @location(3) uv: vec4<f32>,
    // Premultiplied.
    @location(4) color: vec4<f32>,
}

struct GlyphOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
}

@vertex
fn vs_glyph(@builtin(vertex_index) vi: u32, p: GlyphPrim) -> GlyphOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let k = corners[vi];
    let local = mix(p.rect.xy, p.rect.zw, k);
    var out: GlyphOut;
    out.pos = vec4<f32>(
        p.m0.x * local.x + p.m0.y * local.y + p.m0.z,
        p.m1.x * local.x + p.m1.y * local.y + p.m1.z,
        0.0,
        1.0,
    );
    out.uv = mix(p.uv.xy, p.uv.zw, k);
    out.color = p.color;
    return out;
}

@fragment
fn fs_glyph(v: GlyphOut) -> @location(0) vec4<f32> {
    return v.color * textureSample(image_texture, image_sampler, v.uv).r;
}
