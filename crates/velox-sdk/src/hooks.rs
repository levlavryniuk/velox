//! The author-facing hook and observer traits, and the set of them a plugin registered.

use std::future::Future;
use std::sync::Arc;

use velox_plugin::{BoxFuture, EventCx, HookCx};
use velox_protocol::{
    AmendParams, EventKind, Hook, Input, InputAction, Message, PluginError, PluginEvent,
    PromptSection, ToolCall, ToolCallAction, ToolResult,
};

/// The `system_prompt` hook: adds sections to the system prompt.
///
/// The Core asks at the start of every run, so a section may change between runs. Sections of
/// all plugins follow the Core's base prompt in config order. Return an error and the plugin's
/// sections are left out of that run, with a notice to the user.
///
/// For a section that never changes, use [`PluginBuilder::prompt_section`] instead.
///
/// [`PluginBuilder::prompt_section`]: crate::PluginBuilder::prompt_section
pub trait SystemPrompt: Send + Sync + 'static {
    /// The sections to add for the run that is starting.
    fn sections(&self) -> impl Future<Output = Result<Vec<PromptSection>, PluginError>> + Send;
}

/// The `input` hook: sees text on its way to becoming a user message, before it does.
///
/// It runs when the user submits or steers, in config order; each plugin sees what the one
/// before it let through. Text a plugin produced itself arrives with a source other than
/// [`InputSource::User`](crate::InputSource::User), so a hook can leave it alone.
///
/// A hook that fails or takes longer than its timeout is skipped, and the user is told.
pub trait InputHook: Send + Sync + 'static {
    /// What to do with `input`.
    fn input(
        &self,
        input: Input,
        cx: &HookCx,
    ) -> impl Future<Output = Result<InputAction, PluginError>> + Send;
}

/// The `context` hook: rewrites the messages of one provider request.
///
/// It runs before every request, in config order. What it returns is sent to the model and
/// forgotten: the session keeps the messages as they were. Keep a tool call and its result
/// together, or the provider may refuse the request.
///
/// A hook that fails or takes longer than its timeout is skipped, and the user is told.
pub trait ContextHook: Send + Sync + 'static {
    /// The messages to send instead of `messages`.
    fn context(
        &self,
        messages: Vec<Message>,
        cx: &HookCx,
    ) -> impl Future<Output = Result<Vec<Message>, PluginError>> + Send;
}

/// The `tool_call` hook: guards a tool call that passed validation, before it runs.
///
/// It runs in config order, right before the call's group starts, so it sees the effects of
/// earlier groups. Each plugin sees the arguments the one before it let through, and the first
/// block ends the chain. The Core validates rewritten arguments again.
///
/// A hook that fails or takes longer than its timeout blocks the call: a guard that cannot
/// answer must not wave a call through.
pub trait ToolCallHook: Send + Sync + 'static {
    /// Whether `call` runs, and with which arguments.
    fn tool_call(
        &self,
        call: ToolCall,
        cx: &HookCx,
    ) -> impl Future<Output = Result<ToolCallAction, PluginError>> + Send;
}

/// The `tool_result` hook: rewrites what a tool returned before the model sees it.
///
/// It runs in config order after the call, and each plugin sees what the one before it returned.
/// A call that was blocked or never ran has no result to hook.
///
/// A hook that fails or takes longer than its timeout is skipped, and the user is told.
pub trait ToolResultHook: Send + Sync + 'static {
    /// The result to give the model for `call`.
    fn tool_result(
        &self,
        call: ToolCall,
        result: ToolResult,
        cx: &HookCx,
    ) -> impl Future<Output = Result<ToolResult, PluginError>> + Send;
}

