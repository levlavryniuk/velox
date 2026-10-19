//! The models API's list of models, mapped to velox's.

use std::collections::BTreeMap;

use serde::Deserialize;
use velox_sdk::{Modality, Model, ModelCost, ThinkingLevel};

use crate::prices;
use crate::thinking::ThinkingSupport;

const DEFAULT_CONTEXT_WINDOW: u32 = 200_000;
const DEFAULT_MAX_OUTPUT: u32 = 8192;

/// One page of `GET /v1/models`.
#[derive(Debug, Deserialize)]
pub(crate) struct Page {
    data: Vec<ModelInfo>,
    #[serde(default)]
    has_more: bool,
    last_id: Option<String>,
}

impl Page {
    /// The `after_id` that fetches the page after this one, if there is one.
    pub(crate) fn next_cursor(&self) -> Option<&str> {
        self.has_more.then_some(self.last_id.as_deref()).flatten()
    }

    /// The usable models of the page.
    pub(crate) fn entries(
        self,
        overrides: &BTreeMap<String, ModelCost>,
    ) -> impl Iterator<Item = Entry> {
        self.data
            .into_iter()
            .filter(|info| info.lifecycle != Lifecycle::Retired)
            .map(|info| {
                let cost = prices::lookup(overrides, &info.id);
                info.into_entry(cost)
            })
    }
}

/// A model, and what the provider needs to know about it to build a request.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub(crate) model: Model,
    pub(crate) thinking: ThinkingSupport,
}

#[derive(Debug, Deserialize)]
struct ModelInfo {
    id: String,
    display_name: String,
    max_input_tokens: Option<u32>,
    max_tokens: Option<u32>,
    #[serde(default)]
    lifecycle: Lifecycle,
    capabilities: Option<Capabilities>,
}

#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Lifecycle {
    #[default]
    Active,
    Deprecated,
    Retired,
    #[serde(other)]
    Unknown,
}

/// The capabilities the provider reads; the API reports many more.
#[derive(Debug, Default, Deserialize)]
struct Capabilities {
    #[serde(default)]
    image_input: Supported,
    #[serde(default)]
    thinking: ThinkingCapability,
    #[serde(default)]
    effort: EffortCapability,
}

#[derive(Debug, Default, Deserialize)]
struct Supported {
    #[serde(default)]
    supported: bool,
}

#[derive(Debug, Default, Deserialize)]
struct ThinkingCapability {
    #[serde(default)]
    types: ThinkingTypes,
}

#[derive(Debug, Default, Deserialize)]
struct ThinkingTypes {
    #[serde(default)]
    adaptive: Supported,
    #[serde(default)]
    enabled: Supported,
    /// Absent from older replies, where a model that thinks can also be told not to.
    disabled: Option<Supported>,
}

#[derive(Debug, Default, Deserialize)]
struct EffortCapability {
    #[serde(default)]
    low: Supported,
    #[serde(default)]
    medium: Supported,
    #[serde(default)]
    high: Supported,
    /// `null` on a model that has no such level.
    xhigh: Option<Supported>,
    #[serde(default)]
    max: Supported,
}

impl ModelInfo {
    fn into_entry(self, cost: Option<ModelCost>) -> Entry {
        let capabilities = self.capabilities.unwrap_or_default();
        let thinking = capabilities.thinking_support();
        let mut input = vec![Modality::Text];
        if capabilities.image_input.supported {
            input.push(Modality::Image);
        }
        Entry {
            model: Model {
                name: self.display_name,
                context_window: self.max_input_tokens.unwrap_or(DEFAULT_CONTEXT_WINDOW),
                max_output: self.max_tokens.unwrap_or(DEFAULT_MAX_OUTPUT),
                input,
                thinking_levels: thinking.levels(),
                cost,
                id: self.id,
            },
            thinking,
        }
    }
}

impl Capabilities {
    /// Decided from what the API says the model accepts, never from its name.
    fn thinking_support(&self) -> ThinkingSupport {
        let types = &self.thinking.types;
        if types.adaptive.supported {
            ThinkingSupport::Adaptive {
                can_disable: types
                    .disabled
                    .as_ref()
                    .is_none_or(|disabled| disabled.supported),
                efforts: self.effort.offered(),
            }
        } else if types.enabled.supported {
            ThinkingSupport::Budgeted
        } else {
            ThinkingSupport::Unsupported
        }
    }
}

impl EffortCapability {
    /// The levels the model offers with the effort value each is sent as. The top level is
    /// `xhigh` where the model has it and `max` where it does not.
    fn offered(&self) -> Vec<(ThinkingLevel, &'static str)> {
        let top = if self.xhigh.as_ref().is_some_and(|xhigh| xhigh.supported) {
            Some("xhigh")
        } else if self.max.supported {
            Some("max")
        } else {
            None
        };
        [
            (ThinkingLevel::Low, self.low.supported.then_some("low")),
            (
                ThinkingLevel::Medium,
                self.medium.supported.then_some("medium"),
            ),
            (ThinkingLevel::High, self.high.supported.then_some("high")),
            (ThinkingLevel::Xhigh, top),
        ]
        .into_iter()
        .filter_map(|(level, effort)| effort.map(|effort| (level, effort)))
        .collect()
    }
}
