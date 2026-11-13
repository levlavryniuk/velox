//! The parameterized key actions: `run_command`, `select_model` and `set_thinking`. Each carries
//! the target it aims at, which is why they have no id of their own among the actions of the
//! catalog and no keys out of the box: the user writes both in `keybinds.toml`.

use std::fmt;

use velox_engine::ModelRef;
use velox_protocol::ThinkingLevel;

use super::key::Key;

/// Which parameterized action a binding is of; the id the user writes it under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Parameterized {
    RunCommand,
    SelectModel,
    SetThinking,
}

impl Parameterized {
    /// The kinds of binding, in the order the docs list them.
    pub(crate) const ALL: [Self; 3] = [Self::RunCommand, Self::SelectModel, Self::SetThinking];

    /// The id the action has in `[app]`.
    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::RunCommand => "run_command",
            Self::SelectModel => "select_model",
            Self::SetThinking => "set_thinking",
        }
    }

    /// The fields a table of this action has besides `keys`, required ones first.
    pub(super) const fn fields(self) -> &'static [&'static str] {
        match self {
            Self::RunCommand => &["command", "args"],
            Self::SelectModel => &["model", "level"],
            Self::SetThinking => &["level"],
        }
    }
}

/// What a bound key aims at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    /// Runs a Command, a reserved one, a plugin's or a skill, as if `/name args` had been
    /// submitted, and leaves the draft and its history alone.
    Command { name: String, args: String },
    /// Stages the model for the next message, at the level when there is one.
    Model {
        model: ModelRef,
        level: Option<ThinkingLevel>,
    },
    /// Stages the level for the next message.
    Thinking(ThinkingLevel),
}

/// Which of a keymap's [targets](Target) a key action is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct TargetId(pub(super) usize);

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Command { name, args } if args.is_empty() => write!(f, "/{name}"),
            Self::Command { name, args } => write!(f, "/{name} {args}"),
            Self::Model { model, level: None } => write!(f, "{model}"),
            Self::Model {
                model,
                level: Some(level),
            } => write!(f, "{model} at {}", level.name()),
            Self::Thinking(level) => write!(f, "thinking {}", level.name()),
        }
    }
}

/// A target the user bound keys to.
#[derive(Debug, Clone)]
pub(crate) struct Binding {
    pub(crate) kind: Parameterized,
    pub(crate) target: Target,
    pub(crate) keys: Vec<Key>,
}
