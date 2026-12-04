//! The keyboard and the screen of a virtual terminal, which every Front-end test needs.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::Event;
use futures_util::stream::Stream;
use tokio::sync::mpsc;
use velox_terminal_ui::{Signal, Size, Terminal};
use velox_test_fakes::Emulator;

pub(crate) const SIZE: Size = Size {
    width: 56,
    height: 22,
};

/// A keyboard that yields what a test sends it.
pub(crate) struct Keys {
    pub(crate) receiver: mpsc::UnboundedReceiver<Event>,
    /// The pages the TUI opened in the browser.
    pub(crate) opened: Arc<Mutex<Vec<String>>>,
    /// What the TUI showed in the pager, one entry each time it opened.
    pub(crate) paged: Arc<Mutex<Vec<String>>>,
    /// Whether the terminal cannot be taken back from a program it was handed to.
    pub(crate) restore_fails: Arc<AtomicBool>,
    /// How long the terminal takes to say its background, and `None` when it cannot be asked, as
    /// it cannot unless a scenario says it can.
    pub(crate) background_wait: Option<Duration>,
    /// The screen this keyboard is the terminal of, when a scenario looks at it: the real
    /// terminal leaves the alternate screen when it is handed to another program and goes back
    /// to it when it is taken back, so this one does too.
    pub(crate) screen: Option<Emulator>,
    /// What the process is told besides keys, when a scenario tells it anything.
    pub(crate) signals: Option<mpsc::UnboundedReceiver<Signal>>,
}

/// What puts a terminal on its alternate screen, and what takes it off.
pub(crate) const ENTER_ALT_SCREEN: &str = "\x1b[?1049h";
const LEAVE_ALT_SCREEN: &str = "\x1b[?1049l";

impl Keys {
    pub(crate) fn new(receiver: mpsc::UnboundedReceiver<Event>) -> Self {
        Self {
            receiver,
            opened: Arc::default(),
            paged: Arc::default(),
            restore_fails: Arc::default(),
            background_wait: None,
            screen: None,
            signals: None,
        }
    }

    fn show(&self, sequence: &str) {
        if let Some(screen) = &self.screen {
            screen.feed(sequence);
        }
    }
}

impl Terminal for Keys {
    fn page(&mut self, text: &str) -> impl Future<Output = io::Result<()>> {
        self.paged.lock().unwrap().push(without_styling(text));
        std::future::ready(Ok(()))
    }

    fn hand_off(&mut self) -> io::Result<()> {
        self.show(LEAVE_ALT_SCREEN);
        Ok(())
    }

    fn release(&mut self) -> io::Result<()> {
        self.show(LEAVE_ALT_SCREEN);
        Ok(())
    }

    fn take_back(&mut self) -> io::Result<Size> {
        if self.restore_fails.load(Ordering::SeqCst) {
            return Err(io::Error::other("the terminal would not come back"));
        }
        self.show(ENTER_ALT_SCREEN);
        Ok(SIZE)
    }

    fn background_wait(&self) -> Option<Duration> {
        self.background_wait
    }

    fn poll_signal(&mut self, cx: &mut std::task::Context<'_>) -> std::task::Poll<Signal> {
        match self.signals.as_mut().map(|signals| signals.poll_recv(cx)) {
            Some(std::task::Poll::Ready(Some(signal))) => std::task::Poll::Ready(signal),
            Some(std::task::Poll::Ready(None) | std::task::Poll::Pending) | None => {
                std::task::Poll::Pending
            }
        }
    }

    fn open(&mut self, url: &str) -> io::Result<()> {
        self.opened.lock().unwrap().push(url.to_owned());
        Ok(())
    }
}

impl Stream for Keys {
    type Item = io::Result<Event>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.get_mut()
            .receiver
            .poll_recv(cx)
            .map(|next| next.map(Ok))
    }
}

/// `text` without the escape sequences that style it.
fn without_styling(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // A sequence of the form ESC [ parameters, ended by a letter.
            for skipped in chars.by_ref() {
                if skipped.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    plain
}

/// `text` with the spinner's frames, which depend on timing, all written as `*`.
pub(crate) fn calm(text: &str) -> String {
    text.chars()
        .map(|c| {
            if ('\u{2800}'..='\u{28ff}').contains(&c) {
                '*'
            } else {
                c
            }
        })
        .collect()
}
