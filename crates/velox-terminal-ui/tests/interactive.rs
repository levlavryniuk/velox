//! The interactive Front-end against a real Core, drawn into a virtual terminal.
//!
//! No pty: the keyboard is a scripted stream and the screen is the [`Emulator`], which is
//! exactly what the renderer writes to.

#![cfg(test)]

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use futures_util::stream::Stream;
use serde_json::json;
use tokio::sync::mpsc;
use velox_terminal_ui::{
    EditorEnv, GraphicsSupport, Herdr, Keymap, Multiplexer, Options, PaneState, Size,
    SystemClipboard, Terminal, Theme, run_with,
};
use velox_test_fakes::{Emulator, FakeProviderHandle, Harness, Paint, PendingRequest};

/// The size of the test terminal.
const SIZE: Size = Size {
    width: 40,
    height: 8,
};

/// A keyboard that yields the keys a test sends it, and a pager that keeps what it is shown.
struct Keys {
    receiver: mpsc::UnboundedReceiver<Event>,
    paged: Arc<Mutex<Vec<String>>>,
    /// The screen of this terminal, which leaves the alternate screen when another program has
    /// it and returns to it after, as the real one does.
    screen: Emulator,
}

impl Terminal for Keys {
    fn page(&mut self, text: &str) -> impl Future<Output = io::Result<()>> {
        self.paged.lock().unwrap().push(text.to_owned());
        std::future::ready(Ok(()))
    }

    fn hand_off(&mut self) -> io::Result<()> {
        self.screen.feed("\x1b[?1049l");
        Ok(())
    }

    fn release(&mut self) -> io::Result<()> {
        self.screen.feed("\x1b[?1049l");
        Ok(())
    }

