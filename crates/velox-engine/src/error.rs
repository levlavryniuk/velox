//! Error types of the Core's public surface.

use std::path::PathBuf;

use velox_protocol::{PluginError, ProviderError, ProviderErrorKind};

use crate::config::{ConfigError, ModelRef};
use crate::credentials::CredentialError;
use crate::linked::BuildError;
use crate::session::SessionError;

/// Why the Core could not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The config file could not be loaded.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The config names no model and none was given on the command line.
    #[error(
        "no model configured: set `model = \"provider/model\"` in the config or pass --model; \
         `vx models` lists what you can use"
    )]
    NoModel,
    /// The selected model is not offered by any loaded provider.
    #[error(
        "unknown model `{model}`: no loaded provider offers it; `vx models` lists what you can use"
    )]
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
    /// A linked plugin's crate could not be built.
    #[error("linked plugin `{id}` could not be built: {source}")]
    PluginBuild {
        /// The entry's id.
        id: String,
        /// What went wrong.
        source: BuildError,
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

/// Why a model could not be selected.
#[derive(Debug, thiserror::Error)]
pub enum SelectError {
    /// No loaded provider offers the model.
    #[error(
        "unknown model `{model}`: no loaded provider offers it; `vx models` lists what you can use"
    )]
    Unknown {
        /// The model that was asked for.
        model: ModelRef,
    },
    /// The model's provider could not list its models.
    #[error("provider `{provider}` could not list its models: {source}")]
    ModelList {
        /// The provider id.
        provider: String,
        /// What went wrong.
        source: ProviderError,
    },
    /// The model's provider needs a credential and has none, or the store is unusable.
    #[error(transparent)]
    Credentials(#[from] CredentialError),
}

impl From<SelectError> for StartError {
    fn from(error: SelectError) -> Self {
        match error {
            SelectError::Unknown { model } => Self::UnknownModel { model },
            SelectError::ModelList { provider, source } => Self::ModelList { provider, source },
            SelectError::Credentials(error) => Self::Credentials(error),
        }
    }
}

/// Why a favourite could not be saved.
#[derive(Debug, thiserror::Error)]
pub enum FavouriteError {
    /// The Core was not started from a config file, so there is none to save to.
    #[error("there is no config file to save favourites in")]
    NoConfigFile,
    /// The config file does not load, or cannot be written. It is left as it was.
    #[error(transparent)]
    Config(#[from] ConfigError),
}

/// Why logging in to a provider or out of it did not work.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// No loaded provider has this id.
    #[error("unknown provider `{provider}`")]
    UnknownProvider {
        /// The id that was asked for.
        provider: String,
    },
    /// The provider does not declare this way to log in.
    #[error("provider `{provider}` does not offer that way to log in")]
    UnknownMethod {
        /// The provider id.
        provider: String,
    },
    /// The provider could not log the user in, or the user gave up.
    #[error("{}", .0.message)]
    Failed(ProviderError),
    /// The credential store could not be read or written.
    #[error(transparent)]
    Credentials(#[from] CredentialError),
}

/// Why the plugins could not be reloaded. Whatever the reason, nothing changed.
#[derive(Debug, thiserror::Error)]
pub enum ReloadError {
    /// A run is in progress; reloading would change its tools under it.
    #[error("a run is in progress: reload when it has finished")]
    Busy,
    /// The new config does not load: a plugin failed its handshake or the active model is gone.
    #[error(transparent)]
    Failed(#[from] StartError),
}

/// Why the session could not be changed.
#[derive(Debug, thiserror::Error)]
pub enum SwitchError {
    /// A run is in progress; it belongs to the session that is open.
    #[error("a run is in progress: wait for it to finish or abort it")]
    Busy,
    /// Sessions are not being saved (`--no-session`), so there is none to go back to.
    #[error("sessions are not being saved, so there is nothing to resume")]
    NotSaving,
    /// The session could not be opened.
    #[error(transparent)]
    Session(#[from] SessionError),
}

/// A `/skill-name` could not be turned into the message it stands for.
#[derive(Debug, thiserror::Error)]
#[error("could not read skill `{skill}`: {source}")]
pub struct ExpandError {
    /// The skill's name.
    pub skill: String,
    /// What went wrong reading its file.
    pub source: std::io::Error,
}

/// Why an amend did not happen.
#[derive(Debug, thiserror::Error)]
pub enum AmendError {
    /// The edited message is a skill whose file could not be read. Nothing was aborted or cut.
    #[error(transparent)]
    Skill(#[from] ExpandError),
    /// The session has no such message, or its file could not be cut. A run that was in progress
    /// has been aborted nonetheless.
    #[error(transparent)]
    Session(#[from] SessionError),
}

/// Why input was not accepted.
#[derive(Debug, thiserror::Error)]
pub enum SubmitError {
    /// A run is already in progress; only one run exists at a time.
    #[error("a run is already in progress")]
    Busy,
    /// The input is a skill whose file could not be read.
    #[error(transparent)]
    Skill(#[from] ExpandError),
}

/// Why a steer was not accepted.
#[derive(Debug, thiserror::Error)]
pub enum SteerError {
    /// No run is in progress, or the one that was is taking its last turn and will not look at
    /// the queue again. The text is input: submit it to start a run.
    #[error("no run is in progress to steer")]
    NotRunning,
    /// The steer is a skill whose file could not be read.
    #[error(transparent)]
    Skill(#[from] ExpandError),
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
    /// The provider's credential is missing, could not be read, could not be renewed, or was
    /// rejected.
    #[error("{0}")]
    Credential(String),
    /// The model could not be found among those its provider lists, or its provider could not
    /// list them.
    #[error("{0}")]
    Model(String),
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

impl From<SelectError> for RunError {
    fn from(error: SelectError) -> Self {
        Self::Model(error.to_string())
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
