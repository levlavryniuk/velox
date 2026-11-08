//! The parameterized key actions, such as `run_command`. Each carries the target it aims at,
//! which is why they have no id of their own among the actions of the catalog and no keys out of
//! the box: the user writes both in `keybinds.toml`.

/// Which parameterized action a binding is of; the id the user writes it under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Parameterized {
    RunCommand,
}

impl Parameterized {
    /// The kinds of binding, in the order the docs list them.
    pub(super) const ALL: [Self; 1] = [Self::RunCommand];

    /// The id the action has in `[app]`.
    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::RunCommand => "run_command",
        }
    }

    /// The fields a table of this action has besides `keys`, required ones first.
    pub(super) const fn fields(self) -> &'static [&'static str] {
        match self {
            Self::RunCommand => &["command", "args"],
        }
    }
}

/// What a bound key aims at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    /// Runs a Command, a reserved one, a plugin's or a skill, as if `/name args` had been
    /// submitted, and leaves the draft and its history alone.
    Command { name: String, args: String },
}

/// Which of a keymap's [targets](Target) a key action is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct TargetId(pub(super) usize);
