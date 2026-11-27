//! The models `/model` puts to the user: their favourites first, in the order they marked them,
//! then every other model the providers offer.
//!
//! Marking and unmarking a favourite happens here and changes neither what is chosen nor whether
//! the list is open; it only moves the model from one group to the other, and the cursor goes with
//! it.

use crossterm::event::KeyEvent;
use velox_engine::{Favourite, ModelChoice, ModelRef};
use velox_protocol::{Modality, Model};

use crate::footer::tokens;
use crate::keymap::{Keymap, ModelPickerAction, Reaction};
use crate::picker::{Entry, Pick, Picker, View};
use crate::scroll::Way;
use crate::style::{Line, Role, Span, Style};

/// The headings of the two groups, in the order they are listed in.
const GROUPS: [&str; 2] = ["Favourites", "Other models"];
const FAVOURITES: usize = 0;
const OTHERS: usize = 1;

/// A model in the list, which is there whether or not a provider offers it now.
#[derive(Clone)]
struct Listed {
    model: ModelRef,
    favourite: bool,
}

/// What a key did to the list of models.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ModelPick {
    /// The list is still open.
    Open,
    /// The user chose this model.
    Chosen(ModelRef),
    /// The user asked to mark this model as a favourite, or to take the mark off. The list is
    /// still open.
    Toggled(ModelRef),
    /// The user gave up.
    Cancelled,
    /// The user scrolled the conversation behind the list, this way.
    Scrolled(Way),
}

pub(crate) struct ModelPicker {
    picker: Picker<Listed>,
    /// Whether the user can mark and unmark favourites here, which is so wherever there is a
    /// session whose favourites they are.
    markable: bool,
}

impl ModelPicker {
    /// The models to choose from, with `current` under the cursor. With `favourites`, those are
    /// listed first, in their order, whether or not `models` has them, and the user can mark and
    /// unmark favourites here; without, there are none to speak of, as when a model is chosen
    /// before there is a session.
    pub(crate) fn new(
        models: &[ModelChoice],
        favourites: Option<&[Favourite]>,
        current: &ModelRef,
    ) -> Self {
        let entries = entries(models, favourites.unwrap_or_default());
        let selected = entries
            .iter()
            .position(|entry| entry.value.model == *current)
            .unwrap_or_default();
        let picker = Picker::new("Model", entries, selected).grouped(&GROUPS, |listed| {
            if listed.favourite { FAVOURITES } else { OTHERS }
        });
        let markable = favourites.is_some();
        let picker = if markable {
            picker.hinting(ModelPickerAction::ToggleFavourite, "favourite")
        } else {
            picker
        };
        Self { picker, markable }
    }

    /// Lists the models again as `favourites` have them, with the filter and the model under the
    /// cursor as they were.
    pub(crate) fn regroup(&mut self, models: &[ModelChoice], favourites: &[Favourite]) {
        let focused = self
            .picker
            .under_cursor()
            .map(|option| option.model.clone());
        self.picker
            .replace_entries(entries(models, favourites), |option| {
                Some(&option.model) == focused.as_ref()
            });
    }

    pub(crate) fn handle(&mut self, key: KeyEvent, keymap: &Keymap) -> ModelPick {
        let markable = self.markable;
        let mut toggled = None;
        let pick =
            self.picker.handle_with(
                key,
                keymap,
                |picker, action: ModelPickerAction| match action {
                    ModelPickerAction::ToggleFavourite => {
                        toggle(picker.under_cursor().filter(|_| markable), &mut toggled)
                    }
                },
            );
        match (pick, toggled) {
            (_, Some(model)) => ModelPick::Toggled(model),
            (Pick::Open, None) => ModelPick::Open,
            (Pick::Scrolled(way), None) => ModelPick::Scrolled(way),
            (Pick::Chosen(option), None) => ModelPick::Chosen(option.model),
            (Pick::Cancelled, None) => ModelPick::Cancelled,
        }
    }

    pub(crate) fn paste(&mut self, text: &str) {
        self.picker.paste(text);
    }

