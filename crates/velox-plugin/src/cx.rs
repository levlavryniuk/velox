//! Per-call context: cancellation, a credential for providers, and progress for tools.

use std::fmt;
use std::future::Future;
use std::sync::Arc;

use tokio::sync::watch;
use velox_protocol::{
    Credential, InputSource, LoginNotice, PluginError, ProviderError, ProviderErrorKind, ToolOutput,
};

use crate::handle::CoreHandle;
use crate::reply::Reply;

/// Per-call context handed to a provider.
#[derive(Debug, Clone, Default)]
pub struct ProviderCx {
    cancel: Cancel,
    credential: Option<Credential>,
}

impl ProviderCx {
    /// A context whose calls are cancelled through `cancel`, with no credential.
    #[must_use]
    pub fn new(cancel: Cancel) -> Self {
        Self {
            cancel,
            credential: None,
        }
    }

    /// The same context carrying the provider's stored `credential`.
    #[must_use]
    pub fn with_credential(mut self, credential: Option<Credential>) -> Self {
        self.credential = credential;
        self
    }

    /// The provider's credential, which the Core keeps fresh; `None` when it has none stored.
    #[must_use]
    pub fn credential(&self) -> Option<&Credential> {
        self.credential.as_ref()
    }

    /// The token signalling that the Core wants the call to stop.
    #[must_use]
    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }
}

/// Per-call context handed to a provider's `login`: the interaction through which the provider
/// talks to the user, whichever Front-end that is, and the cancel that ends it.
///
/// Every prompt fails with a [`Cancelled`](ProviderErrorKind::Cancelled) error when the user
/// dismisses it or the login is cancelled, so a provider can `?` its way through a flow.
#[derive(Debug, Clone, Default)]
pub struct LoginCx {
    cancel: Cancel,
    core: CoreHandle,
}

impl LoginCx {
    /// A context whose login is cancelled through `cancel`.
    #[must_use]
    pub fn new(cancel: Cancel) -> Self {
        Self {
            cancel,
            core: CoreHandle::default(),
        }
    }

    /// The same context, with the plugin's connection to the Core.
    #[must_use]
    pub fn with_core(mut self, core: CoreHandle) -> Self {
        self.core = core;
        self
    }

    /// The cancel signalling that the user gave up on the login.
    #[must_use]
    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }

    /// Asks for a line of text, such as a username, or the code a browser page showed.
    ///
    /// # Errors
    ///
    /// Fails when the user dismisses the prompt, the login is cancelled or the Core is gone.
    pub async fn text(&self, title: impl Into<String>) -> Result<String, ProviderError> {
        self.prompt(self.core.input(title, None)).await
    }

    /// Asks for text that is not echoed as it is typed, such as an API key.
    ///
    /// # Errors
    ///
    /// Fails when the user dismisses the prompt, the login is cancelled or the Core is gone.
    pub async fn secret(&self, title: impl Into<String>) -> Result<String, ProviderError> {
        self.prompt(self.core.secret(title, None)).await
    }

    /// Asks the user to choose one of `options`, and answers the index of the one chosen.
    ///
    /// # Errors
    ///
    /// Fails when the user dismisses the prompt, the login is cancelled or the Core is gone.
    pub async fn select(
        &self,
        title: impl Into<String>,
        options: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<usize, ProviderError> {
        self.prompt(self.core.select(title, options, None)).await
    }

    /// Asks a yes or no question.
    ///
    /// # Errors
    ///
    /// Fails when the user dismisses the prompt, the login is cancelled or the Core is gone.
    pub async fn confirm(&self, title: impl Into<String>) -> Result<bool, ProviderError> {
        self.prompt(self.core.confirm(title, None)).await
    }

    /// Shows the page the user has to visit to sign in; a Front-end that can opens it.
    ///
    /// # Errors
    ///
    /// Fails when the Core is gone.
    pub async fn show_auth_url(
        &self,
        url: impl Into<String>,
        instructions: Option<String>,
    ) -> Result<(), ProviderError> {
        self.notify(LoginNotice::AuthUrl {
            url: url.into(),
            instructions,
        })
        .await
    }

    /// Shows the code to enter on `url`, for a login that has no browser to come back to.
    ///
    /// # Errors
    ///
    /// Fails when the Core is gone.
    pub async fn show_device_code(
        &self,
        url: impl Into<String>,
        code: impl Into<String>,
    ) -> Result<(), ProviderError> {
        self.notify(LoginNotice::DeviceCode {
            url: url.into(),
            code: code.into(),
        })
        .await
    }

    /// Tells the user how the login is getting on.
    ///
    /// # Errors
    ///
    /// Fails when the Core is gone.
    pub async fn show_progress(&self, message: impl Into<String>) -> Result<(), ProviderError> {
        self.notify(LoginNotice::Progress {
            message: message.into(),
        })
        .await
    }

    async fn notify(&self, notice: LoginNotice) -> Result<(), ProviderError> {
        self.core.notify_login(notice).await.map_err(core_gone)
    }

    /// Waits for the user's reply to a prompt, which ends in an error when they give up.
    async fn prompt<T>(
        &self,
        asked: impl Future<Output = Result<Reply<T>, PluginError>>,
    ) -> Result<T, ProviderError> {
        tokio::select! {
            reply = asked => reply.map_err(core_gone)?.answered().ok_or_else(gave_up),
            () = self.cancel.cancelled() => Err(gave_up()),
        }
    }
}

