use std::borrow::Cow;

use serde_json::json;

use super::*;
use crate::modulation::easing::{Family, Kind as EaseKind};
use crate::modulation::{Lfo, ModulationState, Modulator, NoAudio, Shape, Source};
use crate::project::{ImageContent, ScriptContent, TextContent};

/// 120 bpm at 30 fps, no head padding and beat 0 at 0 s: a beat is 15
/// frames, and beat `b` is on frame `15 b`.
fn project(content: Content) -> Project {
    let mut p = Project::default();
    p.output.fps = 30;
    p.tempo.bpm = 120.0;
    p.tempo.first_beat = 0.0;
    p.padding.head = 0.0;
    let id = p.alloc_layer_id();
    p.layers.push(Layer::new(id, "a", 1, content));
    p
}

fn image() -> Project {
    project(Content::Image(ImageContent::default()))
}

fn key(beat: f64, value: KeyValue, ease: Ease) -> Key {
    Key { beat, value, ease }
}

fn num(beat: f64, v: f64, ease: Ease) -> Key {
    key(beat, KeyValue::Number(v), ease)
}

fn at(keys: &[Key], p: &Project, n: u64) -> f64 {
    value_at(keys, p, n).unwrap().as_number().unwrap()
}

const CUBIC_IN_OUT: Ease = Ease::Eased(Easing::Eased(Family::Cubic, EaseKind::InOut));

#[test]
fn spec_example_round_trips() {
    let text = json!({
        "compositing.opacity": [
            { "beat": 0.0, "value": 0.0, "ease": "linear" },
            { "beat": 64.0, "value": 1.0, "ease": "hold" }
        ],
        "modulation.compositing.transform.rotation.amount": [
            { "beat": 124.0, "value": 0.0, "ease": "hold" },
            { "beat": 128.0, "value": 40.0, "ease": "hold" }
        ],
        "content.color": [
            { "beat": 32.0, "value": "#0050ff", "ease": "cubic_in_out" },
            { "beat": 36.0, "value": "#ffd000", "ease": "linear" }
        ],
        "enabled": [ { "beat": -2.0, "value": false, "ease": "hold" } ]
    });
    let map: std::collections::BTreeMap<String, Vec<Key>> =
        serde_json::from_value(text.clone()).unwrap();
    assert_eq!(map["content.color"][0].ease, CUBIC_IN_OUT);
    assert_eq!(map["enabled"][0].value, KeyValue::Bool(false));
    assert_eq!(serde_json::to_value(&map).unwrap(), text);
    assert!(serde_json::from_value::<Ease>(json!("wobble")).is_err());
    assert_eq!(Ease::all().len(), 32);
}

#[test]
fn evaluation_at_between_before_and_after_keys() {
    let p = image();
    let keys = [
        num(1.0, 10.0, Ease::LINEAR),
        num(3.0, 30.0, Ease::LINEAR),
        num(4.0, 0.0, Ease::LINEAR),
    ];
    assert_eq!(at(&keys, &p, 0), 10.0, "holds before the first key");
    assert_eq!(at(&keys, &p, 15), 10.0, "at a key");
    assert_eq!(at(&keys, &p, 30), 20.0, "halfway, linear");
    assert_eq!(at(&keys, &p, 45), 30.0);
    assert_eq!(at(&keys, &p, 50), 20.0);
    assert_eq!(at(&keys, &p, 60), 0.0);
    assert_eq!(at(&keys, &p, 900), 0.0, "holds after the last key");
    let single = [num(8.0, 7.0, Ease::LINEAR)];
    for n in [0, 120, 500] {
        assert_eq!(at(&single, &p, n), 7.0, "a single key is a constant");
    }
    assert_eq!(value_at(&[], &p, 3), None);
}

#[test]
fn hold_and_an_easing_per_segment() {
    let p = image();
    let keys = [
        num(0.0, 0.0, Ease::Hold),
        num(1.0, 1.0, CUBIC_IN_OUT),
        num(2.0, 0.0, Ease::LINEAR),
    ];
    assert_eq!(at(&keys, &p, 14), 0.0, "hold keeps the value");
    assert_eq!(at(&keys, &p, 15), 1.0, "until the next key's frame");
    // 3 frames into a 15-frame cubic in-out: x = 0.2, eased 4 × 0.2³.
    let eased = 1.0 - 4.0 * 0.2f64.powi(3);
    assert!((at(&keys, &p, 18) - eased).abs() < 1e-12);
    // The last key's ease is kept but unused.
    assert_eq!(at(&keys, &p, 40), 0.0);
}

