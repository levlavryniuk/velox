//! Test doubles for velox, never published: the driven fake provider and the Front-end
//! harness, the Core seam's third adapter.
#![deny(missing_docs)]

mod harness;
mod plugins;
mod prompts;
mod provider;
mod tools;

pub use harness::{Harness, collect, describe, environment};
pub use plugins::{plugin_requiring_config, plugin_with_unreachable_catalog};
pub use prompts::{counting_prompt_plugin, failing_prompt_plugin, prompt_plugin};
pub use provider::{
    FakeProvider, FakeProviderHandle, PendingRequest, fake_plugin, fake_plugin_named, fake_provider,
};
pub use tools::{ToolLog, bash_plugin, read_plugin, tools_plugin};
