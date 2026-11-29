//! Script layers in the frame pipeline (`features/script-runtime.md`):
//! lifecycle per frame, seek modes, hot reload, errors, the watchdog and
//! params. These drive [`ScriptLayers`] directly; they need no GPU.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use mvs_audio::data::AudioData;
use mvs_core::modulation::{Lfo, ModulationState, Modulator, Source};
use mvs_core::project::{Content, Layer, LayerId, Project, ScriptContent, SeekChoice};
use mvs_core::time::Timing;
use mvs_render::MediaSource;
use mvs_render::image_layer::ImageTexture;
use mvs_render::pipeline::Scene;
use mvs_render::scripts::{RESIM_CHUNK, ScriptLayers};
use mvs_script::Options;
use serde_json::json;

/// Script files by path; replacing one is a save.
#[derive(Default)]
struct Files(RefCell<BTreeMap<String, Arc<str>>>);

impl Files {
    fn save(&self, path: &str, source: &str) {
        self.0.borrow_mut().insert(path.into(), source.into());
    }
}

impl MediaSource for Files {
    fn image(&self, _: &str) -> Option<Arc<ImageTexture>> {
        None
    }
    fn font(&self, _: &str) -> Option<Arc<Vec<u8>>> {
        None
    }
    fn script(&self, path: &str) -> Option<Arc<str>> {
        self.0.borrow().get(path).cloned()
    }
}

const ID: LayerId = LayerId(1);

/// One script layer from 1 s on (frame 30 at 30 fps).
fn project(seek: SeekChoice) -> Project {
    let mut p = Project::default();
    p.output.fps = 30;
    let mut layer = Layer::new(
        ID,
        "s",
        7,
        Content::Script(ScriptContent {
            path: "s.lua".into(),
            seek,
            ..ScriptContent::default()
        }),
    );
    layer.timing = Timing {
        in_: 1.0,
        ..Timing::default()
    };
    p.layers.push(layer);
    p.next_layer_id = 2;
    p
}

fn scripts() -> ScriptLayers {
    let options = Options {
        jit_off: true,
        cancel: Some(Arc::default()),
        ..Options::default()
    };
    ScriptLayers::new(Duration::from_millis(500), options)
}

/// A stateful script: a random walk, so any difference in the frames it
/// updated (or their order) shows in its state.
const WALK: &str = r#"
function init() x = 0; steps = 0; started = frame end
function update(dt) x = x + math.random() - 0.5; steps = steps + 1 end
function draw() cls(); print(string.format("%d %d %.12f", started, steps, x)) end
"#;

struct Rig {
    project: Project,
    files: Files,
    audio: AudioData,
    modulation: ModulationState,
    scripts: ScriptLayers,
}

impl Rig {
    fn new(seek: SeekChoice, source: &str) -> Self {
        let files = Files::default();
        files.save("s.lua", source);
        Self {
            project: project(seek),
            files,
            audio: AudioData::silent(),
            modulation: ModulationState::default(),
            scripts: scripts(),
        }
    }

    fn step(&mut self, n: u64) {
        let scene = Scene {
            project: &self.project,
            end: 100.0,
            media: &self.files,
            audio: &self.audio,
        };
        self.modulation.step(&self.project, &self.audio, n);
        self.scripts.step(&scene, n, &self.modulation);
    }

    /// Steps `n` until any resimulation is done, as the preview's settle does.
    fn step_settled(&mut self, n: u64) {
        self.step(n);
        let mut guard = 0;
        while self.scripts.resimulating().is_some() {
            self.step(n);
            guard += 1;
            assert!(guard < 1000, "resimulation doesn't finish");
        }
    }

    /// Draws `n` and returns what the script printed in `draw`.
    fn draw(&mut self, n: u64) -> Option<String> {
        let scene = Scene {
            project: &self.project,
            end: 100.0,
            media: &self.files,
            audio: &self.audio,
        };
        self.scripts.draw(&scene, n, &self.modulation);
        self.scripts.view(ID)?.log.back().cloned()
    }

    fn view(&self) -> &mvs_render::scripts::ScriptView {
        self.scripts.view(ID).expect("the layer has a runtime")
    }
}

#[test]
fn nothing_runs_outside_the_layer_range_and_init_runs_on_its_first_frame() {
    let mut rig = Rig::new(SeekChoice::Script, WALK);
    for n in 0..30 {
        rig.step(n);
    }
    assert_eq!(rig.draw(29), None, "not visible yet: nothing called");
    for n in 30..35 {
        rig.step(n);
    }
    assert_eq!(
        rig.draw(34).unwrap().split(' ').take(2).collect::<Vec<_>>(),
        ["0", "5"]
    );
    assert!(rig.view().problem().is_none());
}

