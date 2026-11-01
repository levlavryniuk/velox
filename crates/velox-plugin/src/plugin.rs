//! The wire `Plugin` trait: the seam between the Core and every plugin.

use std::future::Future;
use std::pin::Pin;

use velox_protocol::{
    AmendParams, AuthMethod, Completion, Credential, DisplayLines, DisplayRequest,
    InitializeParams, Input, InputAction, Manifest, Message, Model, PluginError, PluginEvent,
    PromptSection, ProviderError, Request, ToolCall, ToolCallAction, ToolResult,
};

use crate::cx::{CommandCx, HookCx, LoginCx, ProviderCx, ToolCx};
use crate::events::EventSink;
use crate::handle::CoreHandle;

/// A boxed, sendable future: what the object-safe [`Plugin`] methods return.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The object-safe plugin trait the Core calls.
///
/// `PluginBuilder` in `velox-sdk` builds one from typed contributions. Every argument and result
/// is owned `velox-protocol` data, apart from the call plumbing ([`ProviderCx`], [`EventSink`]),
/// which an adapter turns into messages. An in-process call and a JSON-RPC proxy are therefore
/// interchangeable.
pub trait Plugin: Send + Sync {
    /// Gives the plugin its connection to the Core, before every [`initialize`](Self::initialize)
    /// (a reload connects again). A plugin that makes calls to the Core keeps the handle and
    /// passes it on in the contexts it hands its handlers.
    ///
    /// The default ignores it, for a plugin that never calls the Core.
    fn connect(&self, core: CoreHandle) {
        let _ = core;
    }

    /// The handshake: validates the plugin's config section and reports what it contributes.
    /// Contributions are fixed until the next `initialize` (a reload).
    fn initialize(&self, params: InitializeParams) -> BoxFuture<'_, Result<Manifest, PluginError>>;

    /// The models one of this plugin's providers offers. `cx` carries its credential.
    fn models<'a>(
        &'a self,
        provider: &'a str,
        cx: &'a ProviderCx,
    ) -> BoxFuture<'a, Result<Vec<Model>, ProviderError>>;

    /// Logs the user in to one of this plugin's providers by `method`, one the provider declared,
    /// talking to the user through `cx`. The Core stores the credential it answers.
    fn login<'a>(
        &'a self,
        provider: &'a str,
        method: &'a AuthMethod,
        cx: &'a LoginCx,
    ) -> BoxFuture<'a, Result<Credential, ProviderError>>;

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

    /// Runs one of this plugin's commands with what the user typed after its name. The Core
    /// calls it as soon as the user asks, even while a run is in progress. A failure is shown to
    /// the user.
    ///
    /// The default fails: a plugin that declares no command is never asked.
    fn run_command<'a>(
        &'a self,
        command: &'a str,
        args: &'a str,
        cx: &'a CommandCx,
    ) -> BoxFuture<'a, Result<(), PluginError>> {
        let _ = (args, cx);
        Box::pin(std::future::ready(Err(PluginError::new(format!(
            "this plugin has no command `{command}`"
        )))))
    }

    /// The ways to finish the arguments of `command` that the user has typed `prefix` of. The
    /// Core calls it, debounced and cancellable, only for a command that declared `completes`.
    ///
    /// The default completes nothing.
    fn complete<'a>(
        &'a self,
        command: &'a str,
        prefix: &'a str,
        cx: &'a CommandCx,
    ) -> BoxFuture<'a, Vec<Completion>> {
        let _ = (command, prefix, cx);
        Box::pin(std::future::ready(Vec::new()))
    }

    /// The `system_prompt` hook: the sections this plugin adds to the system prompt. The Core
    /// calls it at the start of every run, and only on plugins that subscribed to
    /// [`Hook::SystemPrompt`](velox_protocol::Hook::SystemPrompt).
    fn system_prompt(&self) -> BoxFuture<'_, Result<Vec<PromptSection>, PluginError>>;

    /// The `input` hook: what to do with text on its way to becoming a user message. The Core
    /// calls it only on plugins that subscribed to [`Hook::Input`](velox_protocol::Hook::Input).
    ///
    /// The default goes on with the text unchanged, for a plugin that did not subscribe.
    fn input<'a>(
        &'a self,
        input: Input,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<InputAction, PluginError>> {
        let _ = cx;
        Box::pin(std::future::ready(Ok(InputAction::Continue {
            text: input.text,
        })))
    }

    /// The `context` hook: the messages to send for one provider request, given the ones the
    /// request would carry. The Core calls it only on plugins that subscribed to
    /// [`Hook::Context`](velox_protocol::Hook::Context).
    ///
    /// The default sends the messages unchanged.
    fn context<'a>(
        &'a self,
        messages: Vec<Message>,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<Vec<Message>, PluginError>> {
        let _ = cx;
        Box::pin(std::future::ready(Ok(messages)))
    }

    /// The `tool_call` hook: whether `call`, which passed validation, runs and with which
    /// arguments. The Core calls it only on plugins that subscribed to
    /// [`Hook::ToolCall`](velox_protocol::Hook::ToolCall).
    ///
    /// The default lets the call run unchanged.
    fn tool_call<'a>(
        &'a self,
        call: ToolCall,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolCallAction, PluginError>> {
        let _ = cx;
        Box::pin(std::future::ready(Ok(ToolCallAction::Continue {
            args: call.args,
        })))
    }

    /// The `tool_result` hook: the result the model gets for `call`, given what the tool
    /// returned. The Core calls it only on plugins that subscribed to
    /// [`Hook::ToolResult`](velox_protocol::Hook::ToolResult).
    ///
    /// The default gives the model the result unchanged.
    fn tool_result<'a>(
        &'a self,
        call: ToolCall,
        result: ToolResult,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolResult, PluginError>> {
        let _ = (call, cx);
        Box::pin(std::future::ready(Ok(result)))
    }

    /// The `amend` hook: what the user's amend discarded, which the Core has cut from the session
    /// by now. The Core calls it only on plugins that subscribed to
    /// [`Hook::Amend`](velox_protocol::Hook::Amend), and starts the run again once it returns.
    ///
    /// The default does nothing, for a plugin that did not subscribe.
    fn amend<'a>(
        &'a self,
        params: AmendParams,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<(), PluginError>> {
        let _ = (params, cx);
        Box::pin(std::future::ready(Ok(())))
    }

    /// Tells the plugin something happened. The Core calls it in order, one event at a time,
    /// and only for the [`EventKind`](velox_protocol::EventKind)s the plugin subscribed to; the
    /// Core never waits for it to return.
    ///
    /// The default ignores the event.
    fn event(&self, event: PluginEvent) -> BoxFuture<'_, ()> {
        let _ = event;
        Box::pin(std::future::ready(()))
    }
}
