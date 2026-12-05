//! Plugins that hook the Core's loop on purpose: ones that rewrite, block, hang and fail at each
//! hook, ones that record plugin events, and one plugin that does all of it over a pipe.

use std::future::Future;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{
    AmendHook, AmendParams, ContentBlock, ContextHook, EventCx, EventKind, Hook, HookCx, Input,
    InputAction, InputHook, Message, Observer, Plugin, PluginBuilder, PluginError, PluginEvent,
    Tool, ToolCall, ToolCallAction, ToolCallHook, ToolCx, ToolError, ToolOutput, ToolResult,
    ToolResultHook,
};

/// A hook written as a closure, so a test says what the hook does and nothing else.
struct Closure<F>(F);

impl<F> InputHook for Closure<F>
where
    F: Fn(Input) -> Result<InputAction, PluginError> + Send + Sync + 'static,
{
    fn input(
        &self,
        input: Input,
        _cx: &HookCx,
    ) -> impl Future<Output = Result<InputAction, PluginError>> + Send {
        std::future::ready((self.0)(input))
    }
}

impl<F> ContextHook for Closure<F>
where
    F: Fn(Vec<Message>) -> Result<Vec<Message>, PluginError> + Send + Sync + 'static,
{
    fn context(
        &self,
        messages: Vec<Message>,
        _cx: &HookCx,
    ) -> impl Future<Output = Result<Vec<Message>, PluginError>> + Send {
        std::future::ready((self.0)(messages))
    }
}

impl<F> ToolCallHook for Closure<F>
where
    F: Fn(ToolCall) -> Result<ToolCallAction, PluginError> + Send + Sync + 'static,
{
    fn tool_call(
        &self,
        call: ToolCall,
        _cx: &HookCx,
    ) -> impl Future<Output = Result<ToolCallAction, PluginError>> + Send {
        std::future::ready((self.0)(call))
    }
}

impl<F> ToolResultHook for Closure<F>
where
    F: Fn(ToolCall, ToolResult) -> Result<ToolResult, PluginError> + Send + Sync + 'static,
{
    fn tool_result(
        &self,
        call: ToolCall,
        result: ToolResult,
        _cx: &HookCx,
    ) -> impl Future<Output = Result<ToolResult, PluginError>> + Send {
        std::future::ready((self.0)(call, result))
    }
}

/// A plugin whose `input` hook is `hook`.
pub fn input_plugin(
    plugin_id: &str,
    hook: impl Fn(Input) -> Result<InputAction, PluginError> + Send + Sync + 'static,
) -> Arc<dyn Plugin> {
    PluginBuilder::new(plugin_id).input(Closure(hook)).build()
}

/// A plugin whose `context` hook is `hook`.
pub fn context_plugin(
    plugin_id: &str,
    hook: impl Fn(Vec<Message>) -> Result<Vec<Message>, PluginError> + Send + Sync + 'static,
) -> Arc<dyn Plugin> {
    PluginBuilder::new(plugin_id).context(Closure(hook)).build()
}

/// A plugin whose `tool_call` hook is `hook`.
pub fn tool_call_plugin(
    plugin_id: &str,
    hook: impl Fn(ToolCall) -> Result<ToolCallAction, PluginError> + Send + Sync + 'static,
) -> Arc<dyn Plugin> {
    PluginBuilder::new(plugin_id)
        .tool_call(Closure(hook))
        .build()
}

/// A plugin whose `tool_result` hook is `hook`.
pub fn tool_result_plugin(
    plugin_id: &str,
    hook: impl Fn(ToolCall, ToolResult) -> Result<ToolResult, PluginError> + Send + Sync + 'static,
) -> Arc<dyn Plugin> {
    PluginBuilder::new(plugin_id)
        .tool_result(Closure(hook))
        .build()
}

/// What a hook that goes wrong does.
#[derive(Clone, Copy)]
enum Fault {
    /// Never answers.
    Hang,
    /// Fails with "hook broke".
    Fail,
}

