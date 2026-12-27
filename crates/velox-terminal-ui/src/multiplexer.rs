//! What velox tells the multiplexer it runs in a pane of, beyond the Program Status Protocol: for
//! herdr, which lists the agents in its panes and reopens their Sessions after a restart.
//!
//! herdr's side of it: <https://herdr.dev/tui/docs/add-herdr-support/>.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::program_status::ProgramStatus;

/// What a multiplexer shows an agent in one of its panes to be doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneState {
    /// Ready for the user.
    Idle,
    /// A Run is in progress.
    Working,
    /// Waiting for the user to answer.
    Blocked,
}

/// A multiplexer has no state for a Run that failed: to call it blocked would claim that velox
/// waits for an answer.
impl From<ProgramStatus> for PaneState {
    fn from(status: ProgramStatus) -> Self {
        match status {
            ProgramStatus::Working => Self::Working,
            ProgramStatus::Blocked => Self::Blocked,
            ProgramStatus::Idle | ProgramStatus::Done | ProgramStatus::Error => Self::Idle,
        }
    }
}

/// What a multiplexer is told of the pane velox runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneReport {
    /// What velox is doing.
    pub state: PaneState,
    /// Where the open Session is stored; `None` for one that is not stored.
    pub session: Option<PathBuf>,
}

/// The multiplexer velox runs in a pane of, as far as the TUI tells it things. It is never to
/// slow the TUI down, and what it fails at is not the user's concern.
pub trait Multiplexer: Send + Sync {
    /// What velox is doing or which Session it has open changed, to `report`. Returns at once.
    fn report(&self, report: &PaneReport);

    /// velox is quitting, and the pane is the shell's again. May wait, but only briefly.
    fn release(&self);
}

/// The name herdr lists velox under, and the one it knows these reports by.
const NAME: &str = "velox";

/// How long one herdr process has to finish before it is killed.
const TIMEOUT: Duration = Duration::from_secs(1);

/// How often a herdr process is looked at to see whether it has finished.
const POLL: Duration = Duration::from_millis(5);

/// How long quitting waits for herdr to hear of it.
const QUIT_WAIT: Duration = Duration::from_secs(1);

/// The most bytes herdr takes a resume command of.
const MAX_RESUME_BYTES: usize = 8 * 1024;

/// What the thread that talks to herdr is told.
enum Tell {
    Report(PaneReport),
    Release,
}

/// herdr, told through its own binary: one process at a time, on a thread of its own.
pub struct Herdr {
    /// What the thread that talks to herdr is told.
    tells: Sender<Tell>,
    /// Hangs up when that thread is done.
    done: Mutex<Receiver<()>>,
}

impl Herdr {
    /// The herdr whose pane velox runs in, going by what `env` says of the environment; `None`
    /// when it runs in none. It resumes a Session with the config file at `config`.
    ///
    /// Inside tmux there is none either: tmux hands herdr's pane to everything it starts, and
    /// several Sessions would overwrite each other in it.
    pub fn from_env(env: impl Fn(&str) -> Option<String>, config: Option<PathBuf>) -> Option<Self> {
        if env("HERDR_ENV").as_deref() != Some("1") || env("TMUX").is_some() {
            return None;
        }
        let pane = Pane {
            bin: env("HERDR_BIN_PATH")?.into(),
            id: env("HERDR_PANE_ID")?,
            config,
            seq: Seq::default(),
            named: false,
        };
        let (tells, told) = channel();
        let (finished, done) = channel();
        thread::Builder::new()
            .name("herdr".to_owned())
            .spawn(move || {
                pane.serve(&told);
                // Hangs up on whoever waits for the release to be told.
                drop(finished);
            })
            .ok()?;
        Some(Self {
            tells,
            done: Mutex::new(done),
        })
    }
}

impl Multiplexer for Herdr {
    fn report(&self, report: &PaneReport) {
        self.tells.send(Tell::Report(report.clone())).ok();
    }

    fn release(&self) {
        self.tells.send(Tell::Release).ok();
        if let Ok(done) = self.done.lock() {
            // It hangs up rather than answers, and is not waited for when it takes too long.
            done.recv_timeout(QUIT_WAIT).ok();
        }
    }
}

/// The pane of herdr that velox runs in, and what herdr's binary is told about it.
struct Pane {
    bin: PathBuf,
    id: String,
    /// The config file a resumed Session is started with.
    config: Option<PathBuf>,
    seq: Seq,
    /// Whether herdr was told the name to show.
    named: bool,
}

impl Pane {
    /// Tells herdr what the TUI `tells`, until velox releases the pane or is gone. What was told
    /// while herdr was busy is skipped, all but the latest.
    fn serve(mut self, tells: &Receiver<Tell>) {
        while let Ok(mut tell) = tells.recv() {
            while let Ok(newer) = tells.try_recv() {
                tell = newer;
            }
            match tell {
                Tell::Report(report) => {
                    let seq = self.seq.next(now_millis());
                    self.run(&self.report_agent(&report, seq));
                    // herdr's preview shows a name only when it is given one, and takes it only
                    // from whoever has the pane.
                    if !std::mem::replace(&mut self.named, true) {
                        self.run(&self.report_metadata(&["--display-agent", NAME]));
                    }
                }
                Tell::Release => {
                    let seq = self.seq.next(now_millis());
                    self.run(&self.release_agent(seq));
                    // The name outlives the release.
                    self.run(&self.report_metadata(&["--clear-display-agent"]));
                    return;
                }
            }
        }
    }

