//! Web access for the agent: reads web pages through a gate that keeps model-chosen URLs off
//! private addresses, and stores each page beside the session for `read` to page through.

mod challenge;
mod config;
mod content;
mod document;
mod error;
mod extract;
mod fetch;
mod files;
mod gate;
mod limits;
mod network;
mod picture;
mod read;
mod slots;
mod store;

use std::process::ExitCode;
use std::sync::Arc;

use velox_sdk::{Plugin, PluginBuilder};

use crate::config::Config;
use crate::fetch::Fetcher;
use crate::gate::AllowPrivate;
pub use crate::network::{Network, Resolver, SystemResolver};
use crate::read::WebRead;
use crate::slots::Slots;
use crate::store::Store;

/// The plugin id used in config.
pub const ID: &str = "web";

fn builder(network: Network) -> PluginBuilder<Config> {
    let store = Arc::new(Store::new());
    // Shared by every handshake, so a reload does not reset how many requests are in flight.
    let slots = Arc::new(Slots::new());
    PluginBuilder::<Config>::with_config(ID)
        .tools(move |config| {
            let allow = AllowPrivate::parse(&config.allow_private)?;
            Ok(vec![WebRead::new(
                Fetcher::new(&network, allow, Arc::clone(&slots))?,
                Arc::clone(&store),
            )])
        })
        .observe(files::TellsOnce::default())
}

/// The web plugin on the real network, called in-process.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    plugin_with(Network::default())
}

/// The web plugin on `network`, which is how tests point it at something other than the
/// internet.
#[must_use]
pub fn plugin_with(network: Network) -> Arc<dyn Plugin> {
    builder(network).build()
}

/// Serves the plugin over stdio.
#[must_use]
pub fn run() -> ExitCode {
    velox_sdk::run(builder(Network::default()))
}
