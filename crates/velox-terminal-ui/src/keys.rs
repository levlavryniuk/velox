//! What the user does at the terminal, with the terminal's own answers taken out, and the one
//! question the TUI asks it.

use std::collections::VecDeque;
use std::io::{self, Write};

use crossterm::event::Event as Input;
use futures_util::StreamExt;
use tokio::time::{Instant, timeout_at};

use crate::terminal_background::{QUERY, Replies, Rgb, Step};
use crate::tui::Terminal;

/// The inputs of a terminal, without its answers to the queries sent through [`Keys`].
#[derive(Debug, Default)]
pub(crate) struct Keys {
    replies: Replies,
    /// Inputs read while waiting for an answer, which the user is yet to be given.
    ready: VecDeque<Input>,
}

impl Keys {
    /// The next input of the user; `None` when the terminal has no more.
    ///
    /// Cancelling this loses nothing: what is read is kept here until it has been returned.
    pub(crate) async fn next<T: Terminal>(
        &mut self,
        terminal: &mut T,
    ) -> Option<io::Result<Input>> {
        loop {
            if let Some(input) = self.ready.pop_front() {
                return Some(Ok(input));
            }
            match terminal.next().await? {
                Ok(input) => self.take(input),
                Err(error) => return Some(Err(error)),
            }
        }
    }

    /// Asks the terminal for its background colour and waits for the answer for as long as the
    /// terminal [says it may take](Terminal::background_wait). `None` when it cannot be asked,
    /// does not answer in time, or says what cannot be read; an answer that comes late is taken
    /// out of the user's input all the same. What the user types meanwhile is kept for
    /// [`Keys::next`].
    ///
    /// # Errors
    ///
    /// Fails when the question cannot be written or the terminal cannot be read.
    pub(crate) async fn background<T: Terminal>(
        &mut self,
        terminal: &mut T,
        out: &mut impl Write,
    ) -> io::Result<Option<Rgb>> {
        let Some(wait) = terminal.background_wait() else {
            return Ok(None);
        };
        out.write_all(QUERY)?;
        out.flush()?;
        self.replies.expect();
        let deadline = Instant::now() + wait;
        loop {
            let Ok(next) = timeout_at(deadline, terminal.next()).await else {
                return Ok(None);
            };
            let Some(input) = next else {
                return Ok(None);
            };
            match self.replies.accept(input?) {
                Step::Held => {}
                Step::Answered(colour) => return Ok(colour),
                Step::Pass(inputs) => self.ready.extend(inputs),
            }
        }
    }

    fn take(&mut self, input: Input) {
        match self.replies.accept(input) {
            Step::Held | Step::Answered(_) => {}
            Step::Pass(inputs) => self.ready.extend(inputs),
        }
    }
}
