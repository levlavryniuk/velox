//! Command-line arguments.

use std::path::PathBuf;

use clap::{Args, Parser};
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

    #[command(flatten)]
    pub(crate) session: SessionArgs,

    /// Config file; overrides `VELOX_CONFIG`.
    #[arg(long, value_name = "PATH")]
    pub(crate) config: Option<PathBuf>,

    /// Model for this process, as `provider_id/model_id`; overrides the config's `model` and the
    /// model a resumed session used.
    #[arg(long, value_name = "PROVIDER/MODEL")]
    pub(crate) model: Option<ModelRef>,

    /// The prompt. Piped stdin, when present, comes first.
    pub(crate) prompt: Option<String>,
}

/// The flags that pick the session; at most one applies.
#[derive(Args)]
pub(crate) struct SessionArgs {
    /// Continue the latest session of this working directory.
    #[arg(short = 'c', long = "continue", conflicts_with_all = ["session", "no_session"])]
    continue_latest: bool,

    /// Continue the session with this id.
    #[arg(long, value_name = "ID", conflicts_with = "no_session")]
    session: Option<String>,

    /// Do not save this run to a session file.
    #[arg(long)]
    no_session: bool,
}

/// Which session a run belongs to.
pub(crate) enum SessionChoice {
    /// Start a new session.
    New,
    /// Continue the latest session of the working directory, or start one if there is none.
    Latest,
    /// Continue the session with this id.
    Id(String),
    /// Keep the run out of any session file.
    Ephemeral,
}

impl SessionArgs {
    pub(crate) fn choice(&self) -> SessionChoice {
        match (&self.session, self.continue_latest, self.no_session) {
            (Some(id), _, _) => SessionChoice::Id(id.clone()),
            (None, true, _) => SessionChoice::Latest,
            (None, false, true) => SessionChoice::Ephemeral,
            (None, false, false) => SessionChoice::New,
        }
    }
}
