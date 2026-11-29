//! Tier 1 tests for the project model (`features/project-model.md`):
//! guardrails #7 (undo round-trip), #8 (file round-trip) and #15 (old-version
//! fixtures), plus the spec's acceptance criteria that touch files.

use std::path::{Path, PathBuf};

use mvs_core::modulation::rate::rate_path;
use mvs_core::modulation::{
    AudioFeature, Ease, Key, KeyValue, Lfo, Modulator, Random, Slew, Source,
};
use mvs_core::project::file::{self, CURRENT_VERSION, LoadError, Warning};
use mvs_core::project::{
    AudioRef, Command, Content, Document, FilterContent, FilterScope, ImageContent, Layer, LayerId,
    Project, ScriptContent, ShaderContent, TextContent, VideoContent,
};
use mvs_core::rng::SeededRng;
use mvs_core::testkit::{fixtures, roundtrip, undo};
use mvs_core::time::Timing;
use serde_json::{Value, json};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// A scratch directory under `target/`, emptied for each test.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-projects")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn load(text: &str) -> Result<Project, LoadError> {
    file::from_json(text).map(|l| l.project)
}

/// The current-version fixture, as a project with every kind of data in it.
fn sample() -> Project {
    load(&std::fs::read_to_string(fixtures_dir().join("project_v4.mvs.json")).unwrap()).unwrap()
}

/// [`sample`] with room for the generator to pick new layer IDs.
fn editable() -> Project {
    Project {
        next_layer_id: 1000,
        ..sample()
    }
}

// ---- random commands ----

fn pick(rng: &mut SeededRng, n: usize) -> usize {
    (rng.next_u64() % n as u64) as usize
}

fn unit(rng: &mut SeededRng) -> f64 {
    // Quantized, so values read like real edits in failure reports.
    (rng.next_f64() * 100.0).round() / 100.0
}

fn param(layer: &Layer, rng: &mut SeededRng) -> (String, Value) {
    let blends = ["normal", "add", "screen", "multiply", "difference"];
    let fits = [
        "contain",
        "cover",
        "stretch",
        "blur_extend",
        "mirror_extend",
    ];
    let (path, value) = match (pick(rng, 7), &layer.content) {
        (0, _) => ("compositing.opacity", json!(unit(rng))),
        (1, _) => ("compositing.blend", json!(blends[pick(rng, blends.len())])),
        (2, _) => ("compositing.transform.x", json!(unit(rng) * 500.0)),
        (3, _) => ("enabled", json!(rng.next_u64().is_multiple_of(2))),
        (4, _) => ("name", json!(format!("layer {}", pick(rng, 100)))),
        (_, Content::Image(_)) if rng.next_u64().is_multiple_of(2) => {
            ("content.blur", json!(unit(rng)))
        }
        (_, Content::Image(_)) => ("content.fit", json!(fits[pick(rng, 5)])),
        (_, Content::Video(_)) => match pick(rng, 3) {
            0 => ("content.dim", json!(unit(rng))),
            1 => ("content.source_in", json!(unit(rng) * 5.0)),
            _ => ("content.fit", json!(fits[pick(rng, 5)])),
        },
        (_, Content::Text(_)) => match pick(rng, 5) {
            0 => ("content.text", json!(format!("line {}", pick(rng, 100)))),
            1 => ("content.size", json!(1.0 + unit(rng) * 200.0)),
            2 => (
                "content.anchor",
                json!(["top_left", "center", "bottom"][pick(rng, 3)]),
            ),
            3 => ("content.outline.width", json!(unit(rng) * 10.0)),
            _ => (
                "content.shadow.color",
                json!(["#00000080", "#ff0080"][pick(rng, 2)]),
            ),
        },
        (_, Content::Script(_) | Content::Shader(_)) => {
            let key = ["count", "speed", "color"][pick(rng, 3)];
            let value = match pick(rng, 3) {
                0 => Value::Null,
                1 => json!(pick(rng, 5000)),
                _ => json!(unit(rng)),
            };
            return (format!("content.params.{key}"), value);
        }
        (_, Content::Filter(_)) => match pick(rng, 3) {
            0 => ("content.scope", json!(["below", "layer"][pick(rng, 2)])),
            1 => ("content.params.exposure", json!(unit(rng) * 2.0 - 1.0)),
            _ => ("content.params.exposure", Value::Null),
        },
    };
    (path.into(), value)
}

