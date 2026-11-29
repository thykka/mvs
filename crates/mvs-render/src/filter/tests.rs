use super::*;

const HEAD: &str = "/* mvs-filter\nid = \"t\"\nname = \"T\"\n";
const BODY: &str = "*/\nfn pixel(uv: vec2f) -> vec4f { return sample_input(uv); }\n";

fn with_params(params: &str) -> Result<FilterDef, String> {
    parse(&format!("{HEAD}{params}{BODY}"))
}

#[test]
fn builtins_parse_with_defaults_in_range() {
    let defs = builtins();
    assert!(!defs.is_empty());
    for def in defs {
        assert_eq!(def.params.len(), def.units.len());
        for p in &def.params {
            if let ParamKind::Number {
                default, min, max, ..
            } = p.kind
            {
                assert!((min..=max).contains(&default), "{} {}", def.id, p.name);
            }
        }
        assert_eq!(find(&def.id), Some(def));
    }
    assert!(find("no_such_filter").is_none());
}

#[test]
fn color_adjust_declares_the_spec_params() {
    let def = find("color_adjust").unwrap();
    let names: Vec<_> = def.params.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "exposure",
            "contrast",
            "saturation",
            "hue",
            "gamma",
            "tint",
            "tint_amount"
        ]
    );
    assert_eq!(def.units[3], Unit::Degrees);
}

#[test]
fn kaleidoscope_declares_the_spec_params() {
    let def = find("kaleidoscope").unwrap();
    let names: Vec<_> = def.params.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        ["segments", "angle", "center_x", "center_y", "zoom", "edge"]
    );
    assert_eq!(
        def.units,
        [
            Unit::None,
            Unit::Degrees,
            Unit::Units,
            Unit::Units,
            Unit::None,
            Unit::None
        ]
    );
}

/// The shader gets a choice as its index, so every built-in's `edge`
/// choice lists the modes in `sample_edge`'s order.
#[test]
fn edge_choices_follow_the_prelude_order() {
    let mut seen = 0;
    for def in builtins() {
        for p in def.params.iter().filter(|p| p.name == "edge") {
            let ParamKind::Choice { choices, .. } = &p.kind else {
                panic!("{}: edge is a choice", def.id);
            };
            assert_eq!(choices, &edge::Edge::NAMES, "{}", def.id);
            seen += 1;
        }
    }
    assert!(seen > 0);
}

#[test]
fn every_param_type_parses() {
    let def = with_params(
        r##"
[[params]]
name = "radius"
type = "number"
unit = "units"
min = 0
max = 500.0
default = 20

[[params]]
name = "count"
type = "integer"
min = 1
max = 32
default = 6

[[params]]
name = "on"
type = "bool"
default = true

[[params]]
name = "tint"
type = "color"
default = "#ff8000"

[[params]]
name = "edge"
type = "choice"
choices = ["clamp", "mirror"]
default = "mirror"
"##,
    )
    .unwrap();
    assert_eq!(def.id, "t");
    assert_eq!(
        def.units,
        [Unit::Units, Unit::None, Unit::None, Unit::None, Unit::None]
    );
    assert!(matches!(
        def.params[1].kind,
        ParamKind::Number {
            integer: true,
            default: 6.0,
            ..
        }
    ));
    assert!(def.shader.contains("fn pixel("));
}

#[test]
fn manifest_errors() {
    let cases = [
        ("bogus = 1\n", "unknown manifest key"),
        (
            "[[params]]\nname = \"a\"\ntype = \"number\"\n",
            "needs a default",
        ),
        (
            "[[params]]\nname = \"a\"\ntype = \"number\"\ndefault = \"x\"\n",
            "must be a number",
        ),
        (
            "[[params]]\nname = \"a\"\ntype = \"number\"\nmax = 1\ndefault = 2\n",
            "outside",
        ),
        (
            "[[params]]\nname = \"a\"\ntype = \"number\"\nstep = 0\ndefault = 0\n",
            "step must be above 0",
        ),
        (
            "[[params]]\nname = \"a\"\ntype = \"integer\"\nstep = 0.5\ndefault = 0\n",
            "step is a whole number",
        ),
        (
            "[[params]]\nname = \"a\"\ntype = \"bool\"\nstep = 1\ndefault = true\n",
            "unknown key \"step\"",
        ),
        (
            "[[params]]\nname = \"a\"\ntype = \"vec2\"\ndefault = 0\n",
            "unknown type",
        ),
        (
            "[[params]]\nname = \"a\"\ntype = \"integer\"\ndefault = 0.5\n",
            "whole numbers",
        ),
        (
            "[[params]]\nname = \"a\"\ntype = \"choice\"\nchoices = [\"x\"]\ndefault = \"y\"\n",
            "isn't one of the choices",
        ),
        (
            "[[params]]\nname = \"a\"\ntype = \"color\"\ndefault = \"red\"\n",
            "#rrggbb",
        ),
        (
            "[[params]]\nname = \"a b\"\ntype = \"bool\"\ndefault = true\n",
            "identifier",
        ),
        (
            "[[params]]\nname = \"a\"\ntype = \"bool\"\ndefault = true\n[[params]]\nname = \"a\"\ntype = \"bool\"\ndefault = true\n",
            "declared twice",
        ),
    ];
    for (params, why) in cases {
        let err = with_params(params).unwrap_err();
        assert!(err.contains(why), "{params:?}: {err}");
    }
    assert!(parse("fn pixel() {}").unwrap_err().contains("manifest"));
    assert!(
        parse("/* mvs-filter\nid = \"t\"\nname = \"T\"\n")
            .unwrap_err()
            .contains("closed")
    );
    assert!(
        parse(&format!("{HEAD}*/\n"))
            .unwrap_err()
            .contains("fn pixel")
    );
    assert!(
        parse("/* mvs-filter\nid = \"9\"\nname = \"T\"\n*/ fn pixel(")
            .unwrap_err()
            .contains("identifier")
    );
}

