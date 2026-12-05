//! The plugin's `[plugin.config]` section.

use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use velox_sdk::{ModelCost, PluginError};

const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
/// Long enough for a model that thinks a while before it streams anything; the API also sends
/// pings while it works.
const DEFAULT_STALL_TIMEOUT_SECS: u64 = 300;

/// The plugin's config; every key is optional.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Where the API lives. Defaults to `https://api.anthropic.com`; set it for a proxy or a
    /// gateway.
    base_url: Option<String>,
    /// How long the API keeps the conversation's prompt cache: `short` (five minutes, the
    /// default), `long` (one hour, written at a higher price) or `none`.
    #[serde(default)]
    cache_retention: CacheRetention,
    /// Cost rates that replace the built-in ones, by model id. A key also covers that model's
    /// dated snapshots (`claude-opus-4-5` covers `claude-opus-4-5-20251101`). The API reports no
    /// prices, so a model that is in neither this table nor the built-in one has no cost.
    #[serde(default)]
    prices: BTreeMap<String, ModelCost>,
    /// How many seconds the API may send nothing before a request is given up as stalled.
    /// Defaults to 300.
    stall_timeout_secs: Option<NonZeroU64>,
}

/// How long the API keeps cached prompt prefixes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CacheRetention {
    /// No prompt caching.
    None,
    /// Five minutes, refreshed on every use.
    #[default]
    Short,
    /// One hour.
    Long,
}

impl CacheRetention {
    /// The request's `cache_control` field, which makes the API cache the conversation up to
    /// its last block and move the breakpoint forward as it grows.
    pub(crate) fn cache_control(self) -> Option<Value> {
        match self {
            Self::None => None,
            Self::Short => Some(json!({ "type": "ephemeral" })),
            Self::Long => Some(json!({ "type": "ephemeral", "ttl": "1h" })),
        }
    }
}

impl Config {
    /// The API's base URL without a trailing slash.
    ///
    /// # Errors
    ///
    /// Fails when `base_url` is not a URL.
    pub(crate) fn validated_base_url(&self) -> Result<String, PluginError> {
        let url = self.base_url.as_deref().unwrap_or(DEFAULT_BASE_URL);
        if reqwest::Url::parse(url).is_err() {
            return Err(PluginError::new(format!("invalid base_url `{url}`")));
        }
        Ok(url.trim_end_matches('/').to_owned())
    }

    pub(crate) fn cache_retention(&self) -> CacheRetention {
        self.cache_retention
    }

    pub(crate) fn prices(&self) -> &BTreeMap<String, ModelCost> {
        &self.prices
    }

    /// How long the API may send nothing before a request is given up.
    pub(crate) fn stall_timeout(&self) -> Duration {
        Duration::from_secs(
            self.stall_timeout_secs
                .map_or(DEFAULT_STALL_TIMEOUT_SECS, NonZeroU64::get),
        )
    }
}
