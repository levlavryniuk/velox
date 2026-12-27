//! The draft in the user's own editor while the session is busy, and when the terminal cannot be
//! taken back from it. The editors are shell scripts that keep the terminal until the scenario
//! lets them go, so what happens meanwhile does not depend on how fast a machine starts them.

#![cfg(test)]

#[path = "common/keys.rs"]
mod keys;

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::mpsc;
use velox_terminal_ui::{
    EditorEnv, GraphicsSupport, Keymap, Multiplexer, Options, PaneState, SystemClipboard, Theme,
    run_with,
};
use velox_test_fakes::{Emulator, FakeProviderHandle, Harness, UI_ID, tool_results, ui_plugin};

use keys::{Keys, SIZE, calm};

/// How long the Front-end is given to take in what it was told and to draw it.
const SETTLE: Duration = Duration::from_millis(300);

/// How long a scenario may take.
const LIMIT: Duration = Duration::from_secs(30);

/// One thing the user does.
enum Do {
    Send(Event),
    Paste(&'static str),
    Pause(u64),
}

fn press(code: KeyCode) -> Do {
    Do::Send(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn ctrl_c() -> Event {
    Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
}

fn ctrl_e() -> Do {
    Do::Send(Event::Key(KeyEvent::new(
        KeyCode::Char('e'),
        KeyModifiers::CONTROL,
    )))
}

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
        theme: Theme::default(),
        theme_path: None,
        editor: EditorEnv::default(),
        clipboard: Arc::new(SystemClipboard),
        graphics: GraphicsSupport::None,
        multiplexer: None,
    }
}

/// A directory for the editor and its signals; it is also the session's working directory.
struct Workshop {
    dir: TempDir,
}

impl Workshop {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Options for a session whose editor keeps the terminal until the scenario [lets it
    /// go](Scene::release), and then leaves `content` in the draft, or the draft as it was.
    fn editing(&self, content: Option<&str>) -> Options {
        let write = content.map_or_else(String::new, |content| {
            format!("printf '{content}' > \"$1\"\n")
        });
        let script = format!(
            "#!/bin/sh\ntouch '{began}'\nwhile [ ! -e '{release}' ]; do sleep 0.02; done\n{write}\
             touch '{done}'\n",
            began = self.path("began").display(),
            release = self.path("release").display(),
            done = self.path("done").display(),
        );
        let editor = self.path("editor");
        fs::write(&editor, script).unwrap();
        fs::set_permissions(&editor, fs::Permissions::from_mode(0o755)).unwrap();
        Options {
            cwd: self.dir.path().to_owned(),
            editor: EditorEnv {
                visual: Some(format!("'{}'", editor.display())),
                editor: None,
            },
            ..options()
        }
    }

    async fn exists(&self, signal: &str) {
        while !self.path(signal).exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// What a scenario's script sees of the session while the editor has the terminal.
struct Scene<'a> {
    shop: &'a Workshop,
    terminal: &'a Emulator,
    during: RefCell<String>,
}

impl Scene<'_> {
    /// Waits for the editor to have the terminal.
    async fn editor_has_the_terminal(&self) {
        self.shop.exists("began").await;
    }

    /// Lets the editor go, when what the session was told meanwhile has been taken in. The
    /// terminal is photographed first, to show that nothing was drawn.
    async fn release(&self) {
        tokio::time::sleep(SETTLE).await;
        *self.during.borrow_mut() = calm(&self.terminal.transcript());
        fs::write(self.shop.path("release"), "").unwrap();
    }
}

/// How a scenario went.
struct Told {
    terminal: Emulator,
    /// What the terminal showed while the editor had it.
    during: String,
    /// What it showed once the editor was gone and the Front-end had drawn again.
    after: String,
}

/// Plays `typed`, the last of which opens the editor, while `script` plays the model and lets the
/// editor go. A scenario ends by quitting.
async fn session(
    harness: &mut Harness,
    shop: &Workshop,
    options: Options,
    typed: Vec<Do>,
    script: impl AsyncFnOnce(&mut FakeProviderHandle, &Scene<'_>),
) -> Told {
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let (sender, receiver) = mpsc::unbounded_channel();
    let (core, provider) = harness.parts();
    let scene = Scene {
        shop,
        terminal: &terminal,
        during: RefCell::default(),
    };
    let after = RefCell::new(String::new());
    let typing = async {
        for step in typed {
            match step {
                Do::Send(event) => sender.send(event).unwrap(),
                Do::Paste(text) => sender.send(Event::Paste(text.to_owned())).unwrap(),
                Do::Pause(millis) => tokio::time::sleep(Duration::from_millis(millis)).await,
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        shop.exists("done").await;
        tokio::time::sleep(SETTLE).await;
        *after.borrow_mut() = calm(&terminal.transcript());
        for _ in 0..2 {
            sender.send(ctrl_c()).unwrap();
        }
    };
    let playing = script(provider, &scene);
    terminal.feed(keys::ENTER_ALT_SCREEN);
    let mut keyboard = Keys::new(receiver);
    keyboard.screen = Some(terminal.clone());
    let running = run_with(core, options, SIZE, keyboard, terminal.clone());
    let (result, (), ()) =
        tokio::time::timeout(LIMIT, async { tokio::join!(running, typing, playing) })
            .await
            .expect("the scenario did not end");
    result.unwrap();
    Told {
        during: scene.during.take(),
        after: after.take(),
        terminal,
    }
}

/// Whether `text` is a row of the draft.
fn in_the_draft(picture: &str, text: &str) -> bool {
    picture.lines().any(|row| row == format!(" {text}"))
}

/// Where `needle` first appears in `picture`.
fn position(picture: &str, needle: &str) -> usize {
    picture
        .find(needle)
        .unwrap_or_else(|| panic!("no {needle:?} in\n{picture}"))
}

/// Starts a run, queues a steer for it and opens the editor on a draft.
fn steer_then_edit() -> Vec<Do> {
    vec![
        Do::Paste("go"),
        press(KeyCode::Enter),
        Do::Pause(100),
        Do::Paste("steer me"),
        press(KeyCode::Enter),
        Do::Pause(100),
        Do::Paste("draft"),
        ctrl_e(),
    ]
}

/// A run that fails while the editor has the terminal, and so never takes the steer.
async fn fails_in_the_editor(provider: &mut FakeProviderHandle, scene: &Scene<'_>) {
    let request = provider.next_request().await.unwrap();
    scene.editor_has_the_terminal().await;
    request.fail(velox_protocol::ProviderError::new(
        velox_protocol::ProviderErrorKind::Other,
        "the roof is on fire",
    ));
    scene.release().await;
}

#[tokio::test]
async fn the_run_goes_on_while_the_editor_has_the_terminal_and_is_shown_when_it_is_back() {
    let shop = Workshop::new();
    let mut harness = Harness::new().await;
    let typed = vec![
        Do::Paste("go"),
        press(KeyCode::Enter),
        Do::Pause(100),
        Do::Paste("draft"),
        ctrl_e(),
    ];

    let told = Box::pin(session(
        &mut harness,
        &shop,
        shop.editing(Some("edited")),
        typed,
        async |provider, scene| {
            let request = provider.next_request().await.unwrap();
            scene.editor_has_the_terminal().await;
            request.text("while you edit");
            request.finish();
            scene.release().await;
        },
    ))
    .await;

    assert!(
        !told.during.contains("while you edit") && !told.during.contains("draft"),
        "nothing is drawn while the editor has the terminal: {}",
        told.during
    );
    assert!(told.after.contains("while you edit"), "{}", told.after);
    assert!(in_the_draft(&told.after, "edited"), "{}", told.after);
    assert_eq!(
        told.terminal.transcript().matches("while you edit").count(),
        1
    );
}

/// A multiplexer that keeps what it is told velox is doing.
#[derive(Default)]
struct Listening(Mutex<Vec<PaneState>>);

impl Multiplexer for Listening {
    fn report(&self, state: PaneState, _session: Option<&Path>) {
        self.0.lock().unwrap().push(state);
    }

    fn release(&self) {}
}

#[tokio::test]
async fn the_multiplexer_is_told_of_a_run_that_ends_while_the_editor_has_the_terminal() {
    let shop = Workshop::new();
    let mut harness = Harness::new().await;
    let multiplexer = Arc::new(Listening::default());
    let told_meanwhile = RefCell::new(Vec::new());
    let options = Options {
        multiplexer: Some(multiplexer.clone()),
        ..shop.editing(None)
    };
    let typed = vec![
        Do::Paste("go"),
        press(KeyCode::Enter),
        Do::Pause(100),
        Do::Paste("draft"),
        ctrl_e(),
    ];

    Box::pin(session(
        &mut harness,
        &shop,
        options,
        typed,
        async |provider, scene| {
            let request = provider.next_request().await.unwrap();
            scene.editor_has_the_terminal().await;
            request.text("while you edit");
            request.finish();
            tokio::time::sleep(SETTLE).await;
            told_meanwhile.replace(multiplexer.0.lock().unwrap().clone());
            scene.release().await;
        },
    ))
    .await;

    assert_eq!(
        told_meanwhile.take(),
        [PaneState::Idle, PaneState::Working, PaneState::Idle]
    );
}

#[tokio::test]
async fn steers_the_run_never_took_come_back_before_the_edited_draft_and_never_over_it() {
    let shop = Workshop::new();
    let mut harness = Harness::new().await;

    let told = Box::pin(session(
        &mut harness,
        &shop,
        shop.editing(Some("edited")),
        steer_then_edit(),
        fails_in_the_editor,
    ))
    .await;

    let after = &told.after;
    assert!(in_the_draft(after, "steer me"), "{after}");
    assert!(in_the_draft(after, "edited"), "{after}");
    assert!(
        position(after, "steer me") < position(after, "edited"),
        "{after}"
    );
}

#[tokio::test]
async fn an_unchanged_return_gets_the_steers_before_the_draft() {
    let shop = Workshop::new();
    let mut harness = Harness::new().await;
    let told = Box::pin(session(
        &mut harness,
        &shop,
        shop.editing(None),
        steer_then_edit(),
        fails_in_the_editor,
    ))
    .await;

    let after = &told.after;
    assert!(in_the_draft(after, "steer me"), "{after}");
    assert!(in_the_draft(after, "draft"), "{after}");
    assert!(
        position(after, "steer me") < position(after, "draft"),
        "{after}"
    );
}

#[tokio::test]
async fn a_steer_the_run_took_while_the_editor_was_open_is_not_given_back() {
    let shop = Workshop::new();
    let mut harness = Harness::new().await;

    let told = Box::pin(session(
        &mut harness,
        &shop,
        shop.editing(Some("edited")),
        steer_then_edit(),
        async |provider, scene| {
            let first = provider.next_request().await.unwrap();
            scene.editor_has_the_terminal().await;
            first.text("A");
            first.finish();
            let second = provider.next_request().await.unwrap();
            second.text("B");
            second.finish();
            scene.release().await;
        },
    ))
    .await;

    assert!(!in_the_draft(&told.after, "steer me"), "{}", told.after);
    assert!(in_the_draft(&told.after, "edited"), "{}", told.after);
    let transcript = told.terminal.transcript();
    assert_eq!(transcript.matches("steer me").count(), 1, "{transcript}");
}

#[tokio::test]
async fn a_question_that_came_while_the_editor_was_open_is_put_after_it_with_its_time_to_run() {
    let shop = Workshop::new();
    let mut harness = Harness::with_plugins(vec![(UI_ID, ui_plugin())]).await;
    let answers = RefCell::new(Vec::new());
    let mut typed = vec![
        Do::Paste("go"),
        press(KeyCode::Enter),
        Do::Pause(100),
        Do::Paste("draft"),
        ctrl_e(),
    ];
    // The question waits for an answer, so the scenario ends only once it has one.
    typed.extend([Do::Pause(2_000), press(KeyCode::Char('y'))]);

    let told = Box::pin(session(
        &mut harness,
        &shop,
        shop.editing(Some("edited")),
        typed,
        async |provider, scene| {
            let request = provider.next_request().await.unwrap();
            scene.editor_has_the_terminal().await;
            request.tool_call(
                "c",
                "confirm",
                json!({ "title": "Push?", "timeout_ms": 1_500 }),
            );
            request.finish_tool_use();
            // Longer than its time limit: the clock does not run while nobody can see it.
            tokio::time::sleep(Duration::from_millis(1_700)).await;
            scene.release().await;
            let request = provider.next_request().await.unwrap();
            answers.borrow_mut().extend(
                tool_results(&request.request().messages)
                    .into_iter()
                    .map(|(_, _, text)| text),
            );
            request.text("ok");
            request.finish();
        },
    ))
    .await;

    assert!(!told.during.contains("Push?"), "{}", told.during);
    assert!(told.after.contains("Push?"), "{}", told.after);
    assert_eq!(*answers.borrow(), ["answered true"]);
}

#[tokio::test]
async fn a_terminal_that_will_not_come_back_ends_the_session_with_both_errors_and_the_draft_kept() {
    let shop = Workshop::new();
    let editor = shop.path("fails");
    fs::write(&editor, "#!/bin/sh\nprintf 'edited' > \"$1\"\nexit 3\n").unwrap();
    fs::set_permissions(&editor, fs::Permissions::from_mode(0o755)).unwrap();
    let options = Options {
        cwd: shop.dir.path().to_owned(),
        editor: EditorEnv {
            visual: Some(format!("'{}'", editor.display())),
            editor: None,
        },
        ..options()
    };
    let mut harness = Harness::new().await;
    let (sender, receiver) = mpsc::unbounded_channel();
    let keyboard = Keys::new(receiver);
    keyboard.restore_fails.store(true, Ordering::SeqCst);
    sender.send(Event::Paste("original".to_owned())).unwrap();
    sender
        .send(Event::Key(KeyEvent::new(
            KeyCode::Char('e'),
            KeyModifiers::CONTROL,
        )))
        .unwrap();
    let (core, _) = harness.parts();

    let ended = run_with(
        core,
        options,
        SIZE,
        keyboard,
        Emulator::new(SIZE.height, SIZE.width),
    );
    let result = tokio::time::timeout(LIMIT, ended).await;

    let message = result.unwrap().unwrap_err().to_string();
    assert!(
        message.contains("the terminal would not come back"),
        "{message}"
    );
    assert!(message.contains("ended with exit status: 3"), "{message}");
    let kept = |name: &str| {
        let word = message
            .split_whitespace()
            .find(|word| word.contains(name))
            .unwrap_or_else(|| panic!("no {name} in {message}"));
        PathBuf::from(word.trim_end_matches([',', '.']).trim_end_matches("md."))
    };
    let (original, left) = (kept("original.md"), kept("draft.md"));
    assert_eq!(fs::read_to_string(&original).unwrap(), "original");
    assert_eq!(fs::read_to_string(&left).unwrap(), "edited");
    let mode = fs::metadata(&original).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    fs::remove_dir_all(original.parent().unwrap()).unwrap();
}