#[test]
fn a_key_between_frames_takes_effect_on_the_frame_containing_it() {
    let mut p = image();
    p.output.fps = 10;
    // At 120 bpm and 10 fps, beat 0.33 is at 0.165 s: inside frame 1.
    assert_eq!(key_frame(&p, 0.33), 1);
    assert_eq!(key_frame(&p, 0.2), 1, "a beat exactly on a frame");
    assert_eq!(key_frame(&p, -0.33), -2, "before the start, counting back");
    let keys = [num(0.33, 5.0, Ease::Hold), num(1.0, 9.0, Ease::Hold)];
    assert_eq!(at(&keys, &p, 0), 5.0);
    assert_eq!(at(&keys, &p, 4), 5.0);
    assert_eq!(at(&keys, &p, 5), 9.0);
    // Linear runs in frame time between the keys' frames 1 and 5.
    let lin = [num(0.33, 0.0, Ease::LINEAR), num(1.0, 8.0, Ease::LINEAR)];
    assert_eq!(at(&lin, &p, 3), 4.0);
}

#[test]
fn keys_sharing_a_frame_resolve_to_the_later_one() {
    // A tempo change can put two keys on one frame.
    let p = image();
    let keys = [
        num(0.0, 1.0, Ease::LINEAR),
        num(0.01, 2.0, Ease::LINEAR),
        num(1.0, 3.0, Ease::LINEAR),
    ];
    assert_eq!(at(&keys, &p, 0), 2.0);
    assert!(check_frames(&p, "x", &keys).is_err());
    assert!(check_frames(&p, "x", &keys[1..]).is_ok());
}

#[test]
fn numbers_clamp_after_overshoot_and_integers_round() {
    let mut p = image();
    let back_out = Ease::Eased(Easing::Eased(Family::Back, EaseKind::Out));
    p.layers[0].keyframes.insert(
        "compositing.opacity".into(),
        vec![num(0.0, 0.0, back_out), num(1.0, 1.0, Ease::LINEAR)],
    );
    let raw = at(&p.layers[0].keyframes["compositing.opacity"], &p, 10);
    assert!(raw > 1.0, "back overshoots: {raw}");
    let mut layer = p.layers[0].clone();
    resolve(&mut layer, &p, 10);
    assert_eq!(layer.compositing.opacity, 1.0);
    // Integers round after clamping, as modulation does.
    let int = Param::script(0.0, 10.0, true);
    let keys = [num(0.0, 0.0, Ease::LINEAR), num(1.0, 10.0, Ease::LINEAR)];
    assert_eq!(int.clamp(at(&keys, &p, 4)), 3.0);
}

#[test]
fn bools_hold() {
    let p = image();
    let keys = [
        key(0.0, KeyValue::Bool(true), Ease::LINEAR),
        key(1.0, KeyValue::Bool(false), Ease::LINEAR),
    ];
    assert_eq!(value_at(&keys, &p, 14), Some(KeyValue::Bool(true)));
    assert_eq!(value_at(&keys, &p, 15), Some(KeyValue::Bool(false)));
}

fn color_at(keys: &[Key], p: &Project, n: u64) -> String {
    match value_at(keys, p, n) {
        Some(KeyValue::Color(c)) => c,
        other => panic!("{other:?}"),
    }
}

#[test]
fn colors_blend_in_oklab_with_linear_alpha() {
    let p = image();
    let keys = [
        key(0.0, KeyValue::Color("#0050ff".into()), Ease::LINEAR),
        key(2.0, KeyValue::Color("#ffd000".into()), Ease::LINEAR),
    ];
    assert_eq!(color_at(&keys, &p, 0), "#0050ff", "hits the first color");
    assert_eq!(color_at(&keys, &p, 30), "#ffd000", "and the last");
    // An OKLab mix computed separately (Python, Ottosson's matrices); the
    // sRGB midpoint would be a dark, grey #80907f.
    let mid = color::parse_hex(&color_at(&keys, &p, 15)).unwrap();
    let want = color::parse_hex("#87a2ba").unwrap();
    for i in 0..4 {
        assert!((mid[i] - want[i]).abs() <= 1.0 / 255.0 + 1e-6, "{mid:?}");
    }
    // Endpoints are exact through the conversion too, at every frame of a
    // hold-free segment's ends.
    let fade = [
        key(0.0, KeyValue::Color("#ff000000".into()), Ease::LINEAR),
        key(2.0, KeyValue::Color("#ff0000ff".into()), Ease::LINEAR),
    ];
    let quarter = color::parse_hex(&color_at(&fade, &p, 7)).unwrap();
    assert_eq!(&color_at(&fade, &p, 7)[..7], "#ff0000", "same color stays");
    let alpha = 7.0 / 30.0;
    assert!((f64::from(quarter[3]) - alpha).abs() <= 0.5 / 255.0 + 1e-6);
}

