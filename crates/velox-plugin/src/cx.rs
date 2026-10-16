//! Per-call context: cancellation.

use std::sync::Arc;

use tokio::sync::watch;

/// Per-call context handed to a provider.
#[derive(Debug, Clone, Default)]
pub struct ProviderCx {
    cancel: Cancel,
}

impl ProviderCx {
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
