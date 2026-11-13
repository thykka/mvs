//! Editing keys in the timeline strip (`features/keyframes.md` → Timeline
//! strip): the key selection, and the key lists that moving, deleting and
//! re-easing it give. Input and drawing are in [`crate::strip`]; the app
//! applies each new list as `Command::SetKeyframes`.

use std::collections::{BTreeMap, BTreeSet};

use mvs_core::modulation::keyframes::{Ease, Key, KeyValue, key_frame};
use mvs_core::project::{LayerId, Project};

/// A selected key: its layer, path and the frame it takes effect on. One
/// path has one key per frame (keys a tempo change put on one frame count
/// as one, as evaluation does).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct KeyRef {
    pub layer: LayerId,
    pub path: String,
    pub frame: i64,
}

pub type Selection = BTreeSet<KeyRef>;

/// The selected frames of each path.
pub fn by_path(selection: &Selection) -> BTreeMap<(LayerId, String), BTreeSet<i64>> {
    let mut paths: BTreeMap<_, BTreeSet<i64>> = BTreeMap::new();
    for r in selection {
        paths
            .entry((r.layer, r.path.clone()))
            .or_default()
            .insert(r.frame);
    }
    paths
}

/// `selection` without the keys that are gone (after an undo, or an edit in
/// the inspector).
pub fn pruned(selection: &Selection, project: &Project) -> Selection {
    selection
        .iter()
        .filter(|r| {
            project
                .layer(r.layer)
                .and_then(|l| l.keyframes.get(&r.path))
                .is_some_and(|keys| keys.iter().any(|k| key_frame(project, k.beat) == r.frame))
        })
        .cloned()
        .collect()
}

/// The beat a key placed on frame `n` gets: the beat at the frame's start,
/// or at its middle if rounding put the start's beat in the frame before.
/// Signed, for keys before the project start.
pub fn beat_of_frame(project: &Project, n: i64) -> f64 {
    let fps = f64::from(project.output.fps.max(1));
    let beat = project.beat_at(n as f64 / fps);
    if key_frame(project, beat) == n {
        beat
    } else {
        project.beat_at((n as f64 + 0.5) / fps)
    }
}

/// Keeps the last key of each run sharing a frame, as evaluation does.
fn one_per_frame(keys: Vec<(i64, Key)>) -> Vec<Key> {
    let mut out: Vec<(i64, Key)> = Vec::with_capacity(keys.len());
    for (frame, key) in keys {
        match out.last_mut() {
            Some((f, last)) if *f == frame => *last = key,
            _ => out.push((frame, key)),
        }
    }
    out.into_iter().map(|(_, k)| k).collect()
}

/// `keys` with those on `frames` moved by `delta` frames. A moved key
/// lands on its new frame's beat (see [`beat_of_frame`]) and replaces a key
/// of the path that stays there.
pub fn moved(keys: &[Key], project: &Project, frames: &BTreeSet<i64>, delta: i64) -> Vec<Key> {
    if delta == 0 {
        return keys.to_vec();
    }
    let (moving, staying): (Vec<_>, Vec<_>) = keys
        .iter()
        .map(|k| (key_frame(project, k.beat), k))
        .partition(|(f, _)| frames.contains(f));
    let targets: BTreeSet<i64> = moving.iter().map(|(f, _)| f + delta).collect();
    let mut out: Vec<(i64, Key)> = staying
        .into_iter()
        .filter(|(f, _)| !targets.contains(f))
        .map(|(f, k)| (f, k.clone()))
        .collect();
    out.extend(moving.into_iter().map(|(f, k)| {
        let frame = f + delta;
        let key = Key {
            beat: beat_of_frame(project, frame),
            ..k.clone()
        };
        (frame, key)
    }));
    // Stable, so keys that shared a frame keep their order.
    out.sort_by(|a, b| a.1.beat.total_cmp(&b.1.beat));
    one_per_frame(out)
}

/// `keys` all moved by `delta` frames, as a moved layer's keys: every key's
/// frame shifts by exactly `delta`.
pub fn all_moved(keys: &[Key], project: &Project, delta: i64) -> Vec<Key> {
    let frames = keys.iter().map(|k| key_frame(project, k.beat)).collect();
    moved(keys, project, &frames, delta)
}

/// `keys` without those on `frames`; `None` once none are left.
pub fn removed(keys: &[Key], project: &Project, frames: &BTreeSet<i64>) -> Option<Vec<Key>> {
    let left: Vec<Key> = keys
        .iter()
        .filter(|k| !frames.contains(&key_frame(project, k.beat)))
        .cloned()
        .collect();
    (!left.is_empty()).then_some(left)
}

/// `keys` with those on `frames` eased `ease`. Bools hold.
pub fn eased(keys: &[Key], project: &Project, frames: &BTreeSet<i64>, ease: Ease) -> Vec<Key> {
    keys.iter()
        .map(|k| {
            let mut k = k.clone();
            if frames.contains(&key_frame(project, k.beat)) && !matches!(k.value, KeyValue::Bool(_))
            {
                k.ease = ease;
            }
            k
        })
        .collect()
}