fn layer_with(content: Content) -> Layer {
    project(content).layers.remove(0)
}

#[test]
fn keyable_paths() {
    let img = layer_with(Content::Image(ImageContent::default()));
    let text = layer_with(Content::Text(TextContent::default()));
    let script = layer_with(Content::Script(ScriptContent::default()));
    assert!(matches!(
        kind(&img, "compositing.opacity"),
        Some(Kind::Number(_))
    ));
    assert!(matches!(kind(&img, "content.blur"), Some(Kind::Number(_))));
    assert_eq!(kind(&img, "enabled"), Some(Kind::Bool));
    assert_eq!(kind(&img, "compositing.clip"), Some(Kind::Bool));
    assert_eq!(kind(&img, "content.color"), None);
    assert_eq!(kind(&img, "compositing.transform.scale_linked"), None);
    assert_eq!(kind(&img, "compositing.blend"), None);
    assert_eq!(kind(&text, "content.shadow.color"), Some(Kind::Color));
    assert_eq!(kind(&text, "content.outline.enabled"), Some(Kind::Bool));
    assert_eq!(kind(&text, "content.italic"), Some(Kind::Bool));
    assert_eq!(kind(&text, "content.text"), None);
    assert_eq!(kind(&text, "content.weight"), None);
    assert_eq!(kind(&script, "content.params.count"), Some(Kind::Script));
    // A modulator's amount, while the modulator exists; not its rate yet.
    let mut m = img.clone();
    let amount = "modulation.compositing.opacity.amount";
    assert_eq!(kind(&m, amount), None);
    m.modulation
        .insert("compositing.opacity".into(), Modulator::default());
    assert_eq!(kind(&m, amount), Some(Kind::Amount));
    assert_eq!(kind(&m, "modulation.compositing.opacity.source.rate"), None);
    // Every listed bool and color has a slot.
    for mut l in [img, text] {
        for path in COMMON_BOOLS.iter().chain(TEXT_BOOLS).chain(TEXT_COLORS) {
            let listed = kind(&l, path).is_some();
            let slot = bool_slot(&mut l, path).is_some() || color_slot(&mut l, path).is_some();
            assert_eq!(listed, slot, "{path}");
        }
    }
}

#[test]
fn validation() {
    let script = layer_with(Content::Script(ScriptContent::default()));
    let text = layer_with(Content::Text(TextContent::default()));
    let ok = |l: &Layer, path: &str, keys: &[Key]| validate(l, path, keys);
    let c = |s: &str| KeyValue::Color(s.into());
    assert!(
        ok(
            &text,
            "content.color",
            &[key(0.0, c("#ff0000"), Ease::LINEAR)]
        )
        .is_ok()
    );
    assert!(ok(&text, "content.color", &[key(0.0, c("red"), Ease::LINEAR)]).is_err());
    assert!(ok(&text, "content.color", &[num(0.0, 1.0, Ease::LINEAR)]).is_err());
    assert!(
        ok(
            &text,
            "content.size",
            &[key(0.0, c("#ff0000"), Ease::LINEAR)]
        )
        .is_err()
    );
    assert!(ok(&text, "content.size", &[num(0.0, f64::NAN, Ease::LINEAR)]).is_err());
    assert!(
        ok(
            &text,
            "content.size",
            &[num(f64::INFINITY, 1.0, Ease::LINEAR)]
        )
        .is_err()
    );
    assert!(ok(&text, "content.size", &[]).is_err());
    assert!(ok(&text, "content.text", &[num(0.0, 1.0, Ease::LINEAR)]).is_err());
    let unsorted = [num(2.0, 1.0, Ease::LINEAR), num(1.0, 1.0, Ease::LINEAR)];
    assert!(ok(&text, "content.size", &unsorted).is_err());
    let same = [num(1.0, 1.0, Ease::LINEAR), num(1.0, 2.0, Ease::LINEAR)];
    assert!(ok(&text, "content.size", &same).is_err());
    // Script params take any one type.
    let path = "content.params.tint";
    assert!(ok(&script, path, &[key(0.0, c("#ff0000"), Ease::LINEAR)]).is_ok());
    let mixed = [
        num(0.0, 1.0, Ease::LINEAR),
        key(1.0, c("#ff0000"), Ease::LINEAR),
    ];
    assert!(ok(&script, path, &mixed).is_err());
}

