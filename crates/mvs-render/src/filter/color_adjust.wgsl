/* mvs-filter
id = "color_adjust"
name = "Color adjust"

[[params]]
name = "exposure"
type = "number"
min = -5.0
max = 5.0
default = 0.0

[[params]]
name = "contrast"
type = "number"
min = 0.0
max = 3.0
default = 1.0

[[params]]
name = "saturation"
type = "number"
min = 0.0
max = 3.0
default = 1.0

[[params]]
name = "hue"
type = "number"
unit = "degrees"
min = -180.0
max = 180.0
default = 0.0

[[params]]
name = "gamma"
type = "number"
min = 0.2
max = 5.0
default = 1.0

[[params]]
name = "tint"
type = "color"
default = "#ffffff"

[[params]]
name = "tint_amount"
type = "number"
min = 0.0
max = 1.0
default = 0.0
*/

// Exposure, contrast, saturation and hue, tint, then gamma. The CPU
// reference in `color_adjust.rs` follows the same steps; keep them in step.
fn filter_pixel(uv: vec2f) -> vec4f {
    let input = sample_input(uv);
    var c = input.rgb * exp2(params.exposure);
    // Contrast around mid-grey: 0.18 in linear light, 0.5 in sRGB numbers.
    let pivot = select(0.5, 0.18, frame.linear == 1u);
    c = max((c - pivot) * params.contrast + pivot, vec3f(0.0));
    if params.saturation != 1.0 || params.hue != 0.0 {
        let lab = linear_to_oklab(to_linear(c));
        let angle = radians(params.hue);
        let ab = vec2f(
            lab.y * cos(angle) - lab.z * sin(angle),
            lab.y * sin(angle) + lab.z * cos(angle),
        ) * params.saturation;
        c = max(from_linear(oklab_to_linear(vec3f(lab.x, ab))), vec3f(0.0));
    }
    c = mix(c, c * params.tint.rgb, params.tint_amount);
    c = pow(c, vec3f(1.0 / params.gamma));
    return vec4f(c, input.a);
}
