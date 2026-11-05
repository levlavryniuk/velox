//! Choosing the model and thinking level for the user's next message.
//!
//! A choice is staged here, in the Front-end, and goes to the Core with the message the user
//! submits next: a run adopts it when it takes that message. Choosing never submits, steers,
//! interrupts or restarts a run, so what the footer says the run is using stays true while a
//! choice waits beside it.

use std::io::Write;

use velox_engine::{Core, ModelRef, Selection, Submission};
use velox_protocol::{Model, ThinkingLevel};

use crate::dialog::Dialog;
use crate::footer::level_with_request;
use crate::tui::Tui;

impl<W: Write> Tui<W> {
    /// `text` as the user's message, asking for what they have staged.
    pub(crate) fn submission(&self, text: String) -> Submission {
        let submission = Submission::new(text);
        match &self.staged {
            Some(staged) => submission.with_selection(staged.clone()),
            None => submission,
        }
    }

    /// What the user's next message will run on: what they staged, else the selection in use.
    fn next_selection(&self, core: &Core) -> Selection {
        self.staged.clone().unwrap_or_else(|| core.selection())
    }

    /// What the provider says about `model`, when it has listed it.
    fn described(core: &Core, model: &ModelRef) -> Option<Model> {
        core.models()
            .into_iter()
            .find(|choice| choice.reference == *model)
            .map(|choice| choice.model)
    }

    /// `/model`: puts the models to the user, with the one the next message asks for under the
    /// cursor.
    pub(crate) fn open_models(&mut self, core: &Core) {
        let next = self.next_selection(core);
        match Dialog::models(core.models(), &next.model) {
            Some(dialog) => self.app.open(dialog),
            None => self.app.fail("no provider offers any model"),
        }
    }

    /// `/thinking`: puts the levels the model of the next message supports to the user.
    pub(crate) fn open_thinking(&mut self, core: &Core) {
        let next = self.next_selection(core);
        let Some(model) = Self::described(core, &next.model) else {
            self.app
                .notice("the model is still being listed, its thinking levels are not known yet");
            return;
        };
        if model.thinking_levels.len() > 1 {
            let current = next.level.clamped_to(&model.thinking_levels);
            self.app
                .open(Dialog::levels(&model.thinking_levels, current, None));
        } else {
            self.app.notice(&format!(
                "{} has no thinking levels to choose from",
                model.name
            ));
        }
    }

    /// Stages `model` for the next message, at `level` or the level that message would have run
    /// at. A model the Core could not run is refused and nothing changes.
    pub(crate) async fn stage_model(
        &mut self,
        core: &Core,
        model: ModelRef,
        level: Option<ThinkingLevel>,
    ) {
        if let Err(error) = core.check_model(&model).await {
            self.app.fail(&error.to_string());
            return;
        }
        let level = level.unwrap_or_else(|| self.next_selection(core).level);
        self.stage(core, Selection { model, level });
    }

    /// Stages `level` for the model the next message asks for.
    pub(crate) fn stage_thinking(&mut self, core: &Core, level: ThinkingLevel) {
        let model = self.next_selection(core).model;
        self.stage(core, Selection { model, level });
    }

    fn stage(&mut self, core: &Core, staged: Selection) {
        let model = Self::described(core, &staged.model);
        let said = describe(&staged, model.as_ref());
        self.staged = Some(staged);
        self.show_footer(core);
        self.app.notice(&format!("Next message: {said}"));
    }

    /// Shows the footer for the selection in use, with what is staged beside it while the two
    /// differ.
    pub(crate) fn show_footer(&mut self, core: &Core) {
        let working = core.selection();
        self.app.select(&working, core.model().as_ref());
        self.drop_staged_once_taken(core, &working);
        let described = self
            .staged
            .as_ref()
            .and_then(|staged| Self::described(core, &staged.model));
        self.app.stage(self.staged.as_ref(), described.as_ref());
    }

    /// A staged choice the run is using, with no submitted message still to bring another, has
    /// been taken: nothing is staged any more.
    fn drop_staged_once_taken(&mut self, core: &Core, working: &Selection) {
        let Some(staged) = &self.staged else { return };
        if self.app.has_queued_steers() || staged.model != working.model {
            return;
        }
        let model = Self::described(core, &staged.model);
        if effective_level(staged, model.as_ref()) == working.level {
            self.staged = None;
        }
    }
}

/// The level `selection` runs at: what was asked for, as far as the model can, or as asked when
/// its provider has not listed it yet.
fn effective_level(selection: &Selection, model: Option<&Model>) -> ThinkingLevel {
    match model {
        Some(model) => selection.level.clamped_to(&model.thinking_levels),
        None => selection.level,
    }
}

/// `selection` as the notice after choosing it says it: the level, when the model reasons, with
/// what was asked for beside it if the model could not run at it.
fn describe(selection: &Selection, model: Option<&Model>) -> String {
    match model.filter(|model| !model.thinking_levels.is_empty()) {
        Some(_) => format!(
            "{} ({})",
            selection.model,
            level_with_request(effective_level(selection, model), selection.level)
        ),
        None => selection.model.to_string(),
    }
}
