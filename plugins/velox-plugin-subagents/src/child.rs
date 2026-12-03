//! A subagent's process: starting `vx -p --json`, following what it adds to its conversation,
//! and stopping it.

use std::io;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use velox_sdk::{Cancel, Message, ThinkingLevel};

use crate::NESTED;

/// How long a cancelled child has between SIGTERM and SIGKILL: well inside the 5 seconds the
/// Core gives a cancelled call.
const TERM_GRACE: Duration = Duration::from_secs(3);
/// How long the lines a child wrote just before it ended have to arrive.
const DRAIN_GRACE: Duration = Duration::from_millis(500);
/// How much of the end of a child's stderr is kept.
const STDERR_LIMIT: usize = 4 * 1024;

/// How to start one subagent.
pub(crate) struct Launch<'a> {
    pub(crate) vx: &'a Path,
    pub(crate) cwd: &'a Path,
    /// The parent's config file, if it has one.
    pub(crate) config: Option<&'a Path>,
    pub(crate) session: &'a Path,
    pub(crate) system_prompt: &'a str,
    /// As `provider/model`.
    pub(crate) model: &'a str,
    pub(crate) thinking: ThinkingLevel,
}

/// How a child ended, and what it said on the way.
pub(crate) struct Finished {
    pub(crate) end: End,
    /// The text of the last assistant message it added, if it added one.
    pub(crate) answer: Option<String>,
    /// The end of what it wrote to stderr.
    pub(crate) stderr: String,
}

pub(crate) enum End {
    Exited(ExitStatus),
    Cancelled,
    /// Waiting for it failed; it was killed.
    Lost(io::Error),
}

/// Runs the subagent `launch` describes on `task` until it exits or `cancel` fires.
///
/// # Errors
///
/// Fails when the child cannot be started.
pub(crate) async fn run(launch: &Launch<'_>, task: &str, cancel: &Cancel) -> io::Result<Finished> {
    let mut child = command(launch).spawn()?;
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(io::Error::other("the child's pipes were not set up"));
    };
    // vx reads all of stdin before it starts, and a child that died early fails the write:
    // the exit status says why, so the write's own error adds nothing.
    stdin.write_all(task.as_bytes()).await.ok();
    drop(stdin);

    let mut lines = BufReader::new(stdout).lines();
    let mut answer = None;
    let mut errors = Vec::new();
    let mut chunk = Vec::with_capacity(1024);
    let (mut stdout_open, mut stderr_open) = (true, true);
    let end = loop {
        tokio::select! {
            () = cancel.cancelled() => {
                stop(&mut child).await;
                break End::Cancelled;
            }
            status = child.wait() => break match status {
                Ok(status) => End::Exited(status),
                Err(error) => {
                    stop(&mut child).await;
                    End::Lost(error)
                }
            },
            line = lines.next_line(), if stdout_open => match line {
                Ok(Some(line)) => take_line(&line, &mut answer),
                Ok(None) | Err(_) => stdout_open = false,
            },
            read = stderr.read_buf(&mut chunk), if stderr_open => {
                stderr_open = matches!(read, Ok(n) if n > 0);
                keep_end(&mut errors, &mut chunk);
            }
        }
    };
    // What it wrote just before it ended. Bounded in time as a whole: anything it left running
    // that holds a pipe and keeps writing must not keep the call waiting.
    let drain = async {
        while stdout_open && let Ok(Some(line)) = lines.next_line().await {
            take_line(&line, &mut answer);
        }
        while stderr_open && matches!(stderr.read_buf(&mut chunk).await, Ok(n) if n > 0) {
            keep_end(&mut errors, &mut chunk);
        }
    };
    tokio::time::timeout(DRAIN_GRACE, drain).await.ok();
    Ok(Finished {
        end,
        answer,
        stderr: String::from_utf8_lossy(&errors).trim().to_owned(),
    })
}

fn command(launch: &Launch<'_>) -> Command {
    let mut command = Command::new(launch.vx);
    command
        .args(["-p", "--json", "--session-file"])
        .arg(launch.session);
    if let Some(config) = launch.config {
        command.arg("--config").arg(config);
    }
    command
        .arg("--append-system-prompt")
        .arg(launch.system_prompt)
        .args(["--model", launch.model])
        .args(["--thinking", launch.thinking.name()])
        .current_dir(launch.cwd)
        .env(NESTED, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Its own group, so that stopping it reaches everything it started.
        .process_group(0)
        .kill_on_drop(true);
    command
}

/// Takes in one `--json` line: a message the child added to its conversation.
fn take_line(line: &str, answer: &mut Option<String>) {
    if let Ok(Message::Assistant(message)) = serde_json::from_str(line) {
        *answer = Some(message.text());
    }
}

/// Moves `chunk` onto the end of `kept`, of which only the last [`STDERR_LIMIT`] bytes stay.
fn keep_end(kept: &mut Vec<u8>, chunk: &mut Vec<u8>) {
    kept.append(chunk);
    let excess = kept.len().saturating_sub(STDERR_LIMIT);
    kept.drain(..excess);
}

/// Asks the child's group to stop, and kills it if it has not within [`TERM_GRACE`].
async fn stop(child: &mut Child) {
    let Some(group) = child
        .id()
        .and_then(|pid| i32::try_from(pid).ok())
        .map(Pid::from_raw)
    else {
        return;
    };
    // Each fails only when the group is already gone, which is the goal.
    killpg(group, Signal::SIGTERM).ok();
    if tokio::time::timeout(TERM_GRACE, child.wait())
        .await
        .is_err()
    {
        killpg(group, Signal::SIGKILL).ok();
        // Nothing to report if reaping fails: it is dead either way.
        child.wait().await.ok();
    }
}
