//! The terminal the TUI reads and writes through: what the user does, with the terminal's own
//! answers taken out, and the one question the TUI asks it.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use crossterm::event::Event as Input;
use futures_util::{Stream, StreamExt};
use tokio::time::{Instant, timeout_at};

use crate::geometry::Size;
use crate::terminal_background::{QUERY, Replies, Rgb, Step};
use crate::tui::{Signal, Terminal};

/// What the TUI hears from its terminal.
#[derive(Debug)]
pub(crate) enum Heard {
    /// What the user did.
    Input(Input),
    /// The process is asked to stop.
    Stop,
    Signal(Signal),
}

/// A [`Terminal`] whose input has the answers to the queries sent through it taken out.
#[derive(Debug)]
pub(crate) struct Console<T> {
    terminal: T,
    replies: Replies,
    /// Inputs read while waiting for an answer, which the user is yet to be given.
    ready: VecDeque<Input>,
}

impl<T: Terminal> Console<T> {
    pub(crate) fn new(terminal: T) -> Self {
        Self {
            terminal,
            replies: Replies::default(),
            ready: VecDeque::new(),
        }
    }

    /// Asks the terminal for its background colour and waits for the answer for as long as the
    /// terminal [says it may take](Terminal::background_wait). `None` when it cannot be asked,
    /// does not answer in time, or says what cannot be read; an answer that comes late is taken
    /// out of the user's input all the same. What the user types meanwhile is kept for the
    /// stream.
    ///
    /// # Errors
    ///
    /// Fails when the question cannot be written or the terminal cannot be read.
    pub(crate) async fn background(&mut self, out: &mut impl Write) -> io::Result<Option<Rgb>> {
        let Some(wait) = self.terminal.background_wait() else {
            return Ok(None);
        };
        out.write_all(QUERY)?;
        out.flush()?;
        self.replies.expect();
        let deadline = Instant::now() + wait;
        loop {
            let Ok(next) = timeout_at(deadline, self.terminal.next()).await else {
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

    /// The next thing the user does or the process is told; `None` when the terminal has no more.
    /// Cancelling a wait for it loses nothing.
    pub(crate) async fn hear(&mut self) -> Option<io::Result<Heard>> {
        std::future::poll_fn(|cx| self.poll_heard(cx)).await
    }

    /// A request to stop or to end is heard before what the user typed, which waits for it.
    fn poll_heard(&mut self, cx: &mut Context<'_>) -> Poll<Option<io::Result<Heard>>> {
        if self.terminal.poll_stop(cx).is_ready() {
            return Poll::Ready(Some(Ok(Heard::Stop)));
        }
        if let Poll::Ready(signal) = self.terminal.poll_signal(cx) {
            return Poll::Ready(Some(Ok(Heard::Signal(signal))));
        }
        Pin::new(self)
            .poll_next(cx)
            .map(|heard| heard.map(|input| input.map(Heard::Input)))
    }

    fn take(&mut self, input: Input) {
        match self.replies.accept(input) {
            Step::Held | Step::Answered(_) => {}
            Step::Pass(inputs) => self.ready.extend(inputs),
        }
    }
}

impl<T: Terminal> Stream for Console<T> {
    type Item = io::Result<Input>;

    /// The next input of the user. Cancelling a wait for it loses nothing: what is read is kept
    /// until it has been returned.
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        loop {
            if let Some(input) = this.ready.pop_front() {
                return Poll::Ready(Some(Ok(input)));
            }
            match this.terminal.poll_next_unpin(cx) {
                Poll::Ready(Some(Ok(input))) => this.take(input),
                other @ (Poll::Ready(Some(Err(_)) | None) | Poll::Pending) => return other,
            }
        }
    }
}

impl<T: Terminal> Terminal for Console<T> {
    fn page(&mut self, text: &str) -> impl Future<Output = io::Result<()>> {
        self.terminal.page(text)
    }

    fn hand_off(&mut self) -> io::Result<()> {
        self.terminal.hand_off()
    }

    fn take_back(&mut self) -> io::Result<Size> {
        self.terminal.take_back()
    }

    fn release(&mut self) -> io::Result<()> {
        self.terminal.release()
    }

    fn background_wait(&self) -> Option<Duration> {
        self.terminal.background_wait()
    }

    fn guard_background(&mut self, restore: Option<&[u8]>) {
        self.terminal.guard_background(restore);
    }

    fn poll_stop(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        self.terminal.poll_stop(cx)
    }

    fn stop(&mut self) -> impl Future<Output = io::Result<()>> {
        self.terminal.stop()
    }

    fn poll_signal(&mut self, cx: &mut Context<'_>) -> Poll<Signal> {
        self.terminal.poll_signal(cx)
    }

    fn cell_pixels(&self) -> Option<(u16, u16)> {
        self.terminal.cell_pixels()
    }

    fn open(&mut self, url: &str) -> io::Result<()> {
        self.terminal.open(url)
    }
}
