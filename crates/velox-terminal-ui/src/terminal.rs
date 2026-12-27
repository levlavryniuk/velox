//! The real terminal: raw mode, the alternate screen, the keyboard and the mouse, the pager and
//! the browser.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, Event as Input, EventStream,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use crossterm::{cursor, execute};
use futures_util::{FutureExt, Stream, StreamExt};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::signal::unix::{Signal as UnixSignal, SignalKind, signal};

use crate::geometry::Size;
use crate::tui::{Signal, Terminal};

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

/// Asks the terminal its name and version (XTVERSION), then for its primary device attributes,
/// which every terminal answers: that answer ends the wait in one that ignores the first.
const VERSION_QUERY: &[u8] = b"\x1b[>0q\x1b[c";

/// How long to wait for [`VERSION_QUERY`]'s answers, in full only when a terminal gives none.
const VERSION_WAIT: Duration = Duration::from_millis(500);

/// What `less` should do when `$LESS` says nothing: pass ANSI styling through.
const LESS_OPTIONS: &str = "R";

/// Asks for xterm's modifyOtherKeys at level 1: keys that otherwise send the same bytes, such as
/// Shift+Enter and Enter, are reported apart.
const MODIFY_OTHER_KEYS: &[u8] = b"\x1b[>4;1m";

/// Turns modifyOtherKeys off again.
const NO_MODIFY_OTHER_KEYS: &[u8] = b"\x1b[>4;0m";

/// Moves to the alternate screen, which a program has to itself and which leaves the shell's
/// screen as it was, and has the mouse reported: buttons and drags, as SGR sequences. Motion
/// without a button is not asked for, which multiplexers are slow to pass on. Focus is reported
/// too, since a terminal that had something else on show may have dropped the images it was
/// sent.
const ENTER_FULLSCREEN: &[u8] = b"\x1b[?1049h\x1b[?1000h\x1b[?1002h\x1b[?1006h\x1b[?1004h";

/// Undoes [`ENTER_FULLSCREEN`].
const LEAVE_FULLSCREEN: &[u8] = b"\x1b[?1004l\x1b[?1006l\x1b[?1002l\x1b[?1000l\x1b[?1049l";

/// Whether the terminal is on the alternate screen, so that leaving it once is all it takes:
/// leaving the alternate screen twice would put the cursor back where it was when it was
/// entered.
static FULLSCREEN: AtomicBool = AtomicBool::new(false);

/// What puts the terminal's background right again, while the TUI has changed it. It is written
/// when the terminal is left, which is how a crash gives the background back: the TUI is not
/// there to do it.
static BACKGROUND_RESTORE: Mutex<Option<Vec<u8>>> = Mutex::new(None);

/// What the terminal on stdin and stdout calls itself, such as `foot(1.28.0)`; `None` when it
/// does not say. To be asked before anything else reads stdin.
#[must_use]
pub fn terminal_version() -> Option<String> {
    // A file of its own, as `Stdin` buffers: what it had read ahead would not be polled for.
    let input = File::from(io::stdin().as_fd().try_clone_to_owned().ok()?);
    enable_raw_mode().ok()?;
    let version = ask_version(input, io::stdout(), VERSION_WAIT);
    disable_raw_mode().ok();
    version.ok().flatten()
}

fn ask_version(
    mut input: impl Read + AsFd,
    mut output: impl Write,
    wait: Duration,
) -> io::Result<Option<String>> {
    output.write_all(VERSION_QUERY)?;
    output.flush()?;
    let deadline = Instant::now() + wait;
    let mut answer = Vec::new();
    let mut chunk = [0; 256];
    while !has_device_attributes(&answer) {
        let left = deadline.saturating_duration_since(Instant::now());
        let timeout = PollTimeout::try_from(left).unwrap_or(PollTimeout::MAX);
        let mut polled = [PollFd::new(input.as_fd(), PollFlags::POLLIN)];
        if poll(&mut polled, timeout)? == 0 {
            break;
        }
        let read = input.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        answer.extend_from_slice(chunk.get(..read).unwrap_or_default());
    }
    let answer = String::from_utf8_lossy(&answer);
    Ok(answer
        .split_once("\x1bP>|")
        .and_then(|(_, rest)| rest.split_once("\x1b\\"))
        .map(|(version, _)| version.to_owned()))
}

/// Whether `answer` holds the whole of `ESC [ ? … c`.
fn has_device_attributes(answer: &[u8]) -> bool {
    answer
        .windows(3)
        .position(|start| start == b"\x1b[?")
        .is_some_and(|at| answer.iter().skip(at).any(|&byte| byte == b'c'))
}

/// The terminal in the mode the TUI needs, until dropped.
pub(crate) struct RawMode;