fn new_layer(p: &Project, rng: &mut SeededRng) -> Layer {
    // IDs below the project's counter that aren't in use count as allocated.
    let id = loop {
        let id = LayerId(1 + rng.next_u64() % (p.next_layer_id - 1));
        if p.layer(id).is_none() {
            break id;
        }
    };
    let content = match pick(rng, 6) {
        0 => Content::Image(ImageContent {
            path: "img/new.png".into(),
            ..ImageContent::default()
        }),
        1 => Content::Text(TextContent::default()),
        2 => Content::Video(VideoContent {
            path: "vid/new.mp4".into(),
            ..VideoContent::default()
        }),
        3 => Content::Script(ScriptContent {
            path: "scripts/new.lua".into(),
            ..ScriptContent::default()
        }),
        4 => Content::Shader(ShaderContent {
            source: "shaders/new.wgsl".into(),
            ..ShaderContent::default()
        }),
        _ => Content::Filter(FilterContent {
            filter: "color_adjust".into(),
            scope: FilterScope::Layer,
            ..FilterContent::default()
        }),
    };
    let video = matches!(content, Content::Video(_));
    let mut layer = Layer::new(id, "new", rng.next_u64(), content);
    if video {
        layer.timing.out = Some(8.0);
    }
    layer
}

fn modulator(rng: &mut SeededRng) -> Modulator {
    let source = match pick(rng, 3) {
        0 => Source::Audio(AudioFeature::Bass),
        1 => Source::Lfo(Lfo {
            rate: [0.25, 1.0, 4.0][pick(rng, 3)],
            ..Lfo::default()
        }),
        _ => Source::Random(Random {
            seed: rng.next_u64(),
            ..Random::default()
        }),
    };
    let mut m = Modulator::new(source, unit(rng));
    m.slew = Slew {
        attack: unit(rng),
        release: unit(rng),
    };
    m
}

/// Keys on opacity, `enabled`, or a modulator's amount or rate, or their
/// removal.
/// Beats at least a beat apart, so no two share a frame at any generated
/// tempo and fps.
fn keyframes(l: &Layer, rng: &mut SeededRng) -> Command {
    let first = l.modulation.iter().next();
    let amount = first.map(|(p, _)| format!("modulation.{p}.amount"));
    let rate = first
        .filter(|(_, m)| !matches!(m.source, Source::Audio(_)))
        .map(|(p, _)| rate_path(p));
    let path = match (pick(rng, 5), amount, rate) {
        (0, Some(a), _) => a,
        (1, _, Some(r)) => r,
        (2, _, _) => "enabled".into(),
        _ => "compositing.opacity".into(),
    };
    let positive = path.ends_with(".rate");
    let eases = Ease::all();
    let keys = (!rng.next_u64().is_multiple_of(4)).then(|| {
        (0..1 + pick(rng, 3))
            .map(|i| Key {
                beat: (4 * i + pick(rng, 4)) as f64 - 2.0,
                value: if path == "enabled" {
                    KeyValue::Bool(rng.next_u64().is_multiple_of(2))
                } else if positive {
                    KeyValue::Number(0.25 + unit(rng))
                } else {
                    KeyValue::Number(unit(rng))
                },
                ease: eases[pick(rng, eases.len())],
            })
            .collect()
    });
    Command::SetKeyframes {
        layer: l.id,
        path,
        keys,
    }
}

fn generate(p: &Project, rng: &mut SeededRng) -> Command {
    let n = p.layers.len();
    let full = n as u64 + 1 >= p.next_layer_id;
    let kind = match (n, full) {
        (0, _) => 1,
        (_, true) => 2 + pick(rng, 8),
        _ => pick(rng, 10),
    };
    let layer = if n == 0 {
        None
    } else {
        Some(&p.layers[pick(rng, n)])
    };
    match (kind, layer) {
        (1, _) => Command::AddLayer {
            index: pick(rng, n + 1),
            layer: Box::new(new_layer(p, rng)),
        },
        (2, Some(l)) => Command::RemoveLayer { id: l.id },
        (3, Some(l)) => Command::MoveLayer {
            id: l.id,
            to_index: pick(rng, n),
        },
        (4, Some(l)) => {
            let in_ = unit(rng) * 10.0;
            // A video layer always has an out.
            let video = matches!(l.content, Content::Video(_));
            let out = (video || rng.next_u64().is_multiple_of(2)).then(|| in_ + unit(rng) * 10.0);
            Command::SetTiming {
                id: l.id,
                timing: Timing {
                    in_,
                    out,
                    fade_in: unit(rng),
                    fade_out: unit(rng),
                },
            }
        }
        (5, Some(l)) => Command::SetModulation {
            layer: l.id,
            // A filter has no transform; its params are modulatable.
            path: match &l.content {
                Content::Filter(_) => ["compositing.opacity", "content.params.exposure"],
                _ => ["compositing.opacity", "compositing.transform.x"],
            }[pick(rng, 2)]
            .into(),
            modulator: (!rng.next_u64().is_multiple_of(3)).then(|| modulator(rng)),
        },
        (6, _) => {
            let (path, value) = match pick(rng, 4) {
                0 => ("output.fps", json!([24, 30, 60][pick(rng, 3)])),
                1 => ("tempo.bpm", json!(60.0 + unit(rng) * 120.0)),
                2 => ("padding.head", json!(unit(rng) * 4.0)),
                _ => (
                    "output.linear_blending",
                    json!(rng.next_u64().is_multiple_of(2)),
                ),
            };
            Command::SetProjectSetting {
                path: path.into(),
                value,
            }
        }
        (9, Some(l)) => keyframes(l, rng),
        (7, Some(l)) => {
            // A gesture-like batch on one layer.
            let cmds = (0..1 + pick(rng, 3))
                .map(|_| {
                    let (path, value) = param(l, rng);
                    Command::SetParam {
                        layer: l.id,
                        path,
                        value,
                    }
                })
                .collect();
            Command::Batch(cmds)
        }
        (_, Some(l)) => {
            let (path, value) = param(l, rng);
            Command::SetParam {
                layer: l.id,
                path,
                value,
            }
        }
        (_, None) => unreachable!("an empty project only generates AddLayer"),
    }
}

