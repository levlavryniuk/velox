//! The choices the reserved commands put to the user: which model, how hard it thinks, which
//! session. Each is a [`Picker`] with its own entries and its own result.

use std::time::SystemTime;

use crossterm::event::KeyEvent;
use velox_engine::{Favourite, ModelChoice, ModelRef, Preset, ProviderLogin, SessionInfo};
use velox_protocol::{AuthMethod, TextWithImages, ThinkingLevel};

use crate::amend::Candidate;
use crate::app::Action;
use crate::keymap::Keymap;
use crate::model_picker::{ModelPick, ModelPicker};
use crate::picker::{Entry, Pick, Picker, View};
use crate::theme::{BundledTheme, Theme};
use crate::theme_picker;

/// What a key did to a dialog.
pub(crate) enum Outcome {
    /// The dialog is still open.
    Open,
    /// The user gave up.
    Closed,
    /// The user chose; the dialog is done and this is what it asked for.
    Chose(Action),
    /// The user chose a message to amend: its number and the message the session holds.
    Amend {
        index: usize,
        message: TextWithImages,
    },
    /// The user's choice leads to a question of this dialog.
    Next(Dialog),
    /// The user asked for something that is done while the dialog stays open.
    Meanwhile(Action),
}

/// What a provider is picked for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    LogIn,
    LogOut,
}

/// What the user can pick to log in to or out of.
#[derive(Clone)]
pub(crate) enum Account {
    /// A provider of a plugin that is loaded.
    Provider(ProviderLogin),
    /// A provider that is not set up yet, which choosing enables first.
    Preset(Preset),
}

/// A choice being put to the user.
pub(crate) enum Dialog {
    /// A model to stage for the next message.
    Model(ModelPicker),
    /// A thinking level, for `model` when picking one for a model, else for the model the next
    /// message asks for.
    Level {
        model: Option<ModelRef>,
        picker: Picker<ThinkingLevel>,
    },
    Session(Picker<String>),
    /// A user message to amend, as its number and what the session holds of it.
    Amend(Picker<(usize, TextWithImages)>),
    /// A provider to log in to or out of.
    Provider {
        purpose: Purpose,
        picker: Picker<Account>,
    },
    /// A way to log in to `provider`.
    Method {
        provider: String,
        picker: Picker<AuthMethod>,
    },
    /// A bundled theme to pin in the theme file.
    Theme(Picker<&'static BundledTheme>),
}

impl Dialog {
    /// The models to choose from, with `current` under the cursor, as when a default is chosen
    /// before there is a session to have favourites. `None` when there are none.
    pub(crate) fn models(choices: &[ModelChoice], current: &ModelRef) -> Option<Self> {
        (!choices.is_empty()).then(|| Self::Model(ModelPicker::new(choices, None, current)))
    }

    /// The models to choose from, the user's `favourites` first and with the means to mark and
    /// unmark them, and `current` under the cursor. `None` when there is nothing to choose.
    pub(crate) fn models_with_favourites(
        choices: &[ModelChoice],
        favourites: &[Favourite],
        current: &ModelRef,
    ) -> Option<Self> {
        (!choices.is_empty() || !favourites.is_empty())
            .then(|| Self::Model(ModelPicker::new(choices, Some(favourites), current)))
    }

    /// Lists the models again as `favourites` have them, when the models are what is open.
    pub(crate) fn regroup_models(&mut self, choices: &[ModelChoice], favourites: &[Favourite]) {
        if let Self::Model(picker) = self {
            picker.regroup(choices, favourites);
        }
    }

    /// The thinking levels to pick from, with `current` under the cursor.
    pub(crate) fn levels(
        supported: &[ThinkingLevel],
        current: ThinkingLevel,
        model: Option<ModelRef>,
    ) -> Self {
        let selected = supported
            .iter()
            .position(|level| *level == current)
            .unwrap_or_default();
        let entries = supported
            .iter()
            .map(|level| Entry {
                label: level.name().to_owned(),
                note: String::new(),
                detail: Vec::new(),
                trail: Vec::new(),
                value: *level,
            })
            .collect();
        let title = match &model {
            Some(model) => format!("Thinking level for {model}"),
            None => "Thinking level".to_owned(),
        };
        Self::Level {
            model,
            picker: Picker::new(&title, entries, selected),
        }
    }

    /// The sessions to resume, in the order given.
    pub(crate) fn sessions(sessions: &[SessionInfo]) -> Self {
        let now = SystemTime::now();
        let entries = sessions
            .iter()
            .map(|info| Entry {
                label: if info.preview.is_empty() {
                    "(no messages yet)".to_owned()
                } else {
                    info.preview.clone()
                },
                note: session_note(info, now),
                detail: Vec::new(),
                trail: Vec::new(),
                value: info.id.clone(),
            })
            .collect();
        Self::Session(Picker::new("Resume a session", entries, 0))
    }

