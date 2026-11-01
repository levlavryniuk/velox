//! The models this provider offers.
//!
//! The API's models list holds ids and nothing else, so for an API key the catalog is a snapshot
//! built into velox, which `[plugin.config]` adds to. The subscription backend lists its models
//! with their capabilities (see `discovery`), and the snapshot stands in when it cannot be asked.

use velox_sdk::ThinkingLevel::{High, Low, Medium, Minimal, Off, Xhigh};
use velox_sdk::{CostRates, Modality, Model, ModelCost, ThinkingLevel};

/// How a model's tokens are paid for: the list prices of the API, or the flat rate of a
/// ChatGPT subscription, which has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Billing {
    /// By the token, at the API's list prices.
    PerToken,
    /// Included in the subscription.
    Subscription,
}

/// Which backends serve a model.
#[derive(Clone, Copy)]
enum Served {
    Both,
    ApiOnly,
}

/// One row of the built-in table.
struct Row {
    id: &'static str,
    name: &'static str,
    served: Served,
    context_window: u32,
    max_output: u32,
    vision: bool,
    levels: &'static [ThinkingLevel],
    /// Dollars per million tokens: input, output and cache reads. Unknown for the newest models.
    price: Option<(f64, f64, f64)>,
}

const GPT5_CONTEXT: u32 = 400_000;
/// The output limit of the GPT-5 models and those since.
pub(crate) const MAX_OUTPUT: u32 = 128_000;
/// The window the newest models are known to give in Codex; the API may allow more.
const CODEX_CONTEXT: u32 = 272_000;

const fn row(
    id: &'static str,
    name: &'static str,
    served: Served,
    levels: &'static [ThinkingLevel],
    price: Option<(f64, f64, f64)>,
) -> Row {
    Row {
        id,
        name,
        served,
        context_window: GPT5_CONTEXT,
        max_output: MAX_OUTPUT,
        vision: true,
        levels,
        price,
    }
}

/// A row for a model whose window is the Codex one.
const fn codex_row(
    id: &'static str,
    name: &'static str,
    served: Served,
    levels: &'static [ThinkingLevel],
    price: Option<(f64, f64, f64)>,
) -> Row {
    Row {
        context_window: CODEX_CONTEXT,
        ..row(id, name, served, levels, price)
    }
}

