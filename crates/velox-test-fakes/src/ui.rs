//! A plugin that asks the user things and shows them state, built for any transport.

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{
    Command, CommandCx, CommandError, CoreHandle, Dialog, DialogKind, DialogOutcome, HookCx, Input,
    InputAction, InputHook, NotifyLevel, Plugin, PluginBuilder, PluginError, Reply, StyledLine,
    Tool, ToolCx, ToolError, ToolOutput,
};

/// The id of the plugin [`ui_plugin`] serves.
pub const UI_ID: &str = "ui";

/// The input the plugin's `input` hook asks the user about before letting it through.
pub const GUARDED: &str = "guarded";

/// A plugin with a way to reach every UI point, for a test to script through the model, a command
/// or an input.
///
/// - the tools `select`, `confirm`, `input` and `ask` put a dialog to the user and answer with
///   how it ended: `answered <what>`, `cancelled`, `not_shown` or `timed_out`. `timeout_ms`
///   limits how long the user gets. Each says in its `asks` the kinds of dialog it opens: `ask`
///   says all of them.
/// - the tools `notify`, `status` and `widget` show something, like the commands of the same name.
/// - the commands `/pick`, `/confirm` and `/input` do the same for the user, and notify how it
///   ended in the same words. A leading `timeout=<ms>` limits the dialog. `/pick a b c` offers `a`, `b` and `c`.
/// - `/notify <level> <text>`, `/status <key> [text]` and `/widget <key> [line | line]` show
///   something; a status without text and a widget without lines are removed.
/// - its `input` hook asks "Let it through?" about the input [`GUARDED`] and consumes it unless
///   the user says yes.
#[must_use]
pub fn ui_plugin() -> Arc<dyn Plugin> {
    ui_builder().build()
}

/// The body of the UI plugin binary: [`ui_plugin`] served over stdio.
#[must_use = "return the exit code from `main`"]
pub fn run_ui_plugin() -> ExitCode {
    velox_sdk::run(ui_builder())
}

fn ui_builder() -> PluginBuilder {
    PluginBuilder::new(UI_ID)
        .tool(SelectTool)
        .tool(ConfirmTool)
        .tool(InputTool)
        .tool(AskTool)
        .tool(NotifyTool)
        .tool(StatusTool)
        .tool(WidgetTool)
        .command(Pick)
        .command(Confirm)
        .command(AskText)
        .command(Notify)
        .command(Status)
        .command(Widget)
        .input(Guard)
}

#[derive(Deserialize, JsonSchema)]
struct SelectArgs {
    title: String,
    options: Vec<String>,
    timeout_ms: Option<u64>,
}

struct SelectTool;

impl Tool for SelectTool {
    const NAME: &'static str = "select";
    const DESCRIPTION: &'static str = "Asks the user to choose one of the options.";
    const ASKS: &'static [DialogKind] = &[DialogKind::Select];
    type Args = SelectArgs;

    async fn call(&self, args: SelectArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let reply = cx
            .core()
            .select(args.title, args.options, timeout(args.timeout_ms))
            .await?;
        Ok(ToolOutput::text(describe(&reply)))
    }
}

#[derive(Deserialize, JsonSchema)]
struct ConfirmArgs {
    title: String,
    timeout_ms: Option<u64>,
}

struct ConfirmTool;

impl Tool for ConfirmTool {
    const NAME: &'static str = "confirm";
    const DESCRIPTION: &'static str = "Asks the user a yes or no question.";
    const ASKS: &'static [DialogKind] = &[DialogKind::Confirm];
    type Args = ConfirmArgs;

    async fn call(&self, args: ConfirmArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let reply = cx
            .core()
            .confirm(args.title, timeout(args.timeout_ms))
            .await?;
        Ok(ToolOutput::text(describe(&reply)))
    }
}

#[derive(Deserialize, JsonSchema)]
struct InputArgs {
    title: String,
    timeout_ms: Option<u64>,
}

struct InputTool;

impl Tool for InputTool {
    const NAME: &'static str = "input";
    const DESCRIPTION: &'static str = "Asks the user for a line of text.";
    const ASKS: &'static [DialogKind] = &[DialogKind::Input];
    type Args = InputArgs;

    async fn call(&self, args: InputArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let reply = cx
            .core()
            .input(args.title, timeout(args.timeout_ms))
            .await?;
        Ok(ToolOutput::text(describe(&reply)))
    }
}

#[derive(Deserialize, JsonSchema)]
struct AskArgs {
    dialog: Dialog,
    timeout_ms: Option<u64>,
}

struct AskTool;

impl Tool for AskTool {
    const NAME: &'static str = "ask";
    const DESCRIPTION: &'static str = "Puts any dialog to the user.";
    const ASKS: &'static [DialogKind] = &DialogKind::ALL;
    type Args = AskArgs;

    async fn call(&self, args: AskArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let outcome = cx
            .core()
            .dialog(args.dialog, timeout(args.timeout_ms))
            .await?;
        let reply = match outcome {
            DialogOutcome::Answered { value } => Reply::Answered(value),
            DialogOutcome::Cancelled => Reply::Cancelled,
            DialogOutcome::NotShown => Reply::NotShown,
            DialogOutcome::TimedOut => Reply::TimedOut,
        };
        Ok(ToolOutput::text(describe(&reply)))
    }
}

#[derive(Deserialize, JsonSchema)]
struct NotifyArgs {
    level: NotifyLevel,
    text: String,
}

struct NotifyTool;

