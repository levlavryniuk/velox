//! The interactive Front-end against a real Core, drawn into a virtual terminal.
//!
//! No pty: the keyboard is a scripted stream and the screen is the [`Emulator`], which is
//! exactly what the renderer writes to.

#![cfg(test)]

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use futures_util::stream::Stream;
use tokio::sync::mpsc;
use velox_test_fakes::PendingRequest;
use velox_test_fakes::{Emulator, Harness};
use velox_tui::{Options, Size, run_with};

/// The size of the test terminal.
const SIZE: Size = Size {
    width: 40,
    height: 8,
};

/// A keyboard that yields the keys a test sends it.
struct Keys {
    receiver: mpsc::UnboundedReceiver<Event>,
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

fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}

fn enter() -> Event {
    key(KeyCode::Enter, KeyModifiers::NONE)
}

fn ctrl_c() -> Event {
    key(KeyCode::Char('c'), KeyModifiers::CONTROL)
}

/// Runs the Front-end on the harness Core and the virtual `terminal`: `keys` are sent with a
/// pause after each so the TUI can process what it gets, and the provider's request is answered
/// by `respond`.
async fn driven(
    harness: &mut Harness,
    terminal: &Emulator,
    respond: fn(&PendingRequest),
    keys: Vec<(Event, u64)>,
) -> io::Result<()> {
    let options = Options {
        cwd: PathBuf::from("/work/project"),
        home: None,
        history: Vec::new(),
    };
    let (core, provider) = harness.parts();
    let (sender, receiver) = mpsc::unbounded_channel();
    let typing = async {
        for (event, pause) in keys {
            sender.send(event).unwrap();
            tokio::time::sleep(Duration::from_millis(pause)).await;
        }
    };
    // A scenario may submit nothing, so waiting for a request is bounded.
    let answering = async {
        if let Ok(Some(request)) =
            tokio::time::timeout(Duration::from_secs(5), provider.next_request()).await
        {
            respond(&request);
        }
    };
    let (result, (), ()) = tokio::join!(
        run_with(core, options, SIZE, Keys { receiver }, terminal.clone()),
        typing,
        answering,
    );
    result
}

/// Streams a short answer and ends the run.
fn answer_with_text(request: &PendingRequest) {
    request.text("Hi there");
    request.finish();
}

fn resize(width: u16, height: u16) -> Event {
    Event::Resize(width, height)
}

#[tokio::test]
async fn a_resize_while_streaming_leaves_the_scrollback_clean() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(24, 60);

    let keys = vec![
        (Event::Paste("hello".to_owned()), 50),
        (resize(60, 24), 50),
        (enter(), 0),
        (ctrl_c(), 400),
        (ctrl_c(), 50),
    ];
    driven(&mut harness, &terminal, answer_with_text, keys)
        .await
        .unwrap();

    // The answer ran across the resize; nothing it drew may have been pushed into scrollback,
    // and the answer is on screen once, not twice.
    assert_eq!(terminal.scrollback_text(), "", "{}", terminal.transcript());
    let transcript = terminal.transcript();
    assert_eq!(transcript.matches("Hi there").count(), 1, "{transcript}");
}

#[tokio::test]
async fn a_submitted_prompt_is_answered_and_committed_to_scrollback() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(SIZE.height, SIZE.width);

    let keys = vec![
        (Event::Paste("hello".to_owned()), 50),
        (enter(), 300),
        (ctrl_c(), 50),
        (ctrl_c(), 0),
    ];
    driven(&mut harness, &terminal, answer_with_text, keys)
        .await
        .unwrap();

    insta::assert_snapshot!(terminal.transcript());
    assert!(terminal.cursor_visible());
}

#[tokio::test]
async fn ctrl_c_once_clears_the_editor_and_the_next_enter_submits_nothing() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(SIZE.height, SIZE.width);

    let keys = vec![
        (Event::Paste("hello".to_owned()), 50),
        (ctrl_c(), 50),
        (enter(), 300),
        (ctrl_c(), 50),
        (ctrl_c(), 0),
    ];
    driven(&mut harness, &terminal, answer_with_text, keys)
        .await
        .unwrap();

    // The first Ctrl+C cleared the editor, so the Enter submitted nothing and no block was
    // committed: the screen holds nothing but the empty live area.
    assert_eq!(terminal.transcript(), "");
}

#[tokio::test]
async fn a_failed_run_is_reported_in_the_live_area() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(SIZE.height, SIZE.width);

    let keys = vec![
        (Event::Paste("hello".to_owned()), 50),
        (enter(), 300),
        (ctrl_c(), 50),
        (ctrl_c(), 0),
    ];
    driven(
        &mut harness,
        &terminal,
        |request| {
            request.fail(velox_protocol::ProviderError::new(
                velox_protocol::ProviderErrorKind::Other,
                "the roof is on fire",
            ));
        },
        keys,
    )
    .await
    .unwrap();

    let transcript = terminal.transcript().replace('\n', " ");
    assert!(transcript.contains("error:"), "{transcript}");
    assert!(transcript.contains("the roof is on fire"), "{transcript}");
}
