//! The TUI and the terminal's background: it asks for the colour, a theme family follows the
//! answer, and the theme's background is set and given back.
//!
//! The terminal's answer arrives as key events, as the key parser the TUI reads input with
//! reports it; these tests send it the same way. What the TUI writes is read off the emulator,
//! escape sequences and all.

#![cfg(test)]

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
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

/// What the terminal had been written when a program had it, and what it was handed to.
type Handoffs = Arc<Mutex<Vec<(&'static str, String)>>>;

/// A keyboard that yields what a test sends it, on a terminal that answers for as long as
/// `wait` says, or cannot be asked.
struct Keys {
    receiver: mpsc::UnboundedReceiver<Event>,
    wait: Option<Duration>,
    /// The screen, to see what had been written to it when the terminal was handed over.
    screen: Emulator,
    handoffs: Handoffs,
    /// What the TUI said puts the background right again, each time it said it.
    guarded: Arc<Mutex<Vec<Option<Vec<u8>>>>>,
}

impl Keys {
    fn new(receiver: mpsc::UnboundedReceiver<Event>, wait: Option<Duration>) -> Self {
        Self {
            receiver,
            wait,
            screen: Emulator::new(SIZE.height, SIZE.width),
            handoffs: Handoffs::default(),
            guarded: Arc::default(),
        }
    }

    fn handed(&self, to: &'static str) {
        let written = self.screen.written();
        self.handoffs.lock().unwrap().push((to, written));
    }
}

impl Terminal for Keys {
    async fn page(&mut self, _text: &str) -> io::Result<()> {
        self.handed("the pager");
        Ok(())
    }

    fn hand_off(&mut self) -> io::Result<()> {
        self.handed("another program");
        Ok(())
    }

    fn take_back(&mut self) -> io::Result<Size> {
        Ok(SIZE)
    }

    fn background_wait(&self) -> Option<Duration> {
        self.wait
    }

    fn guard_background(&mut self, restore: Option<&[u8]>) {
        self.guarded
            .lock()
            .unwrap()
            .push(restore.map(<[u8]>::to_vec));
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

/// What a session left on its terminal, and what was done with the terminal meanwhile.
struct Session {
    terminal: Emulator,
    handoffs: Handoffs,
    guarded: Arc<Mutex<Vec<Option<Vec<u8>>>>>,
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

    /// Everything written to the terminal.
    fn written(&self) -> String {
        self.terminal.written()
    }

    /// What had been written when the terminal was handed to something, as `(to, written)`.
    fn handoffs(&self) -> Vec<(&'static str, String)> {
        self.handoffs.lock().unwrap().clone()
    }
}

/// Starts a session in `theme` on a terminal that answers for as long as `wait` says, plays
/// `keys` and then says `go` and quits.
async fn session(theme: Theme, wait: Option<Duration>, keys: Vec<(Event, u64)>) -> Session {
    session_with(options(theme), wait, keys).await
}

/// [`session`] with `options`.
async fn session_with(
    options: Options,
    wait: Option<Duration>,
    mut keys: Vec<(Event, u64)>,
) -> Session {
    let mut harness = Harness::new().await;
    keys.extend(typed("go"));
    keys.push(key(KeyCode::Enter, KeyModifiers::NONE));
    keys.push((Event::FocusGained, 300));
    keys.push(key(KeyCode::Char('c'), KeyModifiers::CONTROL));
    keys.push(key(KeyCode::Char('c'), KeyModifiers::CONTROL));
    let (core, provider) = harness.parts();
    let (sender, receiver) = mpsc::unbounded_channel();
    let keyboard = Keys::new(receiver, wait);
    let terminal = keyboard.screen.clone();
    let handoffs = Arc::clone(&keyboard.handoffs);
    let guarded = Arc::clone(&keyboard.guarded);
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
        run_with(core, options, SIZE, keyboard, terminal.clone()),
        typing,
        model(provider),
    );
    result.unwrap();
    Session {
        terminal,
        handoffs,
        guarded,
    }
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
        Keys::new(receiver, WAIT),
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

/// A terminal background that is nothing a theme has.
const ORIGINAL: &str = "1234/5678/9abc";

/// What sets the terminal's background to the colour `rgb:` says.
fn set(colour: &str) -> String {
    format!("\x1b]11;rgb:{colour}\x1b\\")
}

/// Puts the background back to the terminal's own default.
const RESET: &str = "\x1b]111\x1b\\";

/// The last control sequence in `written` that sets, or resets, the background.
fn last_background_sequence(written: &str) -> String {
    let (at, _) = written
        .rmatch_indices("\x1b]11")
        .next()
        .expect("the background was never touched or asked about");
    let (sequence, _) = written
        .get(at..)
        .and_then(|rest| rest.split_once("\x1b\\"))
        .expect("an unfinished control sequence");
    format!("{sequence}\x1b\\")
}

/// How often `written` has a sequence that sets or resets the background.
fn background_changes(written: &str) -> usize {
    written.matches("\x1b]11;rgb:").count() + written.matches(RESET).count()
}

const MOCHA_BACKGROUND: &str = "1e1e/1e1e/2e2e";
const LATTE_BACKGROUND: &str = "efef/f1f1/f5f5";
const WHITE: &str = "ffff/ffff/ffff";

#[tokio::test]
async fn the_themes_background_is_set_before_anything_is_drawn_and_the_original_is_back_at_exit() {
    let session = session(theme(""), WAIT, answer(ORIGINAL, 0)).await;

    let written = session.written();
    let set_at = written.find(&set(MOCHA_BACKGROUND)).expect("it is set");
    assert!(written.find(QUERY).unwrap() < set_at, "after asking");
    assert!(
        set_at < written.find('>').unwrap(),
        "before the first prompt"
    );
    assert_eq!(last_background_sequence(&written), set(ORIGINAL));
    assert_eq!(
        background_changes(&written),
        2,
        "once to the theme, once back"
    );
}

#[tokio::test]
async fn a_terminal_that_did_not_say_its_background_is_reset_to_its_default_at_exit() {
    let session = session(theme(""), Some(Duration::from_millis(50)), Vec::new()).await;

    let written = session.written();
    assert!(written.contains(&set(MOCHA_BACKGROUND)));
    assert_eq!(last_background_sequence(&written), RESET);
}

#[tokio::test]
async fn a_theme_without_a_background_never_touches_it() {
    for transparent in [
        "[colors]\nbackground = \"default\"",
        "[colors]\nbackground = \"bright_black\"",
        "[colors]\nbackground = 236",
    ] {
        let session = session(theme(transparent), WAIT, answer(ORIGINAL, 0)).await;

        let written = session.written();
        assert_eq!(
            background_changes(&written),
            0,
            "{transparent}: {written:?}"
        );
    }
}

#[tokio::test]
async fn a_terminal_that_cannot_be_asked_has_its_background_left_alone() {
    let session = session(theme(""), None, Vec::new()).await;

    assert_eq!(background_changes(&session.written()), 0);
    assert!(session.guarded.lock().unwrap().iter().all(Option::is_none));
}

#[tokio::test]
async fn the_terminal_is_told_how_to_put_the_background_right_while_it_is_changed() {
    let session = session(theme(""), WAIT, answer(ORIGINAL, 0)).await;

    let guarded = session.guarded.lock().unwrap().clone();
    assert_eq!(
        guarded.first(),
        Some(&Some(set(ORIGINAL).into_bytes())),
        "from the moment it is set"
    );
    assert_eq!(
        guarded.last(),
        Some(&None),
        "and no longer once it is given back"
    );
}

#[tokio::test]
async fn the_original_background_is_back_before_a_pager_has_the_terminal_and_asked_for_again_after()
{
    let mut keys = answer(ORIGINAL, 0);
    keys.extend(typed("/keymap"));
    keys.push(key(KeyCode::Enter, KeyModifiers::NONE));
    keys.push((Event::FocusGained, 100));
    // The background changed while the pager had the terminal, and the family follows it.
    keys.extend(answer(WHITE, 100));

    let session = session(theme("extends = \"catppuccin\""), WAIT, keys).await;

    let handoffs = session.handoffs();
    let [("the pager", before)] = handoffs.as_slice() else {
        panic!("the pager was not used once: {handoffs:?}");
    };
    assert_eq!(last_background_sequence(before), set(ORIGINAL));
    let written = session.written();
    assert_eq!(written.matches(QUERY).count(), 2, "asked again on return");
    assert!(
        written.contains(&set(LATTE_BACKGROUND)),
        "the light variant's background is set: {written:?}"
    );
    assert_eq!(
        last_background_sequence(&written),
        set(WHITE),
        "and what is given back at exit is what the terminal showed on return"
    );
}

#[tokio::test]
async fn the_original_background_is_back_before_the_editor_has_the_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let editor = dir.path().join("editor");
    std::fs::write(&editor, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o755)).unwrap();
    let options = Options {
        cwd: dir.path().to_owned(),
        editor: EditorEnv {
            visual: Some(format!("'{}'", editor.display())),
            editor: None,
        },
        ..options(theme(""))
    };
    let mut keys = answer(ORIGINAL, 0);
    keys.push(key(KeyCode::Char('e'), KeyModifiers::CONTROL));
    keys.push((Event::FocusGained, 3_000));

    let session = session_with(options, WAIT, keys).await;

    let handoffs = session.handoffs();
    let [("another program", before)] = handoffs.as_slice() else {
        panic!("the editor was not run once: {handoffs:?}");
    };
    assert_eq!(last_background_sequence(before), set(ORIGINAL));
    let written = session.written();
    assert_eq!(written.matches(QUERY).count(), 2, "asked again on return");
    assert!(
        written.matches(&set(MOCHA_BACKGROUND)).count() == 2,
        "set again after: {written:?}"
    );
}
