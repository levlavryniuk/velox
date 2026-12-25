//! The `bash` tool.

use std::num::NonZeroU32;
use std::os::fd::OwnedFd;
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe;
use tokio::process::{Child, Command};
use velox_sdk::{
    ExecutionMode, Role, StyledLine, StyledSpan, Tool, ToolCx, ToolError, ToolOutput, ToolResult,
};

use crate::tail::{Limit, MAX_BYTES, MAX_LINES, Shown, Tail};

/// The most bytes read after the command exited: the capacity of a pipe on Linux.
const DRAIN_LIMIT: usize = 64 * 1024;
/// The shortest time between two reports of what the command has printed so far.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

pub(crate) struct Bash;

#[derive(Deserialize, JsonSchema)]
pub(crate) struct BashArgs {
    /// The command to run with `bash -c`, in the working directory.
    command: String,
    /// Required time limit in seconds (a positive integer). On expiry, the command's process
    /// group is killed and the captured output is returned with a timeout error.
    timeout_seconds: NonZeroU32,
}

impl Tool for Bash {
    const NAME: &'static str = "bash";
    const DESCRIPTION: &'static str = "Run a bash command in the working directory and return \
        its stdout and stderr together. Every call requires a positive timeout_seconds; on \
        expiry the command's process group is killed and its output returned with a timeout \
        error. A non-zero exit is an error. Output is cut to its last 2000 lines or 50KB.";
    // Commands may touch anything, including what another command in the group reads.
    const MODE: ExecutionMode = ExecutionMode::Sequential;
    type Args = BashArgs;

    async fn call(&self, args: BashArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let running = Running::spawn(&args.command)
            .map_err(|error| ToolError::new(format!("cannot run bash: {error}")))?;
        let timeout = Duration::from_secs(u64::from(args.timeout_seconds.get()));
        let (tail, end) = running.finish(cx, timeout).await;
        let shown = tail.show();
        match end {
            End::Exited(Ok(status)) if status.success() => Ok(success(&shown)),
            End::Exited(Ok(status)) => Err(failure(&shown, &describe_exit(status))),
            End::Exited(Err(error)) => Err(failure(&shown, &format!("Command failed: {error}"))),
            End::Cancelled => Err(failure(&shown, "Command cancelled")),
            End::TimedOut => Err(failure(
                &shown,
                &format!("Command timed out after {}s", args.timeout_seconds),
            )),
        }
    }

    fn display_call(&self, args: &BashArgs) -> Option<Vec<StyledLine>> {
        let mut lines = args.command.lines();
        let first = StyledLine::from(vec![
            StyledSpan::new("$").role(Role::Accent).bold(),
            StyledSpan::new(format!(" {}", lines.next().unwrap_or_default())),
        ]);
        Some(
            std::iter::once(first)
                .chain(lines.map(StyledLine::plain))
                .collect(),
        )
    }

    fn display_result(
        &self,
        _args: &BashArgs,
        result: &ToolResult,
        _partial: bool,
    ) -> Option<Vec<StyledLine>> {
        let text = result.text();
        let lines: Vec<&str> = text.lines().collect();
        // A failed command ends with why, after what it printed.
        let reason = if result.is_error { lines.len() } else { 0 };
        Some(
            lines
                .iter()
                .enumerate()
                .map(|(index, line)| {
                    let role = if index + 1 == reason {
                        Role::Error
                    } else {
                        Role::Muted
                    };
                    StyledLine::with_role(role, *line)
                })
                .collect(),
        )
    }
}

/// How waiting for a command ended.
enum End {
    Exited(std::io::Result<ExitStatus>),
    Cancelled,
    TimedOut,
}

/// A spawned command and the read end of the pipe its stdout and stderr share.
struct Running {
    child: Child,
    output: pipe::Receiver,
}

impl Running {
    /// Starts `bash -c command` in its own process group, so cancellation and timeouts reach
    /// everything the command started in that group.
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

