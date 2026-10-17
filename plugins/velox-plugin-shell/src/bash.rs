//! The `bash` tool.

use std::os::fd::OwnedFd;
use std::process::{ExitStatus, Stdio};

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe;
use tokio::process::{Child, Command};
use velox_sdk::{Cancel, ExecutionMode, Tool, ToolCx, ToolError, ToolOutput};

use crate::tail::{Limit, MAX_BYTES, MAX_LINES, Shown, Tail};

pub(crate) struct Bash;

#[derive(Deserialize, JsonSchema)]
pub(crate) struct BashArgs {
    /// The command to run with `bash -c`, in the working directory.
    command: String,
}

impl Tool for Bash {
    const NAME: &'static str = "bash";
    const DESCRIPTION: &'static str = "Run a bash command in the working directory and return \
        its stdout and stderr together. A non-zero exit is an error. Output is cut to its last \
        2000 lines or 50KB.";
    // Commands may touch anything, including what another command in the group reads.
    const MODE: ExecutionMode = ExecutionMode::Sequential;
    type Args = BashArgs;

    async fn call(&self, args: BashArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let running = Running::spawn(&args.command)
            .map_err(|error| ToolError::new(format!("cannot run bash: {error}")))?;
        let (tail, end) = running.finish(cx.cancel()).await;
        let shown = tail.show();
        match end {
            End::Exited(Ok(status)) if status.success() => Ok(success(&shown)),
            End::Exited(Ok(status)) => Err(failure(&shown, &describe_exit(status))),
            End::Exited(Err(error)) => Err(failure(&shown, &format!("Command failed: {error}"))),
            End::Cancelled => Err(failure(&shown, "Command cancelled")),
        }
    }
}

/// How waiting for a command ended.
enum End {
    Exited(std::io::Result<ExitStatus>),
    Cancelled,
}

/// A spawned command and the read end of the pipe its stdout and stderr share.
struct Running {
    child: Child,
    output: pipe::Receiver,
}

impl Running {
    /// Starts `bash -c command` in its own process group, so cancelling reaches everything the
    /// command started.
    fn spawn(command: &str) -> std::io::Result<Self> {
        let (writer, output) = pipe::pipe()?;
        let writer: OwnedFd = writer.into_blocking_fd()?;
        let child = Command::new("bash")
            .arg("-c")
            .arg(command)
            .stdin(Stdio::null())
            .stdout(writer.try_clone()?)
            .stderr(writer)
            .process_group(0)
            .kill_on_drop(true)
            .spawn()?;
        // The `Command` is gone, and with it the parent's copies of the write end: the pipe
        // closes when the last child holding it exits.
        Ok(Self { child, output })
    }

    /// Collects output until the command exits or `cancel` fires.
    ///
    /// Stops at the command's exit, not at the end of the pipe, so a background process that
    /// inherited it does not keep the call waiting.
    async fn finish(mut self, cancel: &Cancel) -> (Tail, End) {
        let mut tail = Tail::default();
        let mut chunk = Vec::with_capacity(8 * 1024);
        let mut open = true;
        let end = loop {
            tokio::select! {
                () = cancel.cancelled() => {
                    self.kill().await;
                    break End::Cancelled;
                }
                status = self.child.wait() => break End::Exited(status),
                read = self.output.read_buf(&mut chunk), if open => {
                    open = matches!(read, Ok(n) if n > 0);
                    tail.push(&chunk);
                    chunk.clear();
                }
            }
        };
        while matches!(self.output.try_read_buf(&mut chunk), Ok(n) if n > 0) {
            tail.push(&chunk);
            chunk.clear();
        }
        (tail, end)
    }

    /// Kills the command's whole process group and reaps the command.
    async fn kill(&mut self) {
        let group = self
            .child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .map(Pid::from_raw);
        if let Some(group) = group {
            // Fails only when the group is already gone, which is the goal.
            killpg(group, Signal::SIGKILL).ok();
        }
        // Nothing to report if reaping fails: the command is dead either way.
        self.child.wait().await.ok();
    }
}

fn describe_exit(status: ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("Command exited with code {code}"),
        (None, Some(signal)) => format!("Command terminated by signal {signal}"),
        (None, None) => "Command ended abnormally".to_owned(),
    }
}

fn success(shown: &Shown) -> ToolOutput {
    ToolOutput::text(with_notice(shown, "(no output)"))
        .with_details(json!({ "exit_code": 0, "truncated": shown.cut_by.is_some() }))
}

/// A failed call: what the command printed, then why it failed.
fn failure(shown: &Shown, reason: &str) -> ToolError {
    let printed = with_notice(shown, "");
    if printed.is_empty() {
        ToolError::new(reason)
    } else {
        ToolError::new(format!("{printed}\n\n{reason}"))
    }
}

/// The shown text, led by a notice when a limit cut it; `when_empty` stands in for no output.
fn with_notice(shown: &Shown, when_empty: &str) -> String {
    let notice = match shown.cut_by {
        Some(Limit::Lines) => format!("[Showing the last {MAX_LINES} lines of the output]\n"),
        Some(Limit::Bytes) => format!("[Showing the last {} KB of the output]\n", MAX_BYTES / 1024),
        None => String::new(),
    };
    if shown.text.is_empty() {
        when_empty.to_owned()
    } else {
        format!("{notice}{}", shown.text)
    }
}