fn apply(p: &mut Project, cmd: Command) -> Command {
    p.apply(cmd.clone())
        .unwrap_or_else(|e| panic!("generated command failed: {e}\n{cmd:#?}"))
}

/// A project after `steps` random commands from seed `seed`.
fn edited(seed: u64, steps: usize) -> Project {
    let mut p = editable();
    let mut rng = SeededRng::new(seed);
    for _ in 0..steps {
        let cmd = generate(&p, &mut rng);
        apply(&mut p, cmd);
    }
    p
}

// ---- guardrails ----

/// #7: random commands, then undo all, then redo all.
#[test]
fn undo_roundtrip() {
    undo::check_undo_roundtrip(&editable(), undo::MAX_CASES, 30, generate, apply).unwrap();
    let empty = Project {
        next_layer_id: 100,
        ..Project::default()
    };
    undo::check_undo_roundtrip(&empty, 20, 10, generate, apply).unwrap();
}

/// #7 through the history the UI uses, with gestures.
#[test]
fn document_undo_redo_everything() {
    let initial = editable();
    let mut doc = Document::new(initial.clone());
    let mut rng = SeededRng::new(99);
    let mut steps = 0;
    for _ in 0..40 {
        let gesture = rng.next_u64().is_multiple_of(4);
        if gesture {
            doc.begin_gesture();
        }
        for _ in 0..if gesture { 5 } else { 1 } {
            let cmd = generate(doc.project(), &mut rng);
            doc.apply(cmd).unwrap();
        }
        if gesture {
            doc.end_gesture();
        }
        steps += 1;
    }
    let edited = doc.project().clone();
    let mut undone = 0;
    while doc.undo() {
        undone += 1;
    }
    assert_eq!(undone, steps, "each gesture is one step");
    assert_eq!(doc.project(), &initial);
    while doc.redo() {}
    assert_eq!(doc.project(), &edited);
}

/// #8: save → load → save is byte-identical and has a schema version.
#[test]
fn save_roundtrip() {
    for project in [Project::default(), sample(), edited(1, 50), edited(2, 50)] {
        let version = roundtrip::check_save_roundtrip(&project, file::to_json, load).unwrap();
        assert_eq!(version, CURRENT_VERSION);
    }
}

/// #15: a fixture per schema version, each still loading.
#[test]
fn old_version_fixtures_load() {
    fixtures::check_fixtures(&fixtures_dir(), CURRENT_VERSION, load).unwrap();
}

/// The current fixture is canonical: it loads without warnings and saves
/// back unchanged. (When the version moves on, it's an old fixture and only
/// has to load.)
#[test]
fn current_fixture_is_canonical() {
    let text = std::fs::read_to_string(
        fixtures_dir().join(format!("project_v{CURRENT_VERSION}.mvs.json")),
    )
    .unwrap();
    assert!(
        !text.contains('\r'),
        "the fixture has CRLF line endings; .gitattributes should keep it LF. \
         Re-check it out: delete it, then `git checkout -- crates/mvs-core/tests/fixtures`"
    );
    let loaded = file::from_json(&text).unwrap();
    assert_eq!(loaded.warnings, vec![]);
    assert_eq!(file::to_json(&loaded.project), text);
}