    pub(crate) fn view(&self, width: usize, height: usize, keymap: &Keymap) -> View {
        self.picker.view(width, height, keymap)
    }
}

/// Asks for the mark of `focused` to be toggled and says the key acted; declines when no model is
/// there to have it.
fn toggle(focused: Option<&Listed>, toggled: &mut Option<ModelRef>) -> Reaction<Pick<Listed>> {
    match focused {
        Some(option) => {
            *toggled = Some(option.model.clone());
            Reaction::Acts(Pick::Open)
        }
        None => Reaction::Declines,
    }
}

/// The favourites, in their order, then the models that are not, in the providers' order.
fn entries(models: &[ModelChoice], favourites: &[Favourite]) -> Vec<Entry<Listed>> {
    let marked = favourites.iter().map(|favourite| &favourite.model);
    let others = models
        .iter()
        .map(|choice| &choice.reference)
        .filter(|model| !marked.clone().any(|marked| marked == *model));
    let listed = marked
        .clone()
        .map(|model| (model, true))
        .chain(others.map(|model| (model, false)));
    listed
        .map(|(model, favourite)| {
            let offered = models
                .iter()
                .find(|choice| choice.reference == *model)
                .ok_or_else(|| unavailable_because(model, models));
            entry(model, favourite, offered)
        })
        .collect()
}

/// `model` as a line of the list: with what the provider says about it, or else why that is
/// missing.
fn entry(
    model: &ModelRef,
    favourite: bool,
    offered: Result<&ModelChoice, String>,
) -> Entry<Listed> {
    let (note, detail) = match offered {
        Ok(choice) => (
            tokens(u64::from(choice.model.context_window)),
            model_detail(&choice.model),
        ),
        Err(reason) => (
            "unavailable".to_owned(),
            vec![Line::styled(&reason, Style::of(Role::Muted))],
        ),
    };
    Entry {
        label: model.to_string(),
        note,
        detail,
        trail: Vec::new(),
        value: Listed {
            model: model.clone(),
            favourite,
        },
    }
}

/// Why no provider offers `model`: its provider is not there at all, or it does not list it.
fn unavailable_because(model: &ModelRef, models: &[ModelChoice]) -> String {
    let provider_is_loaded = models
        .iter()
        .any(|choice| choice.reference.provider == model.provider);
    if provider_is_loaded {
        format!("{} does not offer this model", model.provider)
    } else {
        format!("the provider {} is not loaded", model.provider)
    }
}

/// What the detail pane says about `model`.
fn model_detail(model: &Model) -> Vec<Line> {
    let muted = Style::of(Role::Muted);
    let line = |text: String| Line::styled(&text, muted);
    let mut lines = vec![Line::new(vec![Span::new(&model.name, Style::PLAIN.bold())])];
    lines.push(line(format!(
        "context {} · output up to {}",
        tokens(u64::from(model.context_window)),
        tokens(u64::from(model.max_output))
    )));
    lines.push(line(match &model.cost {
        Some(cost) => format!(
            "${} in · ${} out · ${} cached, per 1M tokens",
            money(cost.rates.input),
            money(cost.rates.output),
            money(cost.rates.cache_read)
        ),
        None => "no cost rates".to_owned(),
    }));
    let vision = if model.input.contains(&Modality::Image) {
        "text and images"
    } else {
        "text only"
    };
    let levels = if model.thinking_levels.is_empty() {
        "no thinking".to_owned()
    } else {
        let names: Vec<_> = model.thinking_levels.iter().map(|l| l.name()).collect();
        format!("thinking: {}", names.join(", "))
    };
    lines.push(line(format!("{vision} · {levels}")));
    lines
}

/// A price in dollars without trailing zeros: `3`, `0.5`, `0.125`.
fn money(dollars: f64) -> String {
    let text = format!("{dollars:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_price_drops_its_trailing_zeros() {
        assert_eq!(money(3.0), "3");
        assert_eq!(money(0.5), "0.5");
        assert_eq!(money(0.125), "0.125");
    }
}
