//! What the user's reserved commands do: ask the Core to change the model, the thinking level or
//! the session, or to reload, and show the result.

use std::io::{self, Write};
use std::path::Path;

use velox_engine::{Config, Core, Events, ModelRef, Preset, Selection};
use velox_protocol::ThinkingLevel;

use crate::app::Action;
use crate::background::Commands;
use crate::dialog::Dialog;
use crate::keymap::Keymap;
use crate::tui::{Options, Tui};

impl<W: Write> Tui<W> {
    /// Carries out `action`, which needs the Core to answer or a command to be started.
    pub(crate) async fn carry_out(
        &mut self,
        core: &Core,
        options: &Options,
        commands: &mut Commands<'_>,
        action: Action,
    ) -> io::Result<()> {
        match action {
            Action::OpenModels => self.open_models(core),
            Action::OpenThinking => self.open_thinking(core),
            Action::OpenLogin => self.open_logins(core, options),
            Action::OpenLogout => self.open_logouts(core),
            Action::Logout(provider) => self.log_out(core, &provider).await,
            Action::OpenSessions => self.open_sessions(core).await,
            Action::OpenAmend => self.app.open_amend(&core.history().await),
            Action::NewSession => {
                let started = core.new_session().await;
                self.start_over(core, started.map(|()| Vec::new())).await?;
            }
            Action::Resume(id) => {
                let resumed = core.resume(&id).await;
                self.start_over(core, resumed).await?;
            }
            Action::Command { name, args } => self.start_command(commands, name, args),
            Action::Login { provider, method } => self.start_login(commands, provider, method),
            Action::Enable(preset) => {
                self.start_enable(commands, options.config_path.clone(), preset);
            }
            Action::CancelCommand => commands.cancel(),
            Action::Reload => self.reload(core, options).await,
            Action::SetModel { model, level } => self.set_model(core, &model, level).await,
            Action::SetThinking(level) => {
                core.set_thinking(level);
                self.show_selection(core, "Thinking");
            }
            Action::Submit(_)
            | Action::Steer(_)
            | Action::Abort
            | Action::Page(_)
            | Action::Quit
            | Action::Amend { .. } => {}
        }
        self.present()
    }

    /// Amends message `index` of the session into `text`, which aborts the run in progress. On
    /// success the screen is wiped and shows what was kept and the edit, and the events of the
    /// run that goes on from it are returned; on failure the edit goes back to the editor.
    pub(crate) async fn amend(
        &mut self,
        core: &Core,
        index: usize,
        text: String,
    ) -> io::Result<Option<Events>> {
        let amended = match core.amend(index, text.clone()).await {
            Ok(amended) => amended,
            Err(error) => {
                self.app.amend_failed(index, &text, &error.to_string());
                return Ok(None);
            }
        };
        let displays = core.tool_displays(&amended.kept).await;
        self.screen.wipe();
        self.app.amended(&amended.kept, &displays, &text);
        self.present()?;
        Ok(Some(amended.events))
    }

    fn open_models(&mut self, core: &Core) {
        match Dialog::models(core.models(), &core.selection()) {
            Some(dialog) => self.app.open(dialog),
            None => self.app.fail("no provider offers any model"),
        }
    }

    fn open_logins(&mut self, core: &Core, options: &Options) {
        match core.logins() {
            Ok(logins) => match Dialog::logins(logins, unset_presets(options)) {
                Some(dialog) => self.app.open(dialog),
                None => self.app.notice("no provider needs a login"),
            },
            Err(error) => self.app.fail(&error.to_string()),
        }
    }

    fn open_logouts(&mut self, core: &Core) {
        match core.logins() {
            Ok(logins) => match Dialog::logouts(logins) {
                Some(dialog) => self.app.open(dialog),
                None => self.app.notice("you are not logged in to any provider"),
            },
            Err(error) => self.app.fail(&error.to_string()),
        }
    }

    async fn log_out(&mut self, core: &Core, provider: &str) {
        match core.logout(provider).await {
            Ok(()) => self.app.notice(&format!("Logged out of {provider}")),
            Err(error) => self.app.fail(&error.to_string()),
        }
    }

    fn open_thinking(&mut self, core: &Core) {
        let Some(model) = core.model() else {
            self.app
                .notice("the model is still being listed, its thinking levels are not known yet");
            return;
        };
        if model.thinking_levels.len() > 1 {
            let current = core.selection().level;
            self.app
                .open(Dialog::levels(&model.thinking_levels, current, None));
        } else {
            self.app.notice(&format!(
                "{} has no thinking levels to choose from",
                model.name
            ));
        }
    }