    /// The beginning of every `herdr pane` command: what it does, to which pane, and on whose
    /// behalf.
    fn command(&self, verb: &str) -> Vec<String> {
        [verb, &self.id, "--source", NAME].map(str::to_owned).into()
    }

    /// Reports the state of `report`, and the command that resumes its Session when herdr would
    /// take it: it rejects the whole report with a command it does not like.
    fn report_agent(&self, report: &PaneReport, seq: u64) -> Vec<String> {
        let state = match report.state {
            PaneState::Idle => "idle",
            PaneState::Working => "working",
            PaneState::Blocked => "blocked",
        };
        let mut command = self.command("report-agent");
        command.extend(["--agent", NAME, "--state", state, "--seq"].map(str::to_owned));
        command.push(seq.to_string());
        let config = self.config.as_deref();
        let session = report.session.as_deref();
        if let Some(resume) = session.and_then(|session| resume_command(config, session)) {
            command.push("--".to_owned());
            command.extend(resume);
        }
        command
    }

    /// Gives the pane up.
    fn release_agent(&self, seq: u64) -> Vec<String> {
        let mut command = self.command("release-agent");
        command.extend(["--agent", NAME, "--seq"].map(str::to_owned));
        command.push(seq.to_string());
        command
    }

    /// Sets or clears the name herdr shows, as `display` says.
    fn report_metadata(&self, display: &[&str]) -> Vec<String> {
        let mut command = self.command("report-metadata");
        command.extend(display.iter().copied().map(str::to_owned));
        command
    }

    /// Runs `herdr pane` with `args` to its end, or kills it when that takes too long. What it
    /// prints would land in the TUI, so it goes nowhere, and neither does its failure.
    fn run(&self, args: &[String]) {
        let spawned = Command::new(&self.bin)
            .arg("pane")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut herdr) = spawned else { return };
        let deadline = Instant::now() + TIMEOUT;
        while let Ok(None) = herdr.try_wait() {
            if Instant::now() >= deadline {
                herdr.kill().ok();
                herdr.wait().ok();
                return;
            }
            thread::sleep(POLL);
        }
    }
}

/// The command that opens the Session stored at `session` again, with the config file at
/// `config`; `None` when herdr would reject it. `--session-file` rather than `--session`: a new
/// Session has no file before its first message, and this creates it. No model: a resumed Session
/// keeps its last Selection.
fn resume_command(config: Option<&Path>, session: &Path) -> Option<Vec<String>> {
    let mut command = vec!["vx".to_owned()];
    if let Some(config) = config {
        command.extend(["--config".to_owned(), absolute(config)?]);
    }
    command.extend(["--session-file".to_owned(), absolute(session)?]);
    // herdr's limit of 64 arguments is out of reach of these five.
    let bytes: usize = command.iter().map(|argument| argument.len() + 1).sum();
    let rejected = |c: char| c == '\'' || c.is_control();
    let accepted = bytes <= MAX_RESUME_BYTES && !command.iter().any(|arg| arg.contains(rejected));
    accepted.then_some(command)
}

/// `path` from the root; `None` when it is not UTF-8.
fn absolute(path: &Path) -> Option<String> {
    std::path::absolute(path)
        .ok()?
        .into_os_string()
        .into_string()
        .ok()
}

/// The number of the last report. herdr drops a report whose number is not above that of every
/// one before it in the pane, those of an earlier velox among them, so it is the clock, and one
/// more than the last where the clock has not moved on.
#[derive(Default)]
struct Seq(u64);

impl Seq {
    /// The number of the next report, at `now`.
    fn next(&mut self, now: u64) -> u64 {
        self.0 = now.max(self.0.saturating_add(1));
        self.0
    }
}

