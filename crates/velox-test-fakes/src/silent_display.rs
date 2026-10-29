//! A plugin that does everything its inner plugin does except render: it never answers `display`,
//! as a plugin whose render handler is stuck.

use std::sync::Arc;

use velox_sdk::{
    AuthMethod, BoxFuture, CommandCx, Completion, CoreHandle, Credential, DisplayLines,
    DisplayRequest, EventSink, HookCx, InitializeParams, Input, InputAction, LoginCx, Manifest,
    Message, Model, Plugin, PluginError, PluginEvent, PromptSection, ProviderCx, ProviderError,
    Request, ToolCall, ToolCallAction, ToolCx, ToolResult,
};

/// `inner`, except that it never answers `display`.
#[must_use]
pub fn silent_display(inner: Arc<dyn Plugin>) -> Arc<dyn Plugin> {
    Arc::new(SilentDisplay(inner))
}

struct SilentDisplay(Arc<dyn Plugin>);

impl Plugin for SilentDisplay {
    fn connect(&self, core: CoreHandle) {
        self.0.connect(core);
    }

    fn initialize(&self, params: InitializeParams) -> BoxFuture<'_, Result<Manifest, PluginError>> {
        self.0.initialize(params)
    }

    fn models<'a>(
        &'a self,
        provider: &'a str,
        cx: &'a ProviderCx,
    ) -> BoxFuture<'a, Result<Vec<Model>, ProviderError>> {
        self.0.models(provider, cx)
    }

    fn login<'a>(
        &'a self,
        provider: &'a str,
        method: &'a AuthMethod,
        cx: &'a LoginCx,
    ) -> BoxFuture<'a, Result<Credential, ProviderError>> {
        self.0.login(provider, method, cx)
    }

    fn refresh<'a>(
        &'a self,
        provider: &'a str,
        credential: Credential,
    ) -> BoxFuture<'a, Result<Credential, ProviderError>> {
        self.0.refresh(provider, credential)
    }

    fn stream<'a>(
        &'a self,
        provider: &'a str,
        request: Request,
        cx: &'a ProviderCx,
        sink: EventSink,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        self.0.stream(provider, request, cx, sink)
    }

    fn call_tool<'a>(
        &'a self,
        tool: &'a str,
        args: serde_json::Value,
        cx: &'a ToolCx,
    ) -> BoxFuture<'a, ToolResult> {
        self.0.call_tool(tool, args, cx)
    }

    fn display(&self, _requests: Vec<DisplayRequest>) -> BoxFuture<'_, Vec<DisplayLines>> {
        Box::pin(std::future::pending())
    }

    fn run_command<'a>(
        &'a self,
        command: &'a str,
        args: &'a str,
        cx: &'a CommandCx,
    ) -> BoxFuture<'a, Result<(), PluginError>> {
        self.0.run_command(command, args, cx)
    }

    fn complete<'a>(
        &'a self,
        command: &'a str,
        prefix: &'a str,
        cx: &'a CommandCx,
    ) -> BoxFuture<'a, Vec<Completion>> {
        self.0.complete(command, prefix, cx)
    }

    fn system_prompt(&self) -> BoxFuture<'_, Result<Vec<PromptSection>, PluginError>> {
        self.0.system_prompt()
    }

    fn input<'a>(
        &'a self,
        input: Input,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<InputAction, PluginError>> {
        self.0.input(input, cx)
    }

    fn context<'a>(
        &'a self,
        messages: Vec<Message>,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<Vec<Message>, PluginError>> {
        self.0.context(messages, cx)
    }

    fn tool_call<'a>(
        &'a self,
        call: ToolCall,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolCallAction, PluginError>> {
        self.0.tool_call(call, cx)
    }

    fn tool_result<'a>(
        &'a self,
        call: ToolCall,
        result: ToolResult,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolResult, PluginError>> {
        self.0.tool_result(call, result, cx)
    }

    fn event(&self, event: PluginEvent) -> BoxFuture<'_, ()> {
        self.0.event(event)
    }
}
