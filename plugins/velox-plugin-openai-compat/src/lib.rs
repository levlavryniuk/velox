//! First-party provider plugin for OpenAI-compatible Chat Completions endpoints.
//!
//! One plugin, many providers: each entry of its config is an endpoint (`Ollama`, `vLLM`,
//! `OpenRouter`, ...). Its models are the ones the config lists, or else the ones the endpoint
//! says it serves.

mod config;
mod discovery;
mod provider;

use std::process::ExitCode;
use std::sync::Arc;

use velox_sdk::{Plugin, PluginBuilder};

use crate::config::Config;
use crate::provider::OpenAiCompat;

/// The plugin id, as used in `[[plugin]] id = "openai-compat"`.
pub const ID: &str = "openai-compat";

fn builder() -> PluginBuilder<Config> {
    PluginBuilder::<Config>::with_config(ID).providers(|config| {
        Ok(config
            .validated_providers()?
            .into_iter()
            .map(OpenAiCompat::new)
            .collect())
    })
}

/// Builds the plugin.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    builder().build()
}

/// Runs the plugin as a subprocess of the Core; the body of the `velox-plugin-openai-compat`
/// binary.
#[must_use = "return the exit code from `main`"]
pub fn run() -> ExitCode {
    velox_sdk::run(builder())
}
