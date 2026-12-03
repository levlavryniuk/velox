//! Tools that behave on purpose, for the Core's tool loop.
//!
//! `slow` and `barrier` write `start <label>` and `end <label>` to a shared [`ToolLog`], which is
//! how a test sees whether calls overlapped.

use std::future::Future;
use std::io::Write as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{
    Cost, ExecutionMode, Plugin, PluginBuilder, Role, StyledLine, StyledSpan, Tool, ToolCx,
    ToolError, ToolOutput, ToolResult, Usage,
};

/// The order in which the timed fake tools started and ended.
#[derive(Debug, Clone, Default)]
pub struct ToolLog(Arc<Mutex<Vec<String>>>);

impl ToolLog {
    /// The entries so far, oldest first.
    #[must_use]
    pub fn entries(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn record(&self, entry: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(entry);
    }
}

/// A plugin offering only a `read` tool, which reads nothing; for tests that need the Core to see
/// a file-read tool.
#[must_use]
pub fn read_plugin(plugin_id: &str) -> Arc<dyn Plugin> {
    PluginBuilder::new(plugin_id).tool(Read).build()
}

/// A plugin offering only a `bash` tool, which runs nothing.
#[must_use]
pub fn bash_plugin(plugin_id: &str) -> Arc<dyn Plugin> {
    PluginBuilder::new(plugin_id).tool(Bash).build()
}

/// A plugin offering `echo`, `slow`, `barrier`, `deaf`, `fail`, `chatty`, `flood` and `spend`,
/// and the log the timed tools write to.
#[must_use]
pub fn tools_plugin(plugin_id: &str) -> (Arc<dyn Plugin>, ToolLog) {
    let log = ToolLog::default();
    let plugin = PluginBuilder::new(plugin_id)
        .tool(Echo)
        .tool(Slow(log.clone()))
        .tool(Barrier(log.clone()))
        .tool(Deaf)
        .tool(Fail)
        .tool(Chatty)
        .tool(Flood)
        .tool(Spend)
        .build();
    (plugin, log)
}

/// What a `spend` call reports its models used: $0.25.
pub const SPENT: Usage = Usage {
    input: 1_000,
    output: 200,
    cache_read: 0,
    cache_write: 0,
    cache_write_1h: None,
    reasoning: None,
    cost: Some(Cost {
        input: 0.2,
        output: 0.05,
        cache_read: 0.0,
        cache_write: 0.0,
    }),
};

/// Returns `spent`, with [`SPENT`] as the usage of the models it called.
struct Spend;

impl Tool for Spend {
    const NAME: &'static str = "spend";
    const DESCRIPTION: &'static str = "Calls a model of its own, and says so.";
    type Args = NoArgs;

