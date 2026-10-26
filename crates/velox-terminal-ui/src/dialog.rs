//! The choices the reserved commands put to the user: which model, how hard it thinks, which
//! session. Each is a [`Picker`] with its own entries and its own result.

use std::time::SystemTime;

use crossterm::event::KeyEvent;
use velox_engine::{ModelChoice, ModelRef, Preset, ProviderLogin, Selection, SessionInfo};
use velox_protocol::{AuthMethod, Modality, Model, ThinkingLevel};

use crate::amend::Candidate;
use crate::app::Action;
use crate::footer::tokens;
use crate::picker::{Entry, Pick, Picker, View};
use crate::style::{Line, Role, Span, Style};

/// What a key did to a dialog.
pub(crate) enum Outcome {
    /// The dialog is still open.
    Open,
    /// The user gave up.
    Closed,
    /// The user chose; the dialog is done and this is what it asked for.
    Chose(Action),
    /// The user chose a message to amend: its number and the text the session holds.
    Amend { index: usize, text: String },
    /// The user chose a model that has thinking levels to choose among, which this dialog asks
    /// next.
    Next(Dialog),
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
    /// A model to switch to. `level` is the thinking level in use, which the level picker that
    /// may follow starts from.
    Model {
        picker: Picker<ModelChoice>,
        level: ThinkingLevel,
    },
    /// A thinking level, for `model` when switching to it, else for the model in use.
    Level {
        model: Option<ModelRef>,
        picker: Picker<ThinkingLevel>,
    },
    Session(Picker<String>),
    /// A user message to amend, as its number and stored text.
    Amend(Picker<(usize, String)>),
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
}