    fn take_back(&mut self) -> io::Result<Size> {
        self.screen.feed("\x1b[?1049h");
        Ok(SIZE)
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

fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}

fn enter() -> Event {
    key(KeyCode::Enter, KeyModifiers::NONE)
}

fn ctrl_c() -> Event {
    key(KeyCode::Char('c'), KeyModifiers::CONTROL)
}

/// What a run of the Front-end left behind besides the screen.
struct Outcome {
    result: io::Result<()>,
    /// What the pager was shown, one entry per time it opened.
    paged: Vec<String>,
}

/// Runs the Front-end on the harness Core and the virtual `terminal` of `size`: `keys` are sent
/// with a pause after each so the TUI can process what it gets, while `script` plays the model.
async fn drive(
    harness: &mut Harness,
    terminal: &Emulator,
    size: Size,
    keys: Vec<(Event, u64)>,
    script: impl AsyncFnOnce(&mut FakeProviderHandle),
) -> Outcome {
    drive_from(harness, terminal, size, options(), keys, script).await
}

/// The theme `theme.toml` would give with `colors` as its `[colors]` table, on a terminal that
/// declares true colour.
fn themed(colors: &str) -> Theme {
    let source = format!("[colors]\n{colors}");
    Theme::parse(&source, Path::new("theme.toml"), Some("truecolor")).unwrap()
}

/// The options of a session that has not begun.
fn options() -> Options {
    Options {
        cwd: PathBuf::from("/work/project"),
        home: None,
        history: Vec::new(),
        displays: HashMap::new(),
        config_path: None,
        presets: Vec::new(),
        keymap: Keymap::default(),
        keybinds_path: None,
        theme: themed(""),
        theme_path: None,
        editor: EditorEnv::default(),
        clipboard: Arc::new(SystemClipboard),
        graphics: GraphicsSupport::None,
        multiplexer: None,
    }
}

/// Like [`drive`], with the TUI starting from `options`.
async fn drive_from(
    harness: &mut Harness,
    terminal: &Emulator,
    size: Size,
    options: Options,
    keys: Vec<(Event, u64)>,
    script: impl AsyncFnOnce(&mut FakeProviderHandle),
) -> Outcome {
    let (core, provider) = harness.parts();
    let (sender, receiver) = mpsc::unbounded_channel();
    let paged = Arc::new(Mutex::new(Vec::new()));
    terminal.feed("\x1b[?1049h");
    let keyboard = Keys {
        receiver,
        paged: Arc::clone(&paged),
        screen: terminal.clone(),
    };
    let typing = async {
        for (event, pause) in keys {
            sender.send(event).unwrap();
            tokio::time::sleep(Duration::from_millis(pause)).await;
        }
    };
    let playing = script(provider);
    let (result, (), ()) = tokio::join!(
        run_with(core, options, size, keyboard, terminal.clone()),
        typing,
        playing,
    );
    let paged = paged.lock().unwrap().clone();
    Outcome { result, paged }
}

/// Like [`drive`] on the default terminal, with a model that answers the first request with
/// `respond`. A scenario may submit nothing, so waiting for the request is bounded.
async fn driven(
    harness: &mut Harness,
    terminal: &Emulator,
    respond: fn(&PendingRequest),
    keys: Vec<(Event, u64)>,
) -> io::Result<()> {
    let answering = async |provider: &mut FakeProviderHandle| {
        if let Ok(Some(request)) =
            tokio::time::timeout(Duration::from_secs(5), provider.next_request()).await
        {
            respond(&request);
        }
    };
    drive(harness, terminal, SIZE, keys, answering).await.result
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
async fn a_resize_while_streaming_shows_the_answer_once() {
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

    // The answer ran across the resize, and it is in the shell once when velox is gone, not twice.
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
    // committed: the screen holds nothing but the empty dock.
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

/// A terminal tall enough for several tool cards.
const TALL: Size = Size {
    width: 40,
    height: 40,
};

fn ctrl_o() -> Event {
    key(KeyCode::Char('o'), KeyModifiers::CONTROL)
}

/// `text` with the spinner's frames, which depend on timing, all written as `*`.
fn calm(text: &str) -> String {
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

/// Types `prompt` and submits it.
fn submit(prompt: &str) -> Vec<(Event, u64)> {
    vec![(Event::Paste(prompt.to_owned()), 50), (enter(), 0)]
}

/// Answers the next request with `calls`, tool calls of `(id, tool, args)`.
async fn call_tools(provider: &mut FakeProviderHandle, calls: &[(&str, &str, serde_json::Value)]) {
    let request = provider.next_request().await.unwrap();
    for (id, tool, args) in calls {
        request.tool_call(id, tool, args.clone());
    }
    request.finish_tool_use();
}

/// Answers the next request with `text` and stops.
async fn say(provider: &mut FakeProviderHandle, text: &str) {
    let request = provider.next_request().await.unwrap();
    request.text(text);
    request.finish();
}

fn quit() -> Vec<(Event, u64)> {
    vec![(ctrl_c(), 50), (ctrl_c(), 0)]
}

#[tokio::test]
async fn parallel_cards_wait_for_the_ones_before_them_and_commit_in_call_order() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(TALL.height, TALL.width);
    let midway = std::cell::RefCell::new(String::new());
    let mut keys = submit("go");
    keys.push((Event::FocusGained, 1500));
    keys.extend(quit());

    let script = async |provider: &mut FakeProviderHandle| {
        call_tools(
            provider,
            &[
                ("a", "slow", json!({ "label": "a", "ms": 800 })),
                ("b", "slow", json!({ "label": "b", "ms": 100 })),
                ("c", "slow", json!({ "label": "c", "ms": 400 })),
            ],
        )
        .await;
        // `b` is done and `c` is still running; `a`, which comes first, holds them both back.
        tokio::time::sleep(Duration::from_millis(250)).await;
        *midway.borrow_mut() = terminal.transcript();
        say(provider, "all done").await;
    };
    let outcome = drive(&mut harness, &terminal, TALL, keys, script).await;
    outcome.result.unwrap();

    insta::assert_snapshot!("while_a_card_waits", calm(&midway.borrow()));
    insta::assert_snapshot!("after_all_commit", calm(&terminal.transcript()));
    let last_column = TALL.width - 1;
    assert!(!terminal.is_styled(2, 0), "the line before a card has none");
    assert!(
        terminal.is_styled(3, last_column),
        "a card begins with a row of padding, which has the background"
    );
    assert!(
        terminal.is_styled(4, last_column),
        "and the background runs to the edge"
    );
    assert!(!terminal.is_styled(1, last_column), "the prompt has none");
}

#[tokio::test]
async fn a_tool_that_renders_itself_shows_its_own_lines_and_the_pager_gets_them_too() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(TALL.height, TALL.width);
    let mut keys = submit("go");
    keys.push((Event::FocusGained, 700));
    keys.push((ctrl_o(), 300));
    keys.extend(quit());

    let script = async |provider: &mut FakeProviderHandle| {
        call_tools(provider, &[("c", "chatty", json!({}))]).await;
        say(provider, "ok").await;
    };
    let options = Options {
        theme: themed("text = \"default\"\nsuccess = \"green\"\naccent = \"cyan\""),
        ..options()
    };
    let outcome = drive_from(&mut harness, &terminal, TALL, options, keys, script).await;
    outcome.result.unwrap();

    insta::assert_snapshot!(calm(&terminal.transcript()));
    assert_eq!(outcome.paged.len(), 1, "Ctrl+O opens the pager once");
    assert_eq!(
        outcome.paged[0].replace('\x1b', "ESC"),
        "ESC[32m✓ESC[0m ESC[36;1mchattyESC[0m (rendered by the tool)\n\n  ESC[32mfinal: doneESC[0m",
        "the pager gets the card with its styling"
    );
}

/// Runs a session in which the user says `go`, the `chatty` tool is called and the model says
/// `ok`, with `theme`, and returns the terminal it ended on.
async fn conversation_in(theme: Theme) -> Emulator {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(TALL.height, TALL.width);
    let mut keys = submit("go");
    keys.push((Event::FocusGained, 700));
    keys.extend(quit());
    let script = async |provider: &mut FakeProviderHandle| {
        call_tools(provider, &[("c", "chatty", json!({}))]).await;
        say(provider, "ok").await;
    };
    let options = Options { theme, ..options() };
    drive_from(&mut harness, &terminal, TALL, options, keys, script)
        .await
        .result
        .unwrap();
    terminal
}

/// The foreground and background of the cell where `text` begins on `terminal`.
fn colours_of(terminal: &Emulator, text: &str) -> (Paint, Paint) {
    let (row, column) = terminal
        .find(text)
        .unwrap_or_else(|| panic!("`{text}` is not on the screen:\n{}", terminal.screen_text()));
    terminal.colours(row, column).unwrap()
}

#[tokio::test]
async fn the_theme_colours_the_prompt_a_plugins_roles_and_the_card_surface() {
    let theme = themed(
        "prompt = \"#010203\"\naccent = \"#0a0b0c\"\nsuccess = \"#0d0e0f\"\nsurface = \"#111213\"",
    );

    let terminal = conversation_in(theme).await;

    let rgb = |red, green, blue| Paint::Rgb(red, green, blue);
    let surface = rgb(0x11, 0x12, 0x13);
    assert_eq!(colours_of(&terminal, "> go").0, rgb(1, 2, 3), "the prompt");
    assert_eq!(
        colours_of(&terminal, "chatty"),
        (rgb(0x0a, 0x0b, 0x0c), surface),
        "the plugin's accent text, on the card"
    );
    assert_eq!(
        colours_of(&terminal, "final: done"),
        (rgb(0x0d, 0x0e, 0x0f), surface),
        "the plugin's success text"
    );
    assert_eq!(
        colours_of(&terminal, "● ok").0,
        rgb(0x0a, 0x0b, 0x0c),
        "the answer's marker is accent too"
    );
}

#[tokio::test]
async fn a_surface_of_default_leaves_the_cards_unfilled() {
    let terminal = conversation_in(themed("surface = \"default\"")).await;

    let (_, background) = colours_of(&terminal, "chatty");
    let (row, _) = terminal.find("chatty").unwrap();
    assert_eq!(background, Paint::Default);
    assert_eq!(
        terminal.colours(row, TALL.width - 1).unwrap().1,
        Paint::Default,
        "and no fill runs to the edge"
    );
}

#[tokio::test]
async fn a_long_result_is_previewed_and_ctrl_o_pages_all_of_it() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(TALL.height, TALL.width);
    let text: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
    let mut keys = submit("go");
    keys.push((Event::FocusGained, 700));
    keys.push((ctrl_o(), 300));
    keys.extend(quit());

    let script = async |provider: &mut FakeProviderHandle| {
        call_tools(
            provider,
            &[("e", "echo", json!({ "text": text.join("\n") }))],
        )
        .await;
        say(provider, "ok").await;
    };
    let outcome = drive(&mut harness, &terminal, TALL, keys, script).await;
    outcome.result.unwrap();

    insta::assert_snapshot!(calm(&terminal.transcript()));
    let paged = &outcome.paged[0];
    assert!(
        paged.contains("line 1\n") || paged.contains("line 1"),
        "{paged}"
    );
    assert!(paged.contains("line 20"), "{paged}");
    assert!(
        !paged.contains("earlier lines"),
        "the pager gets the whole output"
    );
    assert!(
        terminal.cursor_visible(),
        "the screen is back after the pager"
    );
}

#[tokio::test]
async fn a_resumed_session_shows_its_tool_calls_as_their_plugins_render_them() {
    let mut harness = Harness::new().await;
    let events = harness.submit("go").unwrap();
    call_tools(
        &mut harness.provider,
        &[
            ("c", "chatty", json!({})),
            ("e", "echo", json!({ "text": "hi" })),
            ("f", "fail", json!({ "message": "disk on fire" })),
        ],
    )
    .await;
    say(&mut harness.provider, "all done").await;
    velox_test_fakes::collect(events).await;
    let history = harness.provider.recorded().await[1].messages.clone();
    let displays = harness.core().tool_displays(&history).await;
    let terminal = Emulator::new(TALL.height, TALL.width);
    let resumed = Options {
        history,
        displays,
        ..options()
    };

    let outcome = drive_from(&mut harness, &terminal, TALL, resumed, quit(), async |_| {}).await;
    outcome.result.unwrap();

    insta::assert_snapshot!(calm(&terminal.transcript()));
}

fn esc() -> Event {
    key(KeyCode::Esc, KeyModifiers::NONE)
}

#[tokio::test]
async fn a_steer_waits_above_the_editor_until_the_run_takes_it() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(TALL.height, TALL.width);
    let queued = std::cell::RefCell::new(String::new());
    let mut keys = submit("go");
    keys.push((Event::FocusGained, 200));
    keys.extend(submit("actually, B"));
    keys.push((Event::FocusGained, 1200));
    keys.extend(quit());

