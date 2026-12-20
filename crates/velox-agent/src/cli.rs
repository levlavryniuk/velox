//! Command-line arguments.

use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};
use velox_engine::{CargoSource, ModelRef, PluginSource};
use velox_protocol::ThinkingLevel;

/// A terminal coding agent.
#[derive(Parser)]
#[command(name = "vx", version, args_conflicts_with_subcommands = true)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Option<Command>,

    /// Run the prompt once and print the answer to stdout (print mode).
    #[arg(short, long)]
    pub(crate) print: bool,

    /// Also print one line per tool call on stderr.
    #[arg(short, long)]
    pub(crate) verbose: bool,

    /// Print one JSON line per message added to the conversation, in the session file's
    /// `Message` form, instead of the answer. The exit code is still the outcome.
    #[arg(long, requires = "print")]
    pub(crate) json: bool,

    /// Thinking level for this run: off, minimal, low, medium, high or xhigh, clamped to the
    /// nearest one the model supports.
    #[arg(long, value_name = "LEVEL", requires = "print")]
    pub(crate) thinking: Option<ThinkingLevel>,

    /// Text added after the usual system prompt.
    #[arg(long, value_name = "TEXT", requires = "print")]
    pub(crate) append_system_prompt: Option<String>,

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

    /// Log in to a provider. One the config does not have yet (Anthropic, OpenAI, `OpenRouter`,
    /// Ollama or another OpenAI-compatible endpoint) is added to it first. Without a name, you
    /// choose; with one and no terminal, an exported API key is used.
    Login {
        /// A provider of the config, or one of the presets (`anthropic`, `openai`,
        /// `openrouter`, `ollama`).
        provider: Option<String>,
    },

    /// Forget the stored credential of a provider. Without a name, you choose.
    Logout {
        /// A provider you are logged in to.
        provider: Option<String>,
    },

    /// List the models of the providers of the config, with context window, thinking levels and
    /// cost. Exits with 2 when a provider needs a login.
    Models {
        /// Only the models of this provider.
        #[arg(long, value_name = "ID")]
        provider: Option<String>,

        /// Print a JSON array instead of a table.
        #[arg(long)]
        json: bool,
    },

    /// Check the config, the plugins, the credentials and the default model, and say what fixes
    /// each problem. Exits with 1 when something is wrong.
    Doctor,

    /// Summarise the sessions of this working directory: what a session, a run and a turn
    /// usually cost and take in tokens and time, and which models, tools and skills were used.
    Stats {
        /// Print everything instead of the summary, to explore with other tools: one JSON line
        /// per session, run, turn, tool call and plugin entry. `vx docs stats` has the fields.
        #[arg(long)]
        json: bool,
    },

    /// Print a completion script for a shell. It completes subcommands, flags, plugin ids and the
    /// models of the config, so generate it again after the config changes.
    Completions {
        /// The shell to complete for.
        shell: clap_complete::Shell,
    },

    /// Read the documentation embedded in this binary; no config or login needed.
    Docs {
        /// A topic from `vx docs list`.
        #[arg(default_value = "list")]
        topic: String,
    },

    /// Install the latest release of velox with cargo, in place of this one. Installed plugins
    /// are not touched: `vx plugin update` builds them again.
    Update,

    /// Install, update, remove, turn on or off, and list plugins.
    #[command(subcommand)]
    Plugin(PluginCommand),
}

/// What `vx plugin` does.
#[derive(Subcommand)]
pub(crate) enum PluginCommand {
    /// Install a plugin with cargo, check that it starts, and enable it at the end of the plugin
    /// list. If any step fails, nothing is kept.
    Add(Box<AddArgs>),

    /// Build the plugin again from the source it was installed from. Without a name, every
    /// third-party plugin is updated.
    Update {
        /// The id of the plugin.
        name: Option<String>,
    },

    /// Delete a third-party plugin and its config entry. A first-party plugin cannot be
    /// removed, so it is turned off instead.
    Remove {
        /// The id of the plugin.
        name: String,
    },

    /// Write the skeleton of a Rust plugin and link it: velox builds it where it lives, and
    /// `/reload` builds it again after you edit it. Without a config it only writes the crate.
    New {
        /// The plugin's id, which is also its crate's and its executable's name.
        name: String,

        /// Where to write the crate, instead of `~/.config/velox/plugins/<name>`.
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
    },

    /// Turn a plugin on. A first-party Extra the config does not name yet, such as one that came
    /// with a newer velox, is added to it; no login or setup is needed.
    Enable {
        /// The id of the plugin, as `vx plugin list` shows it.
        name: String,
    },

    /// Turn a plugin off. Its entry and config stay in the config file.
    Disable {
        /// The id of the plugin.
        name: String,
    },

    /// Show every plugin of the config, with where it came from, its version and whether it is on,
    /// and the first-party Extras it does not name yet.
    List,
}

