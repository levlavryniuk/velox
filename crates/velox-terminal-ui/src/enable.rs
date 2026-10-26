//! Setting up a provider from `/login`: its plugin is enabled in the config file, loaded, and the
//! user can log in to it, without leaving velox.

use std::convert::Infallible;
use std::path::Path;

use velox_engine::{Config, ConfigFile, Core, Preset, ProviderLogin, name_endpoint};

/// What setting a provider up leaves to do.
pub(crate) struct Enabled {
    /// The provider to log in to, when it needs a login it does not have yet.
    pub(crate) login: Option<ProviderLogin>,
    /// What the reload dropped or skipped.
    pub(crate) warnings: Vec<String>,
}

/// Why a provider was not set up.
pub(crate) enum EnableError {
    /// The user gave up when asked for an endpoint.
    GaveUp,
    /// Nothing was changed, for this reason.
    Failed(String),
}

impl EnableError {
    fn failed(cause: impl std::fmt::Display) -> Self {
        Self::Failed(cause.to_string())
    }
}

/// Enables the plugin of `preset` in the config file at `path`, adding its endpoint, and loads
/// it into `core`. The file is written only once the plugins load with the change, so a config
/// that does not load is left as it was.
pub(crate) async fn enable(
    core: &Core,
    path: Option<&Path>,
    preset: &Preset,
) -> Result<Enabled, EnableError> {
    let path = path.ok_or_else(|| EnableError::failed("there is no config file to add it to"))?;
    let named = if preset.kind.is_custom() {
        let Ok(named) =
            name_endpoint(async |dialog| Ok::<_, Infallible>(core.ask(dialog).await)).await;
        Some(named.ok_or(EnableError::GaveUp)?)
    } else {
        None
    };
    let before = providers(core)?;
    let config = Config::load(path).map_err(EnableError::failed)?;
    let mut file = ConfigFile::open(path).map_err(EnableError::failed)?;
    file.enable_plugin(preset.plugin);
    let endpoint = preset.endpoint(named.as_ref());
    let section = endpoint.and_then(|endpoint| endpoint.added_to(preset.written_section(&config)));
    match (&section, endpoint) {
        (Some(section), _) => file.set_plugin_config(preset.plugin, section),
        (None, Some(endpoint)) if preset.kind.is_custom() => {
            return Err(EnableError::Failed(format!(
                "the config has a provider called {} already: log in to it from this list",
                endpoint.id
            )));
        }
        (None, _) => {}
    }
    let edited = Config::parse(&file.to_toml(), path).map_err(EnableError::failed)?;
    let warnings = core.reload(edited).await.map_err(|error| {
        EnableError::Failed(format!("not set up, the config is unchanged: {error}"))
    })?;
    file.save().map_err(EnableError::failed)?;
    let login = core
        .logins()
        .map_err(EnableError::failed)?
        .into_iter()
        .filter(|login| !login.logged_in)
        .find(|login| match endpoint {
            Some(endpoint) => login.provider == endpoint.id,
            None => !before.contains(&login.provider),
        });
    Ok(Enabled { login, warnings })
}

/// The ids of the providers that can be logged in to now.
fn providers(core: &Core) -> Result<Vec<String>, EnableError> {
    let logins = core.logins().map_err(EnableError::failed)?;
    Ok(logins.into_iter().map(|login| login.provider).collect())
}
