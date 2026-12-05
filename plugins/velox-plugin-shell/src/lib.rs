//! First-party base plugin: the `bash` tool.
//!
//! Commands run in the process's working directory with stdin closed. Output is the command's
//! stdout and stderr interleaved as written, cut to its tail when long.

mod bash;
mod tail;

use std::process::ExitCode;
use std::sync::Arc;

use velox_sdk::{Plugin, PluginBuilder};

use crate::bash::Bash;

/// The plugin id, as used in `[[plugin]] id = "shell"`.
pub const ID: &str = "shell";

const PROMPT: &str = "\
`bash` runs a command in the working directory and returns its combined stdout and stderr; \
a non-zero exit is reported as an error. Every call must set `timeout_seconds` to a positive \
integer: choose a short limit for searches and a longer one for builds or tests. When the limit \
expires, the command's process group is killed and the captured output is returned with a \
timeout error. Stdin is closed, so never run a command that waits for input. Start a long-running \
process in the background, with its output redirected, rather than waiting on it. Scope searches \
to the relevant directory, not the whole computer. Long output is cut to its last lines: when \
you only need part of it, filter it in the command.";

fn builder() -> PluginBuilder {
    PluginBuilder::new(ID).tool(Bash).prompt_section(ID, PROMPT)
}

/// The `bash` tool and its system-prompt section.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    builder().build()
}

/// Runs the plugin as a subprocess of the Core; the body of the `velox-plugin-shell` binary.
#[must_use = "return the exit code from `main`"]
pub fn run() -> ExitCode {
    velox_sdk::run(builder())
}