    async fn open_sessions(&mut self, core: &Core) {
        match core.sessions().await {
            Ok(sessions) if sessions.is_empty() => {
                self.app
                    .notice("there is no earlier session in this directory");
            }
            Ok(sessions) => self.app.open(Dialog::sessions(&sessions)),
            Err(error) => self.app.fail(&error.to_string()),
        }
    }

    async fn set_model(&mut self, core: &Core, model: &ModelRef, level: Option<ThinkingLevel>) {
        match core.set_model(model, level).await {
            Ok(()) => self.show_selection(core, "Model"),
            Err(error) => self.app.fail(&error.to_string()),
        }
    }

    /// Shows the footer and a line saying what requests are made with now.
    fn show_selection(&mut self, core: &Core, what: &str) {
        let Selection { model, level } = core.selection();
        self.show_footer(core);
        let reasons = core
            .model()
            .is_some_and(|chosen| !chosen.thinking_levels.is_empty());
        let level = if reasons {
            format!(" ({})", level.name())
        } else {
            String::new()
        };
        self.app.notice(&format!("{what}: {model}{level}"));
    }

    /// Shows the footer for the model in use now.
    pub(crate) fn show_footer(&mut self, core: &Core) {
        self.app.select(&core.selection(), core.model().as_ref());
    }

    /// The Core changed sessions, or could not: on success the screen is wiped and the new
    /// session's conversation is shown in place of the old.
    async fn start_over(
        &mut self,
        core: &Core,
        switched: Result<Vec<String>, impl std::fmt::Display>,
    ) -> io::Result<()> {
        let warnings = match switched {
            Ok(warnings) => warnings,
            Err(error) => {
                self.app.fail(&error.to_string());
                return Ok(());
            }
        };
        let history = core.history().await;
        let displays = core.tool_displays(&history).await;
        self.screen.wipe();
        self.app.restart(&history, &displays);
        for warning in &warnings {
            self.app.warn(warning);
        }
        self.show_footer(core);
        self.present()
    }

    /// Reads the keymap and the config again. Each is its own file with its own outcome: one that
    /// does not load never stops the other from being reloaded.
    async fn reload(&mut self, core: &Core, options: &Options) {
        self.reload_keymap(options.keybinds_path.as_deref());
        self.reload_core(core, options.config_path.as_deref()).await;
    }

    /// Swaps in the keymap `path` describes, or keeps the one in use and says why.
    fn reload_keymap(&mut self, path: Option<&Path>) {
        let Some(path) = path else {
            return;
        };
        match Keymap::load(path) {
            Ok(keymap) => {
                self.app.set_keymap(keymap);
                self.app.notice("Reloaded the keymap");
            }
            Err(error) => self.app.fail(&format!(
                "not reloaded, the last good keymap is kept:\n{error}"
            )),
        }
    }

    async fn reload_core(&mut self, core: &Core, config_path: Option<&Path>) {
        let Some(path) = config_path else {
            self.app.fail("there is no config file to reload");
            return;
        };
        let config = match Config::load(path) {
            Ok(config) => config,
            Err(error) => {
                self.app
                    .fail(&format!("not reloaded, the old config is kept: {error}"));
                return;
            }
        };
        match core.reload(config).await {
            Ok(warnings) => {
                self.refresh(core, &warnings);
                self.app.notice("Reloaded the config and the plugins");
            }
            Err(error) => self
                .app
                .fail(&format!("not reloaded, the old plugins are kept: {error}")),
        }
    }

    /// Shows what a reload changed: its warnings, the commands and plugins now loaded and the
    /// model in use.
    pub(crate) fn refresh(&mut self, core: &Core, warnings: &[String]) {
        for warning in warnings {
            self.app.warn(warning);
        }
        self.app.set_commands(core.commands());
        self.app.set_plugins(core.plugins());
        self.show_footer(core);
    }
}

/// The presets the config file does not have enabled yet. With no config to read, or one that
/// does not load, nothing is offered: a provider could not be added to it.
fn unset_presets(options: &Options) -> Vec<Preset> {
    let Some(config) = options
        .config_path
        .as_deref()
        .and_then(|path| Config::load(path).ok())
    else {
        return Vec::new();
    };
    options
        .presets
        .iter()
        .filter(|preset| !preset.is_set_up_in(&config))
        .cloned()
        .collect()
}