#[test]
fn params_layout_follows_wgsl_uniform_rules() {
    let def = with_params(
        r##"
[[params]]
name = "a"
type = "number"
default = 1.5

[[params]]
name = "tint"
type = "color"
default = "#ffffff80"

[[params]]
name = "n"
type = "integer"
default = -3

[[params]]
name = "edge"
type = "choice"
choices = ["x", "y", "z"]
default = "z"
"##,
    )
    .unwrap();
    let (fields, size) = layout(&def.params);
    let offsets: Vec<_> = fields.iter().map(|f| f.offset).collect();
    // The color is 16-byte aligned; the struct is rounded up to 16.
    assert_eq!(offsets, [0, 16, 32, 36]);
    assert_eq!(size, 48);
    assert_eq!(
        params_struct(&def.params),
        "struct Params {\n    a: f32,\n    tint: vec4f,\n    n: i32,\n    edge: u32,\n}\n"
    );
    let bytes = pack(&def.params, &BTreeMap::new(), false);
    let word = |at: usize| <[u8; 4]>::try_from(&bytes[at..at + 4]).unwrap();
    assert_eq!(f32::from_le_bytes(word(0)), 1.5);
    assert_eq!(
        f32::from_le_bytes(word(28)),
        128.0 / 255.0,
        "alpha stays straight"
    );
    assert_eq!(i32::from_le_bytes(word(32)), -3);
    assert_eq!(u32::from_le_bytes(word(36)), 2, "a choice is its index");
    let mut values = BTreeMap::new();
    values.insert("tint".to_owned(), ParamValue::Text("#bcbcbc".into()));
    let linear = pack(&def.params, &values, true);
    let r = f32::from_le_bytes(<[u8; 4]>::try_from(&linear[16..20]).unwrap());
    assert!(
        (r - 0.5).abs() < 0.01,
        "linear with linear blending on: {r}"
    );
}

#[test]
fn no_params_is_still_a_struct() {
    let def = with_params("").unwrap();
    assert_eq!(layout(&def.params).1, 16);
    assert!(params_struct(&def.params).contains("_none: u32"));
}

