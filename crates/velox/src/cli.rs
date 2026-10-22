//! Command-line arguments.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use velox_core::ModelRef;

/// A pi-inspired coding agent.
#[derive(Parser)]
#[command(version, args_conflicts_with_subcommands = true)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Option<Command>,

    /// Run the prompt once and print the answer to stdout (print mode).
    #[arg(short, long)]
    pub(crate) print: bool,

    /// Also print one line per tool call on stderr.
    #[arg(short, long)]
    pub(crate) verbose: bool,

    #[command(flatten)]
    pub(crate) session: SessionArgs,

    /// Config file; overrides `VELOX_CONFIG`.
    #[arg(long, value_name = "PATH", global = true)]
    pub(crate) config: Option<PathBuf>,

    /// Model for this process, as `provider_id/model_id`; overrides the config's `model` and the
    /// model a resumed session used.
    #[arg(long, value_name = "PROVIDER/MODEL")]
    pub(crate) model: Option<ModelRef>,

    /// The prompt. Piped stdin, when present, comes first.
    pub(crate) prompt: Option<String>,
}

/// What velox does instead of running the agent.
#[derive(Subcommand)]
pub(crate) enum Command {
    /// Choose a provider, log in and pick the default model, then write the config. Run it again
    /// to change them; what you wrote in the config yourself is kept.
    Setup,
}

/// The flags that pick the session; at most one applies.
#[derive(Args)]
pub(crate) struct SessionArgs {
    /// Continue the latest session of this working directory.
    #[arg(short = 'c', long = "continue", conflicts_with_all = ["session", "no_session"])]
    continue_latest: bool,

    /// Choose a session of this working directory to continue.
    #[arg(short = 'r', long = "resume", conflicts_with_all = ["continue_latest", "session", "no_session"])]
    resume: bool,

    /// Continue the session with this id.
    #[arg(long, value_name = "ID", conflicts_with = "no_session")]
    session: Option<String>,

    /// Do not save this run to a session file.
    #[arg(long)]
    no_session: bool,
}

/// Which session a run belongs to.
#[derive(Clone)]
pub(crate) enum SessionChoice {
    /// Start a new session.
    New,
    /// Continue the latest session of the working directory, or start one if there is none.
    Latest,
    /// Continue the session with this id.
    Id(String),
    /// Keep the run out of any session file.
    Ephemeral,
    /// Let the user choose among the sessions of the working directory.
    Pick,
}

impl SessionArgs {
    pub(crate) fn choice(&self) -> SessionChoice {
        match (
            &self.session,
            self.continue_latest,
            self.resume,
            self.no_session,
        ) {
            (Some(id), ..) => SessionChoice::Id(id.clone()),
            (None, true, ..) => SessionChoice::Latest,
            (None, false, true, _) => SessionChoice::Pick,
            (None, false, false, true) => SessionChoice::Ephemeral,
            (None, false, false, false) => SessionChoice::New,
        }
    }
}
