/* mvs-filter
name = "Spectrum warp"

# How far the loudest band shifts its rows.
[[params]]
name = "amount"
type = "number"
unit = "units"
min = 0.0
max = 400.0
default = 40.0

# Which way the rows move: the spectrum's bass at the bottom, or at the top.
[[params]]
name = "flip"
type = "bool"
default = false

[[params]]
name = "edge"
type = "choice"
choices = ["transparent", "clamp", "mirror", "repeat"]
default = "mirror"
*/

// A filter: shifts each row of its input sideways by the spectrum at that
// height, bass at the bottom and treble at the top. Add it with
// Add… → Filter ▸ From file…, over everything below or over one layer.

fn pixel(uv: vec2f) -> vec4f {
    var height = 1.0 - uv.y;
    // A bool param is a u32: 0 or 1.
    if params.flip != 0u {
        height = uv.y;
    }
    // `spectrum(x)` is 0…1, with x from the lowest band (0) to the highest
    // (1). Units → pixels → this input's texture coordinates.
    let shift = params.amount * spectrum(height) * input.px_per_unit / input.size.x;
    return sample_edge(uv - vec2f(shift, 0.0), params.edge);
}