#[test]
fn resimulate_after_a_seek_matches_a_continuous_run() {
    // Guardrail #16, script half.
    let target = 30 + RESIM_CHUNK * 2 + 17;
    let mut continuous = Rig::new(SeekChoice::Resimulate, WALK);
    for n in 0..=target {
        continuous.step(n);
    }
    let expected = continuous.draw(target).unwrap();

    let mut seeked = Rig::new(SeekChoice::Resimulate, WALK);
    for n in 0..40 {
        seeked.step(n);
    }
    seeked.scripts.reset();
    seeked.step(target);
    let (done, total) = seeked.scripts.resimulating().expect("chunked");
    assert_eq!((done, total), (RESIM_CHUNK, target - 30 + 1));
    assert_eq!(seeked.draw(target), None, "not drawn while resimulating");
    seeked.step_settled(target);
    assert_eq!(seeked.draw(target).unwrap(), expected);
}

#[test]
fn reset_mode_starts_fresh_at_the_seek_and_matches_a_fresh_start_there() {
    let mut a = Rig::new(SeekChoice::Script, WALK);
    for n in 0..60 {
        a.step(n);
    }
    a.scripts.reset();
    a.step(90);
    a.step(91);
    let mut b = Rig::new(SeekChoice::Script, WALK);
    b.step(90);
    b.step(91);
    let (sa, sb) = (a.draw(91).unwrap(), b.draw(91).unwrap());
    assert_eq!(sa, sb, "nothing from before the seek survives");
    assert!(sa.starts_with("60 2 "), "init at the seek: {sa}");
}

#[test]
fn script_meta_picks_the_seek_mode_and_the_layer_overrides_it() {
    let declared = format!("meta = {{ seek = \"resimulate\" }}\n{WALK}");
    for (choice, resimulates) in [
        (SeekChoice::Script, true),
        (SeekChoice::Reset, false),
        (SeekChoice::Resimulate, true),
    ] {
        let mut rig = Rig::new(choice, &declared);
        rig.step(30);
        rig.scripts.reset();
        rig.step_settled(80);
        let started = rig.draw(80).unwrap();
        let expect = if resimulates { "0 51 " } else { "50 1 " };
        assert!(started.starts_with(expect), "{choice:?}: {started}");
    }
}

#[test]
fn cancel_falls_back_to_reset() {
    let mut rig = Rig::new(SeekChoice::Resimulate, WALK);
    rig.step(30);
    rig.scripts.reset();
    rig.step(30 + RESIM_CHUNK * 3);
    assert!(rig.scripts.resimulating().is_some());
    rig.scripts.cancel_resimulation();
    assert!(rig.scripts.resimulating().is_none());
    let n = 30 + RESIM_CHUNK * 3;
    rig.step(n);
    assert!(rig.draw(n).unwrap().starts_with(&format!("{} 1 ", n - 30)));
}

#[test]
fn hot_reload_keeps_state_and_a_broken_save_keeps_the_old_version() {
    let counter =
        "function init() n = 0 end\nfunction update() n = n + 1 end\nfunction draw() print(n) end";
    let mut rig = Rig::new(SeekChoice::Script, counter);
    for n in 30..33 {
        rig.step(n);
    }
    assert_eq!(rig.draw(32).as_deref(), Some("3"));
    let v = rig.scripts.version();
    rig.files.save("s.lua", "function update( n = n + 10 end");
    rig.step(33);
    let e = rig.view().load_error.clone().expect("a syntax error");
    assert!(e.message.starts_with("s.lua:1:"), "{e:?}");
    assert!(rig.scripts.version() > v);
    assert_eq!(
        rig.draw(33).as_deref(),
        Some("4"),
        "the old version runs on"
    );
    rig.files.save(
        "s.lua",
        "function init() n = 0 end\nfunction update() n = n + 10 end\nfunction draw() print(n) end",
    );
    rig.step(34);
    assert!(rig.view().load_error.is_none());
    assert_eq!(
        rig.draw(34).as_deref(),
        Some("14"),
        "state kept, init not called"
    );
    // Paused on a frame: a save shows at once.
    rig.files.save(
        "s.lua",
        "function update() n = n + 10 end\nfunction draw() print(n * 2) end",
    );
    assert_eq!(rig.draw(34).as_deref(), Some("28"));
}