/// The `amend` hook: sees what the user's amend discarded, once the Core has cut the session
/// back and before the run starts again from the edit.
///
/// It cannot veto the amend. Tell the user what it means through
/// [`notify_user`](velox_plugin::CoreHandle::notify_user). A hook that fails or takes longer than
/// its timeout is skipped, the amend goes ahead, and the user is told that the plugin's changes
/// were not undone.
pub trait AmendHook: Send + Sync + 'static {
    /// Reacts to `params`, which holds the messages and this plugin's own entries that were cut.
    fn amend(
        &self,
        params: AmendParams,
        cx: &HookCx,
    ) -> impl Future<Output = Result<(), PluginError>> + Send;
}

/// Observes plugin events: notifications that something happened, which cannot be changed.
///
/// The Core delivers them in order, one at a time, and never waits for one to be handled, so a
/// slow observer falls behind instead of slowing the run down. An event the observer did not
/// subscribe to in [`EVENTS`](Self::EVENTS) is not delivered to it.
pub trait Observer: Send + Sync + 'static {
    /// The kinds of event to receive; [`EventKind::ALL`] for all of them.
    const EVENTS: &'static [EventKind];

    /// Handles one event. `cx` is what the observer may ask of the Core, such as the session's
    /// messages when a session starts.
    fn observe(&self, event: &PluginEvent, cx: &EventCx) -> impl Future<Output = ()> + Send;
}

/// A section whose text never changes.
pub(crate) struct StaticSection(pub(crate) PromptSection);

impl SystemPrompt for StaticSection {
    fn sections(&self) -> impl Future<Output = Result<Vec<PromptSection>, PluginError>> + Send {
        std::future::ready(Ok(vec![self.0.clone()]))
    }
}

/// Everything a plugin registered that the Core calls at a hook or an event.
#[derive(Default)]
pub(crate) struct HookSet {
    system_prompts: Vec<Arc<dyn DynSystemPrompt>>,
    inputs: Vec<Arc<dyn DynInput>>,
    contexts: Vec<Arc<dyn DynContext>>,
    tool_calls: Vec<Arc<dyn DynToolCall>>,
    tool_results: Vec<Arc<dyn DynToolResult>>,
    amends: Vec<Arc<dyn DynAmend>>,
    observers: Vec<Arc<dyn DynObserver>>,
}

impl HookSet {
    pub(crate) fn add_system_prompt(&mut self, hook: impl SystemPrompt) {
        self.system_prompts.push(Arc::new(hook));
    }

    pub(crate) fn add_input(&mut self, hook: impl InputHook) {
        self.inputs.push(Arc::new(hook));
    }

    pub(crate) fn add_context(&mut self, hook: impl ContextHook) {
        self.contexts.push(Arc::new(hook));
    }

    pub(crate) fn add_tool_call(&mut self, hook: impl ToolCallHook) {
        self.tool_calls.push(Arc::new(hook));
    }

    pub(crate) fn add_tool_result(&mut self, hook: impl ToolResultHook) {
        self.tool_results.push(Arc::new(hook));
    }

    pub(crate) fn add_amend(&mut self, hook: impl AmendHook) {
        self.amends.push(Arc::new(hook));
    }

    pub(crate) fn add_observer(&mut self, observer: impl Observer) {
        self.observers.push(Arc::new(observer));
    }

    /// The hooks to subscribe to in the handshake.
    pub(crate) fn subscribed(&self) -> Vec<Hook> {
        [
            (!self.system_prompts.is_empty(), Hook::SystemPrompt),
            (!self.inputs.is_empty(), Hook::Input),
            (!self.contexts.is_empty(), Hook::Context),
            (!self.tool_calls.is_empty(), Hook::ToolCall),
            (!self.tool_results.is_empty(), Hook::ToolResult),
            (!self.amends.is_empty(), Hook::Amend),
        ]
        .into_iter()
        .filter_map(|(registered, hook)| registered.then_some(hook))
        .collect()
    }

    /// The event kinds any observer wants, to subscribe to in the handshake.
    pub(crate) fn subscribed_events(&self) -> Vec<EventKind> {
        EventKind::ALL
            .into_iter()
            .filter(|kind| {
                self.observers
                    .iter()
                    .any(|observer| observer.events().contains(kind))
            })
            .collect()
    }

