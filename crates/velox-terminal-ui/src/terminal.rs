//! The real terminal: raw mode, the keyboard, the pager and the browser.

use std::io::{self, Write};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Mutex, Once, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, Event as Input, EventStream,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use crossterm::{cursor, execute};
use futures_util::{Stream, StreamExt};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::screen::Size;
use crate::tui::Terminal;

/// The pager when `$PAGER` is not set.
const DEFAULT_PAGER: &str = "less";

/// The program that opens a URL in the user's browser.
const BROWSER_OPENER: &str = if cfg!(target_os = "macos") {
    "open"
} else {
    "xdg-open"
};

/// How long to wait for the terminal to say its background: long enough for a terminal that
/// answers, and not so long that one that does not holds up the start.
const BACKGROUND_WAIT: Duration = Duration::from_millis(150);

/// What `less` should do when `$LESS` says nothing: pass ANSI styling through.
const LESS_OPTIONS: &str = "R";

/// Asks for xterm's modifyOtherKeys at level 1: keys that otherwise send the same bytes, such as
/// Shift+Enter and Enter, are reported apart.
const MODIFY_OTHER_KEYS: &[u8] = b"\x1b[>4;1m";

/// Turns modifyOtherKeys off again.
const NO_MODIFY_OTHER_KEYS: &[u8] = b"\x1b[>4;0m";

/// What puts the terminal's background right again, while the TUI has changed it. It is written
/// when the terminal is left, which is how a crash gives the background back: the TUI is not
/// there to do it.
static BACKGROUND_RESTORE: Mutex<Option<Vec<u8>>> = Mutex::new(None);

/// The terminal in the mode the TUI needs, until dropped.
pub(crate) struct RawMode;

impl RawMode {
    pub(crate) fn enter() -> io::Result<Self> {
        leave_on_panic();
        enter()?;
        Ok(Self)
    }
}

/// Has a panic leave the terminal before its message is printed, so that the message can be read
/// and the terminal is not left in raw mode with a changed background.
fn leave_on_panic() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // Nothing can be done about a terminal that fails while it is being given back.
            leave().ok();
            previous(info);
        }));
    });
}

/// Remembers what puts the terminal's background right again, or that nothing has to.
fn guard_restore(restore: Option<&[u8]>) {
    *BACKGROUND_RESTORE
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = restore.map(<[u8]>::to_vec);
}

/// Writes what puts the terminal's background right again, if it has been changed.
fn restore_background(out: &mut impl Write) -> io::Result<()> {
    let pending = BACKGROUND_RESTORE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    match pending {
        Some(bytes) => out.write_all(&bytes),
        None => Ok(()),
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        // Nothing can be done about a terminal that fails while it is being given back.
        leave().ok();
    }
}

fn enter() -> io::Result<()> {
    enable_raw_mode()?;
    let mut out = io::stdout();
    execute!(out, EnableBracketedPaste)?;
    // tmux ignores the Kitty keyboard protocol below and passes Shift+Enter on as a plain
    // Enter, unless the program asks for modifyOtherKeys. A terminal that speaks the Kitty
    // protocol lets it take precedence.
    out.write_all(MODIFY_OTHER_KEYS)?;
    // Pushed unconditionally: a terminal without the Kitty keyboard protocol ignores the
    // sequence, and asking first (`supports_keyboard_enhancement`) races with the
    // terminal's answer — Ghostty was reported as unsupported and Shift+Enter submitted.
    execute!(
        out,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    )
}

/// Gives the terminal back to the shell's mode. Every step is tried, whatever the ones before
/// it did; the first failure is the one returned.
fn leave() -> io::Result<()> {
    let mut out = io::stdout();
    // A terminal without the Kitty keyboard protocol ignores the pop.
    [
        restore_background(&mut out),
        execute!(out, PopKeyboardEnhancementFlags),
        out.write_all(NO_MODIFY_OTHER_KEYS),
        execute!(out, DisableBracketedPaste, cursor::Show),
        disable_raw_mode(),
    ]
    .into_iter()
    .collect()
}

/// The process's terminal: keys from stdin, and a pager run through the shell.
pub struct StdTerminal {
    /// `None` while another program has the terminal: a reader of stdin would take keys meant
    /// for it.
    events: Option<EventStream>,
    pager: String,
}

impl StdTerminal {
    /// The terminal, with the pager `$PAGER` names.
    pub(crate) fn new() -> Self {
        let pager = std::env::var("PAGER")
            .ok()
            .filter(|pager| !pager.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_PAGER.to_owned());
        Self {
            events: Some(EventStream::new()),
            pager,
        }
    }
}

impl Stream for StdTerminal {
    type Item = io::Result<Input>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.get_mut().events.as_mut() {
            Some(events) => events.poll_next_unpin(cx),
            None => Poll::Pending,
        }
    }
}

impl Terminal for StdTerminal {
    async fn page(&mut self, text: &str) -> io::Result<()> {
        self.hand_off()?;
        let shown = run_pager(&self.pager, text).await;
        let back = self.take_back();
        shown.and(back.map(drop))
    }

    fn hand_off(&mut self) -> io::Result<()> {
        self.events = None;
        leave()
    }

    fn take_back(&mut self) -> io::Result<Size> {
        enter()?;
        self.events = Some(EventStream::new());
        let (width, height) = crossterm::terminal::size()?;
        Ok(Size { width, height })
    }

    fn background_wait(&self) -> Option<Duration> {
        Some(BACKGROUND_WAIT)
    }

    fn guard_background(&mut self, restore: Option<&[u8]>) {
        guard_restore(restore);
    }

    fn open(&mut self, url: &str) -> io::Result<()> {
        let mut command = Command::new(BROWSER_OPENER);
        command
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Not waited for: the opener may stay until the browser exits. The runtime reaps it.
        command.spawn().map(drop)
    }
}

/// Runs `pager` through the shell with `text` on its stdin and waits for it to exit. Like git, it
/// is a shell command, so `$PAGER` may carry options.
async fn run_pager(pager: &str, text: &str) -> io::Result<()> {
    let mut command = Command::new("sh");
    command.arg("-c").arg(pager).stdin(Stdio::piped());
    if std::env::var_os("LESS").is_none() {
        command.env("LESS", LESS_OPTIONS);
    }
    let mut child = command.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        // A pager the user quits before the end closes the pipe; that is not a failure.
        stdin.write_all(text.as_bytes()).await.ok();
    }
    let status = child.wait().await?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("`{pager}` exited with {status}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_background_the_tui_left_changed_is_put_right_once_when_the_terminal_is_left() {
        guard_restore(Some(b"put right"));
        let mut out = Vec::new();

        restore_background(&mut out).unwrap();
        restore_background(&mut out).unwrap();

        assert_eq!(out, b"put right");
    }

    #[tokio::test]
    async fn the_pager_is_a_shell_command_that_gets_the_text_on_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shown");
        let pager = format!("cat > '{}'", path.display());

        run_pager(&pager, "styled\ntext").await.unwrap();

        assert_eq!(std::fs::read_to_string(path).unwrap(), "styled\ntext");
    }

    #[tokio::test]
    async fn leaving_the_pager_before_the_end_is_not_a_failure() {
        let long = "line\n".repeat(1_000_000);

        run_pager("true", &long).await.unwrap();
    }

    #[tokio::test]
    async fn a_pager_that_fails_is_reported() {
        let error = run_pager("exit 3", "text").await.unwrap_err();

        assert!(
            error.to_string().contains("`exit 3` exited with"),
            "{error}"
        );
    }
}
