//! The plugin's way to ask the Core things: read the session, and drive it.
//!
//! A plugin reaches the Core through the [`CoreHandle`] its context carries. What is behind the
//! handle depends on the transport: the Core itself for a plugin in the same process, a JSON-RPC
//! `core` request over the pipe for a subprocess. Either way the calls and what they answer are
//! those of [`CoreRequest`].

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use velox_protocol::{
    ActiveModel, CoreRequest, Delivery, HostInfo, InputSource, Message, PluginEntry, PluginError,
    ThinkingLevel,
};

use crate::plugin::BoxFuture;

/// Where a plugin's calls to the Core go: one request, one answer.
pub trait CoreLink: Send + Sync {
    /// Makes `request` and returns the JSON it answers, whose shape [`CoreRequest`] documents.
    fn call(&self, request: CoreRequest) -> BoxFuture<'_, Result<serde_json::Value, PluginError>>;
}

/// A plugin's connection to the Core, for the calls a plugin may make while it handles one.
///
/// The reads answer at once. [`send_message`](Self::send_message), [`abort`](Self::abort) and
/// [`set_model`](Self::set_model) return as soon as the Core has taken the request and never wait
/// for the work: the Core applies them at the next safe boundary, so a handler that makes one
/// cannot deadlock on the work it asked for.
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
        self.ask(CoreRequest::Messages).await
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

    /// Sends `text` as a user message, which goes through the `input` hook first: as a steer of
    /// the run in progress (or a run of its own, when there is none), or as the input of the run
    /// after this one. A command's message reaches the hook as coming from a command, anyone
    /// else's as coming from a plugin.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core cannot be reached.
    pub async fn send_message(
        &self,
        text: impl Into<String>,
        delivery: Delivery,
    ) -> Result<(), PluginError> {
        self.ask(CoreRequest::SendMessage {
            text: text.into(),
            delivery,
            source: self.source,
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

    /// Makes `model` of `provider` the active model from the next request on, at `thinking` or,
    /// with `None`, the level in use.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the Core does not offer the model or cannot be reached.
    pub async fn set_model(
        &self,
        provider: impl Into<String>,
        model: impl Into<String>,
        thinking: Option<ThinkingLevel>,
    ) -> Result<(), PluginError> {
        self.ask(CoreRequest::SetModel {
            provider: provider.into(),
            model: model.into(),
            thinking,
        })
        .await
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

    async fn ask<T: DeserializeOwned>(&self, request: CoreRequest) -> Result<T, PluginError> {
        let answer = self.call(request).await?;
        serde_json::from_value(answer)
            .map_err(|error| PluginError::new(format!("unreadable answer from the Core: {error}")))
    }
}