    let script = async |provider: &mut FakeProviderHandle| {
        let request = provider.next_request().await.unwrap();
        request.text("Working on A");
        tokio::time::sleep(Duration::from_millis(500)).await;
        *queued.borrow_mut() = terminal.transcript();
        request.finish();
        say(provider, "B it is").await;
    };
    let outcome = drive(&mut harness, &terminal, TALL, keys, script).await;
    outcome.result.unwrap();

    insta::assert_snapshot!("a_queued_steer", calm(&queued.borrow()));
    insta::assert_snapshot!("a_taken_steer", calm(&terminal.transcript()));
}

#[tokio::test]
async fn escape_aborts_and_the_steers_the_run_never_took_return_to_the_editor() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(TALL.height, TALL.width);
    let aborted = std::cell::RefCell::new(String::new());
    let mut keys = submit("go");
    keys.push((Event::FocusGained, 200));
    keys.extend(submit("first thought"));
    keys.extend(submit("second thought"));
    keys.push((Event::Paste("a draft".to_owned()), 100));
    keys.push((esc(), 600));
    keys.extend(quit());

    let script = async |provider: &mut FakeProviderHandle| {
        let request = provider.next_request().await.unwrap();
        request.text("Working on it");
        tokio::time::sleep(Duration::from_millis(800)).await;
        *aborted.borrow_mut() = terminal.transcript();
    };
    let outcome = drive(&mut harness, &terminal, TALL, keys, script).await;
    outcome.result.unwrap();

    insta::assert_snapshot!("after_an_abort", calm(&aborted.borrow()));
    assert_eq!(
        harness.provider.recorded().await.len(),
        1,
        "the steers were not taken"
    );
}