/// Every built-in's whole shader parses and validates, so a reserved word
/// or a type error fails here, without a GPU.
#[test]
fn builtin_shaders_compile() {
    let mut sources: Vec<(String, String)> = builtins()
        .iter()
        .filter(|def| def.kind == Kind::Shader)
        .map(|def| (def.id.clone(), gpu::shader_source(def)))
        .collect();
    for entry in ["down", "blur", "up"] {
        sources.push((format!("blur {entry}"), blur::shader_source(entry)));
    }
    for (name, source) in sources {
        validate(&source).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

/// Parses and validates a whole WGSL module with naga.
fn validate(source: &str) -> Result<wgpu::naga::Module, String> {
    use wgpu::naga;
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|e| e.emit_to_string(source))?;
    Ok(module)
}

/// A user shader that reads every prelude name of format v1
/// (`filter-layers.md` → The prelude) compiles.
#[test]
fn the_prelude_has_every_v1_name() {
    let def = parse_user(
        r#"/* mvs-filter */
fn pixel(uv: vec2f) -> vec4f {
    let a = t + dt + f32(frame + fps + seed);
    let b = tempo.bpm + tempo.beat + tempo.bar + tempo.beat_phase + tempo.bar_phase;
    let c = audio.rms + audio.bass + audio.mid + audio.treble;
    let d = spectrum(uv.x) + spectrum_raw(uv.x) + waveform(uv.y) + band(20.0, 200.0);
    let e = input.size.x + input.center.y + input.px_per_unit;
    let f = select(0.0, 1.0, linear_blending) + PI + TAU;
    let p = units_to_uv(uv_to_units(uv));
    let g = sample_edge(p, EDGE_MIRROR) + sample_input(p) + unpremultiply(vec4f(1.0));
    let lab = linear_to_oklab(to_linear(g.rgb));
    let rgb = from_linear(oklab_to_linear(lab));
    return vec4f(rgb * (a + b + c + d + e + f), 1.0);
}
"#,
        "everything",
    )
    .unwrap();
    validate(&gpu::shader_source(&def)).unwrap();
}

#[test]
fn user_files_have_no_id_and_default_their_name() {
    let body = "*/\nfn pixel(uv: vec2f) -> vec4f { return vec4f(1.0); }\n";
    let def = parse_user(&format!("/* mvs-filter\n{body}"), "warp").unwrap();
    assert_eq!((def.id.as_str(), def.name.as_str()), ("", "warp"));
    let def = parse_user(&format!("/* mvs-filter\nname = \"Warp!\"\n{body}"), "warp").unwrap();
    assert_eq!(def.name, "Warp!");
    let err = parse_user(&format!("/* mvs-filter\nid = \"warp\"\n{body}"), "warp").unwrap_err();
    assert!(err.contains("only built-in"), "{err}");
    let err = parse_user(&format!("/* mvs-filter\napi = 1\n{body}"), "warp").unwrap_err();
    assert!(err.contains("unknown manifest key"), "{err}");
    let err = parse_user("/* mvs-filter */ fn pixels(uv: vec2f) {}", "warp").unwrap_err();
    assert!(err.contains("no fn pixel"), "{err}");
}

#[test]
fn audio_use_follows_the_names_in_the_code() {
    let uses = |code: &str| AudioUse::of(code);
    assert_eq!(uses("spectrum(uv.x) + audio.rms"), AudioUse::default());
    assert!(uses("band(20.0, 90.0)").raw);
    assert!(uses("spectrum_raw(0.5)").raw);
    assert!(!uses("my_band(1.0)").raw);
    assert!(uses("waveform(0.5)").waveform);
    assert!(!uses("waveforms").waveform);
    for def in builtins() {
        assert_eq!(def.audio, AudioUse::default(), "{}", def.id);
    }
}

/// `FilterEffect::native` has a branch for each of these.
#[test]
fn native_builtins_are_drawn() {
    let native: Vec<_> = builtins()
        .iter()
        .filter(|def| def.kind == Kind::Native)
        .map(|def| def.id.as_str())
        .collect();
    assert_eq!(native, ["blur"]);
    assert!(find("blur").unwrap().shader.is_empty());
}

#[test]
fn blur_declares_the_spec_params() {
    let def = find("blur").unwrap();
    let names: Vec<_> = def.params.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["radius", "edge"]);
    assert_eq!(def.units, [Unit::Units, Unit::None]);
    assert_eq!(
        def.params[1].default_value(),
        ParamValue::Text("clamp".into())
    );
}

#[test]
fn native_filters_read_their_packed_params() {
    let def = find("blur").unwrap();
    let mut values = BTreeMap::new();
    values.insert("radius".to_owned(), ParamValue::Number(12.5));
    values.insert("edge".to_owned(), ParamValue::Text("mirror".into()));
    let bytes = pack(&def.params, &values, false);
    assert_eq!(unpack(&def.params, &bytes, "radius"), Some(12.5));
    assert_eq!(unpack(&def.params, &bytes, "edge"), Some(2.0));
    assert_eq!(unpack(&def.params, &bytes, "nope"), None);
}

/// A number's or an integer's `step` is kept; without one there's none, as
/// for a script param.
#[test]
fn steps() {
    let def = with_params(
        "[[params]]\nname = \"a\"\ntype = \"number\"\nstep = 0.05\ndefault = 0\n\
         [[params]]\nname = \"b\"\ntype = \"integer\"\nstep = 4\ndefault = 0\n\
         [[params]]\nname = \"c\"\ntype = \"integer\"\ndefault = 0\n\
         [[params]]\nname = \"d\"\ntype = \"number\"\ndefault = 0\n",
    )
    .unwrap();
    let steps: Vec<_> = def
        .params
        .iter()
        .map(|d| match d.kind {
            ParamKind::Number { step, .. } => step,
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(steps, [Some(0.05), Some(4.0), None, None]);
}

/// A manifest's number rules are the script params' own
/// (`mvs_script::decl::number_param`): the same declaration gives the same
/// error through either parser.
#[test]
fn number_rules_are_the_script_params() {
    for (toml, lua) in [
        ("step = 0\ndefault = 0", "{0, step = 0}"),
        ("min = 3\nmax = 2\ndefault = 2", "{2, min = 3, max = 2}"),
        ("max = 1\ndefault = 2", "{2, max = 1}"),
    ] {
        let manifest = with_params(&format!(
            "[[params]]\nname = \"a\"\ntype = \"number\"\n{toml}\n"
        ))
        .unwrap_err();
        let script = script_param_error(&format!("params = {{ a = {lua} }}"));
        let rule = script.strip_prefix("params.a: ").unwrap();
        assert_eq!(manifest, format!("param a: {rule}"), "{toml:?}");
    }
}

/// The error a Lua `params` declaration gives.
fn script_param_error(source: &str) -> String {
    let lua = mlua::Lua::new();
    lua.load(source).exec().unwrap();
    mvs_script::decl::read(&lua.globals(), source).unwrap_err()
}
