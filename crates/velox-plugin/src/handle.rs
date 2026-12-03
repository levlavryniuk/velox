//! The plugin's way to ask the Core things: read the session, and drive it.
//!
//! A plugin reaches the Core through the [`CoreHandle`] its context carries. What is behind the
//! handle depends on the transport: the Core itself for a plugin in the same process, a JSON-RPC
//! `core` request over the pipe for a subprocess. Either way the calls and what they answer are
//! those of [`CoreRequest`].

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::de::DeserializeOwned;
use velox_protocol::{
    ActiveModel, Answer, AvailableModel, CoreRequest, Delivery, Dialog, DialogOutcome, HostInfo,
    InputSource, LoginNotice, Message, ModelSelection, NotifyLevel, PluginEntry, PluginError,
    Question, QuestionnaireAnswer, StyledLine,
};

use crate::plugin::BoxFuture;
use crate::reply::Reply;

/// Where a plugin's calls to the Core go: one request, one answer.
pub trait CoreLink: Send + Sync {
    /// Makes `request` and returns the JSON it answers, whose shape [`CoreRequest`] documents.
    fn call(&self, request: CoreRequest) -> BoxFuture<'_, Result<serde_json::Value, PluginError>>;
}

/// A plugin's connection to the Core, for the calls a plugin may make while it handles one.
///
/// The reads answer at once. [`send_message`](Self::send_message) and [`abort`](Self::abort)
/// return as soon as the Core has taken the request and never wait for the work: the Core applies
/// them at the next safe boundary, so a handler that makes one cannot deadlock on the work it
/// asked for. What shows something to the user answers at once
/// too, except the dialogs ([`select`](Self::select), [`confirm`](Self::confirm),
/// [`input`](Self::input), [`questionnaire`](Self::questionnaire), [`dialog`](Self::dialog)),
/// which wait for the user.
#[derive(Clone)]
pub struct CoreHandle {
    link: Option<Arc<dyn CoreLink>>,
    source: InputSource,
}

impl Default for CoreHandle {
    /// A handle that is not connected to a Core: every call fails.
    fn default() -> Self {
        Self {
            link: None,
            source: InputSource::Plugin,
        }
    }
}

impl fmt::Debug for CoreHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoreHandle")
            .field("connected", &self.link.is_some())
            .finish_non_exhaustive()
    }
}

impl CoreHandle {
    /// A handle whose calls go to `link`.
    #[must_use]
    pub fn new(link: Arc<dyn CoreLink>) -> Self {
        Self {
            link: Some(link),
            source: InputSource::Plugin,
        }
    }

    /// The same connection, saying messages it sends come from `source`.
    #[must_use]
    pub fn sending_as(mut self, source: InputSource) -> Self {
        self.source = source;
        self
    }