/// A conversation of `hello` and a notice from the calls plugin, to show again as a resumed
/// session.
fn conversation_with_a_notice() -> Vec<velox_protocol::Message> {
    use velox_protocol::Message;
    vec![
        Message::user("hello"),
        Message::AgentNotice {
            plugin: "calls".to_owned(),
            text: "src/lib.rs changed".to_owned(),
        },
    ]
}

#[tokio::test]
async fn a_notice_for_the_agent_is_one_muted_line_that_names_who_left_it() {
    let mut harness = Harness::with_plugins(vec![(
        velox_test_fakes::CALLS_ID,
        velox_test_fakes::calls_plugin(),
    )])
    .await;
    let terminal = Emulator::new(TALL.height, TALL.width);
    let notify = json!({ "request": { "call": "notify_agent", "text": "src/lib.rs changed" } });
    let mut keys = vec![(Event::Paste("hello".to_owned()), 50), (enter(), 400)];
    keys.extend(quit());

    let playing = async |provider: &mut FakeProviderHandle| {
        call_tools(provider, &[("n", "core_call", notify)]).await;
        say(provider, "ok").await;
    };
    drive(&mut harness, &terminal, TALL, keys, playing)
        .await
        .result
        .unwrap();

    insta::assert_snapshot!(calm(&terminal.transcript()));
}

