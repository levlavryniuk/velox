//! Choosing the model and thinking level for the user's next message.
//!
//! A choice is staged here, in the Front-end, and goes to the Core with the message the user
//! submits next: a run adopts it when it takes that message. Choosing never submits, steers,
//! interrupts or restarts a run. The footer shows the user's choice, not the run's selection.
//!
//! The user's favourite models are what cycling goes through, and a favourite remembers the
//! thinking level the user last asked of it, which choosing it brings back.

use std::io::Write;

use velox_engine::{Core, ModelRef, Selection, Submission};
use velox_protocol::{Model, TextWithImages, ThinkingLevel};

use crate::app::Direction;
use crate::dialog::Dialog;
use crate::footer::effective_level;
use crate::keymap::ModelPickerAction;
use crate::tui::Tui;

impl<W: Write> Tui<W> {
    /// `message` as the user's message, asking for what they have staged.
    pub(crate) fn submission(&self, message: TextWithImages) -> Submission {
        let submission = Submission::new(message);
        match &self.staged {
            Some(staged) => submission.with_selection(staged.clone()),
            None => submission,
        }
    }

    /// What the user's next message will run on: what they staged, else the working selection.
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

    /// The next message's selection and what the provider says about its model, or a notice that
    /// the levels of the model are not known yet, for as long as the provider has not listed it.
    fn next_model_with_levels(&mut self, core: &Core) -> Option<(Selection, Model)> {
        let next = self.next_selection(core);
        let model = Self::described(core, &next.model);
        if model.is_none() {
            self.app
                .notice("the model is still being listed, its thinking levels are not known yet");
        }
        model.map(|model| (next, model))
    }

    /// `/model`: puts the models to the user, favourites first, with the one the next message
    /// asks for under the cursor.
    pub(crate) fn open_models(&mut self, core: &Core) {
        let next = self.next_selection(core);
        match Dialog::models_with_favourites(&core.models(), &core.favourites(), &next.model) {
            Some(dialog) => self.app.open(dialog),
            None => self.app.fail("no provider offers any model"),
        }
    }

