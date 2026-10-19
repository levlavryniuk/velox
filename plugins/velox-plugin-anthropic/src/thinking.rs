//! How a model takes thinking, and what a thinking block carries back to the API.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use velox_sdk::ThinkingLevel;

/// The smallest `budget_tokens` the API accepts.
const MIN_BUDGET: u32 = 1024;
/// Room left for the answer when a budget is cut to fit under `max_tokens`.
const MIN_ANSWER: u32 = 1024;

/// How a model takes thinking, as its entry in the models API says it accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ThinkingSupport {
    /// The model does not think.
    Unsupported,
    /// The model decides whether and how much to think (`thinking.type: adaptive`), steered by
    /// the API's `effort` setting, which the thinking levels map onto.
    Adaptive {
        /// Whether `thinking.type: disabled` is accepted. A model that cannot be told not to
        /// think always does.
        can_disable: bool,
        /// The levels the model offers, each with the `output_config.effort` value for it. Empty
        /// when the model has no effort setting, which leaves a single "on".
        efforts: Vec<(ThinkingLevel, &'static str)>,
    },
    /// The model thinks within a token budget the caller sets (`thinking.type: enabled`).
    Budgeted,
}

/// The fields a request carries to ask for a thinking level.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct ThinkingParams {
    /// The request's `thinking` field.
    pub(crate) thinking: Option<Value>,
    /// The request's `output_config.effort` value.
    pub(crate) effort: Option<&'static str>,
}

impl ThinkingSupport {
    /// The levels a user can pick for the model; empty when it does not think.
    pub(crate) fn levels(&self) -> Vec<ThinkingLevel> {
        match self {
            Self::Unsupported => Vec::new(),
            Self::Adaptive {
                can_disable,
                efforts,
            } => {
                let on: Vec<_> = if efforts.is_empty() {
                    vec![ThinkingLevel::High]
                } else {
                    efforts.iter().map(|(level, _)| *level).collect()
                };
                can_disable
                    .then_some(ThinkingLevel::Off)
                    .into_iter()
                    .chain(on)
                    .collect()
            }
            Self::Budgeted => vec![
                ThinkingLevel::Off,
                ThinkingLevel::Minimal,
                ThinkingLevel::Low,
                ThinkingLevel::Medium,
                ThinkingLevel::High,
                ThinkingLevel::Xhigh,
            ],
        }
    }

    /// What to send to run at `level` with at most `max_tokens` of output.
    pub(crate) fn params(&self, level: ThinkingLevel, max_tokens: u32) -> ThinkingParams {
        match self {
            Self::Unsupported => ThinkingParams::default(),
            Self::Adaptive {
                can_disable,
                efforts,
            } => {
                if level == ThinkingLevel::Off {
                    return ThinkingParams {
                        thinking: can_disable.then(|| json!({ "type": "disabled" })),
                        effort: None,
                    };
                }
                ThinkingParams {
                    thinking: Some(json!({ "type": "adaptive" })),
                    effort: efforts
                        .iter()
                        .find(|(offered, _)| *offered == level)
                        .map(|(_, effort)| *effort),
                }
            }
            Self::Budgeted => {
                let budget = budget(level).min(max_tokens.saturating_sub(MIN_ANSWER));
                ThinkingParams {
                    thinking: (level != ThinkingLevel::Off && budget >= MIN_BUDGET)
                        .then(|| json!({ "type": "enabled", "budget_tokens": budget })),
                    effort: None,
                }
            }
        }
    }
}

/// The thinking budget of `level`, before it is cut to fit the request.
fn budget(level: ThinkingLevel) -> u32 {
    match level {
        ThinkingLevel::Off => 0,
        ThinkingLevel::Minimal => 1024,
        ThinkingLevel::Low => 2048,
        ThinkingLevel::Medium => 8192,
        ThinkingLevel::High => 16_384,
        ThinkingLevel::Xhigh => 32_768,
    }
}

/// What the API needs back with a thinking block to accept it in a later request; kept as the
/// block's `provider_data`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum ThinkingData {
    /// The signature that vouches for a `thinking` block's text.
    Signature { signature: String },
    /// The opaque payload of a `redacted_thinking` block.
    Redacted { data: String },
}

impl ThinkingData {
    pub(crate) fn to_value(&self) -> Value {
        // A tagged enum of strings always serializes.
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// The data in `provider_data`, or `None` when it is not ours.
    pub(crate) fn from_value(value: &Value) -> Option<Self> {
        serde_json::from_value(value.clone()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adaptive() -> ThinkingSupport {
        ThinkingSupport::Adaptive {
            can_disable: true,
            efforts: vec![
                (ThinkingLevel::Low, "low"),
                (ThinkingLevel::High, "high"),
                (ThinkingLevel::Xhigh, "max"),
            ],
        }
    }

    #[test]
    fn an_adaptive_model_offers_off_and_the_efforts_it_has() {
        assert_eq!(
            adaptive().levels(),
            [
                ThinkingLevel::Off,
                ThinkingLevel::Low,
                ThinkingLevel::High,
                ThinkingLevel::Xhigh
            ]
        );
    }

    #[test]
    fn a_model_that_cannot_stop_thinking_does_not_offer_off() {
        let always_on = ThinkingSupport::Adaptive {
            can_disable: false,
            efforts: Vec::new(),
        };

        assert_eq!(always_on.levels(), [ThinkingLevel::High]);
        assert_eq!(
            always_on.params(ThinkingLevel::Off, 4096),
            ThinkingParams::default()
        );
    }

    #[test]
    fn adaptive_thinking_sends_the_effort_of_the_level() {
        let params = adaptive().params(ThinkingLevel::Xhigh, 4096);

        assert_eq!(params.thinking, Some(json!({ "type": "adaptive" })));
        assert_eq!(params.effort, Some("max"));
    }

    #[test]
    fn off_tells_an_adaptive_model_not_to_think() {
        let params = adaptive().params(ThinkingLevel::Off, 4096);

        assert_eq!(params.thinking, Some(json!({ "type": "disabled" })));
        assert_eq!(params.effort, None);
    }

    #[test]
    fn a_budget_stays_below_max_tokens_and_leaves_room_for_the_answer() {
        let budgeted = ThinkingSupport::Budgeted;

        let roomy = budgeted.params(ThinkingLevel::High, 32_000);
        let tight = budgeted.params(ThinkingLevel::High, 4096);

        assert_eq!(
            roomy.thinking,
            Some(json!({ "type": "enabled", "budget_tokens": 16_384 }))
        );
        assert_eq!(
            tight.thinking,
            Some(json!({ "type": "enabled", "budget_tokens": 3072 }))
        );
    }

    #[test]
    fn no_thinking_is_requested_when_there_is_no_room_for_the_smallest_budget() {
        let params = ThinkingSupport::Budgeted.params(ThinkingLevel::High, 2000);

        assert_eq!(params, ThinkingParams::default());
        assert_eq!(
            ThinkingSupport::Budgeted.params(ThinkingLevel::Off, 32_000),
            ThinkingParams::default()
        );
    }

    #[test]
    fn thinking_data_round_trips_and_foreign_data_is_not_ours() {
        let data = ThinkingData::Signature {
            signature: "sig".to_owned(),
        };

        assert_eq!(ThinkingData::from_value(&data.to_value()), Some(data));
        assert_eq!(ThinkingData::from_value(&json!("sig")), None);
    }
}