/// What to install a plugin from, as `cargo install` takes it.
#[derive(Args, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Origin {
    /// The crate to install, from crates.io; with `--git`, the crate to pick in the repository,
    /// which may be left out if it holds one.
    #[arg(required_unless_present_any = ["git", "path", "command"])]
    pub(crate) crate_name: Option<String>,

    /// The version requirement of the crate, as `cargo install --version` takes it.
    #[arg(long, value_name = "REQ", conflicts_with = "git")]
    pub(crate) version: Option<String>,

    /// Install from this git repository instead of crates.io.
    #[arg(long, value_name = "URL")]
    pub(crate) git: Option<String>,

    /// The commit of the repository.
    #[arg(long, requires = "git", conflicts_with_all = ["tag", "branch"])]
    pub(crate) rev: Option<String>,

    /// The tag of the repository.
    #[arg(long, requires = "git", conflicts_with_all = ["rev", "branch"])]
    pub(crate) tag: Option<String>,

    /// The branch of the repository.
    #[arg(long, requires = "git", conflicts_with_all = ["rev", "tag"])]
    pub(crate) branch: Option<String>,
}

impl Origin {
    /// What a plugin was installed from, when it was installed from somewhere cargo can build
    /// again: a crate or a git repository.
    pub(crate) fn from_source(source: &CargoSource) -> Option<Self> {
        (source.crate_name.is_some() || source.git.is_some()).then(|| Self {
            crate_name: source.crate_name.clone(),
            version: source.version.clone(),
            git: source.git.clone(),
            rev: source.rev.clone(),
            tag: source.tag.clone(),
            branch: source.branch.clone(),
        })
    }

    /// The `source` of a config entry for the plugin that this origin installed as the
    /// executable `bin`.
    pub(crate) fn into_source(self, bin: String) -> PluginSource {
        PluginSource::Cargo(CargoSource {
            crate_name: self.crate_name,
            version: self.version,
            git: self.git,
            rev: self.rev,
            tag: self.tag,
            branch: self.branch,
            bin,
        })
    }
}

/// The arguments of `vx plugin add`.
#[derive(Args)]
pub(crate) struct AddArgs {
    #[command(flatten)]
    pub(crate) origin: Origin,

    /// Link the crate in this directory instead of installing a copy: velox builds it there, on
    /// every start and `/reload`.
    #[arg(long, value_name = "DIR", conflicts_with_all = ["crate_name", "version", "git", "rev", "tag", "branch", "command"])]
    path: Option<PathBuf>,

    /// Run this command as the plugin: any executable that speaks the protocol, in any
    /// language. Everything after it is the command, so give it last. Relative paths are
    /// resolved from where velox runs, so prefer absolute ones.
    #[arg(
        long,
        num_args = 1..,
        allow_hyphen_values = true,
        value_name = "PROGRAM [ARGS]",
        conflicts_with_all = ["crate_name", "version", "git", "rev", "tag", "branch", "bin"]
    )]
    command: Vec<String>,

    /// The executable that is the plugin, for a crate with several. By default the crate's, or
    /// the only one built.
    #[arg(long, value_name = "NAME")]
    pub(crate) bin: Option<String>,
}

/// What `vx plugin add` was asked to add.
pub(crate) enum AddSource<'a> {
    /// A crate that cargo installs a copy of.
    Cargo(&'a Origin),
    /// A crate that is built in place.
    Path(&'a Path),
    /// A command to run.
    Command(&'a [String]),
}

impl AddArgs {
    pub(crate) fn source(&self) -> AddSource<'_> {
        match (&self.path, self.command.as_slice()) {
            (Some(path), _) => AddSource::Path(path),
            (None, []) => AddSource::Cargo(&self.origin),
            (None, command) => AddSource::Command(command),
        }
    }
}

/// The flags that pick the session; at most one applies.
#[derive(Args)]
pub(crate) struct SessionArgs {
    /// Continue the latest session of this working directory.
    #[arg(short = 'c', long = "continue", conflicts_with_all = ["session", "no_session", "session_file"])]
    continue_latest: bool,

    /// Choose a session of this working directory to continue.
    #[arg(short = 'r', long = "resume", conflicts_with_all = ["continue_latest", "session", "no_session", "session_file"])]
    resume: bool,

    /// Continue the session with this id.
    #[arg(long, value_name = "ID", conflicts_with_all = ["no_session", "session_file"])]
    session: Option<String>,

    /// Use the session in this file, which is created when it does not exist. It is listed
    /// with the others only if it lives among them.
    #[arg(long, value_name = "PATH", conflicts_with = "no_session")]
    session_file: Option<PathBuf>,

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
    /// Continue the session in this file, or start one there.
    File(PathBuf),
    /// Keep the run out of any session file.
    Ephemeral,
    /// Let the user choose among the sessions of the working directory.
    Pick,
}

impl SessionArgs {
    pub(crate) fn choice(&self) -> SessionChoice {
        if let Some(path) = &self.session_file {
            return SessionChoice::File(path.clone());
        }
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
