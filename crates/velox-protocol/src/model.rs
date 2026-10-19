//! Models and thinking levels.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::cost::ModelCost;

/// A selectable LLM offered by a provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Model {
    /// The id the provider knows the model by; the Core addresses it as `provider_id/model_id`.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Context window in tokens.
    pub context_window: u32,
    /// Maximum output tokens.
    pub max_output: u32,
    /// What the model accepts as input.
    pub input: Vec<Modality>,
    /// The thinking levels the model supports; empty for a non-reasoning model.
    pub thinking_levels: Vec<ThinkingLevel>,
    /// What its tokens cost; `None` when the provider has no cost rates for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<ModelCost>,
}

/// A kind of input a model accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Modality {
    /// Text.
    Text,
    /// Images.
    Image,
}

/// How much reasoning effort the user asks of a model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingLevel {
    /// No reasoning.
    #[default]
    Off,
    /// Minimal effort.
    Minimal,
    /// Low effort.
    Low,
    /// Medium effort.
    Medium,
    /// High effort.
    High,
    /// Highest effort.
    Xhigh,
}
