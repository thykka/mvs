//! The unsaved-changes prompt: closing the window or opening another
//! project with the dirty flag set asks first (`project-model.md` →
//! Unsaved changes).

use eframe::egui;

/// What waits on the prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    Close,
    Open,
}

/// The user's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Save,
    DontSave,
    Cancel,
}

#[derive(Default)]
pub struct UnsavedPrompt {
    waiting: Option<After>,
    /// Set once closing was allowed: the next close request goes through.
    closing: bool,
}

impl UnsavedPrompt {
    pub fn is_open(&self) -> bool {
        self.waiting.is_some()
    }

    pub fn ask(&mut self, after: After) {
        self.waiting = Some(after);
    }

    /// Whether a close request must be cancelled and asked about first.
    /// Asks when it must.
    pub fn stops_close(&mut self, dirty: bool) -> bool {
        let stop = dirty && !self.closing;
        if stop {
            self.ask(After::Close);
        }
        stop
    }

    /// Shows the prompt while it waits, and returns the answer once given.
    /// `name` is the project's file name, if it has one.
    pub fn show(&mut self, ctx: &egui::Context, name: Option<&str>) -> Option<(After, Choice)> {
        let after = self.waiting?;
        let before = match after {
            After::Close => "closing",
            After::Open => "opening another project",
        };
        let question = match name {
            Some(n) => format!("Save the changes to {n} before {before}?"),
            None => format!("Save the changes before {before}?"),
        };
        let mut choice = None;
        let response = egui::Modal::new(egui::Id::unique("unsaved changes")).show(ctx, |ui| {
            ui.heading("Unsaved changes");
            ui.label(question);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(Choice::Save);
                }
                if ui.button("Don't save").clicked() {
                    choice = Some(Choice::DontSave);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(Choice::Cancel);
                }
            });
        });
        // Escape or a click outside.
        if choice.is_none() && response.should_close() {
            choice = Some(Choice::Cancel);
        }
        let choice = choice?;
        self.waiting = None;
        Some((after, choice))
    }

    /// Whether `after` goes ahead given `choice`. `saved`: for Save,
    /// whether the save left the project clean.
    pub fn proceeds(&mut self, after: After, choice: Choice, saved: bool) -> bool {
        let go = match choice {
            Choice::Save => saved,
            Choice::DontSave => true,
            Choice::Cancel => false,
        };
        if go && after == After::Close {
            self.closing = true;
        }
        go
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_project_closes_without_asking() {
        let mut p = UnsavedPrompt::default();
        assert!(!p.stops_close(false));
        assert!(!p.is_open());
    }

    #[test]
    fn a_dirty_project_asks_once_then_lets_the_close_through() {
        let mut p = UnsavedPrompt::default();
        assert!(p.stops_close(true));
        assert!(p.is_open());
        p.waiting = None;
        assert!(p.proceeds(After::Close, Choice::DontSave, false));
        assert!(
            !p.stops_close(true),
            "the allowed close isn't stopped again"
        );
    }

    #[test]
    fn a_failed_save_or_cancel_goes_nowhere() {
        let mut p = UnsavedPrompt::default();
        assert!(!p.proceeds(After::Close, Choice::Save, false));
        assert!(!p.proceeds(After::Close, Choice::Cancel, true));
        assert!(p.stops_close(true), "still asks next time");
    }

    #[test]
    fn a_successful_save_goes_ahead() {
        let mut p = UnsavedPrompt::default();
        assert!(p.proceeds(After::Open, Choice::Save, true));
        assert!(
            p.stops_close(true),
            "opening doesn't allow a later close unasked"
        );
    }
}
