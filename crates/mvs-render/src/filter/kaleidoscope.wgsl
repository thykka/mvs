/* mvs-filter
id = "kaleidoscope"
name = "Kaleidoscope"

[[params]]
name = "segments"
type = "integer"
min = 1
max = 32
default = 6

[[params]]
name = "angle"
type = "number"
unit = "degrees"
default = 0.0

[[params]]
name = "center_x"
type = "number"
unit = "units"
default = 0.0

[[params]]
name = "center_y"
type = "number"
unit = "units"
default = 0.0

[[params]]
name = "zoom"
type = "number"
min = 0.1
max = 10.0
default = 1.0

[[params]]
name = "edge"
type = "choice"
choices = ["transparent", "clamp", "mirror", "repeat"]
default = "mirror"
*/

// Wedges around the center, each mirrored about its middle. The CPU
// reference in `kaleidoscope.rs` follows the same steps; keep them in step.
fn filter_pixel(uv: vec2f) -> vec4f {
    let center = vec2f(params.center_x, params.center_y);
    let q = uv_to_units(uv) - center;
    let w = TAU / f32(max(params.segments, 1));
    // Clockwise from up, as y is down.
    let theta = atan2(q.x, -q.y);
    let folded = 0.5 * w - abs(theta - w * floor(theta / w) - 0.5 * w);
    let phi = folded + radians(params.angle);
    let r = length(q) / params.zoom;
    let p = center + r * vec2f(sin(phi), -cos(phi));
    return sample_edge(units_to_uv(p), params.edge);
}
