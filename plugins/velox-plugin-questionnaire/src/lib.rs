//! First-party Extra: the `ask_user_question` tool, which puts a questionnaire to the user.
//!
//! The model asks one to four questions in one call; the Front-end draws them and the user
//! answers some or all of them, adds notes, or declines. The tool is offered only where a
//! Front-end draws questionnaires, so never in print mode.

mod args;
mod ask;
mod card;
mod reply;
mod validate;

use std::process::ExitCode;
use std::sync::Arc;

use velox_sdk::{Plugin, PluginBuilder};

use crate::ask::AskUserQuestion;

/// The plugin id, as used in `[[plugin]] id = "questionnaire"`.
pub const ID: &str = "questionnaire";

fn builder() -> PluginBuilder {
    PluginBuilder::new(ID).tool(AskUserQuestion)
}

/// The `ask_user_question` tool.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    builder().build()
}

/// Runs the plugin as a subprocess of the Core; the body of the `velox-plugin-questionnaire`
/// binary.
#[must_use = "return the exit code from `main`"]
pub fn run() -> ExitCode {
    velox_sdk::run(builder())
}
