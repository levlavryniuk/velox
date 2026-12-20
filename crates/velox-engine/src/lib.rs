//! The headless velox Core: config, plugin host, and the agent loop.
//!
//! A Front-end (print mode, the TUI, the test harness) builds a [`Core`] from a [`Config`] and a
//! [`Registry`] of first-party plugins, submits input, and presents the [`Event`]s that come
//! back. The Core knows nothing about the terminal.
#![deny(missing_docs)]

mod auth;
mod calls;
mod catalog;
mod commands;
mod config;
mod config_file;
mod control;
mod core;
mod credentials;
mod display;
mod error;
mod event;
mod hooks;
mod instructions;
mod linked;
mod load;
mod model_cache;
mod notices;
mod plugin_events;
mod preset;
mod private;
mod prompt;
mod replace;
mod retry;
mod run;
mod session;
mod setup;
mod submission;
mod subprocess;
mod tool_exec;
mod tools;
mod ui;

pub use auth::ProviderLogin;
pub use commands::{Builtin, CommandError, CommandInfo, CommandKind, split_command};
pub use config::{
    CargoSource, Config, ConfigError, Favourite, GLOBAL_DIR, HostDirs, ModelRef, PluginEntry,
    PluginSource, Selection, line_and_column, resolve_config_path,
};
pub use config_file::ConfigFile;
pub use core::{Amended, Core, ModelChoice};
pub use credentials::{CredentialError, CredentialStore};
pub use display::ToolDisplay;
pub use error::{
    AmendError, AuthError, ExpandError, FavouriteError, ReloadError, RunError, SelectError,
    StartError, SteerError, SubmitError, SwitchError,
};
pub use event::{Event, Events, RunOutcome};
pub use instructions::split_skill_message;
pub use linked::{BuildError, BuildOutput, Linker};
pub use load::Registry;
pub use preset::{Endpoint, NamedEndpoint, Preset, PresetKind, name_endpoint};
pub use prompt::Environment;
pub use replace::{FileMode, replace_file};
pub use retry::RetryPolicy;
pub use session::{
    Discarded, HistoryEntry, Recorded, Session, SessionError, SessionHistory, SessionInfo,
    SessionStore,
};
pub use setup::{Models, Setup, SetupPlugin};
pub use submission::Submission;
pub use subprocess::{Launch, SubprocessPlugin};
pub use ui::{DialogRequest, Ui, UiEvent};
pub use velox_plugin::Cancel;
