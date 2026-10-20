//! Error types of the Core's public surface.

use std::path::PathBuf;

use velox_protocol::{PluginError, ProviderError, ProviderErrorKind};

use crate::config::{ConfigError, ModelRef};
use crate::credentials::CredentialError;
use crate::session::SessionError;

/// Why the Core could not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The config file could not be loaded.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The config names no model and none was given on the command line.
    #[error("no model configured: set `model = \"provider/model\"` in the config or pass --model")]
    NoModel,
    /// The selected model is not offered by any loaded provider.
    #[error("unknown model `{model}`: no loaded provider offers it")]
    UnknownModel {
        /// The model that was asked for.
        model: ModelRef,
    },
    /// A `[[plugin]]` entry names a plugin velox does not have.
    #[error("unknown plugin `{id}`: it is not a first-party plugin and has no `source`")]
    UnknownPlugin {
        /// The entry's id.
        id: String,
    },
    /// A `[[plugin]]` entry has a `source`, but there is nowhere third-party plugins are
    /// installed.
    #[error(
        "plugin `{id}` is third-party, but there is no data directory to find it in: set HOME, \
         VELOX_DATA_DIR or `data_dir` in the config"
    )]
    NoPluginsDir {
        /// The entry's id.
        id: String,
    },
    /// A third-party plugin's executable could not be started.
    #[error("plugin `{id}` could not be started from {}: {source}", .program.display())]
    PluginSpawn {
        /// The entry's id.
        id: String,
        /// The executable that was run.
        program: PathBuf,
        /// What went wrong.
        source: std::io::Error,
    },
    /// The selected model's provider needs a credential and has none, or the store is unusable.
    #[error(transparent)]
    Credentials(#[from] CredentialError),
    /// The selected model's provider could not list its models.
    #[error("provider `{provider}` could not list its models: {source}")]
    ModelList {
        /// The provider id.
        provider: String,
        /// What went wrong.
        source: ProviderError,
    },
    /// Two enabled `[[plugin]]` entries share an id.
    #[error("plugin `{id}` is listed more than once")]
    DuplicatePlugin {
        /// The repeated id.
        id: String,
    },
    /// A plugin failed its handshake.
    #[error("plugin `{id}` failed to load: {source}")]
    PluginLoad {
        /// The entry's id.
        id: String,
        /// What went wrong.
        source: PluginError,
    },
    /// A plugin reported a different id than its config entry.
    #[error("plugin entry `{entry}` loaded a plugin that calls itself `{reported}`")]
    PluginIdMismatch {
        /// The entry's id.
        entry: String,
        /// The id the plugin reported.
        reported: String,
    },
}

/// Why input was not accepted.
#[derive(Debug, thiserror::Error)]
pub enum SubmitError {
    /// A run is already in progress; only one run exists at a time.
    #[error("a run is already in progress")]
    Busy,
}

/// Why a steer was not accepted.
#[derive(Debug, thiserror::Error)]
pub enum SteerError {
    /// No run is in progress, or the one that was is taking its last step and will not look at
    /// the queue again. The text is input: submit it to start a run.
    #[error("no run is in progress to steer")]
    NotRunning,
}

/// Why a run ended in failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RunError {
    /// The provider failed.
    #[error("provider error: {0}")]
    Provider(ProviderError),
    /// The conversation no longer fits the model's context window.
    #[error(
        "the conversation no longer fits the model's context window ({}); start a new session",
        .0.message
    )]
    ContextOverflow(ProviderError),
    /// The provider's credential is missing, could not be read, or could not be renewed.
    #[error("{0}")]
    Credential(String),
    /// The provider's stream ended without a `done` event.
    #[error("provider ended the stream without finishing the response")]
    IncompleteStream,
    /// The conversation could not be saved to the session file.
    #[error("could not save the session: {0}")]
    Session(String),
}

impl From<ProviderError> for RunError {
    fn from(error: ProviderError) -> Self {
        match error.kind {
            ProviderErrorKind::ContextOverflow => Self::ContextOverflow(error),
            ProviderErrorKind::Auth
            | ProviderErrorKind::RateLimit
            | ProviderErrorKind::Overloaded
            | ProviderErrorKind::Network
            | ProviderErrorKind::InvalidRequest
            | ProviderErrorKind::Cancelled
            | ProviderErrorKind::Other => Self::Provider(error),
        }
    }
}

impl From<CredentialError> for RunError {
    fn from(error: CredentialError) -> Self {
        Self::Credential(error.to_string())
    }
}

impl From<SessionError> for RunError {
    fn from(error: SessionError) -> Self {
        Self::Session(error.to_string())
    }
}