    /// A plugin answers each of these hooks once, so more than one handler is a bug in it.
    pub(crate) fn check(&self) -> Result<(), PluginError> {
        for (hook, count) in [
            ("input", self.inputs.len()),
            ("context", self.contexts.len()),
            ("tool_call", self.tool_calls.len()),
            ("tool_result", self.tool_results.len()),
            ("amend", self.amends.len()),
        ] {
            if count > 1 {
                return Err(PluginError::new(format!(
                    "{count} handlers for the `{hook}` hook; a plugin has at most one"
                )));
            }
        }
        Ok(())
    }

    pub(crate) async fn system_prompt(&self) -> Result<Vec<PromptSection>, PluginError> {
        let mut sections = Vec::new();
        for hook in &self.system_prompts {
            sections.extend(hook.sections().await?);
        }
        Ok(sections)
    }

    pub(crate) fn input<'a>(
        &'a self,
        input: Input,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<InputAction, PluginError>> {
        match self.inputs.first() {
            Some(hook) => hook.input(input, cx),
            None => Box::pin(std::future::ready(Ok(InputAction::Continue {
                text: input.text,
            }))),
        }
    }

    pub(crate) fn context<'a>(
        &'a self,
        messages: Vec<Message>,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<Vec<Message>, PluginError>> {
        match self.contexts.first() {
            Some(hook) => hook.context(messages, cx),
            None => Box::pin(std::future::ready(Ok(messages))),
        }
    }

    pub(crate) fn tool_call<'a>(
        &'a self,
        call: ToolCall,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolCallAction, PluginError>> {
        match self.tool_calls.first() {
            Some(hook) => hook.tool_call(call, cx),
            None => Box::pin(std::future::ready(Ok(ToolCallAction::Continue {
                args: call.args,
            }))),
        }
    }

    pub(crate) fn tool_result<'a>(
        &'a self,
        call: ToolCall,
        result: ToolResult,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolResult, PluginError>> {
        match self.tool_results.first() {
            Some(hook) => hook.tool_result(call, result, cx),
            None => Box::pin(std::future::ready(Ok(result))),
        }
    }

    pub(crate) fn amend<'a>(
        &'a self,
        params: AmendParams,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<(), PluginError>> {
        match self.amends.first() {
            Some(hook) => hook.amend(params, cx),
            None => Box::pin(std::future::ready(Ok(()))),
        }
    }

    pub(crate) async fn observe(&self, event: PluginEvent, cx: &EventCx) {
        let kind = event.kind();
        for observer in &self.observers {
            if observer.events().contains(&kind) {
                observer.observe(&event, cx).await;
            }
        }
    }
}

/// Object-safe twin of [`SystemPrompt`].
trait DynSystemPrompt: Send + Sync {
    fn sections(&self) -> BoxFuture<'_, Result<Vec<PromptSection>, PluginError>>;
}

impl<H: SystemPrompt> DynSystemPrompt for H {
    fn sections(&self) -> BoxFuture<'_, Result<Vec<PromptSection>, PluginError>> {
        Box::pin(SystemPrompt::sections(self))
    }
}

/// Object-safe twin of [`InputHook`].
trait DynInput: Send + Sync {
    fn input<'a>(
        &'a self,
        input: Input,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<InputAction, PluginError>>;
}

impl<H: InputHook> DynInput for H {
    fn input<'a>(
        &'a self,
        input: Input,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<InputAction, PluginError>> {
        Box::pin(InputHook::input(self, input, cx))
    }
}

/// Object-safe twin of [`ContextHook`].
trait DynContext: Send + Sync {
    fn context<'a>(
        &'a self,
        messages: Vec<Message>,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<Vec<Message>, PluginError>>;
}

impl<H: ContextHook> DynContext for H {
    fn context<'a>(
        &'a self,
        messages: Vec<Message>,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<Vec<Message>, PluginError>> {
        Box::pin(ContextHook::context(self, messages, cx))
    }
}