    fn call(
        &self,
        _args: NoArgs,
        _cx: &ToolCx,
    ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send {
        std::future::ready(Ok(ToolOutput::text("spent").with_usage(SPENT)))
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct EchoArgs {
    /// What to return.
    text: String,
}

pub(crate) struct Echo;

impl Tool for Echo {
    const NAME: &'static str = "echo";
    const DESCRIPTION: &'static str = "Returns the text it is given.";
    type Args = EchoArgs;

    fn call(
        &self,
        args: EchoArgs,
        _cx: &ToolCx,
    ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send {
        std::future::ready(Ok(ToolOutput::text(args.text)))
    }
}

#[derive(Deserialize, JsonSchema)]
struct TimedArgs {
    /// Names the call in the log and in the result.
    label: String,
    /// How long the call takes, in milliseconds.
    ms: u64,
}

/// Logs `start <label>`, takes `ms` and logs `end <label>`. When cancelled first it logs
/// `cancelled <label>` instead, and fails.
async fn timed(log: &ToolLog, args: TimedArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
    log.record(format!("start {}", args.label));
    tokio::select! {
        () = tokio::time::sleep(Duration::from_millis(args.ms)) => {}
        () = cx.cancel().cancelled() => {
            log.record(format!("cancelled {}", args.label));
            return Err(ToolError::new("cancelled"));
        }
    }
    log.record(format!("end {}", args.label));
    Ok(ToolOutput::text(args.label))
}

/// A timed tool whose calls run concurrently.
struct Slow(ToolLog);

impl Tool for Slow {
    const NAME: &'static str = "slow";
    const DESCRIPTION: &'static str = "Takes a while, then returns its label.";
    type Args = TimedArgs;

    async fn call(&self, args: TimedArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        timed(&self.0, args, cx).await
    }
}

/// A timed tool whose calls each run alone.
struct Barrier(ToolLog);

impl Tool for Barrier {
    const NAME: &'static str = "barrier";
    const DESCRIPTION: &'static str = "Like `slow`, but never overlaps another call.";
    const MODE: ExecutionMode = ExecutionMode::Sequential;
    type Args = TimedArgs;

    async fn call(&self, args: TimedArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        timed(&self.0, args, cx).await
    }
}

/// Runs for an hour and does not listen when it is told to stop.
struct Deaf;

impl Tool for Deaf {
    const NAME: &'static str = "deaf";
    const DESCRIPTION: &'static str = "Takes an hour, whatever it is told.";
    type Args = NoArgs;

    async fn call(&self, _args: NoArgs, _cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        tokio::time::sleep(Duration::from_hours(1)).await;
        Ok(ToolOutput::text("finally"))
    }
}

#[derive(Deserialize, JsonSchema)]
struct FailArgs {
    /// The error to fail with.
    message: String,
}

/// Always fails.
struct Fail;

impl Tool for Fail {
    const NAME: &'static str = "fail";
    const DESCRIPTION: &'static str = "Always fails with the message it is given.";
    type Args = FailArgs;

    fn call(
        &self,
        args: FailArgs,
        _cx: &ToolCx,
    ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send {
        std::future::ready(Err(ToolError::new(args.message)))
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct NoArgs {}

/// Returns the id the Core gave its call.
pub(crate) struct CallId;

impl Tool for CallId {
    const NAME: &'static str = "call_id";
    const DESCRIPTION: &'static str = "Returns the id of the call.";
    type Args = NoArgs;

    fn call(
        &self,
        _args: NoArgs,
        cx: &ToolCx,
    ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send {
        std::future::ready(Ok(ToolOutput::text(cx.call_id())))
    }
}

/// How long `chatty` waits between its updates: longer than the Core's progress interval, so the
/// Core reports each one.
const CHATTY_PACE: Duration = Duration::from_millis(150);

/// Reports two progress updates, then finishes. It renders itself, so a test can tell the lines
/// of a tool from the default rendering.
pub(crate) struct Chatty;

impl Tool for Chatty {
    const NAME: &'static str = "chatty";
    const DESCRIPTION: &'static str = "Reports progress, then returns `done`.";
    type Args = NoArgs;

    async fn call(&self, _args: NoArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        cx.progress(ToolOutput::text("step 1"));
        tokio::time::sleep(CHATTY_PACE).await;
        cx.progress(ToolOutput::text("step 2"));
        // Long enough for the Core to pick the last update up before the call ends.
        tokio::time::sleep(Duration::from_millis(20)).await;
        Ok(ToolOutput::text("done"))
    }

    fn display_call(&self, _args: &NoArgs) -> Option<Vec<StyledLine>> {
        Some(vec![StyledLine::from(vec![
            StyledSpan::new("chatty").role(Role::Accent).bold(),
            StyledSpan::new(" (rendered by the tool)"),
        ])])
    }

    fn display_result(
        &self,
        _args: &NoArgs,
        result: &ToolResult,
        partial: bool,
    ) -> Option<Vec<StyledLine>> {
        let stage = if partial { "partial" } else { "final" };
        Some(vec![StyledLine::with_role(
            Role::Success,
            format!("{stage}: {}", result.text()),
        )])
    }
}

/// Reports a burst of progress updates, far faster than the Core reports them.
pub(crate) struct Flood;

/// How many updates `flood` makes.
const FLOOD_UPDATES: usize = 30;

impl Tool for Flood {
    const NAME: &'static str = "flood";
    const DESCRIPTION: &'static str = "Reports progress thirty times, 10ms apart.";
    type Args = NoArgs;

    async fn call(&self, _args: NoArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        for update in 1..=FLOOD_UPDATES {
            cx.progress(ToolOutput::text(format!("update {update}")));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok(ToolOutput::text("done"))
    }
}

/// Runs until it is cancelled, then fails.
pub(crate) struct Wait;

impl Tool for Wait {
    const NAME: &'static str = "wait";
    const DESCRIPTION: &'static str = "Does not return until it is cancelled.";
    type Args = NoArgs;

    async fn call(&self, _args: NoArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        cx.cancel().cancelled().await;
        Err(ToolError::new("cancelled"))
    }
}

/// Panics, which should fail the call and nothing else.
pub(crate) struct Panic;

impl Tool for Panic {
    const NAME: &'static str = "panic";
    const DESCRIPTION: &'static str = "Panics.";
    type Args = NoArgs;

    #[expect(
        clippy::manual_async_fn,
        reason = "an `async fn` whose body only diverges trips `unused_async_trait_impl`"
    )]
    fn call(
        &self,
        _args: NoArgs,
        _cx: &ToolCx,
    ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send {
        async {
            #[expect(
                clippy::panic,
                reason = "the point of this tool is a plugin that panics"
            )]
            {
                panic!("the panic tool panicked");
            }
        }
    }
}

/// Takes the whole process down, with status 3.
pub(crate) struct Crash;

impl Tool for Crash {
    const NAME: &'static str = "crash";
    const DESCRIPTION: &'static str = "Exits the process it runs in, saying so on stderr.";
    type Args = NoArgs;

    #[expect(
        clippy::manual_async_fn,
        reason = "an `async fn` whose body only diverges trips `unused_async_trait_impl`"
    )]
    fn call(
        &self,
        _args: NoArgs,
        _cx: &ToolCx,
    ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send {
        async {
            // The process is about to exit; there is nowhere to report a failed write.
            writeln!(std::io::stderr(), "crash tool: going down").ok();
            std::process::exit(3);
        }
    }
}

/// Defines a tool named by the literal that returns `ok` without doing anything.
macro_rules! stub_tool {
    ($type:ident, $name:literal) => {
        struct $type;

        impl Tool for $type {
            const NAME: &'static str = $name;
            const DESCRIPTION: &'static str = "Does nothing.";
            type Args = NoArgs;

            fn call(
                &self,
                _args: NoArgs,
                _cx: &ToolCx,
            ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send {
                std::future::ready(Ok(ToolOutput::text("ok")))
            }
        }
    };
}

stub_tool!(Read, "read");
stub_tool!(Bash, "bash");
