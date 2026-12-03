//! Keeping a subagent going: starting it again on its own session when it crashes or goes quiet,
//! and asking it for an answer once it is out of turns.

use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;

use velox_sdk::Cancel;

use crate::activity::Activity;
use crate::child::{self, End, Launch, Limits};

/// How many times a subagent that crashed or went quiet is started again before the call fails.
const MAX_RESTARTS: usize = 3;
/// `vx`'s exit code for a usage, config or credential error, which a restart can't fix.
const EXIT_USAGE: i32 = 2;
/// What a subagent started again after a crash or a hang is told.
const CONTINUE: &str = "You were interrupted. Continue the task where you left off.";
/// What a subagent started again after running out of turns is told.
const ANSWER_NOW: &str = "Turn limit reached. Don't call tools. Answer now with your best \
                          findings and say what you couldn't check.";

/// Why a cancelled subagent failed.
const CANCELLED: &str = "it was cancelled";

/// How a subagent's runs, together, ended.
pub(crate) struct Supervised {
    pub(crate) outcome: Outcome,
    /// The end of what its last run wrote to stderr.
    pub(crate) stderr: String,
}

pub(crate) enum Outcome {
    /// It finished; its answer is the last message. `out_of_turns` when it answered only because
    /// it was told to at its turn limit.
    Answered { out_of_turns: bool },
    /// It gave up, or was given up on, for this reason.
    Failed(String),
}

/// Runs the subagent `launch` describes on `task` to its answer, starting it again on its own
/// session when it ends abnormally or goes quiet, at most [`MAX_RESTARTS`] times, and once more
/// to answer when it runs out of turns. What its runs do, each restart and the turn limit go into
/// `activity`.
///
/// # Errors
///
/// Fails when the child cannot be started.
pub(crate) async fn supervise(
    launch: &Launch<'_>,
    task: &str,
    limits: Limits,
    cancel: &Cancel,
    activity: &mut Activity<'_>,
) -> io::Result<Supervised> {
    let mut input = task;
    let mut restarts = 0;
    let mut out_of_turns = false;
    loop {
        if cancel.is_cancelled() {
            return Ok(Supervised {
                outcome: Outcome::Failed(CANCELLED.to_owned()),
                stderr: String::new(),
            });
        }
        let finished = child::run(launch, input, limits, activity, cancel).await?;
        let ended = |outcome| Supervised {
            outcome,
            stderr: finished.stderr.clone(),
        };
        let why = match finished.end {
            End::Exited(status) if status.success() => {
                return Ok(ended(Outcome::Answered { out_of_turns }));
            }
            End::Exited(status) if status.code() == Some(EXIT_USAGE) => {
                return Ok(ended(Outcome::Failed(format!(
                    "{}, a usage, config or credential error that a restart can't fix",
                    describe_exit(status)
                ))));
            }
            End::Cancelled => return Ok(ended(Outcome::Failed(CANCELLED.to_owned()))),
            End::OutOfTurns if out_of_turns => {
                return Ok(ended(Outcome::Failed(format!(
                    "it still asked for tools after its turn limit ({})",
                    limits.max_turns
                ))));
            }
            End::OutOfTurns => {
                // Not a restart for trouble, so it doesn't count toward them.
                out_of_turns = true;
                input = ANSWER_NOW;
                activity.warn(&format!(
                    "turn limit ({}) reached, asked for an answer now",
                    limits.max_turns
                ));
                continue;
            }
            End::Exited(status) => describe_exit(status),
            End::Hung => format!(
                "it added nothing to its conversation for {:?}",
                limits.watchdog
            ),
            End::Lost(error) => format!("waiting for it failed ({error}), so it was stopped"),
        };
        if restarts == MAX_RESTARTS {
            return Ok(ended(Outcome::Failed(format!(
                "{why}, after {MAX_RESTARTS} restarts"
            ))));
        }
        restarts += 1;
        input = CONTINUE;
        activity.warn(&format!("restarted ({restarts} of {MAX_RESTARTS}): {why}"));
    }
}

fn describe_exit(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("it exited with code {code}"),
        (None, Some(signal)) => format!("it was killed by signal {signal}"),
        (None, None) => "it ended abnormally".to_owned(),
    }
}