#[test]
fn normalizing_clamps_numbers_and_holds_bools() {
    let text = layer_with(Content::Text(TextContent::default()));
    let mut keys = [num(0.0, 1e9, Ease::LINEAR)];
    normalize(kind(&text, "content.size").unwrap(), &mut keys);
    assert_eq!(
        keys[0].value,
        KeyValue::Number(crate::project::MAX_TEXT_SIZE)
    );
    let mut bools = [key(0.0, KeyValue::Bool(true), Ease::LINEAR)];
    normalize(Kind::Bool, &mut bools);
    assert_eq!(bools[0].ease, Ease::Hold);
}

#[test]
fn resolve_sets_numbers_bools_and_colors() {
    let mut p = project(Content::Text(TextContent::default()));
    let k = &mut p.layers[0].keyframes;
    k.insert(
        "content.size".into(),
        vec![num(0.0, 10.0, Ease::LINEAR), num(1.0, 20.0, Ease::LINEAR)],
    );
    k.insert(
        "content.shadow.enabled".into(),
        vec![key(0.0, KeyValue::Bool(true), Ease::Hold)],
    );
    k.insert(
        "content.outline.color".into(),
        vec![key(0.0, KeyValue::Color("#123456".into()), Ease::Hold)],
    );
    let mut l = p.layers[0].clone();
    resolve(&mut l, &p, 3);
    let Content::Text(t) = &l.content else {
        panic!()
    };
    assert!((t.size - 12.0).abs() < 1e-12);
    assert!(t.shadow.enabled);
    assert_eq!(t.outline.color, "#123456");
    assert_eq!(l.keyframes, p.layers[0].keyframes, "keys are kept");
}

#[test]
fn keys_give_the_base_and_modulation_adds_to_it() {
    let mut p = image();
    let lfo = Lfo {
        shape: Shape::Square,
        ..Lfo::default()
    };
    let mut m = Modulator::new(Source::Lfo(lfo), 10.0);
    m.bipolar = false;
    let l = &mut p.layers[0];
    l.compositing.transform.rotation = 1000.0;
    l.modulation
        .insert("compositing.transform.rotation".into(), m);
    l.keyframes.insert(
        "compositing.transform.rotation".into(),
        vec![num(0.0, 0.0, Ease::LINEAR), num(4.0, 60.0, Ease::LINEAR)],
    );
    // The amount is held at 0, then keyed up on beat 2.
    l.keyframes.insert(
        amount_path("compositing.transform.rotation"),
        vec![num(0.0, 0.0, Ease::Hold), num(2.0, 40.0, Ease::Hold)],
    );
    let s = ModulationState::default();
    let rot = |n| {
        s.effective(&p, &NoAudio, n).layers[0]
            .compositing
            .transform
            .rotation
    };
    // Frame 0: base 0, square high, amount 0.
    assert_eq!(rot(0), 0.0);
    // Frame 15 (beat 1): base 15, amount still 0.
    assert_eq!(rot(15), 15.0);
    // Frame 30 (beat 2): base 30, square high (start of its period), amount 40.
    assert_eq!(rot(30), 70.0);
    // Frame 38: square low in the second half of the beat.
    assert_eq!(rot(38), 38.0);
    let r = s
        .reading(
            &p,
            &NoAudio,
            &p.layers[0],
            "compositing.transform.rotation",
            30,
        )
        .unwrap();
    assert_eq!((r.shaped, r.value), (1.0, 70.0));
}

#[test]
fn keyed_enabled_turns_a_layer_off_and_on() {
    let mut p = image();
    p.layers[0].keyframes.insert(
        "enabled".into(),
        vec![
            key(1.0, KeyValue::Bool(false), Ease::Hold),
            key(2.0, KeyValue::Bool(true), Ease::Hold),
            key(3.0, KeyValue::Bool(false), Ease::Hold),
            key(4.0, KeyValue::Bool(true), Ease::Hold),
        ],
    );
    let s = ModulationState::default();
    let shown: Vec<bool> = (0..75)
        .step_by(15)
        .map(|n| s.effective(&p, &NoAudio, n).layers[0].enabled)
        .collect();
    assert_eq!(shown, [false, false, true, false, true]);
    assert!(enabled_at(&p.layers[0], &p, 35));
    assert!(!enabled_at(&p.layers[0], &p, 50));
    p.layers[0].enabled = false;
    assert!(
        runs(&p.layers[0]),
        "a keyed enabled keeps the layer running"
    );
}

#[test]
fn layers_without_keys_or_modulators_are_borrowed() {
    let p = image();
    let s = ModulationState::default();
    assert!(matches!(s.effective(&p, &NoAudio, 5), Cow::Borrowed(_)));
}