impl Fault {
    async fn answer<T>(self) -> Result<T, PluginError> {
        match self {
            Self::Hang => std::future::pending().await,
            Self::Fail => Err(PluginError::new("hook broke")),
        }
    }
}

/// A hook that goes wrong at every hook there is.
struct Faulty(Fault);

impl InputHook for Faulty {
    fn input(
        &self,
        _input: Input,
        _cx: &HookCx,
    ) -> impl Future<Output = Result<InputAction, PluginError>> + Send {
        self.0.answer()
    }
}

impl ContextHook for Faulty {
    fn context(
        &self,
        _messages: Vec<Message>,
        _cx: &HookCx,
    ) -> impl Future<Output = Result<Vec<Message>, PluginError>> + Send {
        self.0.answer()
    }
}

impl ToolCallHook for Faulty {
    fn tool_call(
        &self,
        _call: ToolCall,
        _cx: &HookCx,
    ) -> impl Future<Output = Result<ToolCallAction, PluginError>> + Send {
        self.0.answer()
    }
}

impl ToolResultHook for Faulty {
    fn tool_result(
        &self,
        _call: ToolCall,
        _result: ToolResult,
        _cx: &HookCx,
    ) -> impl Future<Output = Result<ToolResult, PluginError>> + Send {
        self.0.answer()
    }
}

fn faulty_plugin(plugin_id: &str, fault: Fault, hooks: &[Hook]) -> Arc<dyn Plugin> {
    let builder = PluginBuilder::new(plugin_id);
    hooks
        .iter()
        .fold(builder, |builder, hook| match hook {
            Hook::Input => builder.input(Faulty(fault)),
            Hook::Context => builder.context(Faulty(fault)),
            Hook::ToolCall => builder.tool_call(Faulty(fault)),
            Hook::ToolResult => builder.tool_result(Faulty(fault)),
            Hook::SystemPrompt => builder.system_prompt(Faulty(fault)),
            Hook::Amend => builder.amend(Faulty(fault)),
        })
        .build()
}

impl AmendHook for Faulty {
    fn amend(
        &self,
        _params: AmendParams,
        _cx: &HookCx,
    ) -> impl Future<Output = Result<(), PluginError>> + Send {
        self.0.answer()
    }
}

impl velox_sdk::SystemPrompt for Faulty {
    fn sections(
        &self,
    ) -> impl Future<Output = Result<Vec<velox_sdk::PromptSection>, PluginError>> + Send {
        self.0.answer()
    }
}

/// A plugin whose `hooks` never answer.
#[must_use]
pub fn hanging_plugin(plugin_id: &str, hooks: &[Hook]) -> Arc<dyn Plugin> {
    faulty_plugin(plugin_id, Fault::Hang, hooks)
}

/// A plugin whose `hooks` always fail with "hook broke".
#[must_use]
pub fn failing_hooks_plugin(plugin_id: &str, hooks: &[Hook]) -> Arc<dyn Plugin> {
    faulty_plugin(plugin_id, Fault::Fail, hooks)
}

/// The plugin events a plugin was told about, in order.
#[derive(Debug, Clone, Default)]
pub struct EventLog(Arc<Mutex<Vec<PluginEvent>>>);

impl EventLog {
    /// Adds `event` to the log, for an observer that writes its own.
    pub fn record(&self, event: &PluginEvent) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event.clone());
    }

    /// The events so far.
    #[must_use]
    pub fn events(&self) -> Vec<PluginEvent> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Waits until an event for which `last` holds has arrived, and returns the events up to and
    /// including it. Delivery is asynchronous, so this is how a test sees what the plugin was
    /// told.
    ///
    /// # Panics
    ///
    /// Panics when no such event arrives within ten seconds; this is test support.
    #[expect(
        clippy::panic,
        reason = "test support: an event that never comes should fail the test"
    )]
    pub async fn until(&self, last: impl Fn(&PluginEvent) -> bool) -> Vec<PluginEvent> {
        let waiting = async {
            loop {
                let events = self.events();
                if let Some(position) = events.iter().position(&last) {
                    return events.into_iter().take(position + 1).collect();
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), waiting)
            .await
            .unwrap_or_else(|_| panic!("the event never arrived; got {:?}", self.events()))
    }

    /// [`until`](Self::until) the run ends, as the kind of each event.
    pub async fn kinds_until_run_end(&self) -> Vec<EventKind> {
        self.until(|event| event.kind() == EventKind::RunEnd)
            .await
            .iter()
            .map(PluginEvent::kind)
            .collect()
    }
}

