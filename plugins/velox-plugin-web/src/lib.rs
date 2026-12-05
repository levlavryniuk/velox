//! Web access for the agent: searches the web through keyless search backends, and reads web
//! pages through a gate that keeps model-chosen URLs off private addresses, storing each page
//! beside the session for `read` to page through. A public page that its site blocks is read
//! through a keyless hosted reader instead.

mod chain;
mod challenge;
mod config;
mod content;
mod cooldown;
mod document;
mod error;
mod extract;
mod fetch;
mod files;
mod gate;
mod hosted;
mod limits;
mod mcp;
mod network;
mod picture;
mod read;
mod search;
mod service;
mod slots;
mod store;
mod vendor;

use std::process::ExitCode;
use std::sync::Arc;

use velox_sdk::{Plugin, PluginBuilder};

use crate::config::Config;
use crate::cooldown::Cooldowns;
use crate::fetch::Fetcher;
use crate::hosted::Readers;
pub use crate::network::{Network, Resolver, SystemResolver, Vendors};
use crate::read::WebRead;
use crate::search::WebSearch;
use crate::slots::Slots;
use crate::store::Store;
use crate::vendor::Clients;

/// The plugin id used in config.
pub const ID: &str = "web";

fn builder(network: Network) -> PluginBuilder<Config> {
    let store = Arc::new(Store::new());
    // Shared by every handshake, so a reload resets neither how many requests are in flight
    // nor which vendors are left alone.
    let slots = Arc::new(Slots::new());
    let cooldowns = Arc::new(Cooldowns::default());
    let read_network = network.clone();
    let read_slots = Arc::clone(&slots);
    let read_cooldowns = Arc::clone(&cooldowns);
    PluginBuilder::<Config>::with_config(ID)
        .tools(move |config| {
            let gate = config.gate(&read_network)?;
            let clients = Clients::new(&read_network, &gate, &read_slots)?;
            let readers = Readers::new(&clients, &gate, &read_network, Arc::clone(&read_cooldowns));
            let fetcher = Fetcher::new(&read_network, &gate, Arc::clone(&read_slots))?;
            Ok(vec![WebRead::new(fetcher, readers, Arc::clone(&store))])
        })
        .tools(move |config| {
            let clients = Clients::new(&network, &config.gate(&network)?, &slots)?;
            Ok(vec![WebSearch::new(&clients, Arc::clone(&cooldowns))])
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
#[must_use = "return the exit code from `main`"]
pub fn run() -> ExitCode {
    velox_sdk::run(builder(Network::default()))
}