    /// The user messages to amend, in the order given.
    pub(crate) fn messages(candidates: Vec<Candidate>) -> Self {
        let entries = candidates
            .into_iter()
            .map(|candidate| {
                let lines = candidate
                    .shown
                    .lines()
                    .filter(|line| !line.trim().is_empty());
                Entry {
                    label: lines.clone().next().unwrap_or_default().trim().to_owned(),
                    note: message_note(candidate.index, lines.count()),
                    detail: Vec::new(),
                    trail: Vec::new(),
                    value: (candidate.index, candidate.stored),
                }
            })
            .collect();
        Self::Amend(Picker::new("Amend a message", entries, 0))
    }

    /// The providers to log in to, then the `presets` that are not set up yet; `None` when there
    /// is neither.
    pub(crate) fn logins(providers: Vec<ProviderLogin>, presets: Vec<Preset>) -> Option<Self> {
        let known = providers.into_iter().map(|login| Entry {
            label: login.provider.clone(),
            note: provider_note(&login),
            detail: Vec::new(),
            trail: Vec::new(),
            value: Account::Provider(login),
        });
        let offered = presets.into_iter().map(|preset| Entry {
            label: preset.label.to_owned(),
            note: "not set up yet".to_owned(),
            detail: Vec::new(),
            trail: Vec::new(),
            value: Account::Preset(preset),
        });
        Self::accounts(Purpose::LogIn, known.chain(offered).collect())
    }

    /// The providers with a credential to forget; `None` when there are none.
    pub(crate) fn logouts(providers: Vec<ProviderLogin>) -> Option<Self> {
        let logged_in = providers
            .into_iter()
            .filter(|login| login.logged_in)
            .map(|login| Entry {
                label: login.provider.clone(),
                note: provider_note(&login),
                detail: Vec::new(),
                trail: Vec::new(),
                value: Account::Provider(login),
            });
        Self::accounts(Purpose::LogOut, logged_in.collect())
    }

    fn accounts(purpose: Purpose, entries: Vec<Entry<Account>>) -> Option<Self> {
        let title = match purpose {
            Purpose::LogIn => "Log in to a provider",
            Purpose::LogOut => "Log out of a provider",
        };
        (!entries.is_empty()).then(|| Self::Provider {
            purpose,
            picker: Picker::new(title, entries, 0),
        })
    }

    fn methods(provider: String, methods: Vec<AuthMethod>) -> Self {
        let entries = methods
            .into_iter()
            .map(|method| Entry {
                label: method.name().to_owned(),
                note: String::new(),
                detail: Vec::new(),
                trail: Vec::new(),
                value: method,
            })
            .collect();
        let title = format!("Log in to {provider} with");
        Self::Method {
            provider,
            picker: Picker::new(&title, entries, 0),
        }
    }

    /// The bundled themes to choose from, with the one `current` is built on under the cursor.
    pub(crate) fn themes(current: &Theme) -> Self {
        Self::Theme(theme_picker::picker(current))
    }

    pub(crate) fn handle(&mut self, key: KeyEvent, keymap: &Keymap) -> Outcome {
        match self {
            Self::Model(picker) => match picker.handle(key, keymap) {
                ModelPick::Open => Outcome::Open,
                ModelPick::Cancelled => Outcome::Closed,
                ModelPick::Scrolled(way) => Outcome::Meanwhile(Action::Scroll(way)),
                ModelPick::Chosen(model) => Outcome::Chose(Action::SetModel { model, level: None }),
                ModelPick::Toggled(model) => Outcome::Meanwhile(Action::ToggleFavourite(model)),
            },
            Self::Level { model, picker } => settle(picker.handle(key, keymap), |level| {
                Outcome::Chose(match model.take() {
                    Some(model) => Action::SetModel {
                        model,
                        level: Some(level),
                    },
                    None => Action::SetThinking(level),
                })
            }),
            Self::Session(picker) => settle(picker.handle(key, keymap), |id| {
                Outcome::Chose(Action::Resume(id))
            }),
            Self::Amend(picker) => settle(picker.handle(key, keymap), |(index, message)| {
                Outcome::Amend { index, message }
            }),
            Self::Provider { purpose, picker } => {
                settle(picker.handle(key, keymap), |account| match account {
                    Account::Provider(login) => Self::after_provider(*purpose, login),
                    Account::Preset(preset) => Outcome::Chose(Action::Enable(preset)),
                })
            }
            Self::Method { provider, picker } => settle(picker.handle(key, keymap), |method| {
                Outcome::Chose(Action::Login {
                    provider: std::mem::take(provider),
                    method,
                })
            }),
            Self::Theme(picker) => settle(picker.handle(key, keymap), |theme| {
                Outcome::Chose(Action::SetTheme(theme))
            }),
        }
    }