struct Everything(EventLog);

impl Observer for Everything {
    const EVENTS: &'static [EventKind] = &EventKind::ALL;

    fn observe(&self, event: &PluginEvent, _cx: &EventCx) -> impl Future<Output = ()> + Send {
        self.0.record(event);
        std::future::ready(())
    }
}

struct RunEvents(EventLog);

impl Observer for RunEvents {
    const EVENTS: &'static [EventKind] = &[EventKind::RunStart, EventKind::RunEnd];

    fn observe(&self, event: &PluginEvent, _cx: &EventCx) -> impl Future<Output = ()> + Send {
        self.0.record(event);
        std::future::ready(())
    }
}

/// A plugin that observes every plugin event, and what it was told.
#[must_use]
pub fn observer_plugin(plugin_id: &str) -> (Arc<dyn Plugin>, EventLog) {
    let log = EventLog::default();
    let plugin = PluginBuilder::new(plugin_id)
        .observe(Everything(log.clone()))
        .build();
    (plugin, log)
}

/// A plugin that observes only `run_start` and `run_end`, and what it was told.
#[must_use]
pub fn run_observer_plugin(plugin_id: &str) -> (Arc<dyn Plugin>, EventLog) {
    let log = EventLog::default();
    let plugin = PluginBuilder::new(plugin_id)
        .observe(RunEvents(log.clone()))
        .build();
    (plugin, log)
}

/// Never finishes an event.
struct Stuck;

impl Observer for Stuck {
    const EVENTS: &'static [EventKind] = &EventKind::ALL;

    fn observe(&self, _event: &PluginEvent, _cx: &EventCx) -> impl Future<Output = ()> + Send {
        std::future::pending()
    }
}

/// A plugin that observes every plugin event and never finishes handling one.
#[must_use]
pub fn stuck_observer_plugin(plugin_id: &str) -> Arc<dyn Plugin> {
    PluginBuilder::new(plugin_id).observe(Stuck).build()
}

/// Panics on the first event it is told, and records the others.
struct Fragile {
    log: EventLog,
    panicked: AtomicBool,
}

impl Observer for Fragile {
    const EVENTS: &'static [EventKind] = &EventKind::ALL;

    async fn observe(&self, event: &PluginEvent, _cx: &EventCx) {
        // The point is a plugin that panics: on the first event, and only then.
        let panicked_before = self.panicked.swap(true, Ordering::SeqCst);
        assert!(
            panicked_before,
            "this plugin panics on the first event it is told"
        );
        self.log.record(event);
    }
}

/// A plugin that observes every plugin event, panics on the first, and records the rest.
#[must_use]
pub fn fragile_observer_plugin(plugin_id: &str) -> (Arc<dyn Plugin>, EventLog) {
    let log = EventLog::default();
    let plugin = PluginBuilder::new(plugin_id)
        .observe(Fragile {
            log: log.clone(),
            panicked: AtomicBool::new(false),
        })
        .build();
    (plugin, log)
}

/// The id of the plugin [`run_hooks_plugin`] serves.
pub const HOOKS_ID: &str = "hooks";

/// Input the hooks plugin consumes.
pub const SWALLOW: &str = "swallow";
/// Input, and echo text, the hooks plugin never answers.
pub const HANG: &str = "hang";
/// Echo text the hooks plugin blocks.
pub const FORBIDDEN: &str = "forbidden";
/// What the hooks plugin adds to the end of each result.
pub const CHECKED: &str = " [checked]";
/// The text of the user message the hooks plugin adds to each request.
pub const CONTEXT_NOTE: &str = "[context hook]";