#[test]
fn a_runtime_error_freezes_the_layer_until_a_good_reload() {
    let mut rig = Rig::new(
        SeekChoice::Script,
        "function update() if frame == 2 then error('bad frame') end end\nfunction draw() print(frame) end",
    );
    for n in 30..33 {
        rig.step(n);
        rig.draw(n);
    }
    let e = rig.view().error.clone().expect("frozen");
    assert_eq!(e.message, "s.lua:1: bad frame");
    assert_eq!(rig.view().log.back().map(String::as_str), Some("1"));
    rig.step(33);
    assert_eq!(
        rig.draw(33).as_deref(),
        Some("1"),
        "nothing runs while frozen"
    );
    assert_eq!(
        rig.scripts.problems(&rig.project),
        ["layer \"s\": s.lua:1: bad frame\ns.lua:1: in function 'update'"]
    );
    rig.files.save(
        "s.lua",
        "function update() end\nfunction draw() print('ok', frame) end",
    );
    rig.step(34);
    assert!(rig.view().error.is_none());
    assert_eq!(rig.draw(34).as_deref(), Some("ok\t4"));
}

#[test]
fn an_endless_loop_marks_the_layer_hung_and_a_new_version_recovers() {
    let mut rig = Rig::new(SeekChoice::Script, "function draw() while true do end end");
    rig.step(30);
    rig.draw(30);
    assert!(rig.view().hung);
    assert_eq!(
        rig.view().problem().as_deref(),
        Some("hung, fix the script and save")
    );
    rig.step(31);
    rig.draw(31);
    assert!(rig.view().hung, "the same version stays hung");
    rig.files
        .save("s.lua", "function draw() print('back', frame) end");
    rig.step(32);
    assert!(!rig.view().hung);
    assert_eq!(rig.draw(32).as_deref(), Some("back\t2"));
}

#[test]
fn params_come_from_the_project_and_modulation_within_the_declared_range() {
    let source = r##"
params = {
  count = {3, min = 1, max = 9},
  speed = {0.5, min = 0, max = 1},
  color = {"#ff0080"},
  shape = {"a", choices = {"a", "b"}},
  title = {"Hello"},
}
function draw() print(params.count, params.speed, params.color, params.shape, params.title) end
"##;
    let mut rig = Rig::new(SeekChoice::Script, source);
    rig.step(30);
    assert_eq!(rig.draw(30).as_deref(), Some("3\t0.5\t#ff0080\ta\tHello"));
    let Content::Script(c) = &mut rig.project.layers[0].content else {
        unreachable!()
    };
    c.params.insert("count".into(), json!(42));
    c.params.insert("shape".into(), json!("b"));
    c.params.insert("title".into(), json!("Night drive"));
    // A square LFO that's high on beat 0: +amount, clamped to the range.
    let square = Lfo {
        shape: mvs_core::modulation::Shape::Square,
        ..Lfo::default()
    };
    let mut m = Modulator::new(Source::Lfo(square), 0.75);
    m.bipolar = false;
    rig.project.layers[0]
        .modulation
        .insert("content.params.speed".into(), m);
    rig.project.validate().unwrap();
    rig.step(31);
    assert_eq!(
        rig.draw(31).as_deref(),
        Some("9\t1\t#ff0080\tb\tNight drive")
    );
}

#[test]
fn a_missing_file_is_a_problem() {
    let mut rig = Rig::new(SeekChoice::Script, WALK);
    rig.files.0.borrow_mut().clear();
    rig.step(30);
    assert!(rig.view().missing);
    let problems = rig.scripts.problems(&rig.project);
    assert_eq!(problems, ["layer \"s\": the script file couldn't be read"]);
}

// Live edits while paused (`features/script-runtime.md`).

impl Rig {
    fn set_param(&mut self, name: &str, value: serde_json::Value) {
        let Content::Script(c) = &mut self.project.layers[0].content else {
            unreachable!()
        };
        c.params.insert(name.into(), value);
    }

    /// Every line the script printed, oldest first.
    fn log(&self) -> Vec<String> {
        self.view().log.iter().cloned().collect()
    }
}

/// Prints `u` in every `update` and the title and steps in every `draw`.
const TITLED: &str = r#"
params = { title = {"Hello"} }
function init() steps = 0 end
function update(dt) steps = steps + 1; print("u") end
function draw() print(params.title .. " " .. steps) end
"#;

