//! What velox tells the terminal it is doing, in the Program Status Protocol (OSC 7501), so that
//! a terminal or multiplexer can show which of its panes is working and which waits on the user.
//! A terminal that does not know the sequence ignores it, so it is sent without asking.
//!
//! The spec: <https://www.superlogical.com/rex/docs/build/program-status>.

/// Rings the terminal's bell. tmux drops the reports, and marks the window a bell rang in.
pub(crate) const BELL: char = '\x07';

/// Removes the terminal's record of velox.
pub(crate) const CLEAR: &[u8] = b"\x1b]7501;state=clear\x1b\\";

/// What velox is doing, as one of the protocol's states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProgramStatus {
    /// At rest: nothing has run in this session, or the user aborted the run.
    Idle,
    /// A run is in progress.
    Working,
    /// A plugin asked the user something, and waits for the answer.
    Blocked,
    /// The run finished.
    Done,
    /// The run failed.
    Error,
}

impl ProgramStatus {
    /// The report of this status. A report replaces the terminal's record whole, so every one
    /// says whose it is.
    pub(crate) fn report(self) -> String {
        let state = match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Error => "error",
        };
        format!("\x1b]7501;state={state}:app=velox\x1b\\")
    }

    /// Whether there is something for the user to come back to.
    pub(crate) fn calls_the_user(self) -> bool {
        matches!(self, Self::Blocked | Self::Done | Self::Error)
    }
}
