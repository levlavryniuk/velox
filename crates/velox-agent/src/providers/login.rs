//! `vx login` and `vx logout`.

use std::io;

use tokio::pin;
use velox_engine::{
    Cancel, Config, ConfigFile, CredentialStore, ModelChoice, Preset, Selection, SetupPlugin, Ui,
    UiEvent, name_endpoint,
};
use velox_protocol::{Answer, AuthMethod, Dialog, LoginNotice, NotifyLevel};
use velox_terminal_ui::{BundledTheme, Keymap, Prompter, Theme};

use super::{Account, Exit, Loaded};
use crate::ask::{Interface, Stop, on_a_terminal, select};
use crate::cli::Cli;
use crate::plugins::PRESETS;
use crate::setup::wizard;
use crate::{config, credentials, print};

/// What the user can log in to.
enum Target<'a> {
    /// A provider of a plugin the config enables.
    Account(&'a Account),
    /// A provider that is not set up yet.
    Preset(&'a Preset),
}

/// `vx login [provider]`: logs in to `provider`, first setting it up if it is one of the
/// presets that the config does not have. Without a name, the user chooses.
pub(crate) async fn log_in(cli: &Cli, provider: Option<&str>, keymap: Keymap) -> Result<(), Exit> {
    let loaded = Loaded::open(cli).await?;
    if on_a_terminal() {
        let mut prompter = Prompter::open(keymap).map_err(Stop::from)?;
        connect(loaded, provider, &mut prompter).await
    } else {
        connect(loaded, provider, &mut Unattended).await
    }
}

async fn connect(
    mut loaded: Loaded,
    name: Option<&str>,
    interface: &mut impl Interface,
) -> Result<(), Exit> {
    let accounts = loaded.accounts()?;
    let unset: Vec<&Preset> = PRESETS
        .iter()
        .filter(|preset| !preset.is_set_up_in(&loaded.config))
        .collect();
    let target = match name {
        Some(name) => find(name, &loaded, &accounts, &unset)?,
        None => pick(interface, &accounts, &unset).await?,
    };
    let provider = match target {
        Target::Account(account) => {
            let plugin = account.provider_plugin();
            sign_in(&mut loaded, interface, &plugin).await?;
            account.login.provider.clone()
        }
        Target::Preset(preset) => set_up(&mut loaded, interface, preset).await?,
    };
    if loaded.config.model.is_none() {
        let hint = format!(
            "{provider} has no default model yet: `vx models` lists what you can use, then \
             set `model` in {}",
            loaded.path.display()
        );
        interface.note(&hint).map_err(Stop::from)?;
    }
    Ok(())
}

/// What `name` stands for: a provider of the config, or a preset.
fn find<'a>(
    name: &str,
    loaded: &Loaded,
    accounts: &'a [Account],
    presets: &[&'a Preset],
) -> Result<Target<'a>, Exit> {
    let account = accounts
        .iter()
        .find(|account| account.login.provider == name);
    let preset = presets.iter().find(|preset| preset.name() == Some(name));
    match (account, preset) {
        (Some(account), _) => Ok(Target::Account(account)),
        (None, Some(preset)) => Ok(Target::Preset(preset)),
        (None, None) => {
            if let Some(error) = unloaded(loaded, name) {
                return Err(Exit::failure(error));
            }
            let names = accounts
                .iter()
                .map(|account| account.login.provider.as_str())
                .chain(presets.iter().filter_map(|preset| preset.name()))
                .collect::<Vec<_>>()
                .join(", ");
            Err(Exit::usage(format!(
                "no provider `{name}` to log in to; choose one of: {names}"
            )))
        }
    }
}

/// Why the plugin that would serve the provider `name` is not loaded, when it is in the config
/// and failed to load.
fn unloaded(loaded: &Loaded, name: &str) -> Option<String> {
    let plugin = PRESETS
        .iter()
        .find(|preset| preset.name() == Some(name))
        .map_or(name, |preset| preset.plugin);
    let meeting = loaded
        .plugins
        .iter()
        .find(|meeting| meeting.entry.id == plugin)?;
    let error = meeting.plugin.as_ref().err()?;
    Some(format!(
        "plugin `{plugin}` did not load, so {name} cannot be logged in to: {error}; `vx \
         doctor` says how to fix it"
    ))
}

