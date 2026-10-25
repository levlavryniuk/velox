//! The setup wizard's flow, which does not care how its questions reach the user: pick a
//! provider, meet its plugin (asking for the config it needs), log in, pick the model.

use serde_json::{Value, json};
use velox_core::{
    AuthError, Cancel, Config, Endpoint, Preset, PresetKind, Selection, Setup, SetupPlugin,
    StartError, Ui, endpoint_questions,
};
use velox_protocol::{Answer, AuthMethod};

use crate::ask::{Interface, Stop, confirm, schema, select};

/// What the user chose.
#[derive(Debug)]
pub(crate) struct Chosen {
    /// The id of the provider's plugin.
    pub(crate) plugin: &'static str,
    /// The config the user filled in for it, when the plugin could not start without.
    pub(crate) config: Option<Value>,
    /// The default model and the level it runs at.
    pub(crate) selection: Selection,
}

/// Asks the user to choose a provider, log in to it and pick a model, starting from what `config`
/// says now.
pub(crate) async fn choose(
    setup: &Setup,
    ui: &mut Ui,
    interface: &mut impl Interface,
    config: &Config,
    offered: &[Preset],
) -> Result<Chosen, Stop> {
    let provider = pick_provider(interface, config, offered).await?;
    let named = name_endpoint(interface, provider).await?;
    let endpoint = match (&provider.kind, &named) {
        (PresetKind::Endpoint(endpoint), _) => Some(*endpoint),
        (_, Some((id, base_url))) => Some(Endpoint::named(id, base_url)),
        (PresetKind::Plugin | PresetKind::Custom, None) => None,
    };
    let (plugin, filled_in) = meet(setup, interface, config, provider, endpoint).await?;
    let plugin = match &endpoint {
        Some(endpoint) => plugin.only(endpoint.id),
        None => plugin,
    };
    log_in(setup, ui, interface, &plugin).await?;
    let selection = pick_model(setup, interface, config, &plugin).await?;
    Ok(Chosen {
        plugin: provider.plugin,
        config: filled_in,
        selection,
    })
}

/// The provider to set up. The one in use now is first in the list and marked.
async fn pick_provider<'a>(
    interface: &mut impl Interface,
    config: &Config,
    offered: &'a [Preset],
) -> Result<&'a Preset, Stop> {
    let in_use = config
        .plugins
        .iter()
        .filter(|entry| entry.enabled)
        .find_map(|entry| offered.iter().position(|provider| provider.serves(entry)));
    let mut order: Vec<usize> = (0..offered.len()).collect();
    if let Some(in_use) = in_use {
        order.sort_by_key(|&index| index != in_use);
    }
    let labels = order
        .iter()
        .filter_map(|&index| Some((index, offered.get(index)?)))
        .map(|(index, provider)| {
            if Some(index) == in_use {
                format!("{} (current)", provider.label)
            } else {
                provider.label.to_owned()
            }
        })
        .collect();
    interface.note("One provider is enough: add more later in the config.")?;
    let picked = select(interface, "Provider", labels).await?;
    order
        .get(picked)
        .and_then(|&index| offered.get(index))
        .ok_or(Stop::Cancelled)
}

/// The name and base URL of the endpoint the user wants to add, when `provider` is for one they
/// name.
async fn name_endpoint(
    interface: &mut impl Interface,
    provider: &Preset,
) -> Result<Option<(String, String)>, Stop> {
    if provider.kind != PresetKind::Custom {
        return Ok(None);
    }
    let mut typed = Vec::new();
    for question in endpoint_questions() {
        match interface.ask(&question).await? {
            Some(Answer::Entered(text)) => typed.push(text.trim().to_owned()),
            Some(Answer::Selected(_) | Answer::Confirmed(_)) | None => return Err(Stop::Cancelled),
        }
    }
    let [id, base_url] = <[String; 2]>::try_from(typed).map_err(|_| Stop::Cancelled)?;
    Ok(Some((id, base_url)))
}

