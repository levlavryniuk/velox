//! First-party provider plugin for OpenAI-compatible Chat Completions endpoints.
//!
//! One plugin, many providers: each entry of its config is an endpoint (`Ollama`, `vLLM`,
//! `OpenRouter`, ...) with a static model list. Requests are sent keyless; credentials arrive
//! with the credential slice.

mod config;
mod provider;
mod sse;

use std::sync::Arc;

use velox_sdk::{Plugin, PluginBuilder};

use crate::config::Config;
use crate::provider::OpenAiCompat;

/// The plugin id, as used in `[[plugin]] id = "openai-compat"`.
pub const ID: &str = "openai-compat";

/// Builds the plugin.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    PluginBuilder::<Config>::with_config(ID)
        .providers(|config| {
            Ok(config
                .validated_providers()?
                .into_iter()
                .map(OpenAiCompat::new)
                .collect())
        })
        .build()
}