#[tokio::test]
async fn a_resumed_session_shows_a_stored_notice_as_one_muted_line() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let resumed = Options {
        history: conversation_with_a_notice(),
        ..options()
    };

    drive_from(&mut harness, &terminal, SIZE, resumed, quit(), async |_| {})
        .await
        .result
        .unwrap();

    insta::assert_snapshot!(terminal.transcript());
}

/// A bell rung right after the terminal was told what velox is doing.
const REPORT_WITH_BELL: &str = "\x1b\\\x07";

/// The states the terminal was told velox is in (the Program Status Protocol, OSC 7501), in
/// order.
fn reported(terminal: &Emulator) -> Vec<String> {
    terminal
        .written()
        .split("\x1b]7501;state=")
        .skip(1)
        .filter_map(|report| report.split([':', '\x1b']).next())
        .map(str::to_owned)
        .collect()
}

/// Plays, on a TUI of `options`, a Run in which a plugin asks the user a question, which they
/// answer before they quit. The harness it ran on and the terminal it left.
async fn a_run_with_a_question_in_it(options: Options) -> (Harness, Emulator) {
    let mut harness = Harness::with_plugins(vec![(
        velox_test_fakes::UI_ID,
        velox_test_fakes::ui_plugin(),
    )])
    .await;
    let terminal = Emulator::new(TALL.height, TALL.width);
    let question = json!({ "title": "Pick a branch", "options": ["main", "dev"] });
    let mut keys = submit("go");
    keys.push((Event::FocusGained, 500));
    keys.push((enter(), 300));
    keys.extend(quit());

    let script = async |provider: &mut FakeProviderHandle| {
        call_tools(provider, &[("q", "select", question)]).await;
        say(provider, "ok").await;
    };
    let outcome = drive_from(&mut harness, &terminal, TALL, options, keys, script).await;
    outcome.result.unwrap();
    (harness, terminal)
}

/// What the terminal is told over a Run with a question in it.
const A_RUN_WITH_A_QUESTION: [&str; 6] = ["idle", "working", "blocked", "working", "done", "clear"];

#[tokio::test]
async fn the_terminal_is_told_of_a_run_a_question_in_it_and_its_end_and_nothing_after_the_quit() {
    let (_harness, terminal) = a_run_with_a_question_in_it(options()).await;

    assert_eq!(reported(&terminal), A_RUN_WITH_A_QUESTION);
    let written = terminal.written();
    assert!(
        written.contains("\x1b]7501;state=done:app=velox\x1b\\"),
        "a report says whose it is: {written:?}"
    );
    assert!(
        !written.contains(REPORT_WITH_BELL),
        "no bell for a user who is looking: {written:?}"
    );
}

#[tokio::test]
async fn a_run_that_fails_is_an_error_to_the_terminal() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let mut keys = submit("go");
    keys.push((Event::FocusGained, 300));
    keys.extend(quit());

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

    assert_eq!(reported(&terminal), ["idle", "working", "error", "clear"]);
}

#[tokio::test]
async fn a_run_the_user_aborts_leaves_velox_idle_to_the_terminal() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let mut keys = submit("go");
    keys.push((Event::FocusGained, 200));
    keys.push((esc(), 300));
    keys.extend(quit());

    let script = async |provider: &mut FakeProviderHandle| {
        let request = provider.next_request().await.unwrap();
        request.text("Working on it");
        tokio::time::sleep(Duration::from_millis(400)).await;
    };
    let outcome = drive(&mut harness, &terminal, SIZE, keys, script).await;
    outcome.result.unwrap();

    assert_eq!(reported(&terminal), ["idle", "working", "idle", "clear"]);
}