    /// Adds pasted text to the filter.
    pub(crate) fn paste(&mut self, text: &str) {
        match self {
            Self::Model(picker) => picker.paste(text),
            Self::Level { picker, .. } => picker.paste(text),
            Self::Session(picker) => picker.paste(text),
            Self::Amend(picker) => picker.paste(text),
            Self::Provider { picker, .. } => picker.paste(text),
            Self::Method { picker, .. } => picker.paste(text),
            Self::Theme(picker) => picker.paste(text),
        }
    }

    /// What logging in to `login` asks next: which way, unless it has only one.
    pub(crate) fn after_login_chosen(login: ProviderLogin) -> Outcome {
        Self::after_provider(Purpose::LogIn, login)
    }

    /// A provider to log out of is done with; one to log in to asks which way, unless it has
    /// only one.
    fn after_provider(purpose: Purpose, login: ProviderLogin) -> Outcome {
        let ProviderLogin {
            provider, methods, ..
        } = login;
        if purpose == Purpose::LogOut {
            return Outcome::Chose(Action::Logout(provider));
        }
        match <[AuthMethod; 1]>::try_from(methods) {
            Ok([method]) => Outcome::Chose(Action::Login { provider, method }),
            Err(methods) => Outcome::Next(Self::methods(provider, methods)),
        }
    }

    pub(crate) fn view(&self, width: usize, height: usize, keymap: &Keymap) -> View {
        match self {
            Self::Model(picker) => picker.view(width, height, keymap),
            Self::Level { picker, .. } => picker.view(width, height, keymap),
            Self::Session(picker) => picker.view(width, height, keymap),
            Self::Amend(picker) => picker.view(width, height, keymap),
            Self::Provider { picker, .. } => picker.view(width, height, keymap),
            Self::Method { picker, .. } => picker.view(width, height, keymap),
            Self::Theme(picker) => picker.view(width, height, keymap),
        }
    }
}

/// What a key did to one of the pickers, `chosen` saying what choosing its value comes to. The
/// conversation behind it scrolls while it stays open.
fn settle<T>(pick: Pick<T>, chosen: impl FnOnce(T) -> Outcome) -> Outcome {
    match pick {
        Pick::Open => Outcome::Open,
        Pick::Cancelled => Outcome::Closed,
        Pick::Scrolled(way) => Outcome::Meanwhile(Action::Scroll(way)),
        Pick::Chosen(value) => chosen(value),
    }
}

/// The ways to log in to a provider, and that the user already has.
fn provider_note(login: &ProviderLogin) -> String {
    let methods: Vec<_> = login.methods.iter().map(AuthMethod::name).collect();
    let methods = methods.join(" · ");
    if login.logged_in {
        format!("logged in · {methods}")
    } else {
        methods
    }
}

/// `#3`, and how many more lines the message has when it has several.
fn message_note(index: usize, lines: usize) -> String {
    match lines {
        0 | 1 => format!("#{}", index + 1),
        lines => format!("#{} · {lines} lines", index + 1),
    }
}

/// `3 messages · 2h ago`, or that the session is open in another velox and resumes as a copy.
fn session_note(info: &SessionInfo, now: SystemTime) -> String {
    let count = match info.message_count {
        1 => "1 message".to_owned(),
        count => format!("{count} messages"),
    };
    let age = ago(info.modified, now);
    if info.locked {
        format!("in use elsewhere, resumes as a copy · {count} · {age}")
    } else {
        format!("{count} · {age}")
    }
}

/// How long before `now` that `then` was, in the largest whole unit.
fn ago(then: SystemTime, now: SystemTime) -> String {
    let seconds = now.duration_since(then).unwrap_or_default().as_secs();
    match seconds {
        0..60 => "just now".to_owned(),
        60..3_600 => format!("{}m ago", seconds / 60),
        3_600..86_400 => format!("{}h ago", seconds / 3_600),
        _ => format!("{}d ago", seconds / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn an_age_is_in_the_largest_whole_unit() {
        let now = SystemTime::now();
        let before = |seconds| now - Duration::from_secs(seconds);

        assert_eq!(ago(before(5), now), "just now");
        assert_eq!(ago(before(150), now), "2m ago");
        assert_eq!(ago(before(7_300), now), "2h ago");
        assert_eq!(ago(before(200_000), now), "2d ago");
    }
}