/// A plugin that uses every hook and observes every event, built for any transport.
///
/// - `input`: [`SWALLOW`] is consumed, [`HANG`] is never answered, anything else gains a `!`.
/// - `context`: adds a user message, [`CONTEXT_NOTE`], to every request.
/// - `tool_call`: on `echo`, [`FORBIDDEN`] is blocked, [`HANG`] is never answered, and any other
///   text is upper-cased.
/// - `tool_result`: adds [`CHECKED`] to every result.
/// - it observes every plugin event, and its `seen_events` tool lists their kinds.
#[must_use]
pub fn hooks_plugin() -> Arc<dyn Plugin> {
    hooks_builder().build()
}

/// The body of the hooks plugin binary: [`hooks_plugin`] served over stdio.
#[must_use = "return the exit code from `main`"]
pub fn run_hooks_plugin() -> ExitCode {
    velox_sdk::run(hooks_builder())
}

fn hooks_builder() -> PluginBuilder {
    let log = EventLog::default();
    PluginBuilder::new(HOOKS_ID)
        .input(Scripted)
        .context(Scripted)
        .tool_call(Scripted)
        .tool_result(Scripted)
        .observe(Everything(log.clone()))
        .tool(SeenEvents(log))
}

struct Scripted;

impl InputHook for Scripted {
    async fn input(&self, input: Input, _cx: &HookCx) -> Result<InputAction, PluginError> {
        match input.text.as_str() {
            SWALLOW => Ok(InputAction::Consume),
            HANG => Fault::Hang.answer().await,
            text => Ok(InputAction::Continue {
                text: format!("{text}!"),
            }),
        }
    }
}

impl ContextHook for Scripted {
    fn context(
        &self,
        mut messages: Vec<Message>,
        _cx: &HookCx,
    ) -> impl Future<Output = Result<Vec<Message>, PluginError>> + Send {
        messages.push(Message::user(CONTEXT_NOTE));
        std::future::ready(Ok(messages))
    }
}

impl ToolCallHook for Scripted {
    async fn tool_call(&self, call: ToolCall, _cx: &HookCx) -> Result<ToolCallAction, PluginError> {
        if call.name != "echo" {
            return Ok(ToolCallAction::Continue { args: call.args });
        }
        let text = call
            .args
            .get("text")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        match text {
            FORBIDDEN => Ok(ToolCallAction::Block {
                reason: "that word is forbidden".to_owned(),
            }),
            HANG => Fault::Hang.answer().await,
            text => Ok(ToolCallAction::Continue {
                args: serde_json::json!({ "text": text.to_uppercase() }),
            }),
        }
    }
}

impl ToolResultHook for Scripted {
    fn tool_result(
        &self,
        _call: ToolCall,
        mut result: ToolResult,
        _cx: &HookCx,
    ) -> impl Future<Output = Result<ToolResult, PluginError>> + Send {
        result.content.push(ContentBlock::text(CHECKED));
        std::future::ready(Ok(result))
    }
}

#[derive(Deserialize, JsonSchema)]
struct SeenArgs {
    /// Waits until the plugin has been told this many events.
    at_least: usize,
}

/// Lists the kinds of the events the plugin was told, once it has been told enough.
struct SeenEvents(EventLog);

impl Tool for SeenEvents {
    const NAME: &'static str = "seen_events";
    const DESCRIPTION: &'static str = "Lists the plugin events this plugin was told.";
    type Args = SeenArgs;

    async fn call(&self, args: SeenArgs, _cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let seen = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let events = self.0.events();
                if events.len() >= args.at_least {
                    return events;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .map_err(|_| ToolError::new("the events never arrived"))?;
        let kinds: Vec<String> = seen
            .iter()
            .map(|event| serde_json::to_string(&event.kind()).unwrap_or_default())
            .map(|kind| kind.trim_matches('"').to_owned())
            .collect();
        Ok(ToolOutput::text(kinds.join(",")))
    }
}
