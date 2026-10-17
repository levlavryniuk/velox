//! First-party base plugin: the `read`, `write` and `edit` tools.
//!
//! Relative paths resolve against the process's working directory. File operations are short,
//! so the tools do not poll `Cancel`.

mod edit;
mod read;
mod write;

use std::path::Path;
use std::sync::Arc;

use velox_sdk::{Plugin, PluginBuilder, ToolError};

use crate::edit::Edit;
use crate::read::Read;
use crate::write::Write;

/// The plugin id, as used in `[[plugin]] id = "files"`.
pub const ID: &str = "files";

/// Builds the plugin.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    PluginBuilder::new(ID)
        .tool(Read)
        .tool(Write)
        .tool(Edit)
        .build()
}

/// A failed file operation, worded for the model: what was attempted, on which path, and why.
fn io_error(action: &str, path: &Path, error: &std::io::Error) -> ToolError {
    ToolError::new(format!("cannot {action} {}: {error}", path.display()))
}
