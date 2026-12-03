//! Test doubles for velox, never published: the driven fake provider and the Front-end
//! harness, the Core seam's third adapter.
#![deny(missing_docs)]

mod calls;
mod commands;
mod emulator;
mod harness;
mod hooks;
mod login;
mod plugins;
mod prompts;
mod provider;
mod raw_plugin;
mod rogue;
mod scripted;
mod scripted_ui;
mod silent_display;
mod tools;
mod transport;
mod ui;

pub use calls::{AMEND_ENTRY, CALLS_ID, INPUT_ENTRY, amend_report, calls_plugin, run_calls_plugin};
pub use commands::{commands_plugin, plugin_taking_a_reserved_name};
pub use emulator::{Emulator, Paint};
pub use harness::{
    Harness, assistant_messages, check_transcript, collect, describe, describe_all, environment,
    fake_selection, no_credentials, plain, start_core, tool_results, until,
};
pub use hooks::{
    CHECKED, CONTEXT_NOTE, EventLog, FORBIDDEN, HANG, HOOKS_ID, SWALLOW, context_plugin,
    failing_hooks_plugin, fragile_observer_plugin, hanging_plugin, hooks_plugin, input_plugin,
    observer_plugin, run_hooks_plugin, run_observer_plugin, stuck_observer_plugin,
    tool_call_plugin, tool_result_plugin,
};
pub use login::{
    AUTH_URL, IDP, IDP_MODEL, LOGIN_ID, credential_for, login_plugin, run_login_plugin,
};
pub use plugins::{plugin_requiring_config, plugin_with_unreachable_catalog};
pub use prompts::{counting_prompt_plugin, failing_prompt_plugin, prompt_plugin};
pub use provider::{
    CatalogGate, FakeProvider, FakeProviderHandle, PendingRequest, RENEWED_API_KEY, RefreshGate,
    UNRENEWABLE_API_KEY, fake_plugin, fake_plugin_named, fake_provider, gated_fake_plugin,
    gated_refresh_fake_plugin, keyed_fake_plugin,
};
pub use raw_plugin::write_raw_plugin;
pub use rogue::run_rogue_plugin;
pub use scripted::run_fake_plugin;
pub use scripted_ui::{Asked, Respond, ScriptedUi, Shown};
pub use silent_display::silent_display;
pub use tools::{SPENT, ToolLog, bash_plugin, read_plugin, tools_plugin};
pub use transport::{Transport, example_binary};
pub use ui::{GUARDED, UI_ID, run_ui_plugin, ui_plugin};
