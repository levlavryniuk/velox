//! First-party base plugin: the `read`, `write` and `edit` tools.
//!
//! Relative paths resolve against the process's working directory. File operations are short,
//! so the tools do not poll `Cancel`.
//!
//! The tools share a ledger of what the session has read or written, and `edit` and `write`
//! refuse to change an existing file that is not as the session last saw it.
//!
//! Each change `edit` and `write` make is recorded in the session, with the content it replaced
//! kept beside it, so that an amend puts the files back: see the `amend` hook in `revert`.

mod change;
mod checkpoint;
mod edit;
mod ledger;
mod load;
mod overwrite;
mod read;
mod revert;
mod write;

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use velox_sdk::{Plugin, PluginBuilder, ToolError};

use crate::edit::Edit;
use crate::ledger::Ledger;
use crate::read::Read;
use crate::revert::Revert;
use crate::write::Write;

/// The plugin id, as used in `[[plugin]] id = "files"`.
pub const ID: &str = "files";

const PROMPT: &str = "\
Use `read` to look at a file, not shell commands such as cat or sed; it shows images too. A path \
the user writes after an `@` (`@src/lib.rs`, `@\"My Docs/a.png\"`) is a file or directory they \
want you to look at: read it, without the `@`. Use `edit` for targeted \
changes: each `old_text` must match exactly one place in the file, so include enough \
surrounding text to be unambiguous. Use `write` only to create a file or replace one completely. \
`edit` and `write` refuse to change an existing file you have not `read` in this session, or that \
changed since you last read or wrote it (someone else may have edited it): `read` it again first.";

fn builder() -> PluginBuilder {
    let ledger = Ledger::default();
    PluginBuilder::new(ID)
        .tool(Read::new(ledger.clone()))
        .tool(Write::new(ledger.clone()))
        .tool(Edit::new(ledger.clone()))
        .observe(ledger)
        .amend(Revert)
        .prompt_section(ID, PROMPT)
}

/// The `read`, `write` and `edit` tools and their system-prompt section.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    builder().build()
}

/// Runs the plugin as a subprocess of the Core; the body of the `velox-plugin-files` binary.
#[must_use = "return the exit code from `main`"]
pub fn run() -> ExitCode {
    velox_sdk::run(builder())
}

/// A failed file operation, worded for the model: what was attempted, on which path, and why.
fn io_error(action: &str, path: &Path, error: &std::io::Error) -> ToolError {
    ToolError::new(format!("cannot {action} {}: {error}", path.display()))
}
