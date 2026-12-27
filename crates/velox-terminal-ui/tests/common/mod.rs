//! What the Front-end tests share: a scripted keyboard, a virtual terminal to take pictures of,
//! and a way to play a scenario of keys against the harness Core.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::mpsc;
use velox_picture::Picture;
use velox_terminal_ui::{
    Clipboard, EditorEnv, GraphicsSupport, Keymap, Options, Signal, Size, Theme, run_with,
};
use velox_test_fakes::{Emulator, FakeProviderHandle, Harness};

mod keys;

pub(crate) use keys::{Keys, SIZE, calm};

/// One thing a scenario does.
pub(crate) enum Step {
    /// The keyboard or terminal reports `Event`.
    Input(Event),
    /// Pastes `text`, which is how a test types.
    Type(&'static str),
    Wait(u64),
    /// Takes a picture of everything on the terminal, under `name`.
    Shot(&'static str),
    /// The process is told `Signal` from outside the terminal.
    Told(Signal),
}

pub(crate) use Step::{Shot, Type, Wait};

/// The process is told `signal`; a conversion rather than a constructor of its own, so that a
/// scenario binary that never signals does not leave it unused.
impl From<Signal> for Step {
    fn from(signal: Signal) -> Self {
        Self::Told(signal)
    }
}

/// The key `code`, pressed.
pub(crate) fn key(code: KeyCode) -> Step {
    Step::Input(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

/// The key `c` pressed with Ctrl held.
pub(crate) fn ctrl(c: char) -> Step {
    Step::Input(Event::Key(KeyEvent::new(
        KeyCode::Char(c),
        KeyModifiers::CONTROL,
    )))
}

pub(crate) fn enter() -> Step {
    key(KeyCode::Enter)
}

/// Types a command and submits it.
pub(crate) fn command(text: &'static str) -> Vec<Step> {
    vec![Type(text), enter(), Wait(150)]
}

pub(crate) fn quit() -> Vec<Step> {
    vec![ctrl('c'), ctrl('c')]
}

/// What a scenario saw.
pub(crate) struct Pictures(Vec<(&'static str, String)>);

impl Pictures {
    pub(crate) fn of(&self, name: &str) -> &str {
        let Some((_, picture)) = self.0.iter().find(|(shot, _)| *shot == name) else {
            panic!("no picture called {name}");
        };
        picture
    }
}

pub(crate) fn options() -> Options {
    Options {
        cwd: PathBuf::from("/work/project"),
        home: None,
        history: Vec::new(),
        displays: HashMap::new(),
        config_path: None,
        presets: Vec::new(),
        keymap: Keymap::default(),
        keybinds_path: None,
        theme: Theme::parse("", Path::new("theme.toml"), Some("truecolor")).unwrap(),
        theme_path: None,
        editor: EditorEnv::default(),
        clipboard: clipboard([]),
        graphics: GraphicsSupport::None,
        multiplexer: None,
    }
}

/// What one read of the fake clipboard comes to.
pub(crate) struct Read {
    /// The one byte that is the PNG of the image it holds, so that a test can tell images apart;
    /// `None` when it holds nothing or cannot be read.
    pub(crate) image: Option<u8>,
    /// Its owner never answers.
    pub(crate) hangs: bool,
}

struct FakeClipboard(Mutex<VecDeque<Read>>);

impl Clipboard for FakeClipboard {
    fn image(&self) -> Option<Picture> {
        let read = self.0.lock().unwrap().pop_front()?;
        if read.hangs {
            loop {
                std::thread::park();
            }
        }
        read.image.map(|byte| Picture {
            png: vec![byte],
            width: 1,
            height: 1,
            original: (1, 1),
        })
    }
}

/// A clipboard that answers the reads of `reads` one after the other, and then has nothing.
pub(crate) fn clipboard(reads: impl IntoIterator<Item = Read>) -> Arc<dyn Clipboard> {
    Arc::new(FakeClipboard(Mutex::new(reads.into_iter().collect())))
}

/// Plays `steps` on the harness Core's Front-end while `script` plays the model. A scenario ends
/// by quitting.
pub(crate) async fn play(
    harness: &mut Harness,
    options: Options,
    steps: Vec<Step>,
    script: impl AsyncFnOnce(&mut FakeProviderHandle),
) -> (Emulator, Pictures) {
    play_on(SIZE, harness, options, steps, script).await
}

/// [`play`] on a terminal of `size`.
pub(crate) async fn play_on(
    size: Size,
    harness: &mut Harness,
    options: Options,
    steps: Vec<Step>,
    script: impl AsyncFnOnce(&mut FakeProviderHandle),
) -> (Emulator, Pictures) {
    play_asking_on(size, harness, options, None, steps, script).await
}

/// [`play_on`] a terminal that can be asked for its background, and takes `background_wait` to
/// say what it is: it never says, so the Front-end waits that long and takes it for a dark one.
pub(crate) async fn play_asking_on(
    size: Size,
    harness: &mut Harness,
    options: Options,
    background_wait: Option<Duration>,
    steps: Vec<Step>,
    script: impl AsyncFnOnce(&mut FakeProviderHandle),
) -> (Emulator, Pictures) {
    let terminal = Emulator::new(size.height, size.width);
    let pictures = RefCell::new(Vec::new());
    let (core, provider) = harness.parts();
    let (sender, receiver) = mpsc::unbounded_channel();
    terminal.feed(keys::ENTER_ALT_SCREEN);
    let (told, signals) = mpsc::unbounded_channel();
    let mut keyboard = Keys::new(receiver);
    keyboard.screen = Some(terminal.clone());
    keyboard.signals = Some(signals);
    keyboard.background_wait = background_wait;
    let opened = Arc::clone(&keyboard.opened);
    let shown_in_pager = Arc::clone(&keyboard.paged);
    let typing = async {
        for step in steps {
            match step {
                Step::Input(event) => {
                    sender.send(event).unwrap();
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
                Type(text) => {
                    sender.send(Event::Paste(text.to_owned())).unwrap();
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
                Wait(millis) => tokio::time::sleep(Duration::from_millis(millis)).await,
                Step::Told(signal) => {
                    told.send(signal).unwrap();
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
                Shot(name) => pictures
                    .borrow_mut()
                    .push((name, calm(&terminal.transcript()))),
            }
        }
        drop(sender);
    };
    let playing = script(provider);
    let running = async {
        let (result, (), ()) = tokio::join!(
            run_with(core, options, size, keyboard, terminal.clone()),
            typing,
            playing,
        );
        result.unwrap();
    };
    // A scenario that forgets to quit would wait for a key for ever.
    if tokio::time::timeout(Duration::from_secs(20), running)
        .await
        .is_err()
    {
        let taken = pictures
            .borrow()
            .iter()
            .map(|(name, picture)| format!("--- {name}\n{picture}\n"))
            .collect::<Vec<_>>()
            .join("\n");
        panic!(
            "the scenario did not end; the pictures taken:\n{taken}\nthe terminal shows:\n{}",
            terminal.transcript()
        );
    }
    // What the browser was asked to open, one page to a line, is the last picture.
    let browser = opened.lock().unwrap().join("\n");
    let mut shots = pictures.into_inner();
    shots.push(("browser", browser));
    // What the pager was shown, the pages one after the other, is the one after it.
    let in_pager = shown_in_pager.lock().unwrap().join("\n--- next page ---\n");
    shots.push(("pager", in_pager));
    (terminal, Pictures(shots))
}

/// A script for scenarios in which the model is never asked anything.
pub(crate) async fn silent(_provider: &mut FakeProviderHandle) {}
