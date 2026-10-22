//! What the Front-end tests share: a scripted keyboard, a virtual terminal to take pictures of,
//! and a way to play a scenario of keys against the harness Core.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use futures_util::stream::Stream;
use tokio::sync::mpsc;
use velox_test_fakes::{Emulator, FakeProviderHandle, Harness};
use velox_tui::{Options, Size, Terminal, run_with};

pub(crate) const SIZE: Size = Size {
    width: 56,
    height: 22,
};

/// A keyboard that yields what a test sends it.
pub(crate) struct Keys {
    pub(crate) receiver: mpsc::UnboundedReceiver<Event>,
    /// The pages the TUI opened in the browser.
    pub(crate) opened: Arc<Mutex<Vec<String>>>,
}

impl Keys {
    pub(crate) fn new(receiver: mpsc::UnboundedReceiver<Event>) -> Self {
        Self {
            receiver,
            opened: Arc::default(),
        }
    }
}

impl Terminal for Keys {
    fn page(&mut self, _text: &str) -> impl Future<Output = io::Result<()>> {
        std::future::ready(Ok(()))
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

/// One thing a scenario does.
pub(crate) enum Step {
    Key(KeyCode),
    Ctrl(char),
    /// Pastes `text`, which is how a test types.
    Type(&'static str),
    Wait(u64),
    /// Takes a picture of everything on the terminal, under `name`.
    Shot(&'static str),
}

pub(crate) use Step::{Ctrl, Key, Shot, Type, Wait};

pub(crate) fn enter() -> Step {
    Key(KeyCode::Enter)
}

/// Types a command and submits it.
pub(crate) fn command(text: &'static str) -> Vec<Step> {
    vec![Type(text), enter(), Wait(150)]
}

pub(crate) fn quit() -> Vec<Step> {
    vec![Ctrl('c'), Ctrl('c')]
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

pub(crate) fn options() -> Options {
    Options {
        cwd: PathBuf::from("/work/project"),
        home: None,
        history: Vec::new(),
        displays: HashMap::new(),
        config_path: None,
    }
}

/// Plays `steps` on the harness Core's Front-end while `script` plays the model. A scenario ends
/// by quitting.
pub(crate) async fn play(
    harness: &mut Harness,
    options: Options,
    steps: Vec<Step>,
    script: impl AsyncFnOnce(&mut FakeProviderHandle),
) -> (Emulator, Pictures) {
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let pictures = RefCell::new(Vec::new());
    let (core, provider) = harness.parts();
    let (sender, receiver) = mpsc::unbounded_channel();
    let keyboard = Keys::new(receiver);
    let opened = Arc::clone(&keyboard.opened);
    let typing = async {
        for step in steps {
            match step {
                Key(pressed) => {
                    sender
                        .send(Event::Key(KeyEvent::new(pressed, KeyModifiers::NONE)))
                        .unwrap();
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
                Ctrl(c) => {
                    let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
                    sender.send(Event::Key(key)).unwrap();
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
                Type(text) => {
                    sender.send(Event::Paste(text.to_owned())).unwrap();
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
                Wait(millis) => tokio::time::sleep(Duration::from_millis(millis)).await,
                Shot(name) => pictures
                    .borrow_mut()
                    .push((name, calm(&terminal.transcript()))),
            }
        }
    };
    let playing = script(provider);
    let running = async {
        let (result, (), ()) = tokio::join!(
            run_with(core, options, SIZE, keyboard, terminal.clone()),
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
    (terminal, Pictures(shots))
}

/// A script for scenarios in which the model is never asked anything.
pub(crate) async fn silent(_provider: &mut FakeProviderHandle) {}