impl Dialog {
    /// The models to switch to, with `current` under the cursor. `None` when there are none.
    pub(crate) fn models(choices: Vec<ModelChoice>, current: &Selection) -> Option<Self> {
        let selected = choices
            .iter()
            .position(|choice| choice.reference == current.model)
            .unwrap_or_default();
        let entries: Vec<_> = choices
            .into_iter()
            .map(|choice| Entry {
                label: choice.reference.to_string(),
                note: tokens(u64::from(choice.model.context_window)),
                detail: model_detail(&choice.model),
                value: choice,
            })
            .collect();
        (!entries.is_empty()).then(|| Self::Model {
            picker: Picker::new("Model", entries, selected),
            level: current.level,
        })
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
            value: Account::Provider(login),
        });
        let offered = presets.into_iter().map(|preset| Entry {
            label: preset.label.to_owned(),
            note: "not set up yet".to_owned(),
            detail: Vec::new(),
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
                value: method,
            })
            .collect();
        let title = format!("Log in to {provider} with");
        Self::Method {
            provider,
            picker: Picker::new(&title, entries, 0),
        }
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> Outcome {
        match self {
            Self::Model { picker, level } => match picker.handle(key) {
                Pick::Open => Outcome::Open,
                Pick::Cancelled => Outcome::Closed,
                Pick::Chosen(choice) => Self::after_model(choice, *level),
            },
            Self::Level { model, picker } => match picker.handle(key) {
                Pick::Open => Outcome::Open,
                Pick::Cancelled => Outcome::Closed,
                Pick::Chosen(level) => Outcome::Chose(match model.take() {
                    Some(model) => Action::SetModel {
                        model,
                        level: Some(level),
                    },
                    None => Action::SetThinking(level),
                }),
            },
            Self::Session(picker) => match picker.handle(key) {
                Pick::Open => Outcome::Open,
                Pick::Cancelled => Outcome::Closed,
                Pick::Chosen(id) => Outcome::Chose(Action::Resume(id)),
            },
            Self::Amend(picker) => match picker.handle(key) {
                Pick::Open => Outcome::Open,
                Pick::Cancelled => Outcome::Closed,
                Pick::Chosen((index, text)) => Outcome::Amend { index, text },
            },
            Self::Provider { purpose, picker } => match picker.handle(key) {
                Pick::Open => Outcome::Open,
                Pick::Cancelled => Outcome::Closed,
                Pick::Chosen(Account::Provider(login)) => Self::after_provider(*purpose, login),
                Pick::Chosen(Account::Preset(preset)) => Outcome::Chose(Action::Enable(preset)),
            },
            Self::Method { provider, picker } => match picker.handle(key) {
                Pick::Open => Outcome::Open,
                Pick::Cancelled => Outcome::Closed,
                Pick::Chosen(method) => Outcome::Chose(Action::Login {
                    provider: std::mem::take(provider),
                    method,
                }),
            },
        }
    }

    /// Adds pasted text to the filter.
    pub(crate) fn paste(&mut self, text: &str) {
        match self {
            Self::Model { picker, .. } => picker.paste(text),
            Self::Level { picker, .. } => picker.paste(text),
            Self::Session(picker) => picker.paste(text),
            Self::Amend(picker) => picker.paste(text),
            Self::Provider { picker, .. } => picker.paste(text),
            Self::Method { picker, .. } => picker.paste(text),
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

    /// A model that reasons at several levels asks for one, starting from the level in use or
    /// the nearest the model has; any other is switched to as it is.
    fn after_model(choice: ModelChoice, in_use: ThinkingLevel) -> Outcome {
        let levels = &choice.model.thinking_levels;
        if levels.len() > 1 {
            let start = in_use.clamped_to(levels);
            Outcome::Next(Self::levels(levels, start, Some(choice.reference)))
        } else {
            Outcome::Chose(Action::SetModel {
                model: choice.reference,
                level: None,
            })
        }
    }

    pub(crate) fn view(&self, width: usize, height: usize) -> View {
        match self {
            Self::Model { picker, .. } => picker.view(width, height),
            Self::Level { picker, .. } => picker.view(width, height),
            Self::Session(picker) => picker.view(width, height),
            Self::Amend(picker) => picker.view(width, height),
            Self::Provider { picker, .. } => picker.view(width, height),
            Self::Method { picker, .. } => picker.view(width, height),
        }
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

/// What the detail pane says about `model`.
fn model_detail(model: &Model) -> Vec<Line> {
    let muted = Style::of(Role::Muted);
    let line = |text: String| Line::styled(&text, muted);
    let mut lines = vec![Line::new(vec![Span::new(&model.name, Style::PLAIN.bold())])];
    lines.push(line(format!(
        "context {} · output up to {}",
        tokens(u64::from(model.context_window)),
        tokens(u64::from(model.max_output))
    )));
    lines.push(line(match &model.cost {
        Some(cost) => format!(
            "${} in · ${} out · ${} cached, per 1M tokens",
            money(cost.rates.input),
            money(cost.rates.output),
            money(cost.rates.cache_read)
        ),
        None => "no cost rates".to_owned(),
    }));
    let vision = if model.input.contains(&Modality::Image) {
        "text and images"
    } else {
        "text only"
    };
    let levels = if model.thinking_levels.is_empty() {
        "no thinking".to_owned()
    } else {
        let names: Vec<_> = model.thinking_levels.iter().map(|l| l.name()).collect();
        format!("thinking: {}", names.join(", "))
    };
    lines.push(line(format!("{vision} · {levels}")));
    lines
}

/// A price in dollars without trailing zeros: `3`, `0.5`, `0.125`.
fn money(dollars: f64) -> String {
    let text = format!("{dollars:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// `#3`, and how many more lines the message has when it has several.
fn message_note(index: usize, lines: usize) -> String {
    match lines {
        0 | 1 => format!("#{}", index + 1),
        lines => format!("#{} · {lines} lines", index + 1),
    }
}

/// `3 messages · 2h ago`, or that the session is open in another velox.
fn session_note(info: &SessionInfo, now: SystemTime) -> String {
    let count = match info.message_count {
        1 => "1 message".to_owned(),
        count => format!("{count} messages"),
    };
    let age = ago(info.modified, now);
    if info.locked {
        format!("in use elsewhere · {count} · {age}")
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
    fn a_price_drops_its_trailing_zeros() {
        assert_eq!(money(3.0), "3");
        assert_eq!(money(0.5), "0.5");
        assert_eq!(money(0.125), "0.125");
    }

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
