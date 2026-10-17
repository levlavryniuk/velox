//! Command-line arguments.

use std::path::PathBuf;

use clap::Parser;
use velox_core::ModelRef;

/// A pi-inspired coding agent.
#[derive(Parser)]
#[command(version)]
pub(crate) struct Cli {
    /// Run the prompt once and print the answer to stdout (print mode).
    #[arg(short, long)]
    pub(crate) print: bool,

    /// Also print one line per tool call on stderr.
    #[arg(short, long)]
    pub(crate) verbose: bool,

    /// Config file; overrides `VELOX_CONFIG`.
    #[arg(long, value_name = "PATH")]
    pub(crate) config: Option<PathBuf>,

    /// Model for this process, as `provider_id/model_id`; overrides the config's `model`.
    #[arg(long, value_name = "PROVIDER/MODEL")]
    pub(crate) model: Option<ModelRef>,

    /// The prompt. Piped stdin, when present, comes first.
    pub(crate) prompt: Option<String>,
}
