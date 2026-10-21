//! Per-call context: cancellation, a credential for providers, and progress for tools.

use std::fmt;
use std::sync::Arc;

use tokio::sync::watch;
use velox_protocol::{Credential, ToolOutput};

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

/// Per-call context handed to a tool.
#[derive(Clone)]
pub struct ToolCx {
    cancel: Cancel,
    progress: Arc<dyn Fn(ToolOutput) + Send + Sync>,
}

impl fmt::Debug for ToolCx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolCx")
            .field("cancel", &self.cancel)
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
        }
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
}

impl CommandCx {
    /// A context whose calls are cancelled through `cancel`.
    #[must_use]
    pub fn new(cancel: Cancel) -> Self {
        Self { cancel }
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
}

impl HookCx {
    /// A context whose call is cancelled through `cancel`.
    #[must_use]
    pub fn new(cancel: Cancel) -> Self {
        Self { cancel }
    }

    /// The token signalling that the Core has stopped waiting for the hook, because it took
    /// longer than its timeout.
    #[must_use]
    pub fn cancel(&self) -> &Cancel {
        &self.cancel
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
