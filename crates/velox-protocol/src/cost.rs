//! What tokens cost: a model's cost rates, and what one request came to.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Dollars per million tokens of each kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CostRates {
    /// Input tokens that were not read from or written to the cache.
    pub input: f64,
    /// Output tokens, reasoning included.
    pub output: f64,
    /// Input tokens read from the cache.
    #[serde(default)]
    pub cache_read: f64,
    /// Input tokens written to the cache, with the default retention.
    #[serde(default)]
    pub cache_write: f64,
    /// Input tokens written to the cache with the one-hour retention.
    #[serde(default)]
    pub cache_write_1h: f64,
}

/// Rates that replace the base ones for requests with a long input.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CostTier {
    /// The tier applies to a request reading more input tokens than this, cached ones included.
    pub above_input_tokens: u64,
    /// The rates for the whole request.
    pub rates: CostRates,
}

/// A model's cost rates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelCost {
    /// The rates of a request that falls in no tier.
    pub rates: CostRates,
    /// Rates for long inputs. Of the tiers a request exceeds, the one with the highest
    /// threshold applies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tiers: Vec<CostTier>,
}

/// What one request cost, in dollars.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Cost {
    /// Input tokens that were not read from or written to the cache.
    pub input: f64,
    /// Output tokens.
    pub output: f64,
    /// Input tokens read from the cache.
    pub cache_read: f64,
    /// Input tokens written to the cache, whatever the retention.
    pub cache_write: f64,
}

impl Cost {
    /// The whole request.
    #[must_use]
    pub fn total(&self) -> f64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}
