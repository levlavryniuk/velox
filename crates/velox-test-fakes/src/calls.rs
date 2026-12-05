//! A plugin that makes the calls a plugin may make to the Core, built for any transport.

use std::future::Future;
use std::process::ExitCode;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{
    AmendHook, AmendParams, Command, CommandCx, CommandError, CoreRequest, Delivery, EventCx,
    EventKind, HookCx, Input, InputAction, InputHook, ModelSelection, NotifyLevel, Observer,
    Plugin, PluginBuilder, PluginError, PluginEvent, SessionStartReason, ThinkingLevel, Tool,
    ToolCx, ToolError, ToolOutput,
};

/// The id of the plugin [`calls_plugin`] serves.
pub const CALLS_ID: &str = "calls";

/// The kind of the entry the plugin writes for each input its hook sees: `{ text, source }`.
pub const INPUT_ENTRY: &str = "input";
/// The kind of the entry the plugin writes when it is told a session started again after an amend.
pub const AMEND_ENTRY: &str = "amended";

/// A plugin that makes every call to the Core, for a test to script through the model.
///
/// - the `core_call` tool makes the call its `request` argument describes and answers with what
///   the Core answered, as JSON, or fails with what the Core refused with.
/// - the `say` command sends its arguments as a steer, and `next` as the next run's input.
/// - the `say_on` command sends `provider/model[@level] text` as a steer that asks for the model,
///   and `next_on` as the next run's input that does.
/// - the `notice` command leaves its arguments as an agent notice.
/// - the `stop` command aborts the run.
/// - its `input` hook writes an [`INPUT_ENTRY`] for everything it sees, and lets it through.
/// - its `amend` hook tells the user what it was given, in the form of [`amend_report`].
/// - it writes an [`AMEND_ENTRY`] when it is told the session started again after an amend.
#[must_use]
pub fn calls_plugin() -> Arc<dyn Plugin> {
    calls_builder().build()
}

/// The body of the calls plugin binary: [`calls_plugin`] served over stdio.
#[must_use = "return the exit code from `main`"]
pub fn run_calls_plugin() -> ExitCode {
    velox_sdk::run(calls_builder())
}

fn calls_builder() -> PluginBuilder {
    PluginBuilder::new(CALLS_ID)
        .tool(CoreCall)
        .command(Say)
        .command(Next)
        .command(SayOn)
        .command(NextOn)
        .command(Notice)
        .command(Stop)
        .input(Recording)
        .amend(Reporting)
        .observe(StartRecording)
}

#[derive(Deserialize, JsonSchema)]
struct CoreCallArgs {
    /// The call to make.
    request: CoreRequest,
}

struct CoreCall;

impl Tool for CoreCall {
    const NAME: &'static str = "core_call";
    const DESCRIPTION: &'static str = "Makes a call to the Core.";
    type Args = CoreCallArgs;

    async fn call(&self, args: CoreCallArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let answer = cx.core().call(args.request).await?;
        Ok(ToolOutput::text(answer.to_string()))
    }
}

struct Say;

impl Command for Say {
    const NAME: &'static str = "say";
    const DESCRIPTION: &'static str = "Sends its arguments as a steer";

    async fn run(&self, args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        Ok(cx.core().send_message(args, Delivery::Steer).await?)
    }
}

struct Next;

impl Command for Next {
    const NAME: &'static str = "next";
    const DESCRIPTION: &'static str = "Sends its arguments as the input of the next run";

    async fn run(&self, args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        Ok(cx.core().send_message(args, Delivery::NextRun).await?)
    }
}

/// `provider/model[@level] text`, as the model a message asks for and its text.
fn parse_model_and_text(args: &str) -> Result<(ModelSelection, &str), CommandError> {
    let invalid = || CommandError::from(PluginError::new("expected `provider/model[@level] text`"));
    let (model, text) = args.split_once(' ').ok_or_else(invalid)?;
    let (reference, level) = match model.split_once('@') {
        Some((reference, level)) => (reference, Some(level)),
        None => (model, None),
    };
    let (provider, model) = reference.split_once('/').ok_or_else(invalid)?;
    let thinking = level
        .map(|level| serde_json::from_value::<ThinkingLevel>(level.into()))
        .transpose()
        .map_err(|_| invalid())?;
    let selection = ModelSelection {
        provider: provider.to_owned(),
        model: model.to_owned(),
        thinking,
    };
    Ok((selection, text))
}

struct SayOn;

impl Command for SayOn {
    const NAME: &'static str = "say_on";
    const DESCRIPTION: &'static str = "Sends a steer that asks for a model";

    async fn run(&self, args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        let (selection, text) = parse_model_and_text(args)?;
        Ok(cx
            .core()
            .send_message_with(text, Delivery::Steer, selection)
            .await?)
    }
}

struct NextOn;

impl Command for NextOn {
    const NAME: &'static str = "next_on";
    const DESCRIPTION: &'static str = "Sends the input of the next run, asking for a model";

    async fn run(&self, args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        let (selection, text) = parse_model_and_text(args)?;
        Ok(cx
            .core()
            .send_message_with(text, Delivery::NextRun, selection)
            .await?)
    }
}

struct Notice;

impl Command for Notice {
    const NAME: &'static str = "notice";
    const DESCRIPTION: &'static str = "Leaves its arguments as an agent notice";

    async fn run(&self, args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        Ok(cx.core().notify_agent(args).await?)
    }
}

struct Stop;

impl Command for Stop {
    const NAME: &'static str = "stop";
    const DESCRIPTION: &'static str = "Aborts the run";

    async fn run(&self, _args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        Ok(cx.core().abort().await?)
    }
}

struct Recording;

impl InputHook for Recording {
    async fn input(&self, input: Input, cx: &HookCx) -> Result<InputAction, PluginError> {
        let seen = serde_json::json!({ "text": input.text, "source": input.source });
        cx.core().append_entry(INPUT_ENTRY, seen).await?;
        Ok(InputAction::Continue { text: input.text })
    }
}

/// What the calls plugin's `amend` hook tells the user, for a hook given `discarded_messages`
/// messages and the entries of the kinds `entry_kinds`, when the session holds `session_messages`.
#[must_use]
pub fn amend_report(
    discarded_messages: usize,
    entry_kinds: &[&str],
    session_messages: usize,
) -> String {
    format!(
        "amend: {discarded_messages} messages and entries {entry_kinds:?} discarded, \
         session holds {session_messages} messages"
    )
}

struct Reporting;

impl AmendHook for Reporting {
    async fn amend(&self, params: AmendParams, cx: &HookCx) -> Result<(), PluginError> {
        let kinds: Vec<&str> = params
            .discarded_entries
            .iter()
            .map(|entry| entry.kind.as_str())
            .collect();
        let session_messages = cx.core().messages().await?.len();
        let report = amend_report(params.discarded_messages.len(), &kinds, session_messages);
        cx.core().notify_user(NotifyLevel::Info, report).await
    }
}

struct StartRecording;

impl Observer for StartRecording {
    const EVENTS: &'static [EventKind] = &[EventKind::SessionStart];

    fn observe(&self, event: &PluginEvent, cx: &EventCx) -> impl Future<Output = ()> + Send {
        let core = cx.core().clone();
        let amended = matches!(
            event,
            PluginEvent::SessionStart {
                reason: SessionStartReason::Amend
            }
        );
        async move {
            if amended {
                // Nobody is left to hear about a failure to write.
                core.append_entry(AMEND_ENTRY, serde_json::Value::Null)
                    .await
                    .ok();
            }
        }
    }
}
