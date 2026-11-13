//! Commands: the only way the project changes
//! (`features/project-model.md` → Commands and undo).
//!
//! [`Project::apply`] returns the inverse command, so undo applies the inverse
//! and redo applies what that returns.

use std::fmt;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{Key, Layer, LayerId, Modulator, Project};
use crate::modulation::keyframes;
use crate::time::Timing;

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Sets the value at a parameter path inside a layer, such as
    /// `compositing.opacity` or `content.params.count`. The path must exist,
    /// except under `content.params`, where a missing entry is added and
    /// `null` removes one (back to the script's default).
    SetParam {
        layer: LayerId,
        path: String,
        value: Value,
    },
    /// Inserts a layer at `index`. Its ID must come from
    /// [`Project::alloc_layer_id`] and not be in use.
    AddLayer {
        index: usize,
        /// Boxed: a layer is much larger than the other commands.
        layer: Box<Layer>,
    },
    RemoveLayer {
        id: LayerId,
    },
    MoveLayer {
        id: LayerId,
        to_index: usize,
    },
    SetTiming {
        id: LayerId,
        timing: Timing,
    },
    /// Sets (`Some`) or removes (`None`) the modulator for a parameter path.
    SetModulation {
        layer: LayerId,
        path: String,
        modulator: Option<Modulator>,
    },
    /// Sets (`Some`) or removes (`None`) the keys of a parameter path
    /// (`features/keyframes.md` → Data model). Refuses a path that can't be
    /// keyed, values of the wrong type, and keys out of order or sharing a
    /// frame. Numbers are clamped to the parameter's range.
    SetKeyframes {
        layer: LayerId,
        path: String,
        keys: Option<Vec<Key>>,
    },
    /// The inverse of [`Command::SetKeyframes`]: puts a path's keys back as
    /// they were. Checked like `SetKeyframes`, except that keys may share a
    /// frame: a tempo or fps change since they were set can do that.
    RestoreKeyframes {
        layer: LayerId,
        path: String,
        keys: Option<Vec<Key>>,
    },
    /// Sets the value at a project setting path, such as `output.fps` or
    /// `tempo.bpm`. Layers have their own commands.
    SetProjectSetting {
        path: String,
        value: Value,
    },
    /// Applied in order, undone in reverse, as one step.
    Batch(Vec<Command>),
}

/// A command that couldn't be applied. The project is left unchanged.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandError(pub String);

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CommandError {}

fn err<T>(msg: impl Into<String>) -> Result<T, CommandError> {
    Err(CommandError(msg.into()))
}

/// Paths `SetProjectSetting` can't touch.
const PROTECTED_SETTINGS: [&str; 2] = ["layers", "next_layer_id"];

