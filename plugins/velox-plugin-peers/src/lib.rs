//! Opt-in change notices for files the session has read or written.

mod files;
mod history;
mod journal;
mod peers;

use std::process::ExitCode;
use std::sync::Arc;

use velox_sdk::{Plugin, PluginBuilder};

/// The plugin id used in config.
pub const ID: &str = "peers";

fn builder() -> PluginBuilder {
    let peers = peers::Peers::default();
    PluginBuilder::new(ID)
        .input(peers.clone())
        .tool_result(peers.clone())
        .system_prompt(peers)
}

/// The peer-awareness plugin, called in-process.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    builder().build()
}

/// Serves the plugin over stdio.
#[must_use = "return the exit code from `main`"]
pub fn run() -> ExitCode {
    velox_sdk::run(builder())
}
