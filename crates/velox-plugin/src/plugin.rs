//! The wire `Plugin` trait: the seam between the Core and every plugin.

use std::future::Future;
use std::pin::Pin;

use velox_protocol::{
    Credential, DisplayLines, DisplayRequest, InitializeParams, Manifest, Model, PluginError,
    PromptSection, ProviderError, Request, ToolResult,
};

use crate::cx::{ProviderCx, ToolCx};
use crate::events::EventSink;

/// A boxed, sendable future: what the object-safe [`Plugin`] methods return.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The object-safe plugin trait the Core calls.
///
/// `PluginBuilder` in `velox-sdk` builds one from typed contributions. Every argument and result
/// is owned `velox-protocol` data, apart from the call plumbing ([`ProviderCx`], [`EventSink`]),
/// which an adapter turns into messages. An in-process call and a JSON-RPC proxy are therefore
/// interchangeable.
pub trait Plugin: Send + Sync {
    /// The handshake: validates the plugin's config section and reports what it contributes.
    /// Contributions are fixed until the next `initialize` (a reload).
    fn initialize(&self, params: InitializeParams) -> BoxFuture<'_, Result<Manifest, PluginError>>;

    /// The models one of this plugin's providers offers. `cx` carries its credential.
    fn models<'a>(
        &'a self,
        provider: &'a str,
        cx: &'a ProviderCx,
    ) -> BoxFuture<'a, Result<Vec<Model>, ProviderError>>;

    /// Renews `credential` of one of this plugin's providers, which the Core calls shortly
    /// before it expires and once after the provider answered `Auth`. The Core stores the result.
    fn refresh<'a>(
        &'a self,
        provider: &'a str,
        credential: Credential,
    ) -> BoxFuture<'a, Result<Credential, ProviderError>>;

    /// Runs one request through one of this plugin's providers. `cx` carries its credential.
    fn stream<'a>(
        &'a self,
        provider: &'a str,
        request: Request,
        cx: &'a ProviderCx,
        sink: EventSink,
    ) -> BoxFuture<'a, Result<(), ProviderError>>;

    /// Runs one call of one of this plugin's tools. The Core has already validated `args`
    /// against the tool's declared schema; a failure of the call itself is an error result, not
    /// an `Err`.
    fn call_tool<'a>(
        &'a self,
        tool: &'a str,
        args: serde_json::Value,
        cx: &'a ToolCx,
    ) -> BoxFuture<'a, ToolResult>;

    /// Renders tool calls and results for the Front-end: one answer per request, in order. A
    /// tool that renders nothing, an unknown tool and a failed call all answer `None`, which
    /// leaves the Front-end's default rendering. Rendering is cosmetic, so it cannot fail.
    ///
    /// The default renders nothing, for a plugin that has no tools to display.
    fn display(&self, requests: Vec<DisplayRequest>) -> BoxFuture<'_, Vec<DisplayLines>> {
        Box::pin(std::future::ready(vec![None; requests.len()]))
    }

    /// The `system_prompt` hook: the sections this plugin adds to the system prompt. The Core
    /// calls it at the start of every run, and only on plugins that subscribed to
    /// [`Hook::SystemPrompt`](velox_protocol::Hook::SystemPrompt).
    fn system_prompt(&self) -> BoxFuture<'_, Result<Vec<PromptSection>, PluginError>>;
}