impl Tool for NotifyTool {
    const NAME: &'static str = "notify";
    const DESCRIPTION: &'static str = "Notifies the user.";
    type Args = NotifyArgs;

    async fn call(&self, args: NotifyArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        cx.core().notify_user(args.level, args.text).await?;
        Ok(ToolOutput::text("shown"))
    }
}

#[derive(Deserialize, JsonSchema)]
struct StatusArgs {
    key: String,
    text: Option<String>,
}

struct StatusTool;

impl Tool for StatusTool {
    const NAME: &'static str = "status";
    const DESCRIPTION: &'static str = "Sets a status in the footer.";
    type Args = StatusArgs;

    async fn call(&self, args: StatusArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        cx.core().set_status(args.key, args.text).await?;
        Ok(ToolOutput::text("shown"))
    }
}

#[derive(Deserialize, JsonSchema)]
struct WidgetArgs {
    key: String,
    lines: Vec<String>,
}

struct WidgetTool;

impl Tool for WidgetTool {
    const NAME: &'static str = "widget";
    const DESCRIPTION: &'static str = "Sets a widget above the editor.";
    type Args = WidgetArgs;

    async fn call(&self, args: WidgetArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let lines = args.lines.into_iter().map(StyledLine::plain).collect();
        cx.core().set_widget(args.key, lines).await?;
        Ok(ToolOutput::text("shown"))
    }
}

fn timeout(millis: Option<u64>) -> Option<Duration> {
    millis.map(Duration::from_millis)
}

fn describe<T: std::fmt::Debug>(reply: &Reply<T>) -> String {
    match reply {
        Reply::Answered(value) => format!("answered {value:?}"),
        Reply::Cancelled => "cancelled".to_owned(),
        Reply::NotShown => "not_shown".to_owned(),
        Reply::TimedOut => "timed_out".to_owned(),
    }
}

/// Splits a leading `timeout=<ms>` off the arguments of a command.
fn with_timeout(args: &str) -> (Option<Duration>, &str) {
    let (first, rest) = args.split_once(' ').unwrap_or((args, ""));
    match first
        .strip_prefix("timeout=")
        .and_then(|millis| millis.parse().ok())
    {
        Some(millis) => (Some(Duration::from_millis(millis)), rest),
        None => (None, args),
    }
}

/// Tells the user how a dialog ended, as a notification.
async fn report<T: std::fmt::Debug>(
    core: &CoreHandle,
    reply: Result<Reply<T>, PluginError>,
) -> Result<(), CommandError> {
    Ok(core
        .notify_user(NotifyLevel::Info, describe(&reply?))
        .await?)
}

struct Pick;

impl Command for Pick {
    const NAME: &'static str = "pick";
    const DESCRIPTION: &'static str = "Asks the user to pick one of its arguments";

    async fn run(&self, args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        let (timeout, options) = with_timeout(args);
        let options = options.split_whitespace();
        let reply = cx.core().select("Pick one", options, timeout).await;
        report(cx.core(), reply).await
    }
}

struct Confirm;

impl Command for Confirm {
    const NAME: &'static str = "confirm";
    const DESCRIPTION: &'static str = "Asks the user to confirm its arguments";

    async fn run(&self, args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        let (timeout, title) = with_timeout(args);
        let reply = cx.core().confirm(title, timeout).await;
        report(cx.core(), reply).await
    }
}

struct AskText;

impl Command for AskText {
    const NAME: &'static str = "input";
    const DESCRIPTION: &'static str = "Asks the user for text, titled by its arguments";

    async fn run(&self, args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        let (timeout, title) = with_timeout(args);
        let reply = cx.core().input(title, timeout).await;
        report(cx.core(), reply).await
    }
}

struct Notify;

impl Command for Notify {
    const NAME: &'static str = "notify";
    const DESCRIPTION: &'static str = "Notifies the user: <info|warning|error> <text>";

    async fn run(&self, args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        let (level, text) = args.split_once(' ').unwrap_or((args, ""));
        let level = match level {
            "info" => NotifyLevel::Info,
            "warning" => NotifyLevel::Warning,
            "error" => NotifyLevel::Error,
            other => return Err(CommandError::new(format!("no level `{other}`"))),
        };
        Ok(cx.core().notify_user(level, text).await?)
    }
}

struct Status;

impl Command for Status {
    const NAME: &'static str = "status";
    const DESCRIPTION: &'static str = "Sets a footer status: <key> [text]";

    async fn run(&self, args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        let (key, text) = args.split_once(' ').unwrap_or((args, ""));
        let text = (!text.is_empty()).then(|| text.to_owned());
        Ok(cx.core().set_status(key, text).await?)
    }
}

struct Widget;

impl Command for Widget {
    const NAME: &'static str = "widget";
    const DESCRIPTION: &'static str = "Sets a widget: <key> [line | line]";

    async fn run(&self, args: &str, cx: &CommandCx) -> Result<(), CommandError> {
        let (key, lines) = args.split_once(' ').unwrap_or((args, ""));
        let lines = lines
            .split('|')
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(StyledLine::plain)
            .collect();
        Ok(cx.core().set_widget(key, lines).await?)
    }
}

struct Guard;

impl InputHook for Guard {
    async fn input(&self, input: Input, cx: &HookCx) -> Result<InputAction, PluginError> {
        if input.text != GUARDED {
            return Ok(InputAction::Continue { text: input.text });
        }
        let allowed = cx.core().confirm("Let it through?", None).await?.answered();
        Ok(if allowed == Some(true) {
            InputAction::Continue { text: input.text }
        } else {
            InputAction::Consume
        })
    }
}
