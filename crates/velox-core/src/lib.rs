//! The headless velox Core: config, plugin host, and the agent loop.
//!
//! A Front-end (print mode, the TUI, the test harness) builds a [`Core`] from a [`Config`] and a
//! [`Registry`] of first-party plugins, submits input, and presents the [`Event`]s that come
//! back. The Core knows nothing about the terminal.
#![deny(missing_docs)]

mod config;
mod core;
mod error;
mod event;
mod instructions;
mod prompt;
mod run;
mod session;
mod subprocess;
mod tool_exec;
mod tools;

pub use config::{
    Config, ConfigError, HostDirs, ModelRef, PluginEntry, PluginSource, resolve_config_path,
};
pub use core::{Core, Registry};
pub use error::{RunError, StartError, SubmitError};
pub use event::{Event, Events, RunOutcome};
pub use prompt::Environment;
pub use session::{Session, SessionError, SessionInfo, SessionStore};
pub use subprocess::SubprocessPlugin;
