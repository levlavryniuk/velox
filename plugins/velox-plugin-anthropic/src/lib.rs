//! First-party provider plugin for Claude through the Anthropic Messages API, with an API key.
//!
//! The model list comes from the API itself, so a new Claude model shows up without a velox
//! release. Thinking follows what the API reports each model accepts. The API carries no prices,
//! so cost rates come from a built-in table that `[plugin.config]` can override.
//!
//! The wire protocol is [`Anthropic`], generic over how the API is reached ([`Access`]); another
//! plugin that reaches the same API a different way depends on this crate and supplies its own.

mod access;
mod catalog;
mod config;
mod error;
mod prices;
mod provider;
mod request;
mod stream;
mod thinking;

use std::process::ExitCode;
use std::sync::Arc;

use velox_sdk::{Plugin, PluginBuilder};

pub use crate::access::{Access, ApiKey};
pub use crate::config::{CacheRetention, Config};
pub use crate::provider::Anthropic;

/// The plugin id, as used in `[[plugin]] id = "anthropic"`; also the id of its provider.
pub const ID: &str = "anthropic";

fn builder() -> PluginBuilder<Config> {
    PluginBuilder::<Config>::with_config(ID)
        .providers(|config| Ok(vec![Anthropic::new(ID, config, ApiKey)?]))
}

/// Builds the plugin.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    builder().build()
}

/// Runs the plugin as a subprocess of the Core; the body of the `velox-plugin-anthropic`
/// binary.
#[must_use = "return the exit code from `main`"]
pub fn run() -> ExitCode {
    velox_sdk::run(builder())
}
