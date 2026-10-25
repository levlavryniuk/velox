//! First-party base plugin: the `read`, `write` and `edit` tools.
//!
//! Relative paths resolve against the process's working directory. File operations are short,
//! so the tools do not poll `Cancel`.

mod edit;
mod picture;
mod read;
mod write;

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use velox_sdk::{Plugin, PluginBuilder, ToolError};

use crate::edit::Edit;
use crate::read::Read;
use crate::write::Write;

/// The plugin id, as used in `[[plugin]] id = "files"`.
pub const ID: &str = "files";

const PROMPT: &str = "\
Use `read` to look at a file, not shell commands such as cat or sed; it shows images too. A path \
the user writes after an `@` (`@src/lib.rs`, `@\"My Docs/a.png\"`) is a file or directory they \
want you to look at: read it, without the `@`. Use `edit` for targeted \
changes: each `old_text` must match exactly one place in the file, so include enough \
surrounding text to be unambiguous. Use `write` only to create a file or replace one completely.";

fn builder() -> PluginBuilder {
    PluginBuilder::new(ID)
        .tool(Read)
        .tool(Write)
        .tool(Edit)
        .prompt_section(ID, PROMPT)
}

/// The `read`, `write` and `edit` tools and their system-prompt section.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    builder().build()
}

/// Runs the plugin as a subprocess of the Core; the body of the `velox-plugin-files` binary.
#[must_use]
pub fn run() -> ExitCode {
    velox_sdk::run(builder())
}

/// A failed file operation, worded for the model: what was attempted, on which path, and why.
fn io_error(action: &str, path: &Path, error: &std::io::Error) -> ToolError {
    ToolError::new(format!("cannot {action} {}: {error}", path.display()))
}
