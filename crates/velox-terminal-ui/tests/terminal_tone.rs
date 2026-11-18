//! The TUI asks the terminal for its background colour, and a theme family follows the answer.
//!
//! The terminal's answer arrives as key events, as the key parser the TUI reads input with
//! reports it; these tests send it the same way.

#![cfg(test)]

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use futures_util::stream::Stream;
use tokio::sync::mpsc;
use velox_terminal_ui::{
    EditorEnv, Keymap, Options, Size, Terminal, Theme, pick_session_with, run_with,
};
use velox_test_fakes::{Emulator, FakeProviderHandle, Harness, Paint, collect};

const SIZE: Size = Size {
    width: 40,
    height: 40,
};

/// The control sequence that asks a terminal for its background.
const QUERY: &str = "\x1b]11;?\x1b\\";

/// A keyboard that yields what a test sends it, on a terminal that answers for as long as
/// `wait` says, or cannot be asked.
struct Keys {
    receiver: mpsc::UnboundedReceiver<Event>,
    wait: Option<Duration>,
}

impl Terminal for Keys {
    async fn page(&mut self, _text: &str) -> io::Result<()> {
        Ok(())
    }

    fn hand_off(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn take_back(&mut self) -> io::Result<Size> {
        Ok(SIZE)
    }

    fn background_wait(&self) -> Option<Duration> {
        self.wait
    }

    fn open(&mut self, _url: &str) -> io::Result<()> {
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

fn typed(text: &str) -> Vec<(Event, u64)> {
    text.chars()
        .map(|typed| {
            let modifiers = if typed.is_uppercase() {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            };
            (
                Event::Key(KeyEvent::new(KeyCode::Char(typed), modifiers)),
                0,
            )
        })
        .collect()
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> (Event, u64) {
    (Event::Key(KeyEvent::new(code, modifiers)), 0)
}

/// The keys a terminal's answer to the query arrives as, whose background is `colour`, with
/// `pause` after the last.
fn answer(colour: &str, pause: u64) -> Vec<(Event, u64)> {
    let mut keys = vec![key(KeyCode::Char(']'), KeyModifiers::ALT)];
    keys.extend(typed(&format!("11;rgb:{colour}")));
    keys.push(key(KeyCode::Char('\\'), KeyModifiers::ALT));
    if let Some((_, after)) = keys.last_mut() {
        *after = pause;
    }
    keys
}

const LIGHT: &str = "efef/f1f1/f5f5";
const DARK: &str = "1e1e/1e1e/2e2e";

/// The theme `source` is, on a terminal that declares true colour.
fn theme(source: &str) -> Theme {
    Theme::parse(source, Path::new("theme.toml"), Some("truecolor")).unwrap()
}

fn options(theme: Theme) -> Options {
    Options {
        cwd: PathBuf::from("/work/project"),
        home: None,
        history: Vec::new(),
        displays: HashMap::new(),
        config_path: None,
        presets: Vec::new(),
        keymap: Keymap::default(),
        keybinds_path: None,
        theme,
        editor: EditorEnv::default(),
    }
}

/// What a session left on its terminal.
struct Session {
    terminal: Emulator,
}

impl Session {
    /// The colour the user's message was drawn in: the theme's prompt colour.
    fn prompt_colour(&self) -> Paint {
        let (row, column) = self
            .terminal
            .find("> g")
            .unwrap_or_else(|| panic!("no message on the screen:\n{}", self.terminal.transcript()));
        self.terminal.colours(row, column).unwrap().0
    }
}

/// Starts a session in `theme` on a terminal that answers for as long as `wait` says, plays
/// `keys` and then says `go` and quits.
async fn session(theme: Theme, wait: Option<Duration>, mut keys: Vec<(Event, u64)>) -> Session {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    keys.extend(typed("go"));
    keys.push(key(KeyCode::Enter, KeyModifiers::NONE));
    keys.push((Event::FocusGained, 300));
    keys.push(key(KeyCode::Char('c'), KeyModifiers::CONTROL));
    keys.push(key(KeyCode::Char('c'), KeyModifiers::CONTROL));
    let (core, provider) = harness.parts();
    let (sender, receiver) = mpsc::unbounded_channel();
    let typing = async {
        for (event, pause) in keys {
            sender.send(event).unwrap();
            tokio::time::sleep(Duration::from_millis(pause)).await;
        }
    };
    let model = async |provider: &mut FakeProviderHandle| {
        if let Ok(Some(request)) =
            tokio::time::timeout(Duration::from_secs(5), provider.next_request()).await
        {
            request.text("ok");
            request.finish();
        }
    };
    let (result, (), ()) = tokio::join!(
        run_with(
            core,
            options(theme),
            SIZE,
            Keys { receiver, wait },
            terminal.clone()
        ),
        typing,
        model(provider),
    );
    result.unwrap();
    Session { terminal }
}

fn rgb(red: u8, green: u8, blue: u8) -> Paint {
    Paint::Rgb(red, green, blue)
}

const LATTE_ACCENT: Paint = Paint::Rgb(0x88, 0x39, 0xef);
const MOCHA_ACCENT: Paint = Paint::Rgb(0xcb, 0xa6, 0xf7);

const WAIT: Option<Duration> = Some(Duration::from_millis(400));

#[tokio::test]
async fn a_family_takes_its_light_variant_on_a_light_terminal() {
    let family = theme("extends = \"catppuccin\"");

    let light = session(family.clone(), WAIT, answer(LIGHT, 0)).await;
    let dark = session(family, WAIT, answer(DARK, 0)).await;

    assert_eq!(light.prompt_colour(), LATTE_ACCENT);
    assert_eq!(dark.prompt_colour(), MOCHA_ACCENT);
}

#[tokio::test]
async fn a_pinned_variant_is_the_same_on_any_terminal() {
    let pinned = theme("extends = \"catppuccin-mocha\"");

    let session = session(pinned, WAIT, answer(LIGHT, 0)).await;

    assert_eq!(session.prompt_colour(), MOCHA_ACCENT);
}

#[tokio::test]
async fn overrides_apply_to_the_variant_the_terminal_chose() {
    let family = theme("extends = \"catppuccin\"\n[colors]\nprompt = \"#010203\"");

    let session = session(family, WAIT, answer(LIGHT, 0)).await;

    assert_eq!(session.prompt_colour(), rgb(1, 2, 3));
}

#[tokio::test]
async fn a_terminal_that_does_not_answer_is_taken_for_a_dark_one() {
    let family = theme("extends = \"catppuccin\"");
    let wait = Some(Duration::from_millis(50));

    let session = session(family, wait, Vec::new()).await;

    assert_eq!(session.prompt_colour(), MOCHA_ACCENT);
}

#[tokio::test]
async fn an_answer_that_cannot_be_read_is_taken_for_a_dark_terminal_too() {
    let mut garbled = vec![key(KeyCode::Char(']'), KeyModifiers::ALT)];
    garbled.extend(typed("11;rgb:what"));
    garbled.push(key(KeyCode::Char('\\'), KeyModifiers::ALT));

    let session = session(theme("extends = \"catppuccin\""), WAIT, garbled).await;

    assert_eq!(session.prompt_colour(), MOCHA_ACCENT);
}

#[tokio::test]
async fn a_terminal_that_cannot_be_asked_is_not_sent_the_question() {
    let session = session(theme("extends = \"catppuccin\""), None, Vec::new()).await;

    assert!(!session.terminal.written().contains(QUERY));
    assert_eq!(session.prompt_colour(), MOCHA_ACCENT);
}

#[tokio::test]
async fn a_terminal_that_can_be_asked_is_asked_once() {
    let session = session(theme(""), WAIT, answer(DARK, 0)).await;

    assert_eq!(session.terminal.written().matches(QUERY).count(), 1);
}

#[tokio::test]
async fn an_answer_after_the_wait_is_not_typed_into_the_draft() {
    let late = [vec![(Event::FocusGained, 150)], answer(LIGHT, 100)].concat();

    let session = session(
        theme("extends = \"catppuccin\""),
        Some(Duration::from_millis(50)),
        late,
    )
    .await;

    let shown = session.terminal.transcript();
    assert!(shown.contains("> go"), "{shown}");
    assert!(!shown.contains("rgb"), "{shown}");
    assert_eq!(
        session.prompt_colour(),
        MOCHA_ACCENT,
        "the theme was settled when the wait ran out"
    );
}

#[tokio::test]
async fn what_the_user_types_while_the_answer_is_awaited_is_not_lost() {
    let mut keys = typed("g");
    keys.push((Event::FocusGained, 80));
    keys.extend(answer(LIGHT, 20));

    let session = session(theme("extends = \"catppuccin\""), WAIT, keys).await;

    assert_eq!(session.prompt_colour(), LATTE_ACCENT);
    let shown = session.terminal.transcript();
    assert!(
        shown.contains("> ggo"),
        "the `g` typed first and the `go` after it: {shown}"
    );
}

#[tokio::test]
async fn the_session_picker_follows_the_terminal_too() {
    let mut harness = Harness::new().await;
    let events = harness.submit("first question").unwrap();
    let request = harness.provider.next_request().await.unwrap();
    request.text("first answer");
    request.finish();
    collect(events).await;
    harness.core().new_session().await.unwrap();
    let sessions = harness
        .session_store()
        .list_sessions(Path::new("/work/project"))
        .unwrap();
    let (sender, receiver) = mpsc::unbounded_channel();
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let seen = std::cell::RefCell::new(None);
    let keymap = Keymap::default();

    let picking = pick_session_with(
        &sessions,
        SIZE,
        Keys {
            receiver,
            wait: WAIT,
        },
        terminal.clone(),
        &keymap,
        theme("extends = \"catppuccin\""),
    );
    let typing = async {
        for (event, _) in answer(LIGHT, 0) {
            sender.send(event).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (row, column) = terminal.find(">").expect("the picker's filter prompt");
        *seen.borrow_mut() = terminal
            .colours(row, column)
            .map(|(foreground, _)| foreground);
        sender
            .send(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
            .unwrap();
    };
    let (picked, ()) = tokio::join!(picking, typing);

    assert_eq!(picked.unwrap(), None);
    assert_eq!(*seen.borrow(), Some(LATTE_ACCENT));
}
