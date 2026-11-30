//! Undo/redo history and the dirty flag
//! (`features/project-model.md` → Commands and undo).

use std::collections::VecDeque;

use super::{Command, CommandError, Project};

/// History is capped at this many undo steps; the oldest are dropped.
pub const MAX_UNDO_STEPS: usize = 1000;

/// An open project with its history. The project can only be changed through
/// [`Document::apply`], so every edit is undoable.
///
/// Only project data is undoable. Selection, playhead, preview scale and panel
/// layout live elsewhere.
#[derive(Debug)]
pub struct Document {
    project: Project,
    undo: VecDeque<Command>,
    redo: Vec<Command>,
    /// Inverses collected during a gesture, in apply order.
    gesture: Option<Vec<Command>>,
    dirty: bool,
}

impl Document {
    pub fn new(project: Project) -> Self {
        Self {
            project,
            undo: VecDeque::new(),
            redo: Vec::new(),
            gesture: None,
            dirty: false,
        }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    /// Applies a command as a new undo step (or as part of the open gesture),
    /// and clears the redo stack.
    pub fn apply(&mut self, cmd: Command) -> Result<(), CommandError> {
        let inverse = self.project.apply(cmd)?;
        self.dirty = true;
        self.redo.clear();
        match &mut self.gesture {
            Some(inverses) => {
                // A drag sends many updates to one parameter. The first
                // inverse already restores the value from before the drag.
                let repeat = inverses
                    .last()
                    .is_some_and(|last| same_target(last, &inverse));
                if !repeat {
                    inverses.push(inverse);
                }
            }
            None => self.push_undo(inverse),
        }
        Ok(())
    }

    /// Starts a gesture, such as a slider drag. Every command until
    /// [`Document::end_gesture`] becomes a single undo step.
    pub fn begin_gesture(&mut self) {
        self.end_gesture();
        self.gesture = Some(Vec::new());
    }

    pub fn end_gesture(&mut self) {
        let Some(mut inverses) = self.gesture.take() else {
            return;
        };
        match inverses.len() {
            0 => {}
            1 => self.push_undo(inverses.remove(0)),
            _ => {
                inverses.reverse();
                self.push_undo(Command::Batch(inverses));
            }
        }
    }

    pub fn in_gesture(&self) -> bool {
        self.gesture.is_some()
    }

    fn push_undo(&mut self, inverse: Command) {
        if self.undo.len() == MAX_UNDO_STEPS {
            self.undo.pop_front();
        }
        self.undo.push_back(inverse);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.gesture.as_ref().is_some_and(|g| !g.is_empty())
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Undoes the last step. Returns `false` if there was nothing to undo.
    pub fn undo(&mut self) -> bool {
        self.end_gesture();
        let Some(inverse) = self.undo.pop_back() else {
            return false;
        };
        let redo = self
            .project
            .apply(inverse)
            .expect("an inverse applies to the state it came from");
        self.redo.push(redo);
        self.dirty = true;
        true
    }

    /// Redoes the last undone step. Returns `false` if there was nothing to redo.
    pub fn redo(&mut self) -> bool {
        self.end_gesture();
        let Some(cmd) = self.redo.pop() else {
            return false;
        };
        let inverse = self
            .project
            .apply(cmd)
            .expect("a redo applies to the state it was undone from");
        self.push_undo(inverse);
        self.dirty = true;
        true
    }

    /// Unsaved changes: the title bar shows `*`, and closing asks first.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Records a save. `written` is the project as saved (from
    /// [`super::file::save_file`]), which may have rewritten media paths. If it
    /// did, the history is cleared, since its commands hold the old paths.
    pub fn mark_saved(&mut self, written: Project) {
        self.end_gesture();
        if written != self.project {
            self.undo.clear();
            self.redo.clear();
            self.project = written;
        }
        self.dirty = false;
    }

    /// Hands out a fresh layer ID for an `AddLayer` command. Not an edit, so
    /// it's neither undoable nor dirtying.
    pub fn alloc_layer_id(&mut self) -> super::LayerId {
        self.project.alloc_layer_id()
    }
}

/// Whether two commands set the same thing, so that within a gesture the
/// later one's inverse adds nothing: the same parameter, timing, modulator,
/// keys or setting, or batches of such, in the same order.
fn same_target(a: &Command, b: &Command) -> bool {
    use Command::*;
    match (a, b) {
        (
            SetParam {
                layer: a, path: p, ..
            },
            SetParam {
                layer: b, path: q, ..
            },
        )
        | (
            SetModulation {
                layer: a, path: p, ..
            },
            SetModulation {
                layer: b, path: q, ..
            },
        )
        | (
            RestoreKeyframes {
                layer: a, path: p, ..
            },
            RestoreKeyframes {
                layer: b, path: q, ..
            },
        ) => a == b && p == q,
        (SetTiming { id: a, .. }, SetTiming { id: b, .. }) => a == b,
        (SetProjectSetting { path: p, .. }, SetProjectSetting { path: q, .. }) => p == q,
        (Batch(a), Batch(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_target(a, b))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Content, ImageContent, Layer, LayerId};
    use serde_json::json;

    fn doc() -> (Document, LayerId) {
        let mut p = Project::default();
        let id = p.alloc_layer_id();
        p.layers.push(Layer::new(
            id,
            "a",
            1,
            Content::Image(ImageContent::default()),
        ));
        (Document::new(p), id)
    }

    fn opacity(layer: LayerId, v: f64) -> Command {
        Command::SetParam {
            layer,
            path: "compositing.opacity".into(),
            value: json!(v),
        }
    }

    fn get_opacity(d: &Document) -> f64 {
        d.project().layers[0].compositing.opacity
    }

    #[test]
    fn undo_redo() {
        let (mut d, id) = doc();
        assert!(!d.can_undo());
        d.apply(opacity(id, 0.5)).unwrap();
        d.apply(opacity(id, 0.25)).unwrap();
        assert!(d.undo());
        assert_eq!(get_opacity(&d), 0.5);
        assert!(d.undo());
        assert_eq!(get_opacity(&d), 1.0);
        assert!(!d.undo());
        assert!(d.redo());
        assert!(d.redo());
        assert_eq!(get_opacity(&d), 0.25);
        assert!(!d.redo());
    }

    #[test]
    fn new_command_clears_redo() {
        let (mut d, id) = doc();
        d.apply(opacity(id, 0.5)).unwrap();
        d.undo();
        assert!(d.can_redo());
        d.apply(opacity(id, 0.7)).unwrap();
        assert!(!d.can_redo());
    }

    #[test]
    fn failed_command_leaves_history_alone() {
        let (mut d, id) = doc();
        d.apply(opacity(id, 0.5)).unwrap();
        d.undo();
        assert!(d.apply(opacity(LayerId(77), 0.1)).is_err());
        assert!(d.can_redo());
    }

    #[test]
    fn slider_drag_is_one_undo_step() {
        let (mut d, id) = doc();
        d.begin_gesture();
        for i in 1..=60 {
            d.apply(opacity(id, 1.0 - f64::from(i) / 100.0)).unwrap();
        }
        d.end_gesture();
        assert_eq!(get_opacity(&d), 0.4);
        assert_eq!(d.undo.len(), 1);
        assert!(d.undo());
        assert_eq!(get_opacity(&d), 1.0);
        assert!(!d.can_undo());
        assert!(d.redo());
        assert_eq!(get_opacity(&d), 0.4);
    }

    #[test]
    fn timing_drag_is_one_undo_step() {
        let (mut d, id) = doc();
        d.begin_gesture();
        for i in 1..=10 {
            let timing = crate::time::Timing {
                in_: f64::from(i),
                ..crate::time::Timing::default()
            };
            d.apply(Command::SetTiming { id, timing }).unwrap();
        }
        d.end_gesture();
        assert_eq!(d.undo.len(), 1);
        assert!(d.undo());
        assert_eq!(d.project().layers[0].timing.in_, 0.0);
    }

    #[test]
    fn batch_drag_keeps_one_inverse() {
        let (mut d, _) = doc();
        let before = d.project().clone();
        d.begin_gesture();
        for i in 1..=30 {
            let cmd = before.head_padding_change(f64::from(i) / 10.0);
            d.apply(cmd).unwrap();
        }
        d.end_gesture();
        assert_eq!(d.project().padding.head, 3.0);
        assert!(
            matches!(&d.undo[0], Command::Batch(cmds) if cmds.len() == 2),
            "the first step's inverse only, not one per step: {:?}",
            d.undo
        );
        assert!(d.undo());
        assert_eq!(*d.project(), before);
    }

    #[test]
    fn mixed_gesture_undoes_in_reverse() {
        let (mut d, id) = doc();
        d.begin_gesture();
        d.apply(opacity(id, 0.5)).unwrap();
        d.apply(Command::SetParam {
            layer: id,
            path: "name".into(),
            value: json!("b"),
        })
        .unwrap();
        d.apply(opacity(id, 0.3)).unwrap();
        d.end_gesture();
        d.undo();
        assert_eq!(get_opacity(&d), 1.0);
        assert_eq!(d.project().layers[0].name, "a");
        d.redo();
        assert_eq!(get_opacity(&d), 0.3);
        assert_eq!(d.project().layers[0].name, "b");
    }

    #[test]
    fn undo_during_gesture_closes_it() {
        let (mut d, id) = doc();
        d.begin_gesture();
        d.apply(opacity(id, 0.5)).unwrap();
        assert!(d.can_undo());
        assert!(d.undo());
        assert!(!d.in_gesture());
        assert_eq!(get_opacity(&d), 1.0);
    }

    #[test]
    fn history_is_capped() {
        let (mut d, id) = doc();
        for i in 0..MAX_UNDO_STEPS + 5 {
            d.apply(opacity(id, i as f64 / 2000.0)).unwrap();
        }
        let mut n = 0;
        while d.undo() {
            n += 1;
        }
        assert_eq!(n, MAX_UNDO_STEPS);
        assert_eq!(get_opacity(&d), 4.0 / 2000.0);
    }

    #[test]
    fn dirty_flag() {
        let (mut d, id) = doc();
        assert!(!d.is_dirty());
        d.alloc_layer_id();
        assert!(!d.is_dirty(), "allocating an ID isn't an edit");
        d.apply(opacity(id, 0.5)).unwrap();
        assert!(d.is_dirty());
        d.mark_saved(d.project().clone());
        assert!(!d.is_dirty());
        assert!(d.can_undo(), "saving without path changes keeps history");
        d.undo();
        assert!(d.is_dirty());
    }

    #[test]
    fn save_that_rewrites_paths_clears_history() {
        let (mut d, id) = doc();
        d.apply(opacity(id, 0.5)).unwrap();
        let mut written = d.project().clone();
        written.audio = Some(crate::project::AudioRef {
            path: "a.flac".into(),
        });
        d.mark_saved(written.clone());
        assert_eq!(d.project(), &written);
        assert!(!d.can_undo());
    }
}