/// Prices are dollars per million tokens, from OpenAI's published rate cards. The reasoning
/// levels are the `reasoning.effort` values each model accepts.
const BUILT_IN: &[Row] = &[
    // The Core's fixed scale ends at xhigh, so it cannot yet offer upstream max and ultra.
    codex_row(
        "gpt-6.1-sol",
        "GPT-6.1-Sol",
        Served::Both,
        &[Low, Medium, High, Xhigh],
        Some((2.0, 10.0, 0.1)),
    ),
    codex_row(
        "gpt-6-astra",
        "GPT-6-Astra",
        Served::Both,
        &[Low, Medium, High, Xhigh],
        Some((10.0, 50.0, 1.0)),
    ),
    codex_row(
        "gpt-6-sol",
        "GPT-6-Sol",
        Served::Both,
        &[Low, Medium, High, Xhigh],
        Some((2.0, 10.0, 0.2)),
    ),
    codex_row(
        "gpt-6-luna",
        "GPT-6-Luna",
        Served::Both,
        &[Low, Medium, High, Xhigh],
        Some((0.1, 0.5, 0.01)),
    ),
    codex_row(
        "gpt-5.6-sol",
        "GPT-5.6-Sol",
        Served::Both,
        &[Low, Medium, High, Xhigh],
        Some((4.0, 20.0, 0.4)),
    ),
    codex_row(
        "gpt-5.6-terra",
        "GPT-5.6-Terra",
        Served::Both,
        &[Low, Medium, High, Xhigh],
        Some((2.0, 12.0, 0.2)),
    ),
    codex_row(
        "gpt-5.6-luna",
        "GPT-5.6-Luna",
        Served::Both,
        &[Low, Medium, High, Xhigh],
        Some((0.2, 1.2, 0.02)),
    ),
    codex_row(
        "gpt-5.5",
        "GPT-5.5",
        Served::Both,
        &[Low, Medium, High, Xhigh],
        Some((5.0, 30.0, 0.5)),
    ),
    row(
        "gpt-5.4",
        "GPT-5.4",
        Served::ApiOnly,
        &[Off, Low, Medium, High, Xhigh],
        None,
    ),
    row(
        "gpt-5.4-mini",
        "GPT-5.4 mini",
        Served::ApiOnly,
        &[Off, Low, Medium, High, Xhigh],
        None,
    ),
    row(
        "gpt-5.3-codex",
        "GPT-5.3 Codex",
        Served::ApiOnly,
        &[Low, Medium, High, Xhigh],
        None,
    ),
    row(
        "gpt-5.2",
        "GPT-5.2",
        Served::ApiOnly,
        &[Off, Low, Medium, High, Xhigh],
        Some((1.75, 14.0, 0.175)),
    ),
    row(
        "gpt-5.2-codex",
        "GPT-5.2 Codex",
        Served::ApiOnly,
        &[Low, Medium, High, Xhigh],
        Some((1.75, 14.0, 0.175)),
    ),
    row(
        "gpt-5.1",
        "GPT-5.1",
        Served::ApiOnly,
        &[Off, Low, Medium, High],
        Some((1.25, 10.0, 0.125)),
    ),
    row(
        "gpt-5.1-codex-max",
        "GPT-5.1 Codex Max",
        Served::ApiOnly,
        &[Low, Medium, High, Xhigh],
        Some((1.25, 10.0, 0.125)),
    ),
    row(
        "gpt-5.1-codex-mini",
        "GPT-5.1 Codex mini",
        Served::ApiOnly,
        &[Medium, High],
        Some((0.25, 2.0, 0.025)),
    ),
    row(
        "gpt-5.1-codex",
        "GPT-5.1 Codex",
        Served::ApiOnly,
        &[Low, Medium, High],
        Some((1.25, 10.0, 0.125)),
    ),
    row(
        "gpt-5",
        "GPT-5",
        Served::ApiOnly,
        &[Minimal, Low, Medium, High],
        Some((1.25, 10.0, 0.125)),
    ),
    row(
        "gpt-5-mini",
        "GPT-5 mini",
        Served::ApiOnly,
        &[Minimal, Low, Medium, High],
        Some((0.25, 2.0, 0.025)),
    ),
    row(
        "gpt-5-nano",
        "GPT-5 nano",
        Served::ApiOnly,
        &[Minimal, Low, Medium, High],
        Some((0.05, 0.4, 0.005)),
    ),
    Row {
        context_window: 1_047_576,
        max_output: 32_768,
        ..row(
            "gpt-4.1",
            "GPT-4.1",
            Served::ApiOnly,
            &[],
            Some((2.0, 8.0, 0.5)),
        )
    },
    Row {
        context_window: 1_047_576,
        max_output: 32_768,
        ..row(
            "gpt-4.1-mini",
            "GPT-4.1 mini",
            Served::ApiOnly,
            &[],
            Some((0.4, 1.6, 0.1)),
        )
    },
];

impl Row {
    fn served_with(&self, billing: Billing) -> bool {
        match (self.served, billing) {
            (Served::Both, _) | (Served::ApiOnly, Billing::PerToken) => true,
            (Served::ApiOnly, Billing::Subscription) => false,
        }
    }

    fn model(&self, billing: Billing) -> Model {
        let mut input = vec![Modality::Text];
        if self.vision {
            input.push(Modality::Image);
        }
        let cost = match billing {
            Billing::PerToken => self.price,
            Billing::Subscription => None,
        };
        Model {
            id: self.id.to_owned(),
            name: self.name.to_owned(),
            context_window: self.context_window,
            max_output: self.max_output,
            input,
            thinking_levels: self.levels.to_vec(),
            cost: cost.map(|(input, output, cache_read)| ModelCost {
                rates: CostRates {
                    input,
                    output,
                    cache_read,
                    // OpenAI caches on its own and reports no cache writes.
                    cache_write: 0.0,
                    cache_write_1h: 0.0,
                },
                tiers: Vec::new(),
            }),
        }
    }
}

/// The models of the built-in snapshot that `billing` can use.
pub(crate) fn built_in(billing: Billing) -> Vec<Model> {
    BUILT_IN
        .iter()
        .filter(|row| row.served_with(billing))
        .map(|row| row.model(billing))
        .collect()
}

/// `models`, with `added` replacing any of them that has the same id and the rest following.
pub(crate) fn with_added(mut models: Vec<Model>, added: &[Model]) -> Vec<Model> {
    for model in added {
        match models.iter_mut().find(|known| known.id == model.id) {
            Some(known) => *known = model.clone(),
            None => models.push(model.clone()),
        }
    }
    models
}