#[test]
fn a_param_edit_while_paused_redraws_the_frame_once_without_updating() {
    let mut rig = Rig::new(SeekChoice::Script, TITLED);
    rig.step(30);
    rig.step(31);
    assert_eq!(rig.draw(31).as_deref(), Some("Hello 2"));
    let before = rig.log().len();
    // Several edits in one tick: the tick draws once, with the latest.
    rig.set_param("title", json!("Night"));
    rig.set_param("title", json!("Night drive"));
    rig.step(31);
    assert_eq!(rig.draw(31).as_deref(), Some("Night drive 2"));
    assert_eq!(rig.log()[before..], ["Night drive 2"], "no update ran");
    // The same inputs again: no call.
    rig.draw(31);
    assert_eq!(rig.log().len(), before + 1);
    // Playing on uses the edited value, as if it had been there.
    rig.step(32);
    assert_eq!(rig.draw(32).as_deref(), Some("Night drive 3"));
}

#[test]
fn compositor_changes_dont_call_the_script_and_a_tempo_change_redraws() {
    let mut rig = Rig::new(SeekChoice::Script, TITLED);
    rig.step(30);
    rig.draw(30);
    let before = rig.log().len();
    let c = &mut rig.project.layers[0].compositing;
    c.opacity = 0.5;
    c.transform.x = 100.0;
    c.transform.rotation = 45.0;
    rig.step(30);
    rig.draw(30);
    assert_eq!(rig.log().len(), before, "a transform isn't a draw input");
    rig.project.tempo.bpm = 140.0;
    rig.draw(30);
    assert_eq!(rig.log().len(), before + 1, "tempo is");
}

/// The walk, with a restart param `init()` reads.
const COUNTED: &str = r#"
params = { count = {1, min = 1, max = 9, on_change = "restart"} }
function init() x = 0; steps = 0; started = frame; n = params.count end
function update(dt) x = x + math.random() - 0.5; steps = steps + 1 end
function draw() print(string.format("%d %d %d %.12f", n, started, steps, x)) end
"#;

#[test]
fn a_restart_param_edit_while_paused_resets_at_the_frame_in_reset_mode() {
    let mut rig = Rig::new(SeekChoice::Reset, COUNTED);
    for n in 30..=40 {
        rig.step(n);
    }
    rig.set_param("count", json!(4));
    rig.step(40);
    let edited = rig.draw(40).unwrap();
    let mut fresh = Rig::new(SeekChoice::Reset, COUNTED);
    fresh.set_param("count", json!(4));
    fresh.step(40);
    assert_eq!(edited, fresh.draw(40).unwrap());
    assert!(edited.starts_with("4 10 1 "), "{edited}");
}

#[test]
fn a_restart_param_edit_while_paused_resimulates_in_resimulate_mode() {
    // Guardrail #16: the same as a continuous run with the new value.
    let target = 30 + RESIM_CHUNK + 5;
    let mut continuous = Rig::new(SeekChoice::Resimulate, COUNTED);
    continuous.set_param("count", json!(4));
    for n in 0..=target {
        continuous.step(n);
    }
    let expected = continuous.draw(target).unwrap();

    let mut edited = Rig::new(SeekChoice::Resimulate, COUNTED);
    for n in 0..=target {
        edited.step(n);
    }
    edited.draw(target);
    edited.set_param("count", json!(4));
    edited.step(target);
    assert!(edited.scripts.resimulating().is_some(), "chunked");
    edited.step_settled(target);
    assert_eq!(edited.draw(target).unwrap(), expected);
}

#[test]
fn a_restart_param_edit_while_playing_is_always_a_reset() {
    let mut rig = Rig::new(SeekChoice::Resimulate, COUNTED);
    rig.scripts.set_playing(true);
    for n in 30..=40 {
        rig.step(n);
    }
    rig.set_param("count", json!(4));
    rig.step(41);
    assert!(
        rig.scripts.resimulating().is_none(),
        "playback doesn't stall"
    );
    let drawn = rig.draw(41).unwrap();
    assert!(drawn.starts_with("4 11 1 "), "{drawn}");
}

#[test]
fn modulation_on_a_restart_param_doesnt_restart_the_layer() {
    let mut rig = Rig::new(SeekChoice::Reset, COUNTED);
    let mut m = Modulator::new(Source::Lfo(Lfo::default()), 1.0);
    m.bipolar = false;
    rig.project.layers[0]
        .modulation
        .insert("content.params.count".into(), m);
    rig.project.validate().unwrap();
    for n in 30..=60 {
        rig.step(n);
    }
    let drawn = rig.draw(60).unwrap();
    let fields: Vec<_> = drawn.split(' ').collect();
    assert_eq!(
        fields[1..3],
        ["0", "31"],
        "started at 0, never again: {drawn}"
    );
}