/// The milliseconds since the Unix epoch.
fn now_millis() -> u64 {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since_epoch.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The environment of a herdr pane.
    const IN_HERDR: [(&str, &str); 3] = [
        ("HERDR_ENV", "1"),
        ("HERDR_PANE_ID", "w1:p2"),
        ("HERDR_BIN_PATH", "/opt/herdr"),
    ];

    /// Whether velox reports to herdr in an environment of `variables`.
    fn reports_in(variables: &[(&str, &str)]) -> bool {
        let env = |name: &str| {
            let (_, value) = variables.iter().find(|(variable, _)| *variable == name)?;
            Some((*value).to_owned())
        };
        Herdr::from_env(env, None).is_some()
    }

    #[test]
    fn velox_reports_in_a_herdr_pane() {
        assert!(reports_in(&IN_HERDR));
    }

    #[test]
    fn velox_does_not_report_when_herdr_left_any_of_its_variables_out() {
        for (missing, _) in IN_HERDR {
            let rest: Vec<_> = IN_HERDR
                .into_iter()
                .filter(|(name, _)| *name != missing)
                .collect();
            assert!(!reports_in(&rest), "without {missing}");
        }
        let disabled = [IN_HERDR[1], IN_HERDR[2], ("HERDR_ENV", "0")];
        assert!(!reports_in(&disabled));
    }

    #[test]
    fn velox_does_not_report_from_inside_tmux() {
        let mut in_tmux = IN_HERDR.to_vec();
        in_tmux.push(("TMUX", "/tmp/tmux-1000/default,1,0"));

        assert!(!reports_in(&in_tmux));
    }

    fn pane(config: Option<&str>) -> Pane {
        Pane {
            bin: PathBuf::from("/opt/herdr"),
            id: "w1:p2".to_owned(),
            config: config.map(PathBuf::from),
            seq: Seq::default(),
            named: false,
        }
    }

    /// What follows `herdr pane` when `pane` reports that velox works on the Session at
    /// `session`, in one line.
    fn report(pane: &Pane, session: Option<&str>) -> String {
        let report = PaneReport {
            state: PaneState::Working,
            session: session.map(PathBuf::from),
        };
        pane.report_agent(&report, 7).join(" ")
    }

    /// A report of the state alone.
    const STATE_ONLY: &str =
        "report-agent w1:p2 --source velox --agent velox --state working --seq 7";

    #[test]
    fn a_report_carries_the_command_that_resumes_the_session_with_its_config() {
        assert_eq!(
            report(&pane(Some("/etc/velox.toml")), Some("/data/a.jsonl")),
            format!("{STATE_ONLY} -- vx --config /etc/velox.toml --session-file /data/a.jsonl")
        );
    }

    #[test]
    fn the_resume_command_names_no_config_when_there_is_no_config_file() {
        assert_eq!(
            report(&pane(None), Some("/data/a.jsonl")),
            format!("{STATE_ONLY} -- vx --session-file /data/a.jsonl")
        );
    }

    #[test]
    fn the_paths_of_the_resume_command_are_absolute() {
        let cwd = std::env::current_dir().unwrap();

        let reported = report(&pane(None), Some("a.jsonl"));

        let session = cwd.join("a.jsonl");
        assert_eq!(
            reported,
            format!("{STATE_ONLY} -- vx --session-file {}", session.display())
        );
    }

    #[test]
    fn a_session_that_is_not_stored_is_reported_without_a_resume_command() {
        assert_eq!(report(&pane(Some("/etc/velox.toml")), None), STATE_ONLY);
    }

    #[test]
    fn a_resume_command_herdr_would_reject_is_left_out_of_the_report() {
        let long = format!("/data/{}.jsonl", "a".repeat(MAX_RESUME_BYTES));
        for session in [
            "/data/it's.jsonl",
            "/data/a\x1b.jsonl",
            "/data/a\n.jsonl",
            &long,
        ] {
            assert_eq!(
                report(&pane(None), Some(session)),
                STATE_ONLY,
                "{session:?}"
            );
        }
        assert_eq!(
            report(&pane(Some("/it's/velox.toml")), Some("/data/a.jsonl")),
            STATE_ONLY
        );
    }

    #[test]
    fn the_states_are_the_ones_herdr_knows() {
        let states = [PaneState::Idle, PaneState::Working, PaneState::Blocked]
            .map(|state| PaneReport {
                state,
                session: None,
            })
            .map(|report| pane(None).report_agent(&report, 1).join(" "));

        assert!(states[0].contains("--state idle"), "{states:?}");
        assert!(states[1].contains("--state working"), "{states:?}");
        assert!(states[2].contains("--state blocked"), "{states:?}");
    }

    #[test]
    fn a_run_that_ended_or_failed_is_idle_to_a_multiplexer() {
        use ProgramStatus::{Blocked, Done, Error, Idle, Working};

        assert_eq!(
            [Idle, Done, Error].map(PaneState::from),
            [PaneState::Idle; 3]
        );
        assert_eq!(PaneState::from(Working), PaneState::Working);
        assert_eq!(PaneState::from(Blocked), PaneState::Blocked);
    }

    #[test]
    fn the_release_and_the_name_are_told_for_the_pane_on_velox_s_behalf() {
        let pane = pane(None);

        assert_eq!(
            pane.release_agent(9).join(" "),
            "release-agent w1:p2 --source velox --agent velox --seq 9"
        );
        assert_eq!(
            pane.report_metadata(&["--display-agent", NAME]).join(" "),
            "report-metadata w1:p2 --source velox --display-agent velox"
        );
        assert_eq!(
            pane.report_metadata(&["--clear-display-agent"]).join(" "),
            "report-metadata w1:p2 --source velox --clear-display-agent"
        );
    }

    #[test]
    fn every_report_has_a_higher_number_than_the_one_before() {
        let mut seq = Seq::default();

        // The clock stands still, runs back, and moves on.
        let numbers = [1000, 1000, 1000, 900, 5000].map(|now| seq.next(now));

        assert_eq!(numbers, [1000, 1001, 1002, 1003, 5000]);
    }
}