fn gave_up() -> ProviderError {
    ProviderError::new(ProviderErrorKind::Cancelled, "login cancelled")
}

fn core_gone(error: PluginError) -> ProviderError {
    ProviderError::new(ProviderErrorKind::Other, error.message)
}

/// Per-call context handed to a tool.
#[derive(Clone)]
pub struct ToolCx {
    cancel: Cancel,
    progress: Arc<dyn Fn(ToolOutput) + Send + Sync>,
    core: CoreHandle,
    call_id: String,
}

impl fmt::Debug for ToolCx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolCx")
            .field("cancel", &self.cancel)
            .field("call_id", &self.call_id)
            .finish_non_exhaustive()
    }
}

impl ToolCx {
    /// A context whose calls are cancelled through `cancel` and whose progress goes to
    /// `on_progress`. The callback must not block.
    #[must_use]
    pub fn new(cancel: Cancel, on_progress: impl Fn(ToolOutput) + Send + Sync + 'static) -> Self {
        Self {
            cancel,
            progress: Arc::new(on_progress),
            core: CoreHandle::default(),
            call_id: String::new(),
        }
    }

    /// The same context, with the plugin's connection to the Core.
    #[must_use]
    pub fn with_core(mut self, core: CoreHandle) -> Self {
        self.core = core;
        self
    }

    /// The same context, for the call with `id` in the conversation.
    #[must_use]
    pub fn with_call_id(mut self, id: impl Into<String>) -> Self {
        self.call_id = id.into();
        self
    }

    /// The id of the call in the conversation, as in its `ToolCall`: empty when the Core did not
    /// say, as one older than protocol 6.3 does not.
    #[must_use]
    pub fn call_id(&self) -> &str {
        &self.call_id
    }

    /// What the tool may ask of the Core.
    #[must_use]
    pub fn core(&self) -> &CoreHandle {
        &self.core
    }

    /// The token signalling that the Core wants the call to stop.
    #[must_use]
    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }

    /// Reports partial output while the call is still running.
    pub fn progress(&self, output: ToolOutput) {
        (self.progress)(output);
    }
}

/// Per-call context handed to a command, whether it runs or completes.
#[derive(Debug, Clone, Default)]
pub struct CommandCx {
    cancel: Cancel,
    core: CoreHandle,
}

impl CommandCx {
    /// A context whose calls are cancelled through `cancel`.
    #[must_use]
    pub fn new(cancel: Cancel) -> Self {
        Self {
            cancel,
            core: CoreHandle::default(),
        }
    }

    /// The same context, with the plugin's connection to the Core. A message the command sends
    /// reaches the `input` hook as coming from a command.
    #[must_use]
    pub fn with_core(mut self, core: CoreHandle) -> Self {
        self.core = core.sending_as(InputSource::Command);
        self
    }

    /// What the command may ask of the Core.
    #[must_use]
    pub fn core(&self) -> &CoreHandle {
        &self.core
    }

    /// The token signalling that the Core wants the call to stop.
    #[must_use]
    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }
}

/// Per-call context handed to a hook.
#[derive(Debug, Clone, Default)]
pub struct HookCx {
    cancel: Cancel,
    core: CoreHandle,
}

impl HookCx {
    /// A context whose call is cancelled through `cancel`.
    #[must_use]
    pub fn new(cancel: Cancel) -> Self {
        Self {
            cancel,
            core: CoreHandle::default(),
        }
    }

    /// The same context, with the plugin's connection to the Core.
    #[must_use]
    pub fn with_core(mut self, core: CoreHandle) -> Self {
        self.core = core;
        self
    }

    /// What the hook may ask of the Core.
    #[must_use]
    pub fn core(&self) -> &CoreHandle {
        &self.core
    }

    /// The token signalling that the Core has stopped waiting for the hook, because it took
    /// longer than its timeout.
    #[must_use]
    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }
}

/// Context handed to a plugin event handler: what it may ask of the Core.
#[derive(Debug, Clone, Default)]
pub struct EventCx {
    core: CoreHandle,
}

impl EventCx {
    /// A context with the plugin's connection to the Core.
    #[must_use]
    pub fn new(core: CoreHandle) -> Self {
        Self { core }
    }

    /// What the handler may ask of the Core.
    #[must_use]
    pub fn core(&self) -> &CoreHandle {
        &self.core
    }
}

/// A cancellation token. Clones share one flag.
#[derive(Debug, Clone)]
pub struct Cancel {
    flag: Arc<watch::Sender<bool>>,
}

impl Default for Cancel {
    fn default() -> Self {
        Self::new()
    }
}

impl Cancel {
    /// A token that has not been cancelled.
    #[must_use]
    pub fn new() -> Self {
        Self {
            flag: Arc::new(watch::channel(false).0),
        }
    }

    /// Signals cancellation to every clone.
    pub fn cancel(&self) {
        self.flag.send_replace(true);
    }

    /// Whether [`cancel`](Self::cancel) has been called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.flag.borrow()
    }

    /// Resolves once the token is cancelled.
    pub async fn cancelled(&self) {
        let mut receiver = self.flag.subscribe();
        if receiver.wait_for(|cancelled| *cancelled).await.is_err() {
            // Unreachable while `self` holds the sender; never resolve rather than report a
            // cancellation nobody asked for.
            std::future::pending::<()>().await;
        }
    }
}