/// The provider the user picks, among those logged in to first and then the presets.
async fn pick<'a>(
    interface: &mut impl Interface,
    accounts: &'a [Account],
    presets: &[&'a Preset],
) -> Result<Target<'a>, Exit> {
    if !interface.attended() {
        return Err(Exit::usage(
            "choosing a provider needs a terminal: name it, as in `vx login anthropic`",
        ));
    }
    let targets: Vec<Target<'a>> = accounts
        .iter()
        .map(Target::Account)
        .chain(presets.iter().copied().map(Target::Preset))
        .collect();
    let labels = targets
        .iter()
        .map(|target| match target {
            Target::Account(account) if account.login.logged_in => {
                format!("{} (logged in)", account.login.provider)
            }
            Target::Account(account) => account.login.provider.clone(),
            Target::Preset(preset) => preset.label.to_owned(),
        })
        .collect();
    let picked = select(interface, "Log in to", labels).await?;
    targets
        .into_iter()
        .nth(picked)
        .ok_or_else(|| Exit::from(Stop::Cancelled))
}

/// Adds the provider of `preset` to the config and logs in to it. The file is written only once
/// the login has worked, and what the user wrote in it is kept. Returns the provider's id.
async fn set_up(
    loaded: &mut Loaded,
    interface: &mut impl Interface,
    preset: &Preset,
) -> Result<String, Exit> {
    let named = if preset.kind.is_custom() {
        let named = name_endpoint(async |dialog| interface.ask(&dialog).await)
            .await
            .map_err(Stop::from)?;
        Some(named.ok_or(Stop::Cancelled)?)
    } else {
        None
    };
    let endpoint = preset.endpoint(named.as_ref());
    let (plugin, section) =
        wizard::meet(&loaded.setup, interface, &loaded.config, preset, endpoint).await?;
    let plugin = match &endpoint {
        Some(endpoint) => plugin.only(endpoint.id),
        None => plugin,
    };
    sign_in(loaded, interface, &plugin).await?;

    let mut file = ConfigFile::open(&loaded.path).map_err(Stop::failed)?;
    file.enable_plugin(preset.plugin);
    if let Some(section) = &section {
        file.set_plugin_config(preset.plugin, section);
    }
    file.save().map_err(Stop::failed)?;
    interface
        .note(&format!(
            "Added {} to {}",
            preset.label,
            loaded.path.display()
        ))
        .map_err(Stop::from)?;
    Ok(endpoint.map_or_else(
        || preset.plugin.to_owned(),
        |endpoint| endpoint.id.to_owned(),
    ))
}

/// Logs in to the providers of `plugin` that need it, and says which needs none.
async fn sign_in(
    loaded: &mut Loaded,
    interface: &mut impl Interface,
    plugin: &SetupPlugin,
) -> Result<(), Stop> {
    if loaded
        .setup
        .logins(plugin)
        .map_err(Stop::failed)?
        .is_empty()
    {
        return Ok(interface.note("It needs no login")?);
    }
    if interface.attended() {
        wizard::log_in(&loaded.setup, &mut loaded.ui, interface, plugin).await?;
    } else {
        log_in_unattended(loaded, interface, plugin).await?;
    }
    let logins = loaded.setup.logins(plugin).map_err(Stop::failed)?;
    match logins.iter().find(|login| !login.logged_in) {
        Some(login) => Err(Stop::failed(format!("not logged in to {}", login.provider))),
        None => Ok(()),
    }
}

/// Logs in with an API key, which a run without a terminal can only take from the environment.
async fn log_in_unattended(
    loaded: &mut Loaded,
    interface: &mut impl Interface,
    plugin: &SetupPlugin,
) -> Result<(), Stop> {
    for login in loaded.setup.logins(plugin).map_err(Stop::failed)? {
        let provider = &login.provider;
        let Some(method) = login
            .methods
            .iter()
            .find(|method| matches!(method, AuthMethod::ApiKey { .. }))
        else {
            return Err(Stop::failed(format!(
                "{provider} cannot be logged in to without a terminal: run `vx login \
                 {provider}` in one"
            )));
        };
        let cancel = Cancel::new();
        let attempt = loaded.setup.login(plugin, provider, method, &cancel);
        let outcome = interface.serve(&mut loaded.ui, &cancel, attempt).await?;
        outcome.map_err(|error| {
            Stop::failed(format!(
                "could not log in to {provider} without a terminal ({error}): export the API \
                 key and run it again, or run `vx login {provider}` in a terminal"
            ))
        })?;
        interface.note(&format!("Logged in to {provider}"))?;
    }
    Ok(())
}