#[tokio::test]
async fn the_bell_rings_when_a_run_ends_while_the_user_is_looking_elsewhere() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let mut keys = submit("go");
    keys.push((Event::FocusLost, 500));
    keys.extend(quit());

    let script = async |provider: &mut FakeProviderHandle| {
        let request = provider.next_request().await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        answer_with_text(&request);
    };
    let outcome = drive(&mut harness, &terminal, SIZE, keys, script).await;
    outcome.result.unwrap();

    let written = terminal.written();
    assert!(
        written.contains("state=done:app=velox\x1b\\\x07"),
        "{written:?}"
    );
    assert_eq!(written.matches(REPORT_WITH_BELL).count(), 1, "{written:?}");
}

/// What a multiplexer was told.
#[derive(Debug, Clone, PartialEq)]
enum Told {
    /// What velox is doing, and where the open Session is stored.
    Report(PaneState, Option<PathBuf>),
    Released,
}

/// A multiplexer that keeps what it is told.
#[derive(Default)]
struct Listening(Mutex<Vec<Told>>);

impl Listening {
    fn told(&self) -> Vec<Told> {
        self.0.lock().unwrap().clone()
    }
}

impl Multiplexer for Listening {
    fn report(&self, state: PaneState, session: Option<&Path>) {
        let session = session.map(Path::to_owned);
        self.0.lock().unwrap().push(Told::Report(state, session));
    }

    fn release(&self) {
        self.0.lock().unwrap().push(Told::Released);
    }
}

/// The options of a session in a pane of `multiplexer`.
fn in_a_pane_of(multiplexer: Arc<dyn Multiplexer>) -> Options {
    Options {
        multiplexer: Some(multiplexer),
        ..options()
    }
}

/// What a multiplexer is told while the Session stored at `session` stays open, then of the
/// quit.
fn told_of(states: &[PaneState], session: Option<&Path>) -> Vec<Told> {
    let reports = states
        .iter()
        .map(|state| Told::Report(*state, session.map(Path::to_owned)));
    reports.chain([Told::Released]).collect()
}

#[tokio::test]
async fn the_multiplexer_is_told_of_a_run_a_question_in_it_and_its_end_and_then_of_the_quit() {
    use PaneState::{Blocked, Idle, Working};
    let multiplexer = Arc::new(Listening::default());

    let (harness, terminal) = a_run_with_a_question_in_it(in_a_pane_of(multiplexer.clone())).await;

    let session = harness.core().session_path().await;
    assert!(session.is_some(), "the session is a stored one");
    assert_eq!(
        multiplexer.told(),
        told_of(&[Idle, Working, Blocked, Working, Idle], session.as_deref())
    );
    assert_eq!(
        reported(&terminal),
        A_RUN_WITH_A_QUESTION,
        "the terminal is told what it is told without a multiplexer"
    );
}

#[tokio::test]
async fn a_run_that_fails_leaves_velox_idle_to_the_multiplexer() {
    use PaneState::{Idle, Working};
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let multiplexer = Arc::new(Listening::default());
    let mut keys = submit("go");
    keys.push((Event::FocusGained, 300));
    keys.extend(quit());

    let failing = async |provider: &mut FakeProviderHandle| {
        provider
            .next_request()
            .await
            .unwrap()
            .fail(velox_protocol::ProviderError::new(
                velox_protocol::ProviderErrorKind::Other,
                "the roof is on fire",
            ));
    };
    let options = in_a_pane_of(multiplexer.clone());
    let outcome = drive_from(&mut harness, &terminal, SIZE, options, keys, failing).await;
    outcome.result.unwrap();

    let session = harness.core().session_path().await;
    assert_eq!(
        multiplexer.told(),
        told_of(&[Idle, Working, Idle], session.as_deref())
    );
}

#[tokio::test]
async fn the_multiplexer_is_told_of_a_new_session_though_velox_does_nothing_new() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let multiplexer = Arc::new(Listening::default());
    let first = harness.core().session_path().await;
    let mut keys = submit("/new");
    keys.push((Event::FocusGained, 200));
    keys.extend(quit());

    let options = in_a_pane_of(multiplexer.clone());
    let outcome = drive_from(&mut harness, &terminal, SIZE, options, keys, async |_| {}).await;
    outcome.result.unwrap();

    let second = harness.core().session_path().await;
    assert_ne!(first, second);
    assert_eq!(
        multiplexer.told(),
        [
            Told::Report(PaneState::Idle, first),
            Told::Report(PaneState::Idle, second),
            Told::Released,
        ]
    );
}

