//! What a plugin asks of the Core: the `core` request and what it answers.

use std::path::PathBuf;
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::hook::InputSource;
use crate::model::{Model, ThinkingLevel};
use crate::styled::StyledLine;
use crate::ui::{Dialog, LoginNotice, NotifyLevel};

/// When a message a plugin sends is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// As a steer: the run in progress takes it at its next boundary. With no run in progress it
    /// starts one.
    Steer,
    /// Once the run in progress has ended, as the input of a run of its own; at once when there
    /// is no run. The only way for a plugin to chain runs.
    NextRun,
}

/// One of a plugin's own entries in the session, as it wrote it with `append_entry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginEntry {
    /// What the plugin calls this kind of entry.
    pub kind: String,
    /// What it stored.
    pub data: serde_json::Value,
}

/// The model a run is making its requests with: its working selection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActiveModel {
    /// The id of the provider that serves it.
    pub provider: String,
    /// What the provider says about it.
    pub model: Model,
    /// The level it runs at, which is one of the model's own.
    pub thinking: ThinkingLevel,
}

/// A model a loaded provider offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AvailableModel {
    /// The id of the provider that serves it.
    pub provider: String,
    /// What the provider says about it.
    pub model: Model,
}

/// The model, and optionally the level, a message asks the run to continue with once it takes
/// that message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelSelection {
    /// The provider that serves the model.
    pub provider: String,
    /// The model's id.
    pub model: String,
    /// The level to run it at, or the level in use when the message is taken. A level the model
    /// does not support becomes the nearest one it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<ThinkingLevel>,
}

/// Where and what the Core is running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HostInfo {
    /// The working directory the agent's tools operate in.
    pub cwd: PathBuf,
    /// The version of velox, as `major.minor.patch`.
    pub velox_version: String,
    /// The ids of the loaded plugins, in config order.
    pub plugins: Vec<String>,
    /// A process-local counter advanced whenever a session starts, including amend and reload.
    /// Temporary plugin state about the previous session is stale when this changes.
    pub session_generation: u64,
    /// A directory only this plugin uses, for state that outlives a session; the Core creates
    /// it. `None` when this velox keeps no data on disk.
    pub data_dir: Option<PathBuf>,
    /// The file the session is stored in, which the Core creates when the first entry is
    /// written. `None` when the session is not saved. A plugin that keeps files for a session
    /// puts them beside it, so they go away with it: in a directory named like it with an
    /// extension of the plugin's own (`<session>.<extension>`). A fork gets hard links to the
    /// files in that directory, so a plugin writes each file once or replaces it whole, and
    /// never changes one in place.
    pub session_file: Option<PathBuf>,
    /// The config file the Core loaded, so that a plugin can start velox with the same config.
    /// `None` when the Core was given its config without a file, and from a Core older than
    /// protocol 6.3.
    #[serde(default)]
    pub config_path: Option<PathBuf>,
}

