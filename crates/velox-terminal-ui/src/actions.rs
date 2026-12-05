//! What the user's reserved commands do: ask the Core to change the session, log in or out, or
//! reload, and show the result. Choosing a model or thinking level is [`staging`](crate::staging).

use std::io::{self, Write};
use std::path::Path;

use velox_engine::{Config, Core, Events, Preset};
use velox_protocol::TextWithImages;

use crate::app::Action;
use crate::background::Commands;
use crate::console::Console;
use crate::dialog::Dialog;
use crate::keymap::Keymap;
use crate::theme::{BundledTheme, Theme};
use crate::tui::{Options, Terminal, Tui};

impl<W: Write> Tui<W> {
    /// Carries out `action`, which needs the Core to answer or a command to be started.
    pub(crate) async fn carry_out(
        &mut self,
        core: &Core,
        terminal: &mut Console<impl Terminal>,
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
                if resumed.is_ok() {
                    // The session brings back the selection it last used; a choice made for the
                    // one that was open would only override it.
                    self.staged = None;
                }
                self.start_over(core, resumed).await?;
            }
            Action::Command { name, args } => self.start_command(commands, name, args),
            Action::Login { provider, method } => self.start_login(commands, provider, method),
            Action::Enable(preset) => {
                self.start_enable(commands, options.config_path.clone(), preset);
            }
            Action::CancelCommand => commands.cancel(),
            Action::Reload => self.reload(core, terminal, options).await?,
            Action::OpenTheme => self.open_themes(options),
            Action::SetTheme(theme) => self.pick_theme(terminal, options, theme)?,
            Action::SetModel { model, level } => self.stage_model(core, model, level).await,
            Action::SetThinking(level) => self.stage_thinking(core, level).await,
            Action::CycleModel(direction) => self.cycle_model(core, direction).await,
            Action::CycleThinking => self.cycle_thinking(core).await,
            Action::ToggleFavourite(model) => self.toggle_favourite(core, &model).await,
            Action::Submit(_)
            | Action::Steer(_)
            | Action::Abort
            | Action::Page(_)
            | Action::Scroll(_)
            | Action::Copy(_)
            | Action::ShowKeymap
            | Action::EditDraft(_)
            | Action::AttachImage
            | Action::Quit
            | Action::Amend { .. } => {}
        }
        self.present()
    }

    /// Amends message `index` of the session into `message`, which aborts the run in progress. On
    /// success the screen is wiped and shows what was kept and the edit, and the events of the
    /// run that goes on from it are returned; on failure the edit goes back to the editor.
    pub(crate) async fn amend(
        &mut self,
        core: &Core,
        index: usize,
        message: TextWithImages,
    ) -> io::Result<Option<Events>> {
        let amended = match core.amend(index, self.submission(message.clone())).await {
            Ok(amended) => amended,
            Err(error) => {
                self.app.amend_failed(index, message, &error.to_string());
                return Ok(None);
            }
        };
        let displays = core.tool_displays(&amended.kept).await;
        self.view.follow();
        self.app.amended(&amended.kept, &displays, message);
        self.present()?;
        Ok(Some(amended.events))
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
        self.canvas.delete_images()?;
        let history = core.history().await;
        let displays = core.tool_displays(&history).await;
        self.view.follow();
        self.app.restart(&history, &displays);
        for warning in &warnings {
            self.app.warn(warning);
        }
        self.show_footer(core);
        self.present()
    }

    /// Reads the keymap, the theme and the config again. Each is its own file with its own
    /// outcome: one that does not load never stops the others from being reloaded.
    async fn reload(
        &mut self,
        core: &Core,
        terminal: &mut Console<impl Terminal>,
        options: &Options,
    ) -> io::Result<()> {
        self.reload_keymap(options.keybinds_path.as_deref());
        self.reload_theme(terminal, options.theme_path.as_deref())?;
        self.reload_core(core, options.config_path.as_deref()).await;
        Ok(())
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
            Err(error) => {
                self.app.fail(&format!(
                    "not reloaded, the last good keymap is kept:\n{error}"
                ));
                self.app.keep_keymap(error.to_string());
            }
        }
    }

    /// Swaps in the theme `path` describes, or keeps the one in use and says why.
    fn reload_theme(
        &mut self,
        terminal: &mut impl Terminal,
        path: Option<&Path>,
    ) -> io::Result<()> {
        let Some(path) = path else {
            return Ok(());
        };
        match self.canvas.theme().reload(path) {
            Ok(theme) => {
                self.draw_in(terminal, &theme)?;
                self.app.notice("Reloaded the theme");
            }
            Err(error) => self.app.fail(&format!(
                "not reloaded, the last good theme is kept:\n{error}"
            )),
        }
        Ok(())
    }

    /// Puts the bundled themes to the user, when there is a theme file to save the choice in.
    fn open_themes(&mut self, options: &Options) {
        if options.theme_path.is_none() {
            self.app.fail(NO_THEME_FILE);
            return;
        }
        self.app.open(Dialog::themes(self.canvas.theme()));
    }

    /// Saves `chosen` in the theme file and draws in it from now on, or keeps the theme in use
    /// and says why not.
    fn pick_theme(
        &mut self,
        terminal: &mut impl Terminal,
        options: &Options,
        chosen: &BundledTheme,
    ) -> io::Result<()> {
        let Some(path) = options.theme_path.as_deref() else {
            self.app.fail(NO_THEME_FILE);
            return Ok(());
        };
        match self.canvas.theme().pin(path, chosen) {
            Ok(theme) => {
                self.draw_in(terminal, &theme)?;
                self.app.notice(&format!("Theme: {}", chosen.label()));
            }
            Err(error) => self.app.fail(&error.to_string()),
        }
        Ok(())
    }

    /// Draws what comes next in `theme`. A family in it follows the terminal as it was found: the
    /// terminal's background is not asked for again, so what was saved before velox changed it is
    /// still what is given back.
    fn draw_in(&mut self, terminal: &mut impl Terminal, theme: &Theme) -> io::Result<()> {
        let tone = self.canvas.theme().tone();
        self.canvas.set_theme(theme.for_tone(tone));
        self.show_background(terminal)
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

/// Why `/theme` has nowhere to save a choice.
const NO_THEME_FILE: &str =
    "there is no theme file to save a choice in: there is no home directory and no VELOX_THEME";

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