/// A program in `dir` that stands in for herdr's binary, as the multiplexer of a pane. It adds a
/// line to the file `told` there for each time it is run: what it was run with, after `quiet`
/// when what it prints goes nowhere. It ends as `ending` says.
fn herdr_stand_in(dir: &Path, ending: &str) -> Arc<dyn Multiplexer> {
    use std::os::unix::fs::PermissionsExt;
    let (bin, told) = (dir.join("herdr"), dir.join("told"));
    let script = format!(
        "#!/bin/sh\n\
         [ /dev/fd/1 -ef /dev/null ] && [ /dev/fd/2 -ef /dev/null ] && quiet=quiet\n\
         echo \"$quiet $*\" >> '{}'\n\
         {ending}\n",
        told.display()
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let env = |name: &str| match name {
        "HERDR_ENV" => Some("1".to_owned()),
        "HERDR_PANE_ID" => Some("w1:p2".to_owned()),
        "HERDR_BIN_PATH" => Some(bin.display().to_string()),
        _ => None,
    };
    Arc::new(Herdr::from_env(env, None).unwrap())
}

/// What the stand-in for herdr in `dir` was run with, a line for each time, with the number of
/// a report, which is the clock's, written as `N`. The numbers are returned apart.
fn told_to_the_stand_in(dir: &Path) -> (Vec<String>, Vec<u64>) {
    let told = std::fs::read_to_string(dir.join("told")).unwrap_or_default();
    let mut numbers = Vec::new();
    let lines = told.lines().map(|line| {
        let mut words: Vec<&str> = line.split(' ').collect();
        if let Some(flag) = words.iter().position(|word| *word == "--seq") {
            numbers.push(words[flag + 1].parse().unwrap());
            words[flag + 1] = "N";
        }
        words.join(" ")
    });
    (lines.collect(), numbers)
}

#[tokio::test]
async fn a_herdr_that_fails_is_told_of_the_session_and_the_quit_and_shows_nothing() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let dir = tempfile::tempdir().unwrap();
    let options = in_a_pane_of(herdr_stand_in(dir.path(), "exit 1"));
    let keys = vec![(Event::FocusGained, 500), (ctrl_c(), 50), (ctrl_c(), 0)];

    let outcome = drive_from(&mut harness, &terminal, SIZE, options, keys, async |_| {}).await;
    outcome.result.unwrap();

    let session = harness.core().session_path().await.unwrap();
    let (told, numbers) = told_to_the_stand_in(dir.path());
    let velox = "w1:p2 --source velox";
    assert_eq!(
        told,
        [
            format!(
                "quiet pane report-agent {velox} --agent velox --state idle --seq N \
                 -- vx --session-file {}",
                session.display()
            ),
            format!("quiet pane report-metadata {velox} --display-agent velox"),
            format!("quiet pane release-agent {velox} --agent velox --seq N"),
            format!("quiet pane report-metadata {velox} --clear-display-agent"),
        ]
    );
    assert!(numbers[0] < numbers[1], "{numbers:?}");
}

#[tokio::test]
async fn a_herdr_that_hangs_holds_up_neither_the_run_nor_the_quit() {
    let mut harness = Harness::new().await;
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let dir = tempfile::tempdir().unwrap();
    let options = in_a_pane_of(herdr_stand_in(dir.path(), "exec sleep 5"));
    let mut keys = submit("hello");
    keys.push((Event::FocusGained, 300));
    keys.extend(quit());
    let started = std::time::Instant::now();

    let answering = async |provider: &mut FakeProviderHandle| say(provider, "Hi there").await;
    let outcome = drive_from(&mut harness, &terminal, SIZE, options, keys, answering).await;
    outcome.result.unwrap();

    let took = started.elapsed();
    assert!(took < Duration::from_secs(4), "it took {took:?}");
    let transcript = terminal.transcript();
    assert!(transcript.contains("Hi there"), "{transcript}");
    let (told, _) = told_to_the_stand_in(dir.path());
    assert!(!told.is_empty(), "herdr was run, and hung");
}
