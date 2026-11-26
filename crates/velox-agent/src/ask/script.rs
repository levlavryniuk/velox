//! The user, as a script of what they do, for testing flows that ask. A question nobody scripted
//! fails the test.

use std::collections::VecDeque;
use std::io;

use velox_engine::{Cancel, ModelChoice, Selection, Ui, UiEvent};
use velox_protocol::{Answer, Dialog, ThinkingLevel};
use velox_terminal_ui::{BundledTheme, Theme};

use super::Interface;

/// One thing the user does, in the order the wizard asks.
#[derive(Debug)]
pub(crate) enum Do {
    Select(usize),
    Confirm(bool),
    Input(&'static str),
    Secret(&'static str),
    Model(&'static str, ThinkingLevel),
    /// Chooses the bundled theme with this id.
    Theme(&'static str),
    Cancel,
}

/// The user, as a script. A question nobody scripted fails the test.
pub(crate) struct User {
    script: VecDeque<Do>,
    /// Every dialog it was asked.
    pub(crate) asked: Vec<Dialog>,
    /// Everything it was told, in order.
    pub(crate) said: Vec<String>,
}

impl User {
    pub(crate) fn new(script: impl IntoIterator<Item = Do>) -> Self {
        Self {
            script: script.into_iter().collect(),
            asked: Vec::new(),
            said: Vec::new(),
        }
    }

    fn next(&mut self, wanted: &str) -> Do {
        let Some(next) = self.script.pop_front() else {
            panic!("nobody scripted an answer to: {wanted}");
        };
        next
    }

    fn reply(&mut self, dialog: &Dialog) -> Option<Answer> {
        self.asked.push(dialog.clone());
        match (dialog, self.next(dialog.title())) {
            (Dialog::Select { .. }, Do::Select(index)) => Some(Answer::Select { index }),
            (Dialog::Confirm { .. }, Do::Confirm(confirmed)) => Some(Answer::Confirm { confirmed }),
            (Dialog::Input { .. }, Do::Input(text)) => Some(Answer::Input {
                text: text.to_owned(),
            }),
            (Dialog::Secret { .. }, Do::Secret(text)) => Some(Answer::Secret {
                text: text.to_owned(),
            }),
            (_, Do::Cancel) => None,
            (dialog, other) => panic!("{other:?} does not answer {dialog:?}"),
        }
    }

    pub(crate) fn titles(&self) -> Vec<&str> {
        self.asked.iter().map(Dialog::title).collect()
    }
}

impl Interface for User {
    fn ask(&mut self, dialog: &Dialog) -> impl Future<Output = io::Result<Option<Answer>>> {
        std::future::ready(Ok(self.reply(dialog)))
    }

    fn choose_model(
        &mut self,
        choices: Vec<ModelChoice>,
        _current: Option<Selection>,
    ) -> impl Future<Output = io::Result<Option<Selection>>> {
        let chosen = match self.next("a model") {
            Do::Model(model, level) => {
                let offered: Vec<_> = choices
                    .iter()
                    .map(|choice| choice.reference.to_string())
                    .collect();
                let Some(chosen) = choices
                    .iter()
                    .find(|choice| choice.reference.to_string() == model)
                else {
                    panic!("{model} is not among {offered:?}");
                };
                Some(Selection {
                    model: chosen.reference.clone(),
                    level,
                })
            }
            Do::Cancel => None,
            other @ (Do::Select(_)
            | Do::Confirm(_)
            | Do::Input(_)
            | Do::Secret(_)
            | Do::Theme(_)) => {
                panic!("{other:?} does not choose a model")
            }
        };
        std::future::ready(Ok(chosen))
    }

    fn choose_theme(
        &mut self,
        _current: &Theme,
    ) -> impl Future<Output = io::Result<Option<&'static BundledTheme>>> {
        let chosen = match self.next("a theme") {
            Do::Theme(id) => {
                let Some(chosen) = BundledTheme::find(id) else {
                    panic!("{id} is not a bundled theme");
                };
                Some(chosen)
            }
            Do::Cancel => None,
            other @ (Do::Select(_)
            | Do::Confirm(_)
            | Do::Input(_)
            | Do::Secret(_)
            | Do::Model(..)) => panic!("{other:?} does not choose a theme"),
        };
        std::future::ready(Ok(chosen))
    }

    async fn serve<R>(
        &mut self,
        ui: &mut Ui,
        _cancel: &Cancel,
        work: impl Future<Output = R>,
    ) -> io::Result<R> {
        tokio::pin!(work);
        loop {
            tokio::select! {
                done = &mut work => return Ok(done),
                event = ui.next() => match event {
                    UiEvent::Ask(request) => match self.reply(&request.dialog) {
                        Some(answer) => request.answer(answer),
                        None => request.cancel(),
                    },
                    UiEvent::Login { notice, .. } => self.said.push(format!("{notice:?}")),
                    UiEvent::Notify { text, .. } => self.said.push(text),
                    UiEvent::Status { .. } | UiEvent::Widget { .. } | UiEvent::Unshown { .. } => {}
                },
            }
        }
    }

    fn note(&mut self, text: &str) -> io::Result<()> {
        self.said.push(text.to_owned());
        Ok(())
    }
}