/// Loads the plugin of `provider`. One that names an `endpoint` gets it added to the config. A
/// plugin that cannot start without config says what it wants, and the user is asked for it;
/// config the user already wrote is never replaced.
async fn meet(
    setup: &Setup,
    interface: &mut impl Interface,
    config: &Config,
    provider: &Preset,
    endpoint: Option<Endpoint<'_>>,
) -> Result<(SetupPlugin, Option<Value>), Stop> {
    let written = provider.written_section(config);
    if let Some(extended) = endpoint
        .and_then(|endpoint| endpoint.added_to(written.clone().unwrap_or_else(|| json!({}))))
    {
        let plugin = setup
            .load(provider.plugin, extended.clone())
            .await
            .map_err(Stop::failed)?;
        return Ok((plugin, Some(extended)));
    }
    let started = setup
        .load(
            provider.plugin,
            written.clone().unwrap_or_else(|| json!({})),
        )
        .await;
    let schema = match (started, &written) {
        (Ok(plugin), _) => return Ok((plugin, None)),
        (Err(StartError::PluginLoad { source, .. }), None) if source.config_schema.is_some() => {
            source.config_schema.unwrap_or_default()
        }
        (Err(error), _) => return Err(Stop::failed(error)),
    };
    interface.note(&format!("{} needs some settings first.", provider.label))?;
    let section = schema::fill(&schema, interface).await?;
    let plugin = setup
        .load(provider.plugin, section.clone())
        .await
        .map_err(Stop::failed)?;
    Ok((plugin, Some(section)))
}

/// Logs in to each provider of `plugin` that needs it. A login that fails is offered again; one
/// the user lets go leaves that provider without a credential, which `pick_model` then notices
/// if it leaves nothing to use.
async fn log_in(
    setup: &Setup,
    ui: &mut Ui,
    interface: &mut impl Interface,
    plugin: &SetupPlugin,
) -> Result<(), Stop> {
    let logins = setup.logins(plugin).map_err(Stop::failed)?;
    for login in logins {
        let provider = &login.provider;
        if login.logged_in {
            let title = format!("Already logged in to {provider}. Log in again?");
            if !confirm(interface, &title).await? {
                continue;
            }
        }
        let method = pick_method(interface, provider, login.methods).await?;
        loop {
            let cancel = Cancel::new();
            let attempt = setup.login(plugin, provider, &method, &cancel);
            match interface.serve(ui, &cancel, attempt).await? {
                Ok(()) => {
                    interface.note(&format!("Logged in to {provider}"))?;
                    break;
                }
                Err(error) => {
                    interface.note(&failure(&error))?;
                    if !confirm(interface, "Try again?").await? {
                        break;
                    }
                }
            }
        }
    }
    Ok(())
}

fn failure(error: &AuthError) -> String {
    format!("Login failed: {error}")
}

/// The way to log in to `provider`: the only one it has, or the user's choice.
async fn pick_method(
    interface: &mut impl Interface,
    provider: &str,
    mut methods: Vec<AuthMethod>,
) -> Result<AuthMethod, Stop> {
    if methods.len() > 1 {
        let names = methods
            .iter()
            .map(|method| method.name().to_owned())
            .collect();
        let picked = select(interface, &format!("Log in to {provider} with"), names).await?;
        if picked < methods.len() {
            return Ok(methods.swap_remove(picked));
        }
    }
    methods
        .into_iter()
        .next()
        .ok_or_else(|| Stop::failed(format!("{provider} offers no way to log in")))
}

/// The default model and thinking level, from the models the user can use now.
async fn pick_model(
    setup: &Setup,
    interface: &mut impl Interface,
    config: &Config,
    plugin: &SetupPlugin,
) -> Result<Selection, Stop> {
    let models = setup.models(plugin).await;
    for problem in &models.problems {
        interface.note(problem)?;
    }
    if models.choices.is_empty() {
        return Err(Stop::Failed(
            "there is no model to use: log in to the provider first".to_owned(),
        ));
    }
    let current = config.model.clone().map(|model| Selection {
        model,
        level: config.thinking.unwrap_or_default(),
    });
    interface
        .choose_model(models.choices, current)
        .await?
        .ok_or(Stop::Cancelled)
}
