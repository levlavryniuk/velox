//! First-party provider plugin for OpenAI models through the Responses API.
//!
//! One provider, `openai`, with two ways to log in. An API key is sent to the public API; a ChatGPT
//! subscription (the plan Codex is included in) signs in with OAuth and is sent to the Codex
//! backend, which speaks the same protocol. The credential stored for the provider says which.
//!
//! The public API does not list what its models can do, so for an API key the model catalog is a
//! snapshot built into velox that `[plugin.config]` adds to. The Codex backend does list them, so
//! a subscription offers what it says, and falls back to the snapshot when it cannot be asked.
//! Thinking follows the efforts each model accepts.

mod callback;
mod catalog;
mod config;
mod credential;
mod discovery;
mod error;
mod oauth;
mod provider;
mod request;
mod stream;

use std::process::ExitCode;
use std::sync::Arc;

use velox_sdk::{Plugin, PluginBuilder};

pub use crate::config::Config;
use crate::provider::OpenAi;

/// The plugin id, as used in `[[plugin]] id = "openai"`; also the id of its provider.
pub const ID: &str = "openai";

fn builder() -> PluginBuilder<Config> {
    PluginBuilder::<Config>::with_config(ID).providers(|config| Ok(vec![OpenAi::new(ID, config)?]))
}

/// Builds the plugin.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    builder().build()
}

/// Runs the plugin as a subprocess of the Core; the body of the `velox-plugin-openai` binary.
#[must_use = "return the exit code from `main`"]
pub fn run() -> ExitCode {
    velox_sdk::run(builder())
}
