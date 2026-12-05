//! The plugin's `[plugin.config]` section.

use std::num::NonZeroU64;
use std::time::Duration;

use schemars::{JsonSchema, Schema};
use serde::Deserialize;
use serde_json::Value;
use velox_sdk::{Modality, Model, PluginError, ThinkingLevel};

pub(crate) const DEFAULT_CONTEXT_WINDOW: u32 = 128_000;
pub(crate) const DEFAULT_MAX_OUTPUT: u32 = 16_384;
/// Long enough for a local endpoint to load a model before it answers.
const DEFAULT_STALL_TIMEOUT_SECS: u64 = 300;

/// The plugin's config: one entry per endpoint.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    /// The providers to contribute, each an OpenAI-compatible endpoint.
    providers: Vec<ProviderConfig>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = ask_whether_an_api_key_is_required)]
pub(crate) struct ProviderConfig {
    pub(crate) id: String,
    pub(crate) base_url: String,
    /// Whether the endpoint wants an API key, sent as a bearer token. Endpoints that run
    /// locally usually do not.
    #[serde(default)]
    pub(crate) requires_api_key: bool,
    /// The models to offer. Left out, the endpoint is asked for its own list (`GET /models`).
    #[serde(default)]
    models: Vec<ModelConfig>,
    /// How many seconds the endpoint may send nothing before a request is given up as stalled.
    /// Defaults to 300; raise it for an endpoint that takes longer to load a model.
    stall_timeout_secs: Option<NonZeroU64>,
}

/// The file may leave `requires_api_key` out, but a user asked for this provider's config has to
/// say, or an endpoint that wants a key would get none and no way to log in.
fn ask_whether_an_api_key_is_required(schema: &mut Schema) {
    if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
        required.push(Value::from("requires_api_key"));
    }
}

/// A model is either a bare id or a table with details.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
enum ModelConfig {
    Id(String),
    Detailed(DetailedModel),
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DetailedModel {
    id: String,
    name: Option<String>,
    context_window: Option<u32>,
    max_output: Option<u32>,
}

impl Config {
    /// Validates the section and returns the providers it describes.
    pub(crate) fn validated_providers(&self) -> Result<Vec<&ProviderConfig>, PluginError> {
        for provider in &self.providers {
            if provider.id.is_empty() || provider.id.contains('/') {
                return Err(PluginError::new(format!(
                    "provider id `{}` must be non-empty and contain no `/`",
                    provider.id
                )));
            }
            if reqwest::Url::parse(&provider.base_url).is_err() {
                return Err(PluginError::new(format!(
                    "provider `{}`: invalid base_url `{}`",
                    provider.id, provider.base_url
                )));
            }
        }
        Ok(self.providers.iter().collect())
    }
}

impl ProviderConfig {
    pub(crate) fn models(&self) -> Vec<Model> {
        self.models.iter().map(ModelConfig::to_model).collect()
    }

    /// How long the endpoint may send nothing before a request is given up.
    pub(crate) fn stall_timeout(&self) -> Duration {
        Duration::from_secs(
            self.stall_timeout_secs
                .map_or(DEFAULT_STALL_TIMEOUT_SECS, NonZeroU64::get),
        )
    }
}

impl ModelConfig {
    fn to_model(&self) -> Model {
        let (id, name, context_window, max_output) = match self {
            Self::Id(id) => (id, None, None, None),
            Self::Detailed(model) => (
                &model.id,
                model.name.as_ref(),
                model.context_window,
                model.max_output,
            ),
        };
        Model {
            id: id.clone(),
            name: name.unwrap_or(id).clone(),
            context_window: context_window.unwrap_or(DEFAULT_CONTEXT_WINDOW),
            max_output: max_output.unwrap_or(DEFAULT_MAX_OUTPUT),
            input: vec![Modality::Text],
            thinking_levels: Vec::<ThinkingLevel>::new(),
            cost: None,
        }
    }
}