/// `vx logout [provider]`: forgets the stored credential of `provider`. Without a name, the
/// user chooses among those logged in to.
pub(crate) async fn log_out(cli: &Cli, provider: Option<&str>, keymap: Keymap) -> Result<(), Exit> {
    let (provider, store) = if let Some(provider) = provider {
        (provider.to_owned(), store_of(cli)?)
    } else {
        let loaded = Loaded::open(cli).await?;
        (choose_logged_in(&loaded, keymap).await?, loaded.store)
    };
    if store.get(&provider).map_err(Exit::usage)?.is_none() {
        return Err(Exit::usage(format!("not logged in to {provider}")));
    }
    store.remove(&provider).await.map_err(Exit::failure)?;
    print::warn(&format!("Logged out of {provider}"));
    Ok(())
}

/// The credential store of the config `cli` names.
fn store_of(cli: &Cli) -> Result<CredentialStore, Exit> {
    let path = config::path(cli.config.as_deref()).map_err(Exit::usage)?;
    let config = Config::load(&path).map_err(Exit::usage)?;
    credentials::store(&config).map_err(Exit::usage)
}

async fn choose_logged_in(loaded: &Loaded, keymap: Keymap) -> Result<String, Exit> {
    if !on_a_terminal() {
        return Err(Exit::usage(
            "choosing a provider needs a terminal: name it, as in `vx logout anthropic`",
        ));
    }
    let providers: Vec<String> = loaded
        .accounts()?
        .into_iter()
        .filter(|account| account.login.logged_in)
        .map(|account| account.login.provider)
        .collect();
    if providers.is_empty() {
        return Err(Exit::usage("you are not logged in to any provider"));
    }
    let mut prompter = Prompter::open(keymap).map_err(Stop::from)?;
    let picked = select(&mut prompter, "Log out of", providers.clone()).await?;
    providers
        .into_iter()
        .nth(picked)
        .ok_or_else(|| Exit::from(Stop::Cancelled))
}

/// No one to ask: what a login with no terminal talks to. It says what plugins show on stderr,
/// accepts the exported API key a login offers (the one question it can say yes to), and ends the
/// login at any other question.
struct Unattended;

impl Unattended {
    fn show(event: UiEvent, cancel: &Cancel) {
        match event {
            UiEvent::Notify { level, text, .. } => match level {
                NotifyLevel::Info => print::warn(&text),
                NotifyLevel::Warning => print::warn(&format!("warning: {text}")),
                NotifyLevel::Error => print::warn(&format!("error: {text}")),
            },
            UiEvent::Login { notice, .. } => match notice {
                LoginNotice::AuthUrl { url, .. } => print::warn(&format!("Open {url}")),
                LoginNotice::DeviceCode { url, code } => {
                    print::warn(&format!("Enter {code} at {url}"));
                }
                LoginNotice::Progress { message } => print::warn(&message),
            },
            UiEvent::Ask(request) => {
                if matches!(request.dialog, Dialog::Confirm { .. }) {
                    request.answer(Answer::Confirm { confirmed: true });
                } else {
                    Self::give_up(&request.plugin, &request.dialog, cancel);
                }
            }
            UiEvent::Unshown { plugin, dialog } => Self::give_up(&plugin, &dialog, cancel),
            UiEvent::Status { .. } | UiEvent::Widget { .. } => {}
        }
    }

    /// Ends the login, which asked `dialog` of a terminal there is not.
    fn give_up(plugin: &str, dialog: &Dialog, cancel: &Cancel) {
        print::warn(&format!(
            "{plugin} asked \"{}\", which needs a terminal",
            dialog.title()
        ));
        cancel.cancel();
    }
}

impl Interface for Unattended {
    fn ask(&mut self, _dialog: &Dialog) -> impl Future<Output = io::Result<Option<Answer>>> {
        std::future::ready(Ok(None))
    }

    fn choose_model(
        &mut self,
        _choices: Vec<ModelChoice>,
        _current: Option<Selection>,
    ) -> impl Future<Output = io::Result<Option<Selection>>> {
        std::future::ready(Ok(None))
    }

    fn choose_theme(
        &mut self,
        _current: &Theme,
    ) -> impl Future<Output = io::Result<Option<&'static BundledTheme>>> {
        std::future::ready(Ok(None))
    }

    async fn serve<R>(
        &mut self,
        ui: &mut Ui,
        cancel: &Cancel,
        work: impl Future<Output = R>,
    ) -> io::Result<R> {
        pin!(work);
        loop {
            tokio::select! {
                done = &mut work => {
                    while let Some(event) = ui.try_next() {
                        Self::show(event, cancel);
                    }
                    return Ok(done);
                }
                event = ui.next() => Self::show(event, cancel),
            }
        }
    }

    fn note(&mut self, text: &str) -> io::Result<()> {
        print::warn(text);
        Ok(())
    }

    fn attended(&self) -> bool {
        false
    }
}
