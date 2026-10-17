//! Test doubles for velox, never published: the driven fake provider and the Front-end
//! harness, the Core seam's third adapter.
#![deny(missing_docs)]

mod harness;
mod plugins;
mod provider;

pub use harness::{Harness, collect};
pub use plugins::{plugin_requiring_config, plugin_with_unreachable_catalog};
pub use provider::{
    FakeProvider, FakeProviderHandle, PendingRequest, fake_plugin, fake_plugin_named, fake_provider,
};
