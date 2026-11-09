//! Guardrail #5 (script side): the same script with the same seed produces
//! identical frames on every run.

use mvs_core::determinism::frame_hashes;
use mvs_script::ScriptRuntime;

const SCRIPT: &str = r#"
function init()
  particles = {}
  for i = 1, 50 do
    particles[i] = { x = math.random(), y = math.random(), v = math.random(-5, 5) }
  end
end
function update(dt)
  for _, p in ipairs(particles) do
    p.x = (p.x + p.v * dt) % 1
    if math.random() < 0.1 then p.v = math.random(-5, 5) end
  end
end
function draw()
  local out = {}
  for i, p in ipairs(particles) do out[i] = string.format("%.9f", p.x) end
  return table.concat(out, ",")
end
"#;

fn run(seed: u64) -> Vec<u64> {
    let make = || {
        let rt = ScriptRuntime::new(seed).unwrap();
        rt.load("test", SCRIPT).unwrap();
        rt.call_optional::<_, ()>("init", ()).unwrap();
        rt
    };
    frame_hashes(make, 60, |rt, _| {
        rt.call_optional::<_, ()>("update", 1.0 / 30.0).unwrap();
        let s: Option<String> = rt.call_optional("draw", ()).unwrap();
        s.unwrap().into_bytes()
    })
}

#[test]
fn script_frames_are_deterministic() {
    assert_eq!(run(123), run(123));
}

#[test]
fn seed_changes_output() {
    assert_ne!(run(123), run(124));
}