    /// Collects output until the command exits, the call is cancelled, or its deadline expires,
    /// reporting what it has printed so far while it runs.
    ///
    /// Stops at the command's exit, not at the end of the pipe, so a background process that
    /// inherited it does not keep the call waiting.
    async fn finish(mut self, cx: &ToolCx, timeout: Duration) -> (Tail, End) {
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        let mut tail = Tail::default();
        let mut chunk = Vec::with_capacity(8 * 1024);
        let mut open = true;
        let mut reported: Option<Instant> = None;
        let end = loop {
            tokio::select! {
                () = cx.cancel().cancelled() => {
                    self.kill().await;
                    break End::Cancelled;
                }
                () = &mut deadline => {
                    self.kill().await;
                    break End::TimedOut;
                }
                status = self.child.wait() => break End::Exited(status),
                read = self.output.read_buf(&mut chunk), if open => {
                    open = matches!(read, Ok(n) if n > 0);
                    flush(&mut chunk, &mut tail);
                    if reported.is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL) {
                        reported = Some(Instant::now());
                        report(cx, &tail);
                    }
                }
            }
        };
        self.drain_into(&mut tail);
        (tail, end)
    }

    /// Takes what the command wrote that has not been read yet.
    ///
    /// Reads the pipe itself, which never blocks, rather than through tokio: tokio reads only
    /// once it has been told the pipe is readable, and a command can exit before it is told.
    /// Bounded by [`DRAIN_LIMIT`]: a background process that keeps writing must not keep the
    /// call from returning.
    fn drain_into(&mut self, tail: &mut Tail) {
        let mut chunk = [0; 8 * 1024];
        let mut drained = 0;
        while drained < DRAIN_LIMIT {
            match nix::unistd::read(&self.output, &mut chunk) {
                Ok(read) if read > 0 => {
                    drained += read;
                    tail.push(chunk.get(..read).unwrap_or_default());
                }
                Err(Errno::EINTR) => {}
                Ok(_) | Err(_) => break,
            }
        }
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

/// Tells the Front-end what the command has printed so far.
fn report(cx: &ToolCx, tail: &Tail) {
    if let Some(printed) = printed(&tail.snapshot()) {
        cx.progress(ToolOutput::text(printed));
    }
}

/// Moves `chunk` into `tail`.
fn flush(chunk: &mut Vec<u8>, tail: &mut Tail) {
    tail.push(chunk);
    chunk.clear();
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
    let text = printed(shown).unwrap_or_else(|| "(no output)".to_owned());
    ToolOutput::text(text)
        .with_details(json!({ "exit_code": 0, "truncated": shown.cut_by.is_some() }))
}

/// A failed call: what the command printed, if anything, then why it failed.
fn failure(shown: &Shown, reason: &str) -> ToolError {
    match printed(shown) {
        Some(printed) => ToolError::new(format!("{printed}\n\n{reason}")),
        None => ToolError::new(reason),
    }
}

/// What the command printed, led by a notice when a limit cut it; `None` when it printed nothing.
fn printed(shown: &Shown) -> Option<String> {
    if shown.text.is_empty() {
        return None;
    }
    let notice = match shown.cut_by {
        Some(Limit::Lines) => format!("[Showing the last {MAX_LINES} lines of the output]\n"),
        Some(Limit::Bytes) => format!("[Showing the last {} KB of the output]\n", MAX_BYTES / 1024),
        None => String::new(),
    };
    Some(format!("{notice}{}", shown.text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn what_a_command_printed_is_kept_when_it_exits_before_the_pipe_is_first_read() {
        let mut running = Running::spawn("echo quick").unwrap();
        // The runtime is kept from running meanwhile, so it is never told the pipe is readable.
        while running.child.try_wait().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut tail = Tail::default();

        running.drain_into(&mut tail);

        assert_eq!(tail.show().text, "quick");
    }
}