impl RawMode {
    /// Raw mode on the screen the shell is on.
    pub(crate) fn enter() -> io::Result<Self> {
        leave_on_panic();
        enter(false)?;
        Ok(Self)
    }

    /// Raw mode on the alternate screen, with the mouse reported.
    pub(crate) fn enter_fullscreen() -> io::Result<Self> {
        leave_on_panic();
        enter(true)?;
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

fn enter(fullscreen: bool) -> io::Result<()> {
    enable_raw_mode()?;
    let mut out = io::stdout();
    if fullscreen {
        // Before it is written: a failed write may have got part of it through, and what is
        // left is then to be undone all the same.
        FULLSCREEN.store(true, Ordering::SeqCst);
        out.write_all(ENTER_FULLSCREEN)?;
    }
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

/// Leaves the alternate screen, if the terminal is on it.
fn leave_fullscreen(out: &mut impl Write) -> io::Result<()> {
    if FULLSCREEN.swap(false, Ordering::SeqCst) {
        out.write_all(LEAVE_FULLSCREEN)
    } else {
        Ok(())
    }
}

/// Gives the terminal back to the shell's mode. Every step is tried, whatever the ones before
/// it did; the first failure is the one returned.
fn leave() -> io::Result<()> {
    let mut out = io::stdout();
    // A terminal without the Kitty keyboard protocol ignores the pop. The keyboard's flags are
    // kept per screen, so they are popped before the alternate screen is left.
    [
        restore_background(&mut out),
        execute!(out, PopKeyboardEnhancementFlags),
        out.write_all(NO_MODIFY_OTHER_KEYS),
        execute!(out, DisableBracketedPaste),
        leave_fullscreen(&mut out),
        execute!(out, cursor::Show),
        disable_raw_mode(),
    ]
    .into_iter()
    .collect()
}

/// The signals the TUI answers itself, which for as long as they are listened to no longer do
/// what they do to any other process: stopping it, or ending it without a word.
///
/// Listening is tokio's, so the handlers do nothing but note that a signal came; everything that
/// has to be done about it, which includes writing to the terminal, is done by the TUI after.
struct Signals {
    /// The terminal's `SIGTSTP`: stop.
    stop: UnixSignal,
    /// `SIGCONT`: the process was continued.
    resume: UnixSignal,
    /// `SIGTERM` and `SIGHUP`: end.
    terminate: [UnixSignal; 2],
    /// `SIGINT`: end. It is a signal, not a key, only when it comes from outside the terminal:
    /// raw mode makes Ctrl+C a key. While another program has the terminal it is that
    /// program's: Ctrl+C reaches every process of the foreground job.
    interrupt: UnixSignal,
}

impl Signals {
    fn listen() -> io::Result<Self> {
        Ok(Self {
            stop: signal(SignalKind::from_raw(nix::libc::SIGTSTP))?,
            resume: signal(SignalKind::from_raw(nix::libc::SIGCONT))?,
            terminate: [
                signal(SignalKind::terminate())?,
                signal(SignalKind::hangup())?,
            ],
            interrupt: signal(SignalKind::interrupt())?,
        })
    }

    /// Whether the process was continued or is asked to end.
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Signal> {
        if self.resume.poll_recv(cx).is_ready() {
            return Poll::Ready(Signal::Continue);
        }
        let ended = self
            .terminate
            .iter_mut()
            .chain([&mut self.interrupt])
            .any(|signal| signal.poll_recv(cx).is_ready());
        if ended {
            Poll::Ready(Signal::Terminate)
        } else {
            Poll::Pending
        }
    }

    /// Forgets the interrupts that came while another program had the terminal.
    fn forget_interrupts(&mut self) {
        while self.interrupt.recv().now_or_never().is_some() {}
    }

    /// Stops the process until it is continued. The `SIGCONT` that continues it is not news
    /// afterwards: it is what the TUI has been waiting for.
    async fn stop(&mut self) -> io::Result<()> {
        nix::sys::signal::raise(nix::sys::signal::Signal::SIGSTOP).map_err(io::Error::from)?;
        self.resume.recv().await;
        Ok(())
    }
}

/// The process's terminal: keys from stdin, and a pager run through the shell.
pub struct StdTerminal {
    /// Whether it is taken back onto the alternate screen when another program is done with it.
    fullscreen: bool,
    /// `None` while another program has the terminal: a reader of stdin would take keys meant
    /// for it.
    events: Option<EventStream>,
    pager: String,
    /// What the process is told besides keys, when the terminal answers it.
    signals: Option<Signals>,
}

impl StdTerminal {
    /// The terminal, with the pager `$PAGER` names, whose process is left to the default of every
    /// signal.
    pub(crate) fn new() -> Self {
        let pager = std::env::var("PAGER")
            .ok()
            .filter(|pager| !pager.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_PAGER.to_owned());
        Self {
            fullscreen: false,
            events: Some(EventStream::new()),
            pager,
            signals: None,
        }
    }

    /// The terminal as [`new`](Self::new) for the TUI, which lives on the alternate screen and
    /// answers the signals that stop, continue and end the process, so that the terminal is given
    /// back before it does.
    ///
    /// # Errors
    ///
    /// Fails when the signals cannot be listened to.
    pub(crate) fn for_tui() -> io::Result<Self> {
        Ok(Self {
            fullscreen: true,
            signals: Some(Signals::listen()?),
            ..Self::new()
        })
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
        let shown = paged(&self.pager, text, self.signals.as_mut()).await;
        let back = self.take_back();
        shown.and(back.map(drop))
    }

    fn hand_off(&mut self) -> io::Result<()> {
        self.events = None;
        leave()
    }

    fn take_back(&mut self) -> io::Result<Size> {
        if let Some(signals) = self.signals.as_mut() {
            signals.forget_interrupts();
        }
        enter(self.fullscreen)?;
        self.events = Some(EventStream::new());
        let (width, height) = crossterm::terminal::size()?;
        Ok(Size { width, height })
    }

    fn release(&mut self) -> io::Result<()> {
        self.events = None;
        leave()
    }

    fn background_wait(&self) -> Option<Duration> {
        Some(BACKGROUND_WAIT)
    }

    fn poll_stop(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        match self.signals.as_mut() {
            Some(signals) => signals.stop.poll_recv(cx).map(drop),
            None => Poll::Pending,
        }
    }

    async fn stop(&mut self) -> io::Result<()> {
        match self.signals.as_mut() {
            Some(signals) => signals.stop().await,
            None => Ok(()),
        }
    }

    fn poll_signal(&mut self, cx: &mut Context<'_>) -> Poll<Signal> {
        match self.signals.as_mut() {
            Some(signals) => signals.poll(cx),
            None => Poll::Pending,
        }
    }

    fn guard_background(&mut self, restore: Option<&[u8]>) {
        guard_restore(restore);
    }

    fn cell_pixels(&self) -> Option<(u16, u16)> {
        let size = crossterm::terminal::window_size().ok()?;
        let width = size.width.checked_div(size.columns)?;
        let height = size.height.checked_div(size.rows)?;
        (width > 0 && height > 0).then_some((width, height))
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

/// Runs the pager as [`run_pager`] does, and stops this process whenever it is asked to, as the
/// pager stops with it: they are in the one foreground job, and the shell has to see it stopped.
async fn paged(pager: &str, text: &str, mut signals: Option<&mut Signals>) -> io::Result<()> {
    let mut running = std::pin::pin!(run_pager(pager, text));
    loop {
        let stop = std::future::poll_fn(|cx| match signals.as_deref_mut() {
            Some(signals) => signals.stop.poll_recv(cx).map(drop),
            None => Poll::Pending,
        });
        tokio::select! {
            shown = &mut running => return shown,
            () = stop => {
                if let Some(signals) = signals.as_deref_mut() {
                    signals.stop().await?;
                }
            }
        }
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

    /// Polls `signals` once.
    async fn told(signals: &mut Signals) -> Poll<Signal> {
        std::future::poll_fn(|cx| Poll::Ready(signals.poll(cx))).await
    }

    #[tokio::test]
    async fn an_interrupt_is_an_end_unless_another_program_had_the_terminal_when_it_came() {
        let mut signals = Signals::listen().unwrap();
        let interrupt = nix::sys::signal::Signal::SIGINT;

        nix::sys::signal::raise(interrupt).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(told(&mut signals).await, Poll::Ready(Signal::Terminate));

        nix::sys::signal::raise(interrupt).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        signals.forget_interrupts();
        assert_eq!(told(&mut signals).await, Poll::Pending);
    }

    /// What `ask_version` makes of a terminal that answers `reply`.
    fn version_of(reply: &str) -> Option<String> {
        let (input, mut terminal) = std::os::unix::net::UnixStream::pair().unwrap();
        terminal.write_all(reply.as_bytes()).unwrap();
        ask_version(input, Vec::new(), Duration::from_millis(50)).unwrap()
    }

    #[test]
    fn a_terminal_says_its_name_or_only_its_attributes_or_nothing() {
        assert_eq!(
            version_of("\x1bP>|foot(1.28.0)\x1b\\\x1b[?62;4;22c"),
            Some("foot(1.28.0)".to_owned())
        );
        assert_eq!(version_of("\x1b[?62;22c"), None);
        assert_eq!(version_of(""), None);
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
