//! The plugin's `[plugin.config]` section.

use std::num::NonZeroU64;
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{Modality, Model, ModelCost, PluginError, ThinkingLevel};

const DEFAULT_API_URL: &str = "https://api.openai.com/v1";
const DEFAULT_SUBSCRIPTION_URL: &str = "https://chatgpt.com/backend-api/codex";
const DEFAULT_AUTH_URL: &str = "https://auth.openai.com";
/// Long enough for a model that reasons a while before it streams anything.
const DEFAULT_STALL_TIMEOUT_SECS: u64 = 300;
/// OpenAI registers this loopback port for the Codex client.
pub(crate) const DEFAULT_CALLBACK_PORT: u16 = 1455;
/// OpenAI registers this fallback loopback port for the Codex client too.
pub(crate) const FALLBACK_CALLBACK_PORT: u16 = 1457;

/// The plugin's config; every key is optional.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Where the API lives for a login with an API key. Defaults to `https://api.openai.com/v1`;
    /// set it for a proxy or a gateway.
    base_url: Option<String>,
    /// Where requests go for a login with a ChatGPT subscription. Defaults to
    /// `https://chatgpt.com/backend-api/codex`.
    subscription_url: Option<String>,
    /// The sign-in service of a ChatGPT subscription login. Defaults to
    /// `https://auth.openai.com`.
    auth_url: Option<String>,
    /// The local port a subscription login listens on for the browser's return. Defaults to
    /// OpenAI's registered port 1455; when it is busy, velox tries its registered fallback 1457.
    /// Configure another port only for a custom sign-in service.
    callback_port: Option<u16>,
    /// Models to offer next to the built-in ones, or instead of one with the same id. The
    /// built-in list is a snapshot, so this is how to use a model released after velox.
    #[serde(default)]
    models: Vec<ModelConfig>,
    /// How many seconds a service may send nothing before a request is given up as stalled.
    /// Defaults to 300.
    stall_timeout_secs: Option<NonZeroU64>,
}

/// A model the config adds.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ModelConfig {
    /// The id the API knows the model by.
    id: String,
    /// The name shown to the user; defaults to the id.
    name: Option<String>,
    /// Context window in tokens.
    context_window: u32,
    /// Maximum output tokens.
    max_output: u32,
    /// Whether the model reads images. Defaults to `true`.
    #[serde(default = "yes")]
    vision: bool,
    /// The thinking levels the model accepts; none for a model that does not reason.
    #[serde(default)]
    thinking_levels: Vec<ThinkingLevel>,
    /// What its tokens cost, in dollars per million. Without it the model has no cost.
    cost: Option<ModelCost>,
}

fn yes() -> bool {
    true
}

impl From<&ModelConfig> for Model {
    fn from(config: &ModelConfig) -> Self {
        let mut input = vec![Modality::Text];
        if config.vision {
            input.push(Modality::Image);
        }
        Self {
            id: config.id.clone(),
            name: config.name.clone().unwrap_or_else(|| config.id.clone()),
            context_window: config.context_window,
            max_output: config.max_output,
            input,
            thinking_levels: config.thinking_levels.clone(),
            cost: config.cost.clone(),
        }
    }
}

/// A URL from the config, or its default, without a trailing slash.
fn validated_url(url: Option<&str>, default: &str, key: &str) -> Result<String, PluginError> {
    let url = url.unwrap_or(default);
    if reqwest::Url::parse(url).is_err() {
        return Err(PluginError::new(format!("invalid {key} `{url}`")));
    }
    Ok(url.trim_end_matches('/').to_owned())
}

impl Config {
    /// The endpoints, checked.
    ///
    /// # Errors
    ///
    /// Fails when one of the URLs is not a URL.
    pub(crate) fn endpoints(&self) -> Result<Endpoints, PluginError> {
        Ok(Endpoints {
            api: validated_url(self.base_url.as_deref(), DEFAULT_API_URL, "base_url")?,
            subscription: validated_url(
                self.subscription_url.as_deref(),
                DEFAULT_SUBSCRIPTION_URL,
                "subscription_url",
            )?,
            auth: validated_url(self.auth_url.as_deref(), DEFAULT_AUTH_URL, "auth_url")?,
            callback_port: self.callback_port.unwrap_or(DEFAULT_CALLBACK_PORT),
        })
    }

    /// The models the config adds.
    pub(crate) fn models(&self) -> Vec<Model> {
        self.models.iter().map(Model::from).collect()
    }

    /// How long a service may send nothing before a request is given up.
    pub(crate) fn stall_timeout(&self) -> Duration {
        Duration::from_secs(
            self.stall_timeout_secs
                .map_or(DEFAULT_STALL_TIMEOUT_SECS, NonZeroU64::get),
        )
    }
}

/// Where the plugin's requests go.
#[derive(Debug, Clone)]
pub(crate) struct Endpoints {
    /// The Responses API of a login with an API key.
    pub(crate) api: String,
    /// The Codex backend of a login with a ChatGPT subscription.
    pub(crate) subscription: String,
    /// The sign-in service.
    pub(crate) auth: String,
    /// The port the sign-in's browser return is awaited on.
    pub(crate) callback_port: u16,
}