impl Project {
    /// Applies a command and returns its inverse. On error, nothing changes.
    pub fn apply(&mut self, cmd: Command) -> Result<Command, CommandError> {
        match cmd {
            Command::SetParam { layer, path, value } => {
                let index = self.index_of(layer)?;
                if path == "id" {
                    return err("a layer's ID can't be changed");
                }
                if path == "timing" || path.starts_with("timing.") {
                    return err("use SetTiming to change a layer's timing");
                }
                if path == "modulation" || path.starts_with("modulation.") {
                    return err("use SetModulation to change a layer's modulation");
                }
                if path == "keyframes" || path.starts_with("keyframes.") {
                    return err("use SetKeyframes to change a layer's keys");
                }
                let (new, old) = set_path(&self.layers[index], &path, value)
                    .map_err(|e| CommandError(format!("layer {layer}: {e}")))?;
                new.validate().map_err(CommandError)?;
                self.layers[index] = new;
                Ok(Command::SetParam {
                    layer,
                    path,
                    value: old,
                })
            }
            Command::AddLayer { index, layer } => {
                if index > self.layers.len() {
                    return err(format!("layer index {index} is out of range"));
                }
                if self.layer(layer.id).is_some() {
                    return err(format!("layer ID {} is already in use", layer.id));
                }
                if layer.id.0 >= self.next_layer_id {
                    return err(format!("layer ID {} wasn't allocated", layer.id));
                }
                layer.validate().map_err(CommandError)?;
                let id = layer.id;
                self.layers.insert(index, *layer);
                Ok(Command::RemoveLayer { id })
            }
            Command::RemoveLayer { id } => {
                let index = self.index_of(id)?;
                let layer = self.layers.remove(index);
                Ok(Command::AddLayer {
                    index,
                    layer: Box::new(layer),
                })
            }
            Command::MoveLayer { id, to_index } => {
                let from = self.index_of(id)?;
                if to_index >= self.layers.len() {
                    return err(format!("layer index {to_index} is out of range"));
                }
                let layer = self.layers.remove(from);
                self.layers.insert(to_index, layer);
                Ok(Command::MoveLayer { id, to_index: from })
            }
            Command::SetTiming { id, timing } => {
                let index = self.index_of(id)?;
                let mut new = self.layers[index].clone();
                let old = std::mem::replace(&mut new.timing, timing);
                new.validate().map_err(CommandError)?;
                self.layers[index] = new;
                Ok(Command::SetTiming { id, timing: old })
            }
            Command::SetModulation {
                layer,
                path,
                modulator,
            } => {
                let index = self.index_of(layer)?;
                if let Some(m) = &modulator {
                    self.layers[index]
                        .validate_modulator(&path, m)
                        .map_err(CommandError)?;
                }
                let map = &mut self.layers[index].modulation;
                let old = match modulator {
                    Some(m) => map.insert(path.clone(), m),
                    None => map.remove(&path),
                };
                let restore = Command::SetModulation {
                    layer,
                    path: path.clone(),
                    modulator: old,
                };
                // The keys of fields the modulator no longer has go in the
                // same step: all of them when it's removed, its rate's when
                // the source changes to audio. Undo brings the modulator
                // back first.
                let prefix = format!("modulation.{path}.");
                let l = &self.layers[index];
                let fields: Vec<String> = l
                    .keyframes
                    .keys()
                    .filter(|p| p.starts_with(&prefix) && keyframes::kind(l, p).is_none())
                    .cloned()
                    .collect();
                let keyed = &mut self.layers[index].keyframes;
                if fields.is_empty() {
                    return Ok(restore);
                }
                let mut inverse = vec![restore];
                for field in fields {
                    let keys = keyed.remove(&field);
                    inverse.push(Command::RestoreKeyframes {
                        layer,
                        path: field,
                        keys,
                    });
                }
                Ok(Command::Batch(inverse))
            }
            Command::SetKeyframes { layer, path, keys } => {
                self.set_keyframes(layer, path, keys, true)
            }
            Command::RestoreKeyframes { layer, path, keys } => {
                self.set_keyframes(layer, path, keys, false)
            }
            Command::SetProjectSetting { path, value } => {
                let root = path.split('.').next().unwrap_or_default();
                if PROTECTED_SETTINGS.contains(&root) {
                    return err(format!("{path} can't be set as a project setting"));
                }
                // Layers aren't settings: keep them out of the JSON round trip.
                let layers = std::mem::take(&mut self.layers);
                let result = set_path(self, &path, value);
                self.layers = layers;
                let (mut new, old): (Project, Value) = result.map_err(CommandError)?;
                new.layers = std::mem::take(&mut self.layers);
                if let Err(e) = new.validate() {
                    self.layers = new.layers;
                    return err(e);
                }
                *self = new;
                Ok(Command::SetProjectSetting { path, value: old })
            }
            Command::Batch(cmds) => {
                let mut inverses = Vec::with_capacity(cmds.len());
                for cmd in cmds {
                    match self.apply(cmd) {
                        Ok(inv) => inverses.push(inv),
                        Err(e) => {
                            // Roll back what was applied, so the batch is all or nothing.
                            for inv in inverses.into_iter().rev() {
                                self.apply(inv)
                                    .expect("an inverse applies to the state it came from");
                            }
                            return Err(e);
                        }
                    }
                }
                inverses.reverse();
                Ok(Command::Batch(inverses))
            }
        }
    }

