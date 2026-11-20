//! Commands: what the user runs by typing a slash.
//!
//! Three kinds share one namespace. The Core reserves a few names for itself and a Front-end
//! carries them out, plugins contribute commands the Core runs, and every skill is a command that
//! expands to a message. Where names clash, reserved wins over a plugin's, and a plugin's wins
//! over a skill.

use std::sync::Arc;

use velox_plugin::{Cancel, CommandCx, Plugin};
use velox_protocol::{CommandDeclaration, Completion};

use crate::load::collision_warning;

/// The reserved commands a Front-end can carry out today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    /// Log in to a provider.
    Login,
    /// Forget a provider's credential.
    Logout,
    /// Choose the model for the next message.
    Model,
    /// Choose the thinking level for the next message.
    Thinking,
    /// Start a new session.
    New,
    /// Resume an earlier session.
    Resume,
    /// Edit an earlier user message and run again from it.
    Amend,
    /// Reload the config and the plugins.
    Reload,
    /// Show the keys the Front-end responds to.
    Keymap,
    /// Choose the Front-end's theme.
    Theme,
    /// Leave velox.
    Quit,
}

impl Builtin {
    const ALL: [Self; 11] = [
        Self::Model,
        Self::Thinking,
        Self::New,
        Self::Resume,
        Self::Amend,
        Self::Reload,
        Self::Keymap,
        Self::Theme,
        Self::Login,
        Self::Logout,
        Self::Quit,
    ];

    /// Whether the Core keeps `name` for itself, so that no plugin takes it.
    fn is_reserved(name: &str) -> bool {
        Self::ALL.iter().any(|builtin| builtin.name() == name)
    }

    /// What the user types after the slash.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Logout => "logout",
            Self::Model => "model",
            Self::Thinking => "thinking",
            Self::New => "new",
            Self::Resume => "resume",
            Self::Amend => "amend",
            Self::Reload => "reload",
            Self::Keymap => "keymap",
            Self::Theme => "theme",
            Self::Quit => "quit",
        }
    }

    /// What the user is told it does.
    #[must_use]
    pub fn description(self) -> &'static str {
        match self {
            Self::Login => "Log in to a provider",
            Self::Logout => "Forget a provider's credential",
            Self::Model => "Choose the next message's model",
            Self::Thinking => "Choose the next message's thinking level",
            Self::New => "Start a new session",
            Self::Resume => "Resume an earlier session",
            Self::Amend => "Edit an earlier message",
            Self::Reload => "Reload the config and the plugins",
            Self::Keymap => "Show the keys velox responds to",
            Self::Theme => "Choose the colours velox draws in",
            Self::Quit => "Leave velox",
        }
    }
}

/// How long a plugin gets to complete a command's arguments before the user is shown nothing.
const COMPLETION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Where a command comes from, which says who carries it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    /// Reserved by the Core; the Front-end carries it out with the Core's session and model
    /// methods.
    Reserved(Builtin),
    /// Contributed by a plugin; [`Core::run_command`](crate::Core::run_command) runs it.
    Plugin,
    /// A skill; typing it sends the skill's instructions as a message, which
    /// [`Core::submit`](crate::Core::submit) and [`Core::steer`](crate::Core::steer) expand.
    Skill,
}

/// A command the user can type, as completion lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandInfo {
    /// What follows the slash.
    pub name: String,
    /// What it does.
    pub description: String,
    /// Who carries it out.
    pub kind: CommandKind,
    /// Whether [`Core::complete`](crate::Core::complete) can offer its arguments.
    pub completes: bool,
}

/// Why a plugin command did not run to completion.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommandError {
    /// No plugin contributes a command with this name.
    #[error("unknown command `/{name}`")]
    Unknown {
        /// The name that was asked for.
        name: String,
    },
    /// The command ran and failed.
    #[error("/{name}: {message}")]
    Failed {
        /// The command.
        name: String,
        /// What the plugin said.
        message: String,
    },
}

/// Splits `/name arguments` into the name and the trimmed arguments. `None` for text that does not
/// start with a slash and a name.
#[must_use]
pub fn split_command(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    (!name.is_empty()).then(|| (name, args.trim()))
}

struct Registered {
    owner: String,
    plugin: Arc<dyn Plugin>,
    declaration: CommandDeclaration,
}

/// The plugin commands contributed so far, in config order; the first plugin to offer a name
/// keeps it.
#[derive(Default)]
pub(crate) struct Commands {
    registered: Vec<Registered>,
}

impl Commands {
    /// Registers `declaration` as contributed by plugin `owner`.
    ///
    /// Returns a warning instead when the name is reserved or an earlier plugin offers it.
    pub(crate) fn register(
        &mut self,
        owner: &str,
        plugin: &Arc<dyn Plugin>,
        declaration: CommandDeclaration,
    ) -> Option<String> {
        if Builtin::is_reserved(&declaration.name) {
            return Some(format!(
                "plugin `{owner}`: command `{}` dropped, velox reserves the name",
                declaration.name
            ));
        }
        if let Some(first) = self.get(&declaration.name) {
            return Some(collision_warning(
                owner,
                "command",
                &declaration.name,
                &first.owner,
            ));
        }
        self.registered.push(Registered {
            owner: owner.to_owned(),
            plugin: Arc::clone(plugin),
            declaration,
        });
        None
    }

    fn get(&self, name: &str) -> Option<&Registered> {
        self.registered
            .iter()
            .find(|command| command.declaration.name == name)
    }

    /// Whether `name` is a reserved or plugin command, so that a skill of that name is hidden.
    pub(crate) fn shadows_skill(&self, name: &str) -> bool {
        Builtin::is_reserved(name) || self.get(name).is_some()
    }

    /// The reserved commands, then the plugins', each in its own order.
    pub(crate) fn list(&self) -> impl Iterator<Item = CommandInfo> {
        let built_in = Builtin::ALL.into_iter().map(|builtin| CommandInfo {
            name: builtin.name().to_owned(),
            description: builtin.description().to_owned(),
            kind: CommandKind::Reserved(builtin),
            completes: false,
        });
        let plugins = self.registered.iter().map(|command| CommandInfo {
            name: command.declaration.name.clone(),
            description: command.declaration.description.clone(),
            kind: CommandKind::Plugin,
            completes: command.declaration.completes,
        });
        built_in.chain(plugins)
    }

    /// Runs the plugin command `name`; `cancel` tells it to stop early.
    pub(crate) async fn run(
        &self,
        name: &str,
        args: &str,
        cancel: &Cancel,
    ) -> Result<(), CommandError> {
        let command = self.get(name).ok_or_else(|| CommandError::Unknown {
            name: name.to_owned(),
        })?;
        let cx = CommandCx::new(cancel.clone());
        command
            .plugin
            .run_command(name, args, &cx)
            .await
            .map_err(|error| CommandError::Failed {
                name: name.to_owned(),
                message: error.message,
            })
    }

    /// What the plugin offers to finish the arguments of `name`: nothing for a command that does
    /// not complete, and nothing from a plugin that takes too long.
    pub(crate) async fn complete(
        &self,
        name: &str,
        prefix: &str,
        cancel: &Cancel,
    ) -> Vec<Completion> {
        let Some(command) = self
            .get(name)
            .filter(|command| command.declaration.completes)
        else {
            return Vec::new();
        };
        let cx = CommandCx::new(cancel.clone());
        let asking = command.plugin.complete(name, prefix, &cx);
        tokio::time::timeout(COMPLETION_TIMEOUT, asking)
            .await
            .unwrap_or_default()
    }
}
