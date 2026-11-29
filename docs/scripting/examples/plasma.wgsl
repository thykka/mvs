/* mvs-filter
name = "Plasma"

[[params]]
name = "speed"
type = "number"
min = 0.0
max = 10.0
default = 1.0

# The size of one wave.
[[params]]
name = "scale"
type = "number"
unit = "units"
min = 1.0
max = 5000.0
default = 160.0

[[params]]
name = "color_a"
type = "color"
default = "#ff3366"

[[params]]
name = "color_b"
type = "color"
default = "#2244ff"

# How much the bass brightens it.
[[params]]
name = "pulse"
type = "number"
min = 0.0
max = 2.0
default = 0.5
*/

// A shader layer: draws a moving plasma from nothing (its input is
// transparent). Add it with Add… → Shader…; the layer's transform,
// opacity, blend and fades apply as for any layer.

fn pixel(uv: vec2f) -> vec4f {
    // Units from the canvas center, so the waves keep their size at every
    // output size and preview scale.
    let p = uv_to_units(uv) / params.scale;
    let time = t * params.speed;
    let v = sin(p.x + time)
        + sin(p.y * 1.3 - time * 0.7)
        + sin((p.x + p.y) * 0.7 + time * 1.1)
        + sin(length(p) * 1.5 - time * 1.3);
    // v is −4…4: 0…1 between the two colors.
    let k = v * 0.125 + 0.5;
    let color = mix(params.color_a.rgb, params.color_b.rgb, k);
    return vec4f(color * (1.0 + params.pulse * audio.bass), 1.0);
}