    /// `/thinking`: puts the levels the model of the next message supports to the user.
    pub(crate) fn open_thinking(&mut self, core: &Core) {
        let Some((next, model)) = self.next_model_with_levels(core) else {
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

    /// Stages `model` for the next message, at `level` or else at the level it is asked for
    /// when it is chosen: the one saved for it, when it is a favourite, and for any other model
    /// the one the next message would have run at. A level given is saved for the model too, if
    /// it is a favourite. A model the catalog does not offer right now is said so, and one the
    /// Core could not run is refused: nothing changes either way.
    pub(crate) async fn stage_model(
        &mut self,
        core: &Core,
        model: ModelRef,
        level: Option<ThinkingLevel>,
    ) {
        if !core.models().iter().any(|choice| choice.reference == model) {
            self.app.notice(&format!(
                "{model} is not among the models on offer right now"
            ));
            return;
        }
        if let Err(error) = core.check_model(&model).await {
            self.app.fail(&error.to_string());
            return;
        }
        let chosen = level.unwrap_or_else(|| self.level_of_choosing(core, &model));
        self.stage(
            core,
            Selection {
                model: model.clone(),
                level: chosen,
            },
        );
        if let Some(level) = level {
            self.remember_level(core, &model, level).await;
        }
    }

    /// The level `model` is asked for when it is chosen without one: a favourite goes back to the
    /// level saved for it, or to the one the config asks for when it has none, and any other
    /// model keeps the level that is staged. What is asked for is not clamped here: the model it
    /// is for shows what it runs at, and what was asked for stays asked for.
    fn level_of_choosing(&self, core: &Core, model: &ModelRef) -> ThinkingLevel {
        match core.favourite(model) {
            Some(favourite) => favourite
                .thinking
                .unwrap_or_else(|| core.default_thinking()),
            None => self.next_selection(core).level,
        }
    }

    /// Stages `level` for the model the next message asks for, and saves it for the model to be
    /// asked at again if it is a favourite.
    pub(crate) async fn stage_thinking(&mut self, core: &Core, level: ThinkingLevel) {
        let model = self.next_selection(core).model;
        self.stage(
            core,
            Selection {
                model: model.clone(),
                level,
            },
        );
        self.remember_level(core, &model, level).await;
    }

    /// Saves `level` as the one `model` is asked for when it is chosen, if it is a favourite. The
    /// level is staged whether or not that could be saved, and the user is told when it could not.
    async fn remember_level(&mut self, core: &Core, model: &ModelRef, level: ThinkingLevel) {
        if core.favourite(model).is_some()
            && let Err(error) = core.set_favourite_thinking(model, level).await
        {
            self.app.fail(&format!(
                "thinking changed, favourite preference not saved: {error}"
            ));
        }
    }

    /// Stages the favourite after (or before) the one the next message asks for, wrapping round
    /// at either end. A favourite the catalog does not offer is skipped; one that is offered but
    /// cannot be chosen, for want of a credential, is an error, and nothing is skipped past it.
    pub(crate) async fn cycle_model(&mut self, core: &Core, direction: Direction) {
        let current = self.next_selection(core).model;
        let offered = core.models();
        let eligible: Vec<ModelRef> = core
            .favourites()
            .into_iter()
            .map(|favourite| favourite.model)
            .filter(|model| offered.iter().any(|choice| choice.reference == *model))
            .collect();
        let Some(target) = cycled(&eligible, &current, direction) else {
            self.notice_no_favourites();
            return;
        };
        if *target != current {
            self.stage_model(core, target.clone(), None).await;
        }
    }

    fn notice_no_favourites(&mut self) {
        let how = match self.app.key_label(ModelPickerAction::ToggleFavourite) {
            Some(key) => format!("mark some with {key} in the model picker"),
            None => "mark some in the model picker".to_owned(),
        };
        self.app
            .notice(&format!("no favourite model to cycle to: {how}"));
    }

    /// Stages the thinking level after the one the next message asks for among those its model
    /// supports, wrapping round after the last.
    pub(crate) async fn cycle_thinking(&mut self, core: &Core) {
        let Some((next, model)) = self.next_model_with_levels(core) else {
            return;
        };
        let mut levels = model.thinking_levels.clone();
        levels.sort_unstable();
        levels.dedup();
        if levels.len() < 2 {
            self.app.notice(&format!(
                "{} has no thinking levels to cycle through",
                model.name
            ));
            return;
        }
        let current = next.level.clamped_to(&levels);
        let after = levels
            .iter()
            .position(|level| *level == current)
            .map_or(0, |at| at + 1);
        if let Some(level) = levels.get(after % levels.len()) {
            self.stage_thinking(core, *level).await;
        }
    }

    /// Marks `model` as a favourite, or takes the mark off, and lists the models again in the
    /// groups that now hold. Neither chooses the model nor closes the list.
    pub(crate) async fn toggle_favourite(&mut self, core: &Core, model: &ModelRef) {
        let saved = if core.favourite(model).is_some() {
            core.unmark_favourite(model).await
        } else {
            core.mark_favourite(model).await
        };
        match saved {
            Ok(()) => self.app.regroup_models(&core.models(), &core.favourites()),
            Err(error) => self.app.fail(&error.to_string()),
        }
    }

    fn stage(&mut self, core: &Core, staged: Selection) {
        self.staged = Some(staged);
        self.show_footer(core);
    }

    /// Shows the user's selection, keeping message-bound adoption out of the presentation.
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

/// The model `direction` of `current` among `models`, wrapping round at the ends. From a model
/// that is not among them, next is the first and previous the last. `None` when there are none.
fn cycled<'a>(
    models: &'a [ModelRef],
    current: &ModelRef,
    direction: Direction,
) -> Option<&'a ModelRef> {
    let last = models.len().checked_sub(1)?;
    let target = match (models.iter().position(|model| model == current), direction) {
        (Some(at), Direction::Next) => (at + 1) % models.len(),
        (Some(at), Direction::Previous) => at.checked_sub(1).unwrap_or(last),
        (None, Direction::Next) => 0,
        (None, Direction::Previous) => last,
    };
    models.get(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models(names: &[&str]) -> Vec<ModelRef> {
        names.iter().map(|name| name.parse().unwrap()).collect()
    }

    fn cycle(list: &[&str], current: &str, direction: Direction) -> Option<String> {
        cycled(&models(list), &current.parse().unwrap(), direction).map(ToString::to_string)
    }

    #[test]
    fn cycling_wraps_round_at_both_ends() {
        let list = ["a/1", "a/2", "a/3"];

        assert_eq!(cycle(&list, "a/1", Direction::Next).as_deref(), Some("a/2"));
        assert_eq!(cycle(&list, "a/3", Direction::Next).as_deref(), Some("a/1"));
        assert_eq!(
            cycle(&list, "a/2", Direction::Previous).as_deref(),
            Some("a/1")
        );
        assert_eq!(
            cycle(&list, "a/1", Direction::Previous).as_deref(),
            Some("a/3")
        );
    }

    #[test]
    fn from_a_model_that_is_not_in_the_list_next_is_the_first_and_previous_the_last() {
        let list = ["a/1", "a/2", "a/3"];

        assert_eq!(cycle(&list, "b/x", Direction::Next).as_deref(), Some("a/1"));
        assert_eq!(
            cycle(&list, "b/x", Direction::Previous).as_deref(),
            Some("a/3")
        );
    }

    #[test]
    fn a_list_of_one_cycles_to_itself_and_an_empty_one_to_nothing() {
        assert_eq!(
            cycle(&["a/1"], "a/1", Direction::Next).as_deref(),
            Some("a/1")
        );
        assert_eq!(
            cycle(&["a/1"], "b/x", Direction::Previous).as_deref(),
            Some("a/1")
        );
        assert_eq!(cycle(&[], "a/1", Direction::Next), None);
    }
}