// ---- acceptance criteria ----

#[test]
fn changing_fps_keeps_timings_in_seconds() {
    let mut p = sample();
    let before: Vec<Timing> = p.layers.iter().map(|l| l.timing.clone()).collect();
    p.apply(Command::SetProjectSetting {
        path: "output.fps".into(),
        value: json!(60),
    })
    .unwrap();
    let after: Vec<Timing> = p.layers.iter().map(|l| l.timing.clone()).collect();
    assert_eq!(before, after);
    let saved = load(&file::to_json(&p)).unwrap();
    assert_eq!(saved.output.fps, 60);
    assert_eq!(saved.layers[0].timing, before[0]);
}

fn project_with_media(dir: &Path) -> Project {
    std::fs::create_dir_all(dir.join("img")).unwrap();
    std::fs::create_dir_all(dir.join("audio")).unwrap();
    std::fs::write(dir.join("img/bg.png"), b"png").unwrap();
    std::fs::write(dir.join("audio/track.flac"), b"flac").unwrap();
    let abs = std::path::absolute(dir).unwrap();
    let mut p = Project {
        // An absolute path, as if picked in a file dialog.
        audio: Some(AudioRef {
            path: abs.join("audio/track.flac").to_string_lossy().into(),
        }),
        ..Project::default()
    };
    let id = p.alloc_layer_id();
    let img = ImageContent {
        path: "img/bg.png".into(),
        ..ImageContent::default()
    };
    p.layers.push(Layer::new(id, "bg", 1, Content::Image(img)));
    p
}

#[test]
fn moved_project_folder_still_finds_media() {
    let root = scratch("moved");
    let original = root.join("drive_c/proj");
    let p = project_with_media(&original);

    let written = file::save_file(&p, &original.join("p.mvs.json"), None).unwrap();
    assert_eq!(
        written.audio.as_ref().unwrap().path,
        "audio/track.flac",
        "absolute paths are saved relative"
    );

    let moved = root.join("drive_d/backup/proj");
    std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
    std::fs::rename(&original, &moved).unwrap();
    let loaded = file::load_file(&moved.join("p.mvs.json")).unwrap();
    assert_eq!(loaded.warnings, vec![]);
    assert_eq!(loaded.project, written);
}

#[test]
fn missing_media_is_a_warning() {
    let dir = scratch("missing");
    let p = project_with_media(&dir);
    let written = file::save_file(&p, &dir.join("p.mvs.json"), None).unwrap();
    std::fs::remove_file(dir.join("img/bg.png")).unwrap();
    let loaded = file::load_file(&dir.join("p.mvs.json")).unwrap();
    assert_eq!(
        loaded.warnings,
        vec![Warning::MissingMedia {
            layer: Some(written.layers[0].id),
            path: "img/bg.png".into(),
        }]
    );
}

#[test]
fn save_as_rebases_relative_paths() {
    let root = scratch("save_as");
    let old = root.join("old");
    let p = project_with_media(&old);
    let p = file::save_file(&p, &old.join("p.mvs.json"), None).unwrap();

    let new = root.join("new/nested");
    std::fs::create_dir_all(&new).unwrap();
    let written = file::save_file(&p, &new.join("p.mvs.json"), Some(&old)).unwrap();
    assert_eq!(
        written.layers[0].media_paths(),
        vec!["../../old/img/bg.png"]
    );
    let loaded = file::load_file(&new.join("p.mvs.json")).unwrap();
    assert_eq!(loaded.warnings, vec![]);
}

#[test]
fn newer_version_file_is_refused_and_unchanged() {
    let dir = scratch("newer");
    let path = dir.join("future.mvs.json");
    let text = file::to_json(&sample()).replace(
        &format!("\"version\": {CURRENT_VERSION}"),
        &format!("\"version\": {}", CURRENT_VERSION + 1),
    );
    std::fs::write(&path, &text).unwrap();
    let err = file::load_file(&path).unwrap_err();
    assert!(err.to_string().contains("newer version of mvs"), "{err}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
}

#[test]
fn unknown_field_is_named_in_a_warning() {
    let text = file::to_json(&sample()).replacen(
        "\"padding\": {",
        "\"padding\": {\n    \"swing\": 0.1,",
        1,
    );
    let loaded = file::from_json(&text).unwrap();
    let [warning] = loaded.warnings.as_slice() else {
        panic!("{:?}", loaded.warnings)
    };
    assert_eq!(
        warning,
        &Warning::UnknownFields(vec!["padding.swing".into()])
    );
    assert!(warning.to_string().contains("padding.swing"));
}