    /// The session's messages, oldest first.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn messages(&self) -> Result<Vec<Message>, PluginError> {
        self.messages_since(0).await
    }

    /// The session's messages from the one at index `since`, oldest first: what was added since
    /// a plugin last looked. Messages are only ever added until the session generation changes,
    /// so keeping up with them needs no more than this.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn messages_since(&self, since: usize) -> Result<Vec<Message>, PluginError> {
        self.ask(CoreRequest::Messages { since }).await
    }

    /// The entries this plugin appended to the session, oldest first: how it restores its state
    /// when a session starts or resumes. Other plugins' entries are not visible.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn entries(&self) -> Result<Vec<PluginEntry>, PluginError> {
        self.ask(CoreRequest::Entries).await
    }

    /// The model the next request is made with.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn model(&self) -> Result<ActiveModel, PluginError> {
        self.ask(CoreRequest::Model).await
    }

    /// The working directory, the velox version and this plugin's data directory.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn info(&self) -> Result<HostInfo, PluginError> {
        self.ask(CoreRequest::Info).await
    }

    /// The working directory the agent's tools operate in.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn cwd(&self) -> Result<PathBuf, PluginError> {
        Ok(self.info().await?.cwd)
    }

    /// The models the loaded providers offer, in config order.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn models(&self) -> Result<Vec<AvailableModel>, PluginError> {
        self.ask(CoreRequest::Models).await
    }

    /// Saves `config`, a JSON object, as this plugin's whole `[plugin.config]` in the config
    /// file, keeping the comments and formatting of what stays. The plugin is not initialized
    /// again, so it starts using `config` itself.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when there is no config file, it cannot be written, or the Core
    /// cannot be reached.
    pub async fn set_config(&self, config: serde_json::Value) -> Result<(), PluginError> {
        self.ask(CoreRequest::SetConfig { config }).await
    }

    /// Sends `text` as a user message, which goes through the `input` hook first: as a steer of
    /// the run in progress (or a run of its own, when there is none), or as the input of the run
    /// after this one. A command's message reaches the hook as coming from a command, anyone
    /// else's as coming from a plugin. The run goes on with the model it is using.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn send_message(
        &self,
        text: impl Into<String>,
        delivery: Delivery,
    ) -> Result<(), PluginError> {
        self.send(text.into(), delivery, None).await
    }

    /// Like [`send_message`](Self::send_message), and the run goes on with `selection` from the
    /// moment it takes the message. That is how a plugin changes the model: the change follows
    /// the message and never lands in the middle of a run's turns. The user's own unsent choice
    /// is never touched.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached. A model the Core does not offer
    /// fails the run that takes the message.
    pub async fn send_message_with(
        &self,
        text: impl Into<String>,
        delivery: Delivery,
        selection: ModelSelection,
    ) -> Result<(), PluginError> {
        self.send(text.into(), delivery, Some(selection)).await
    }

    async fn send(
        &self,
        text: String,
        delivery: Delivery,
        selection: Option<ModelSelection>,
    ) -> Result<(), PluginError> {
        self.ask(CoreRequest::SendMessage {
            text,
            delivery,
            source: self.source,
            selection,
        })
        .await
    }

    /// Aborts the run in progress at the next checkpoint. Does nothing when there is none.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn abort(&self) -> Result<(), PluginError> {
        self.ask(CoreRequest::Abort).await
    }

    /// Writes an entry of `kind` into the session. The model never sees it; it comes back
    /// through [`entries`](Self::entries), and is discarded with the turns after it when the
    /// user amends an earlier message.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the entry cannot be written or the Core cannot be reached.
    pub async fn append_entry(
        &self,
        kind: impl Into<String>,
        data: serde_json::Value,
    ) -> Result<(), PluginError> {
        self.ask(CoreRequest::AppendEntry {
            kind: kind.into(),
            data,
        })
        .await
    }

    /// Asks the user to choose one of `options`, who can narrow a long list by typing. Answers
    /// the index of the option chosen. Without a `timeout` the user takes as long as they like.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn select(
        &self,
        title: impl Into<String>,
        options: impl IntoIterator<Item = impl Into<String>>,
        timeout: Option<Duration>,
    ) -> Result<Reply<usize>, PluginError> {
        let dialog = Dialog::Select {
            title: title.into(),
            options: options.into_iter().map(Into::into).collect(),
        };
        self.answer_to(dialog, timeout, |answer| match answer {
            Answer::Select { index } => Some(index),
            Answer::Confirm { .. }
            | Answer::Input { .. }
            | Answer::Secret { .. }
            | Answer::Questionnaire(_) => None,
        })
        .await
    }

    /// Asks the user a yes or no question.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn confirm(
        &self,
        title: impl Into<String>,
        timeout: Option<Duration>,
    ) -> Result<Reply<bool>, PluginError> {
        let dialog = Dialog::Confirm {
            title: title.into(),
            message: None,
        };
        self.answer_to(dialog, timeout, |answer| match answer {
            Answer::Confirm { confirmed } => Some(confirmed),
            Answer::Select { .. }
            | Answer::Input { .. }
            | Answer::Secret { .. }
            | Answer::Questionnaire(_) => None,
        })
        .await
    }

    /// Asks the user for a line of text.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn input(
        &self,
        title: impl Into<String>,
        timeout: Option<Duration>,
    ) -> Result<Reply<String>, PluginError> {
        let dialog = Dialog::Input {
            title: title.into(),
            placeholder: None,
        };
        self.entered(dialog, timeout).await
    }

    /// Asks the user for text that is not to be shown as they type it, such as an API key.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn secret(
        &self,
        title: impl Into<String>,
        timeout: Option<Duration>,
    ) -> Result<Reply<String>, PluginError> {
        let dialog = Dialog::Secret {
            title: title.into(),
        };
        self.entered(dialog, timeout).await
    }

    /// Puts `questions` to the user together, as a questionnaire, and answers what they
    /// submitted: one answer per question, any of them blank. A tool that calls this lists
    /// [`DialogKind::Questionnaire`](velox_protocol::DialogKind::Questionnaire) in its `asks`.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn questionnaire(
        &self,
        questions: Vec<Question>,
        timeout: Option<Duration>,
    ) -> Result<Reply<QuestionnaireAnswer>, PluginError> {
        let dialog = Dialog::Questionnaire { questions };
        self.answer_to(dialog, timeout, |answer| match answer {
            Answer::Questionnaire(answer) => Some(answer),
            Answer::Select { .. }
            | Answer::Confirm { .. }
            | Answer::Input { .. }
            | Answer::Secret { .. } => None,
        })
        .await
    }

    /// Puts any `dialog` to the user, for the ones the shorthands above leave out a field of (a
    /// confirm's message, an input's placeholder).
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn dialog(
        &self,
        dialog: Dialog,
        timeout: Option<Duration>,
    ) -> Result<DialogOutcome, PluginError> {
        self.ask(CoreRequest::Ask { dialog, timeout }).await
    }

    /// Tells the user something, as a line in the conversation. It is not stored in the session.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn notify_user(
        &self,
        level: NotifyLevel,
        text: impl Into<String>,
    ) -> Result<(), PluginError> {
        self.ask(CoreRequest::NotifyUser {
            level,
            text: text.into(),
        })
        .await
    }

    /// Leaves `text` for the model, as an agent notice from this plugin. The Core takes it at the
    /// next boundary of the run in progress without skipping any tool call, or right after the
    /// input of the next run; it never starts a run or keeps one going. It is dropped when a
    /// session starts before it is taken.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn notify_agent(&self, text: impl Into<String>) -> Result<(), PluginError> {
        self.ask(CoreRequest::NotifyAgent { text: text.into() })
            .await
    }

    /// Tells the user how a login is going. It is not stored in the session.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn notify_login(&self, notice: LoginNotice) -> Result<(), PluginError> {
        self.ask(CoreRequest::NotifyLogin { notice }).await
    }

    /// Shows `text` in the footer under `key`, replacing what this plugin showed there before.
    /// `None` removes it.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn set_status(
        &self,
        key: impl Into<String>,
        text: Option<String>,
    ) -> Result<(), PluginError> {
        self.ask(CoreRequest::SetStatus {
            key: key.into(),
            text,
        })
        .await
    }

    /// Shows `lines` above the editor under `key`, replacing what this plugin showed there
    /// before. No lines removes it.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn set_widget(
        &self,
        key: impl Into<String>,
        lines: Vec<StyledLine>,
    ) -> Result<(), PluginError> {
        self.ask(CoreRequest::SetWidget {
            key: key.into(),
            lines,
        })
        .await
    }

    /// Makes `request` and returns the JSON the Core answers, as [`CoreRequest`] documents. The
    /// typed methods are this with the answer decoded; a transport that carries requests for a
    /// plugin uses this one.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core refuses the request or cannot be reached.
    pub async fn call(&self, request: CoreRequest) -> Result<serde_json::Value, PluginError> {
        let link = self
            .link
            .as_ref()
            .ok_or_else(|| PluginError::new("this plugin is not connected to a Core"))?;
        link.call(request).await
    }

    /// Puts `dialog` to the user and reads the answer with `pick`, which says what an answer of
    /// the right kind holds.
    async fn answer_to<T>(
        &self,
        dialog: Dialog,
        timeout: Option<Duration>,
        pick: impl FnOnce(Answer) -> Option<T>,
    ) -> Result<Reply<T>, PluginError> {
        match self.dialog(dialog, timeout).await? {
            DialogOutcome::Answered { value } => pick(value)
                .map(Reply::Answered)
                .ok_or_else(|| PluginError::new("the Core answered a dialog with the wrong kind")),
            DialogOutcome::Cancelled => Ok(Reply::Cancelled),
            DialogOutcome::NotShown => Ok(Reply::NotShown),
            DialogOutcome::TimedOut => Ok(Reply::TimedOut),
        }
    }

    /// Puts a `dialog` that is answered with text to the user.
    async fn entered(
        &self,
        dialog: Dialog,
        timeout: Option<Duration>,
    ) -> Result<Reply<String>, PluginError> {
        self.answer_to(dialog, timeout, |answer| match answer {
            Answer::Input { text } | Answer::Secret { text } => Some(text),
            Answer::Select { .. } | Answer::Confirm { .. } | Answer::Questionnaire(_) => None,
        })
        .await
    }

    async fn ask<T: DeserializeOwned>(&self, request: CoreRequest) -> Result<T, PluginError> {
        let answer = self.call(request).await?;
        serde_json::from_value(answer)
            .map_err(|error| PluginError::new(format!("unreadable answer from the Core: {error}")))
    }
}
