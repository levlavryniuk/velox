//! First-party Extra: asks the user before `bash` runs, or before `read`, `write`, `edit` or
//! `web_read` use a file outside the project.
//!
//! The user allows a call once, for the session, or always (saved to the plugin's config), or
//! denies it. Where nobody can answer, in print mode and in subagents, a call the config does not
//! allow is blocked.

mod allowed;
mod ask;
mod command;
mod guard;
mod path;

use std::process::ExitCode;
use std::sync::{Arc, PoisonError};

use velox_sdk::{Plugin, PluginBuilder};

use crate::allowed::Allowed;
use crate::guard::{Guard, Saved};

/// The plugin id, as used in `[[plugin]] id = "approval"`.
pub const ID: &str = "approval";

fn builder() -> PluginBuilder<Allowed> {
    let saved = Saved::default();
    let in_config = Arc::clone(&saved);
    PluginBuilder::<Allowed>::with_config(ID)
        .on_config(move |allowed| {
            *in_config.write().unwrap_or_else(PoisonError::into_inner) = allowed.clone();
            Ok(())
        })
        .tool_call(Guard::new(saved))
}

/// The `tool_call` hook that asks the user.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    builder().build()
}

/// Runs the plugin as a subprocess of the Core; the body of the `velox-plugin-approval` binary.
#[must_use = "return the exit code from `main`"]
pub fn run() -> ExitCode {
    velox_sdk::run(builder())
}