/// Object-safe twin of [`ToolCallHook`].
trait DynToolCall: Send + Sync {
    fn tool_call<'a>(
        &'a self,
        call: ToolCall,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolCallAction, PluginError>>;
}

impl<H: ToolCallHook> DynToolCall for H {
    fn tool_call<'a>(
        &'a self,
        call: ToolCall,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolCallAction, PluginError>> {
        Box::pin(ToolCallHook::tool_call(self, call, cx))
    }
}

/// Object-safe twin of [`ToolResultHook`].
trait DynToolResult: Send + Sync {
    fn tool_result<'a>(
        &'a self,
        call: ToolCall,
        result: ToolResult,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolResult, PluginError>>;
}

impl<H: ToolResultHook> DynToolResult for H {
    fn tool_result<'a>(
        &'a self,
        call: ToolCall,
        result: ToolResult,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolResult, PluginError>> {
        Box::pin(ToolResultHook::tool_result(self, call, result, cx))
    }
}

/// Object-safe twin of [`AmendHook`].
trait DynAmend: Send + Sync {
    fn amend<'a>(
        &'a self,
        params: AmendParams,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<(), PluginError>>;
}

impl<H: AmendHook> DynAmend for H {
    fn amend<'a>(
        &'a self,
        params: AmendParams,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<(), PluginError>> {
        Box::pin(AmendHook::amend(self, params, cx))
    }
}

/// Object-safe twin of [`Observer`].
trait DynObserver: Send + Sync {
    fn events(&self) -> &'static [EventKind];
    fn observe<'a>(&'a self, event: &'a PluginEvent, cx: &'a EventCx) -> BoxFuture<'a, ()>;
}

impl<O: Observer> DynObserver for O {
    fn events(&self) -> &'static [EventKind] {
        O::EVENTS
    }

    fn observe<'a>(&'a self, event: &'a PluginEvent, cx: &'a EventCx) -> BoxFuture<'a, ()> {
        Box::pin(Observer::observe(self, event, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Passing;

    impl InputHook for Passing {
        fn input(
            &self,
            input: Input,
            _cx: &HookCx,
        ) -> impl Future<Output = Result<InputAction, PluginError>> + Send {
            std::future::ready(Ok(InputAction::Continue { text: input.text }))
        }
    }

    /// Observes the kinds `EVENTS` says.
    macro_rules! watching {
        ($name:ident, $kinds:expr) => {
            struct $name;

            impl Observer for $name {
                const EVENTS: &'static [EventKind] = $kinds;

                fn observe(
                    &self,
                    _event: &PluginEvent,
                    _cx: &EventCx,
                ) -> impl Future<Output = ()> + Send {
                    std::future::ready(())
                }
            }
        };
    }

    watching!(WatchingRuns, &[EventKind::RunStart]);
    watching!(WatchingTools, &[EventKind::ToolEnd, EventKind::RunStart]);

    #[test]
    fn a_hook_is_subscribed_to_once_it_has_a_handler() {
        let mut hooks = HookSet::default();
        assert_eq!(hooks.subscribed(), []);

        hooks.add_input(Passing);

        assert_eq!(hooks.subscribed(), [Hook::Input]);
    }

    #[test]
    fn a_second_handler_for_a_chain_hook_is_refused() {
        let mut hooks = HookSet::default();
        hooks.add_input(Passing);
        hooks.add_input(Passing);

        let error = hooks.check().unwrap_err();

        assert_eq!(
            error.message,
            "2 handlers for the `input` hook; a plugin has at most one"
        );
    }

    #[test]
    fn the_subscribed_events_are_the_union_of_what_the_observers_want_in_a_stable_order() {
        let mut hooks = HookSet::default();
        hooks.add_observer(WatchingTools);
        hooks.add_observer(WatchingRuns);

        assert_eq!(
            hooks.subscribed_events(),
            [EventKind::RunStart, EventKind::ToolEnd]
        );
    }
}
