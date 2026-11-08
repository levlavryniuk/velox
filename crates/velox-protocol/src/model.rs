//! Models and thinking levels.

use std::str::FromStr;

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

/// How much reasoning effort the user asks of a model. Levels are ordered from `Off` up.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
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

impl ThinkingLevel {
    /// Every level, from `Off` up.
    pub const ALL: [Self; 6] = [
        Self::Off,
        Self::Minimal,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::Xhigh,
    ];

    /// The level's name as the config file and the user's screen write it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
        }
    }

    /// The level a model that supports `supported` is run at when `self` is asked for: `self`
    /// when it is supported, else the supported level nearest to it (the lower one on a tie).
    /// A model that supports none does not reason, whatever is asked.
    #[must_use]
    pub fn clamped_to(self, supported: &[Self]) -> Self {
        let distance = |level: Self| (level as u8).abs_diff(self as u8);
        supported
            .iter()
            .copied()
            .min_by_key(|&level| (distance(level), level))
            .unwrap_or(Self::Off)
    }
}

impl FromStr for ThinkingLevel {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|level| level.name() == name)
            .ok_or_else(|| {
                let names = Self::ALL.map(Self::name).join(", ");
                format!("unknown thinking level `{name}`: the levels are {names}")
            })
    }
}

#[cfg(test)]
mod tests {
    use super::ThinkingLevel::{self, High, Low, Medium, Minimal, Off, Xhigh};

    #[test]
    fn a_supported_level_is_kept() {
        assert_eq!(Medium.clamped_to(&[Off, Low, Medium, High]), Medium);
    }

    #[test]
    fn an_unsupported_level_moves_to_the_nearest_one_and_down_on_a_tie() {
        assert_eq!(Xhigh.clamped_to(&[Off, Low, High]), High);
        assert_eq!(Medium.clamped_to(&[Low, High]), Low);
        assert_eq!(Off.clamped_to(&[Minimal, High]), Minimal);
    }

    #[test]
    fn a_model_that_does_not_reason_runs_at_off() {
        assert_eq!(High.clamped_to(&[]), Off);
    }

    #[test]
    fn a_level_is_read_from_its_name() {
        for level in ThinkingLevel::ALL {
            assert_eq!(level.name().parse(), Ok(level));
        }
        assert_eq!(
            "extreme".parse::<ThinkingLevel>(),
            Err("unknown thinking level `extreme`: the levels are off, minimal, low, medium, high, xhigh".to_owned())
        );
    }
}