/// The selection after its keys moved by `delta` frames.
pub fn shifted(selection: &Selection, delta: i64) -> Selection {
    selection
        .iter()
        .map(|r| KeyRef {
            frame: r.frame + delta,
            ..r.clone()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::project::{Content, Layer, TextContent};

    /// 120 BPM at 10 fps from 0 s: a beat is 5 frames.
    fn project() -> Project {
        let mut p = Project::default();
        p.output.fps = 10;
        p.tempo.bpm = 120.0;
        p.tempo.first_beat = 0.0;
        p.padding.head = 0.0;
        p
    }

    fn num(beat: f64, v: f64) -> Key {
        Key {
            beat,
            value: KeyValue::Number(v),
            ease: Ease::LINEAR,
        }
    }

    fn frames(fs: &[i64]) -> BTreeSet<i64> {
        fs.iter().copied().collect()
    }

    fn beats(keys: &[Key]) -> Vec<f64> {
        keys.iter().map(|k| k.beat).collect()
    }

    #[test]
    fn beats_of_frames_round_trip_before_and_after_the_start() {
        let mut p = project();
        p.tempo.bpm = 128.0;
        for n in [-31, -1, 0, 1, 7, 14, 15, 299] {
            assert_eq!(key_frame(&p, beat_of_frame(&p, n)), n, "frame {n}");
        }
    }

    #[test]
    fn moving_keeps_order_and_snaps_to_the_new_frame() {
        let p = project();
        let keys = vec![num(0.0, 1.0), num(1.0, 2.0), num(4.0, 3.0)];
        // Frame 5 (beat 1) moves 12 frames, past the key on frame 20.
        let k = moved(&keys, &p, &frames(&[5]), 12);
        assert_eq!(beats(&k), [0.0, 3.4, 4.0]);
        assert_eq!(k[1].value, KeyValue::Number(2.0));
        // Before the project start.
        let k = moved(&keys, &p, &frames(&[0, 5]), -10);
        assert_eq!(beats(&k), [-2.0, -1.0, 4.0]);
        // No move keeps the beats as they were, even off a frame's start.
        let keys = vec![num(0.13, 1.0)];
        assert_eq!(moved(&keys, &p, &frames(&[0]), 0), keys);
    }

    #[test]
    fn a_moved_key_replaces_the_one_it_lands_on() {
        let p = project();
        let keys = vec![num(0.0, 1.0), num(1.0, 2.0), num(2.0, 3.0)];
        let k = moved(&keys, &p, &frames(&[0]), 5);
        assert_eq!(beats(&k), [1.0, 2.0]);
        assert_eq!(k[0].value, KeyValue::Number(1.0));
        // Two selected keys move together, without replacing each other.
        let k = moved(&keys, &p, &frames(&[0, 5]), 5);
        assert_eq!(beats(&k), [1.0, 2.0]);
        assert_eq!(k[0].value, KeyValue::Number(1.0));
        assert_eq!(k[1].value, KeyValue::Number(2.0));
    }

    #[test]
    fn keys_sharing_a_frame_move_as_the_later_one() {
        let p = project();
        // Beats 1.0 and 1.1 are both on frame 5 (after a tempo change).
        let keys = vec![num(1.0, 1.0), num(1.1, 2.0)];
        let k = moved(&keys, &p, &frames(&[5]), 5);
        assert_eq!(k.len(), 1);
        assert_eq!(k[0].value, KeyValue::Number(2.0));
        assert_eq!(key_frame(&p, k[0].beat), 10);
    }

    #[test]
    fn a_moved_layers_keys_shift_by_exactly_the_same_frames() {
        let mut p = project();
        p.output.fps = 30;
        p.tempo.bpm = 128.0;
        p.tempo.first_beat = 0.37;
        let keys = vec![num(-1.3, 0.0), num(0.0, 1.0), num(1.01, 2.0), num(7.5, 3.0)];
        for delta in [-41, -1, 1, 17, 300] {
            let k = all_moved(&keys, &p, delta);
            assert_eq!(k.len(), keys.len());
            for (old, new) in keys.iter().zip(&k) {
                assert_eq!(
                    key_frame(&p, new.beat),
                    key_frame(&p, old.beat) + delta,
                    "{delta}"
                );
                assert_eq!(new.value, old.value);
            }
        }
    }

    #[test]
    fn deleting_and_easing() {
        let p = project();
        let keys = vec![num(0.0, 1.0), num(1.0, 2.0)];
        assert_eq!(removed(&keys, &p, &frames(&[5])), Some(vec![num(0.0, 1.0)]));
        assert_eq!(removed(&keys, &p, &frames(&[0, 5])), None);
        let k = eased(&keys, &p, &frames(&[0]), Ease::Hold);
        assert_eq!(k[0].ease, Ease::Hold);
        assert_eq!(k[1].ease, Ease::LINEAR);
        let bools = vec![Key {
            beat: 0.0,
            value: KeyValue::Bool(true),
            ease: Ease::Hold,
        }];
        assert_eq!(eased(&bools, &p, &frames(&[0]), Ease::LINEAR), bools);
    }

    #[test]
    fn the_selection_follows_moves_and_drops_keys_that_are_gone() {
        let mut p = project();
        let mut l = Layer::new(LayerId(1), "t", 1, Content::Text(TextContent::default()));
        l.keyframes
            .insert("compositing.opacity".into(), vec![num(0.0, 1.0)]);
        p.layers.push(l);
        let r = |frame| KeyRef {
            layer: LayerId(1),
            path: "compositing.opacity".into(),
            frame,
        };
        let sel: Selection = [r(0), r(5)].into();
        assert_eq!(pruned(&sel, &p), [r(0)].into());
        assert_eq!(shifted(&sel, 3), [r(3), r(8)].into());
        assert_eq!(by_path(&sel).values().next(), Some(&frames(&[0, 5])));
    }
}