/// Params of `core`: one thing a plugin asks of the Core, tagged by `call`.
///
/// The reads answer at once. `send_message` is queued: the answer only says the Core took it, and
/// the Core delivers it in turn, so a call cannot wait on the work it asked for. `abort` takes
/// effect at once but only matters at a boundary (the next checkpoint), and `append_entry`
/// answers once the entry is written. `ask` is the one call that
/// waits, for the user; the others that show something answer at once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum CoreRequest {
    /// The session's messages from the one at index `since`, oldest first. Answers `Message[]`:
    /// every message when `since` is 0, the default, and none when the session has no more.
    ///
    /// Within one `session_generation` messages are only ever added, so a plugin that keeps up
    /// with them asks for the ones after those it has, since protocol 6.2. An older Core ignores
    /// `since` and answers every message.
    Messages {
        /// How many messages to leave out at the start.
        #[serde(default)]
        since: usize,
    },
    /// The entries this plugin appended to the session, oldest first. Answers `PluginEntry[]`.
    /// A plugin never sees another plugin's entries.
    Entries,
    /// The model the run is making its requests with. Answers [`ActiveModel`].
    Model,
    /// Where and what the Core is running. Answers [`HostInfo`].
    Info,
    /// The models the loaded providers offer, in config order. Answers `AvailableModel[]`.
    /// Providers list their models in the background, so one that has not answered yet offers
    /// what it offered last time, or nothing. Since protocol 6.3.
    Models,
    /// Replaces this plugin's own `[plugin.config]` in the config file the Core loaded with
    /// `config`, keeping the comments and formatting of what stays. It never writes another
    /// plugin's entry or another file, and the plugin is not initialized again: it takes the new
    /// config itself. Answers `null`; fails when there is no config file or it cannot be written.
    /// Since protocol 6.3.
    SetConfig {
        /// The whole new section, a JSON object.
        config: serde_json::Value,
    },
    /// Sends `text` as a user message. Answers `null`.
    SendMessage {
        /// The message.
        text: String,
        /// When it is taken.
        delivery: Delivery,
        /// `command` when a command sends it, otherwise `plugin`; the `input` hook sees which.
        /// `user` counts as `plugin`.
        #[serde(default = "plugin_source")]
        source: InputSource,
        /// The model to continue with once the Core takes this message, which is the only way a
        /// plugin changes the model: the change follows the message, so it never lands halfway
        /// through a run's turns. Messages taken together as one batch use the latest one's.
        /// Without it the message continues with the model in use.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selection: Option<ModelSelection>,
    },
    /// Aborts the run in progress, at the next checkpoint: right after the current hook or tool
    /// returns, or at once if the model is streaming. Answers `null`; does nothing when there is
    /// no run.
    Abort,
    /// Writes an entry into the session: never sent to the model, replayed to the plugin through
    /// `entries`, and discarded with the turns after it when the user amends an earlier message.
    /// Answers `null`.
    AppendEntry {
        /// What this kind of entry is called.
        kind: String,
        /// What to store.
        data: serde_json::Value,
    },
    /// Puts a dialog to the user and waits for the answer. Answers [`DialogOutcome`](crate::DialogOutcome). Dialogs
    /// from several plugins queue and are shown one at a time, and the time a plugin spends
    /// waiting for one does not count towards the timeout of its hooks.
    Ask {
        /// The question.
        dialog: Dialog,
        /// How long the user gets, counted from when the dialog is shown. Without one, as long as
        /// they take.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<Duration>,
    },
    /// Tells the user something, as a line in the conversation. Not stored in the session.
    /// Answers `null`.
    NotifyUser {
        /// How much it matters.
        level: NotifyLevel,
        /// What to say.
        text: String,
    },
    /// Leaves an agent notice: `text` goes to the model, from this plugin, rather than to the
    /// user. The Core queues it and answers `null` at once. It is taken at the next boundary of
    /// the run in progress, together with the steers but without skipping any tool call, or,
    /// when none is in progress or it is ending, right after the input message of the next run.
    /// A notice never starts a run and never keeps one going. Notices not yet taken are dropped
    /// whenever a session starts (new, resume, amend, reload). A taken notice is stored in the
    /// session as a [`Message::AgentNotice`](crate::Message::AgentNotice).
    NotifyAgent {
        /// What to tell the model.
        text: String,
    },
    /// Tells the user how a login is going: where to sign in, a code to enter, or progress. Not
    /// stored in the session. Answers `null`.
    NotifyLogin {
        /// What to tell them.
        notice: LoginNotice,
    },
    /// Sets the text this plugin shows under `key` in the footer, or removes it when `text` is
    /// missing. Answers `null`.
    SetStatus {
        /// Which of the plugin's statuses; setting the same key again replaces it.
        key: String,
        /// What to show.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// Sets the block of lines this plugin shows under `key` above the editor, or removes it
    /// when `lines` is empty. Answers `null`.
    SetWidget {
        /// Which of the plugin's widgets; setting the same key again replaces it.
        key: String,
        /// What to show.
        lines: Vec<StyledLine>,
    },
}

fn plugin_source() -> InputSource {
    InputSource::Plugin
}
