//! The wire `Plugin` trait: the seam between the Core and every plugin.

use std::future::Future;
use std::pin::Pin;

use serde::{Deserialize, Serialize};

use crate::model::Model;
use crate::provider::{EventSink, ProviderCx, ProviderError, Request};

/// The protocol version spoken across the seam. A major-version mismatch will refuse a plugin
/// once the subprocess adapter exists; in-process plugins always match.
pub const PROTOCOL_VERSION: &str = "1.0";

/// A boxed, sendable future: what the object-safe [`Plugin`] methods return.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The object-safe plugin trait the Core calls.
///
/// [`PluginBuilder`](crate::PluginBuilder) builds one from typed contributions. Every argument
/// and result is owned and serializable, so an in-process call and a JSON-RPC proxy are
/// interchangeable.
pub trait Plugin: Send + Sync {
    /// The handshake: validates the plugin's config section and reports what it contributes.
    /// Contributions are fixed until the next `initialize` (a reload).
    fn initialize(&self, params: InitializeParams) -> BoxFuture<'_, Result<Manifest, PluginError>>;

    /// The models one of this plugin's providers offers.
    fn models<'a>(
        &'a self,
        provider: &'a str,
        cx: &'a ProviderCx,
    ) -> BoxFuture<'a, Result<Vec<Model>, ProviderError>>;

    /// Runs one request through one of this plugin's providers.
    fn stream<'a>(
        &'a self,
        provider: &'a str,
        request: Request,
        cx: &'a ProviderCx,
        sink: EventSink,
    ) -> BoxFuture<'a, Result<(), ProviderError>>;
}

/// What the Core sends in the handshake.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InitializeParams {
    /// The protocol version the Core speaks.
    pub protocol: String,
    /// The plugin's `[plugin.config]` section as JSON; an empty object when absent.
    pub config: serde_json::Value,
}

/// What a plugin reports in the handshake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// The plugin id; must equal the id of its config entry.
    pub id: String,
    /// The protocol version the plugin speaks.
    pub protocol: String,
    /// Ids of the providers it contributes.
    pub providers: Vec<String>,
}

/// The handshake failed; most often an invalid config section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
pub struct PluginError {
    /// Human-readable detail.
    pub message: String,
}

impl PluginError {
    /// An error with the given message.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}