    /// `SetKeyframes`, and with `new_frames` off, `RestoreKeyframes`.
    fn set_keyframes(
        &mut self,
        layer: LayerId,
        path: String,
        keys: Option<Vec<Key>>,
        new_frames: bool,
    ) -> Result<Command, CommandError> {
        let index = self.index_of(layer)?;
        let old = match keys.filter(|k| !k.is_empty()) {
            Some(mut keys) => {
                let l = &self.layers[index];
                let fail = |e: String| CommandError(format!("layer {layer}: {e}"));
                keyframes::validate(l, &path, &keys).map_err(fail)?;
                if new_frames {
                    keyframes::check_frames(self, &path, &keys).map_err(fail)?;
                }
                if let Some(kind) = keyframes::kind(l, &path) {
                    keyframes::normalize(kind, &mut keys);
                }
                self.layers[index].keyframes.insert(path.clone(), keys)
            }
            None => self.layers[index].keyframes.remove(&path),
        };
        Ok(Command::RestoreKeyframes {
            layer,
            path,
            keys: old,
        })
    }

    fn index_of(&self, id: LayerId) -> Result<usize, CommandError> {
        self.layer_index(id)
            .ok_or_else(|| CommandError(format!("no layer with ID {id}")))
    }
}

/// Writes `value` at a dotted `path` in `target`'s JSON form and reads the
/// result back. Returns the new object and the value that was replaced.
fn set_path<T>(target: &T, path: &str, value: Value) -> Result<(T, Value), String>
where
    T: Serialize + DeserializeOwned,
{
    let mut json = serde_json::to_value(target).map_err(|e| e.to_string())?;
    let (parent_path, key) = match path.rsplit_once('.') {
        Some((parent, key)) => (Some(parent), key),
        None => (None, path),
    };
    let mut parent = &mut json;
    for part in parent_path.into_iter().flat_map(|p| p.split('.')) {
        parent = parent
            .get_mut(part)
            .ok_or_else(|| format!("no parameter {path}"))?;
    }
    let free_form = parent_path == Some("content.params");
    let Value::Object(map) = parent else {
        return Err(format!("no parameter {path}"));
    };
    let old = match (map.get_mut(key), free_form) {
        (Some(slot), false) => std::mem::replace(slot, value),
        (_, true) if value.is_null() => map.remove(key).unwrap_or(Value::Null),
        (_, true) => map.insert(key.into(), value).unwrap_or(Value::Null),
        (None, false) => return Err(format!("no parameter {path}")),
    };
    let new = serde_json::from_value(json).map_err(|e| format!("{path}: {e}"))?;
    Ok((new, old))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{BlendMode, Content, ImageContent, ScriptContent};
    use serde_json::json;

    fn project() -> (Project, LayerId, LayerId) {
        let mut p = Project::default();
        let a = p.alloc_layer_id();
        let b = p.alloc_layer_id();
        p.layers.push(Layer::new(
            a,
            "img",
            1,
            Content::Image(ImageContent::default()),
        ));
        p.layers.push(Layer::new(
            b,
            "script",
            2,
            Content::Script(ScriptContent::default()),
        ));
        (p, a, b)
    }

    fn set(layer: LayerId, path: &str, value: Value) -> Command {
        Command::SetParam {
            layer,
            path: path.into(),
            value,
        }
    }

    #[test]
    fn set_param_and_inverse() {
        let (mut p, a, _) = project();
        let inv = p.apply(set(a, "compositing.opacity", json!(0.25))).unwrap();
        assert_eq!(p.layers[0].compositing.opacity, 0.25);
        assert_eq!(inv, set(a, "compositing.opacity", json!(1.0)));
        p.apply(set(a, "compositing.blend", json!("screen")))
            .unwrap();
        assert_eq!(p.layers[0].compositing.blend, BlendMode::Screen);
        p.apply(set(a, "content.blur", json!(12))).unwrap();
        let Content::Image(img) = &p.layers[0].content else {
            panic!()
        };
        assert_eq!(img.blur, 12.0);
    }

    #[test]
    fn bad_set_param_changes_nothing() {
        let (mut p, a, _) = project();
        let before = p.clone();
        for cmd in [
            set(a, "compositing.nope", json!(1)),
            set(a, "compositing.opacity", json!("high")),
            set(a, "compositing.blend", json!("overlay")),
            set(a, "id", json!(9)),
            set(a, "timing.in", json!(1.0)),
            set(a, "content.params.x", json!(1)),
            set(LayerId(99), "name", json!("x")),
        ] {
            assert!(p.apply(cmd.clone()).is_err(), "{cmd:?}");
            assert_eq!(p, before);
        }
    }

    #[test]
    fn script_params_can_be_added_and_removed() {
        let (mut p, _, b) = project();
        let inv = p.apply(set(b, "content.params.count", json!(200))).unwrap();
        assert_eq!(inv, set(b, "content.params.count", Value::Null));
        let Content::Script(s) = &p.layers[1].content else {
            panic!()
        };
        assert_eq!(s.params["count"], json!(200));
        p.apply(inv).unwrap();
        let Content::Script(s) = &p.layers[1].content else {
            panic!()
        };
        assert!(s.params.is_empty());
    }

    #[test]
    fn layer_list_commands() {
        let (mut p, a, b) = project();
        let inv = p.apply(Command::MoveLayer { id: a, to_index: 1 }).unwrap();
        assert_eq!(p.layers[1].id, a);
        assert_eq!(inv, Command::MoveLayer { id: a, to_index: 0 });

        let inv = p.apply(Command::RemoveLayer { id: b }).unwrap();
        assert_eq!(p.layers.len(), 1);
        p.apply(inv).unwrap();
        assert_eq!(p.layers[0].id, b);

        let reused = Layer::new(a, "dup", 0, Content::Image(ImageContent::default()));
        assert!(
            p.apply(Command::AddLayer {
                index: 0,
                layer: Box::new(reused)
            })
            .is_err()
        );
        let unallocated = Layer::new(LayerId(50), "x", 0, Content::Image(ImageContent::default()));
        assert!(
            p.apply(Command::AddLayer {
                index: 0,
                layer: Box::new(unallocated)
            })
            .is_err()
        );
    }

    #[test]
    fn timing_is_validated() {
        let (mut p, a, _) = project();
        let bad = Timing {
            in_: 2.0,
            out: Some(1.0),
            ..Timing::default()
        };
        assert!(p.apply(Command::SetTiming { id: a, timing: bad }).is_err());
    }

    #[test]
    fn project_settings() {
        let (mut p, _, _) = project();
        let inv = p
            .apply(Command::SetProjectSetting {
                path: "output.fps".into(),
                value: json!(60),
            })
            .unwrap();
        assert_eq!(p.output.fps, 60);
        assert_eq!(p.layers.len(), 2, "layers survive");
        p.apply(inv).unwrap();
        assert_eq!(p.output.fps, 30);

        let before = p.clone();
        for (path, value) in [
            ("output.fps", json!(0)),
            ("layers", json!([])),
            ("next_layer_id", json!(1)),
            ("tempo.nope", json!(1)),
        ] {
            let cmd = Command::SetProjectSetting {
                path: path.into(),
                value,
            };
            assert!(p.apply(cmd).is_err(), "{path}");
            assert_eq!(p, before);
        }
    }

    #[test]
    fn audio_can_be_set_and_cleared() {
        let (mut p, _, _) = project();
        let inv = p
            .apply(Command::SetProjectSetting {
                path: "audio".into(),
                value: json!({"path": "a.flac"}),
            })
            .unwrap();
        assert_eq!(p.audio.as_ref().unwrap().path, "a.flac");
        p.apply(inv).unwrap();
        assert_eq!(p.audio, None);
    }

    #[test]
    fn modulation() {
        let (mut p, a, _) = project();
        let m = crate::modulation::Modulator {
            amount: 0.5,
            ..Default::default()
        };
        let bad = Command::SetModulation {
            layer: a,
            path: "compositing.blend".into(),
            modulator: Some(m.clone()),
        };
        assert!(p.apply(bad).unwrap_err().0.contains("can't be modulated"));
        let inv = p
            .apply(Command::SetModulation {
                layer: a,
                path: "compositing.opacity".into(),
                modulator: Some(m.clone()),
            })
            .unwrap();
        assert_eq!(p.layers[0].modulation["compositing.opacity"], m);
        p.apply(inv).unwrap();
        assert!(p.layers[0].modulation.is_empty());
    }

    fn key(beat: f64, value: f64) -> Key {
        Key {
            beat,
            value: crate::modulation::KeyValue::Number(value),
            ease: crate::modulation::Ease::LINEAR,
        }
    }

    fn set_keys(layer: LayerId, path: &str, keys: Option<Vec<Key>>) -> Command {
        Command::SetKeyframes {
            layer,
            path: path.into(),
            keys,
        }
    }

    #[test]
    fn set_keyframes_refusals() {
        let (mut p, a, _) = project();
        let before = p.clone();
        let flag = Key {
            value: crate::modulation::KeyValue::Bool(true),
            ..key(0.0, 0.0)
        };
        for (cmd, why) in [
            (
                set_keys(a, "compositing.blend", Some(vec![key(0.0, 1.0)])),
                "can't be keyed",
            ),
            (
                set_keys(a, "compositing.opacity", Some(vec![flag])),
                "must be a finite number",
            ),
            (
                set_keys(
                    a,
                    "compositing.opacity",
                    Some(vec![key(2.0, 1.0), key(1.0, 0.0)]),
                ),
                "sorted",
            ),
            (
                // 0.01 beats apart: the same frame at 120 bpm and 30 fps.
                set_keys(
                    a,
                    "compositing.opacity",
                    Some(vec![key(1.0, 1.0), key(1.01, 0.0)]),
                ),
                "share a frame",
            ),
            (
                set_keys(
                    a,
                    "modulation.compositing.opacity.amount",
                    Some(vec![key(0.0, 1.0)]),
                ),
                "can't be keyed",
            ),
            (
                set_keys(LayerId(99), "compositing.opacity", None),
                "no layer",
            ),
            (set(a, "keyframes", json!({})), "use SetKeyframes"),
        ] {
            let e = p.apply(cmd.clone()).unwrap_err();
            assert!(e.0.contains(why), "{cmd:?}: {e}");
            assert_eq!(p, before);
        }
    }

    #[test]
    fn set_keyframes_clamps_and_undoes() {
        let (mut p, a, _) = project();
        let keys = vec![key(0.0, -1.0), key(4.0, 3.0)];
        let inv = p
            .apply(set_keys(a, "compositing.opacity", Some(keys)))
            .unwrap();
        let stored = &p.layers[0].keyframes["compositing.opacity"];
        assert_eq!(stored, &vec![key(0.0, 0.0), key(4.0, 1.0)], "clamped");
        let redo = p.apply(inv).unwrap();
        assert!(p.layers[0].keyframes.is_empty());
        p.apply(redo).unwrap();
        assert_eq!(p.layers[0].keyframes.len(), 1);
        // An empty list removes the path, as `None` does.
        p.apply(set_keys(a, "compositing.opacity", Some(vec![])))
            .unwrap();
        assert!(p.layers[0].keyframes.is_empty());
    }

    #[test]
    fn undo_restores_keys_that_a_tempo_change_put_on_one_frame() {
        let (mut p, a, _) = project();
        let path = "compositing.opacity";
        let keys = vec![key(1.0, 1.0), key(1.2, 0.0)];
        p.apply(set_keys(a, path, Some(keys.clone()))).unwrap();
        p.apply(Command::SetProjectSetting {
            path: "output.fps".into(),
            value: json!(1),
        })
        .unwrap();
        let inv = p.apply(set_keys(a, path, None)).unwrap();
        assert!(matches!(inv, Command::RestoreKeyframes { .. }));
        p.apply(inv).unwrap();
        assert_eq!(p.layers[0].keyframes[path], keys);
        assert!(p.apply(set_keys(a, path, Some(keys))).is_err());
    }

    #[test]
    fn removing_a_modulator_removes_its_keys_in_one_step() {
        let (mut p, a, _) = project();
        let m = crate::modulation::Modulator::default();
        p.apply(Command::SetModulation {
            layer: a,
            path: "compositing.opacity".into(),
            modulator: Some(m.clone()),
        })
        .unwrap();
        let amount = "modulation.compositing.opacity.amount";
        p.apply(set_keys(
            a,
            amount,
            Some(vec![key(0.0, 0.0), key(8.0, 0.5)]),
        ))
        .unwrap();
        p.apply(set_keys(
            a,
            "compositing.opacity",
            Some(vec![key(0.0, 0.5)]),
        ))
        .unwrap();
        let before = p.clone();
        let inv = p
            .apply(Command::SetModulation {
                layer: a,
                path: "compositing.opacity".into(),
                modulator: None,
            })
            .unwrap();
        let keys: Vec<_> = p.layers[0].keyframes.keys().collect();
        assert_eq!(
            keys,
            ["compositing.opacity"],
            "the parameter's own keys stay"
        );
        let redo = p.apply(inv).unwrap();
        assert_eq!(p, before);
        p.apply(redo).unwrap();
        assert!(p.layers[0].modulation.is_empty());
        assert_eq!(p.layers[0].keyframes.len(), 1);
    }

    #[test]
    fn rate_keys_follow_the_source() {
        use crate::modulation::{AudioFeature, Lfo, MIN_RATE, Modulator, Source};
        let (mut p, a, _) = project();
        let path = "compositing.opacity";
        let set_mod = |m: Modulator| Command::SetModulation {
            layer: a,
            path: path.into(),
            modulator: Some(m),
        };
        let audio = Modulator::new(Source::Audio(AudioFeature::Bass), 0.5);
        let lfo = Modulator::new(Source::Lfo(Lfo::default()), 0.5);
        let rate = "modulation.compositing.opacity.source.rate";
        p.apply(set_mod(audio.clone())).unwrap();
        assert!(
            p.apply(set_keys(a, rate, Some(vec![key(0.0, 1.0)])))
                .is_err(),
            "audio has no rate"
        );
        p.apply(set_mod(lfo)).unwrap();
        assert!(
            p.apply(set_keys(a, rate, Some(vec![key(0.0, 0.0)])))
                .is_err(),
            "a rate must be positive"
        );
        p.apply(set_keys(a, rate, Some(vec![key(0.0, 1e-6), key(8.0, 4.0)])))
            .unwrap();
        assert_eq!(
            p.layers[0].keyframes[rate][0].value.as_number(),
            Some(MIN_RATE)
        );
        let amount = "modulation.compositing.opacity.amount";
        p.apply(set_keys(a, amount, Some(vec![key(0.0, 0.2)])))
            .unwrap();
        // Switching to audio drops the rate keys but keeps the amount's.
        let before = p.clone();
        let inv = p.apply(set_mod(audio)).unwrap();
        let keys: Vec<_> = p.layers[0].keyframes.keys().collect();
        assert_eq!(keys, [amount]);
        p.apply(inv).unwrap();
        assert_eq!(p, before);
    }

    #[test]
    fn batch_is_all_or_nothing() {
        let (mut p, a, _) = project();
        let before = p.clone();
        let batch = Command::Batch(vec![
            set(a, "name", json!("renamed")),
            set(a, "compositing.opacity", json!(0.5)),
            set(a, "compositing.nope", json!(1)),
        ]);
        assert!(p.apply(batch).is_err());
        assert_eq!(p, before);

        let inv = p
            .apply(Command::Batch(vec![
                set(a, "compositing.opacity", json!(0.5)),
                set(a, "compositing.opacity", json!(0.7)),
            ]))
            .unwrap();
        p.apply(inv).unwrap();
        assert_eq!(p, before, "inverses run in reverse order");
    }
}
