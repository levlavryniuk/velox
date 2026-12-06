//! Asking an endpoint which models it serves: `GET {base_url}/models`, which Ollama, vLLM,
//! `OpenRouter` and most other OpenAI-compatible servers answer.

use serde::{Deserialize, Deserializer};
use serde_json::Value;
use velox_sdk::{CostRates, Modality, Model, ModelCost, ThinkingLevel};

const TOKENS_PER_MILLION: f64 = 1_000_000.0;

use crate::config::{DEFAULT_CONTEXT_WINDOW, DEFAULT_MAX_OUTPUT};

/// The body of the models endpoint. Only the OpenAI field `id` is always there; the rest is
/// what `OpenRouter` adds, used when present.
///
/// Each model is read on its own: one that has no `id` is left out, and a field of one that
/// does not fit is read as absent, so a single odd model never fails the whole listing.
#[derive(Deserialize)]
pub(crate) struct Listing {
    data: Vec<Value>,
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    #[serde(default, deserialize_with = "or_absent")]
    name: Option<String>,
    #[serde(default, deserialize_with = "or_absent")]
    context_length: Option<u32>,
    #[serde(default, deserialize_with = "or_absent")]
    architecture: Option<Architecture>,
    #[serde(default, deserialize_with = "or_absent")]
    top_provider: Option<TopProvider>,
    #[serde(default, deserialize_with = "or_absent")]
    pricing: Option<Pricing>,
}

/// Reads a field that does not fit its type as absent.
fn or_absent<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: for<'a> Deserialize<'a>,
{
    let value = Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

#[derive(Deserialize)]
struct Architecture {
    #[serde(default)]
    input_modalities: Vec<String>,
}

#[derive(Deserialize)]
struct TopProvider {
    #[serde(default, deserialize_with = "or_absent")]
    max_completion_tokens: Option<u32>,
}

/// The token prices `OpenRouter` adds to its model listings, in dollars per token.
#[derive(Deserialize)]
struct Pricing {
    prompt: Rate,
    completion: Rate,
    #[serde(default, deserialize_with = "or_absent")]
    input_cache_read: Option<Rate>,
    #[serde(default, deserialize_with = "or_absent")]
    input_cache_write: Option<Rate>,
}

/// A price in dollars per token: `OpenRouter` sends a decimal string, other servers a number.
#[derive(Deserialize)]
#[serde(untagged)]
enum Rate {
    Text(String),
    Number(f64),
}

impl Rate {
    /// Parses one non-negative, finite rate and scales it to dollars per million tokens.
    fn per_million(&self) -> Option<f64> {
        let per_token = match self {
            Self::Text(text) => text.parse::<f64>().ok()?,
            Self::Number(number) => *number,
        };
        let per_million = per_token * TOKENS_PER_MILLION;
        (per_token.is_finite() && per_token >= 0.0 && per_million.is_finite())
            .then_some(per_million)
    }
}

impl Pricing {
    /// Converts `OpenRouter`'s decimal strings to velox's dollars-per-million-token rates.
    fn into_cost(self) -> Option<ModelCost> {
        Some(ModelCost {
            rates: CostRates {
                input: self.prompt.per_million()?,
                output: self.completion.per_million()?,
                cache_read: self
                    .input_cache_read
                    .as_ref()
                    .and_then(Rate::per_million)
                    .unwrap_or(0.0),
                cache_write: self
                    .input_cache_write
                    .as_ref()
                    .and_then(Rate::per_million)
                    .unwrap_or(0.0),
                cache_write_1h: 0.0,
            },
            tiers: Vec::new(),
        })
    }
}

impl Listing {
    pub(crate) fn into_models(self) -> Vec<Model> {
        self.data
            .into_iter()
            .filter_map(|value| serde_json::from_value::<Listed>(value).ok())
            .map(Listed::into_model)
            .collect()
    }
}

impl Listed {
    fn into_model(self) -> Model {
        let context_window = self.context_length.unwrap_or(DEFAULT_CONTEXT_WINDOW);
        let max_output = self
            .top_provider
            .and_then(|provider| provider.max_completion_tokens)
            .unwrap_or(DEFAULT_MAX_OUTPUT)
            .min(context_window);
        let sees_images = self.architecture.is_some_and(|architecture| {
            architecture
                .input_modalities
                .iter()
                .any(|modality| modality == "image")
        });
        let mut input = vec![Modality::Text];
        if sees_images {
            input.push(Modality::Image);
        }
        Model {
            name: self.name.unwrap_or_else(|| self.id.clone()),
            id: self.id,
            context_window,
            max_output,
            input,
            thinking_levels: Vec::<ThinkingLevel>::new(),
            cost: self.pricing.and_then(Pricing::into_cost),
        }
    }
}
