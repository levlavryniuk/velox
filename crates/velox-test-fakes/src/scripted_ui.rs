//! A stand-in for the user at the Front-end seam: answers the dialogs plugins open from a script
//! and keeps what they showed.

use std::collections::VecDeque;
use std::future::Future;
use std::time::Duration;

use velox_engine::{DialogRequest, Ui, UiEvent};
use velox_protocol::{Answer, Dialog, LoginNotice, NotifyLevel, QuestionnaireAnswer, StyledLine};

/// What the user does with one dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Respond {
    /// Chooses the option at this index of a select.
    Select(usize),
    /// Answers a confirm.
    Confirm(bool),
    /// Types this into an input.
    Input(String),
    /// Types this into a secret input.
    Secret(String),
    /// Submits these answers to a questionnaire.
    Questionnaire(QuestionnaireAnswer),
    /// Dismisses the dialog.
    Cancel,
    /// Never sees the dialog, as when the Front-end goes away before its turn.
    NotShown,
    /// Answers that the dialog's timeout ran out, without waiting for the clock.
    TimeOut,
}

/// A dialog that was put to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The plugin that asked.
    pub plugin: String,
    /// The question.
    pub dialog: Dialog,
    /// The timeout the plugin set.
    pub timeout: Option<Duration>,
}

/// What a plugin showed the user without asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// A notification.
    Notify {
        /// The plugin that sent it.
        plugin: String,
        /// How much it matters.
        level: NotifyLevel,
        /// What it said.
        text: String,
    },
    /// A provider said how its login was going.
    Login {
        /// The plugin whose provider it is.
        plugin: String,
        /// What it said.
        notice: LoginNotice,
    },
    /// A status was set, or removed when `text` is `None`.
    Status {
        /// The plugin whose status it is.
        plugin: String,
        /// Which of its statuses.
        key: String,
        /// What it says.
        text: Option<String>,
    },
    /// A widget was set, or removed when there are no lines.
    Widget {
        /// The plugin whose widget it is.
        plugin: String,
        /// Which of its widgets.
        key: String,
        /// What it shows.
        lines: Vec<StyledLine>,
    },
}

/// The user, as a script: each dialog gets the next [`Respond`], and a dialog with none left
/// fails the test, because nobody said what the user would do.
pub struct ScriptedUi {
    ui: Ui,
    script: VecDeque<Respond>,
    asked: Vec<Asked>,
    unshown: Vec<Asked>,
    shown: Vec<Shown>,
    /// How long the user takes to respond.
    delay: Duration,
}

impl ScriptedUi {
    /// A user who responds to the dialogs of `ui` as `script` says, in order.
    #[must_use]
    pub fn new(ui: Ui, script: impl IntoIterator<Item = Respond>) -> Self {
        Self {
            ui,
            script: script.into_iter().collect(),
            asked: Vec::new(),
            unshown: Vec::new(),
            shown: Vec::new(),
            delay: Duration::ZERO,
        }
    }

    /// The same user, who takes `delay` to respond to each dialog.
    #[must_use]
    pub fn after(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Runs `work` while the user responds to the dialogs it opens, and returns what it did.
    /// Whatever plugins showed before it finished has been taken in when this returns.
    pub async fn serve<T>(&mut self, work: impl Future<Output = T>) -> T {
        tokio::pin!(work);
        loop {
            tokio::select! {
                done = &mut work => {
                    self.take_in_what_is_waiting();
                    return done;
                }
                event = self.ui.next() => self.take_in(event),
            }
        }
    }

    /// The dialogs that were put to the user, in order.
    #[must_use]
    pub fn asked(&self) -> &[Asked] {
        &self.asked
    }

    /// The dialogs of kinds this user's Front-end does not draw, which were never put to them,
    /// in order. Their timeouts are not kept.
    #[must_use]
    pub fn unshown(&self) -> &[Asked] {
        &self.unshown
    }

    /// What plugins showed without asking, in order.
    #[must_use]
    pub fn shown(&self) -> &[Shown] {
        &self.shown
    }

    /// The text of every notification, in order.
    #[must_use]
    pub fn notices(&self) -> Vec<&str> {
        self.shown
            .iter()
            .filter_map(|shown| match shown {
                Shown::Notify { text, .. } => Some(text.as_str()),
                Shown::Login { .. } | Shown::Status { .. } | Shown::Widget { .. } => None,
            })
            .collect()
    }

    fn take_in_what_is_waiting(&mut self) {
        while let Some(event) = self.ui.try_next() {
            self.take_in(event);
        }
    }

    fn take_in(&mut self, event: UiEvent) {
        match event {
            UiEvent::Notify {
                plugin,
                level,
                text,
            } => self.shown.push(Shown::Notify {
                plugin,
                level,
                text,
            }),
            UiEvent::Login { plugin, notice } => {
                self.shown.push(Shown::Login { plugin, notice });
            }
            UiEvent::Status { plugin, key, text } => {
                self.shown.push(Shown::Status { plugin, key, text });
            }
            UiEvent::Widget { plugin, key, lines } => {
                self.shown.push(Shown::Widget { plugin, key, lines });
            }
            UiEvent::Ask(request) => self.respond(request),
            UiEvent::Unshown { plugin, dialog } => self.unshown.push(Asked {
                plugin,
                dialog,
                timeout: None,
            }),
        }
    }

    #[expect(
        clippy::panic,
        reason = "test support: a dialog nobody scripted should fail the test loudly"
    )]
    fn respond(&mut self, request: DialogRequest) {
        let asked = Asked {
            plugin: request.plugin.clone(),
            dialog: request.dialog.clone(),
            timeout: request.timeout,
        };
        let Some(response) = self.script.pop_front() else {
            panic!("a dialog nobody scripted a response to: {asked:?}");
        };
        response.check_answers(&asked.dialog);
        self.asked.push(asked);
        if self.delay.is_zero() {
            response.deliver(request);
        } else {
            let delay = self.delay;
            tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                response.deliver(request);
            });
        }
    }
}

impl Respond {
    /// Fails the test unless this is something one can do with `dialog`.
    fn check_answers(&self, dialog: &Dialog) {
        let fits = matches!(
            (dialog, self),
            (Dialog::Select { .. }, Self::Select(_))
                | (Dialog::Confirm { .. }, Self::Confirm(_))
                | (Dialog::Input { .. }, Self::Input(_))
                | (Dialog::Secret { .. }, Self::Secret(_))
                | (Dialog::Questionnaire { .. }, Self::Questionnaire(_))
                | (_, Self::Cancel | Self::NotShown | Self::TimeOut)
        );
        assert!(fits, "{self:?} does not answer {dialog:?}");
    }

    fn deliver(self, request: DialogRequest) {
        match self {
            Self::Select(index) => request.answer(Answer::Select { index }),
            Self::Confirm(confirmed) => request.answer(Answer::Confirm { confirmed }),
            Self::Input(text) => request.answer(Answer::Input { text }),
            Self::Secret(text) => request.answer(Answer::Secret { text }),
            Self::Questionnaire(answer) => request.answer(Answer::Questionnaire(answer)),
            Self::Cancel => request.cancel(),
            // A request let go before it is shown answers so itself.
            Self::NotShown => drop(request),
            Self::TimeOut => request.time_out(),
        }
    }
}
