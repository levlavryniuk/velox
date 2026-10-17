//! The author-facing `Provider` trait.

use std::future::Future;

use velox_plugin::{EventSink, ProviderCx};
use velox_protocol::{Model, ProviderError, Request};

/// A connection from the Core to an LLM service: its models and streaming.
///
/// Authors write `async fn` in their impl; the `Send` bound on the returned futures is what the
/// Core needs to drive them from any task. Providers never retry: they classify failures with
/// [`ProviderError`] and the Core decides.
pub trait Provider: Send + Sync + 'static {
    /// The provider id; models are addressed as `provider_id/model_id`.
    fn id(&self) -> &str;

    /// The models this provider offers. May be a static list.
    fn models(
        &self,
        cx: &ProviderCx,
    ) -> impl Future<Output = Result<Vec<Model>, ProviderError>> + Send;

    /// Runs one request, pushing events into `sink` as they arrive.
    ///
    /// Returns `Ok` once the stream ended with a `Done` event. When the call is cancelled it
    /// stops and returns an error of kind `Cancelled`.
    fn stream(
        &self,
        request: Request,
        cx: &ProviderCx,
        sink: EventSink,
    ) -> impl Future<Output = Result<(), ProviderError>> + Send;
}
