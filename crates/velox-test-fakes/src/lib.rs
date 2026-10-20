//! Test doubles for velox, never published: the driven fake provider and the Front-end
//! harness, the Core seam's third adapter.
#![deny(missing_docs)]

mod commands;
mod emulator;
mod harness;
mod plugins;
mod prompts;
mod provider;
mod rogue;
mod scripted;
mod tools;
mod transport;

pub use commands::{commands_plugin, plugin_taking_a_reserved_name};
pub use emulator::Emulator;
pub use harness::{
    Harness, assistant_messages, check_transcript, collect, describe, describe_all, environment,
    no_credentials, plain, tool_results, until,
};
pub use plugins::{plugin_requiring_config, plugin_with_unreachable_catalog};
pub use prompts::{counting_prompt_plugin, failing_prompt_plugin, prompt_plugin};
pub use provider::{
    FakeProvider, FakeProviderHandle, PendingRequest, RENEWED_API_KEY, UNRENEWABLE_API_KEY,
    fake_plugin, fake_plugin_named, fake_provider, keyed_fake_plugin,
};
pub use rogue::run_rogue_plugin;
pub use scripted::run_fake_plugin;
pub use tools::{ToolLog, bash_plugin, read_plugin, tools_plugin};
pub use transport::{Transport, example_binary};
