//! Configuring velox before there is a session: meeting a provider's plugin, logging in to it and
//! seeing its models, which is what the setup wizard does.
//!
//! A [`Core`](crate::Core) needs a model to start, and a first run has none yet, so setup has its
//! own, much smaller host. It loads one plugin at a time, answers what the plugin asks of the
//! user the way the Core does (through the [`Ui`]), and has nothing else to offer it.

use std::sync::Arc;

use serde_json::Value;
use velox_plugin::{Cancel, Plugin};
use velox_protocol::{AuthMethod, DialogKind, Manifest};

use crate::auth::{self, ProviderLogin};
use crate::calls::{self, Calls};
use crate::config::{ModelRef, PluginEntry};
use crate::core::ModelChoice;
use crate::credentials::{CredentialError, CredentialStore, Credentials};
use crate::error::{AuthError, StartError};
use crate::load::{ProviderHandle, Registry, handshake, initialize, list_models};
use crate::subprocess::{Launch, SubprocessPlugin};
use crate::ui::{Answerer, Ui};

/// The host a plugin meets while velox is being set up.
pub struct Setup {
    registry: Registry,
    credentials: Credentials,
    calls: Calls,
}

/// A plugin that has been through its handshake during setup.
#[derive(Clone)]
pub struct SetupPlugin {
    providers: Vec<Arc<ProviderHandle>>,
}

/// The models a plugin's providers offer, and what kept some from offering any.
#[derive(Debug, Default)]
pub struct Models {
    /// The models, in the order the providers declared.
    pub choices: Vec<ModelChoice>,
    /// A line for each provider that could not list its models.
    pub problems: Vec<String>,
}

impl SetupPlugin {
    /// The plugin with only its provider `id`: for a choice of one provider among the several a
    /// plugin contributes, which is then the only one logged in to and listed.
    #[must_use]
    pub fn only(mut self, id: &str) -> Self {
        self.providers.retain(|provider| provider.id() == id);
        self
    }
}

impl Setup {
    /// A host that finds first-party plugins in `registry` and keeps credentials in `store`, and
    /// the [`Ui`] through which the plugins it loads show and ask the user things, to be
    /// presented while a login runs by a Front-end that draws the dialogs of kinds `draws`.
    /// Must be called within a Tokio runtime.
    #[must_use]
    pub fn new(registry: Registry, store: CredentialStore, draws: &[DialogKind]) -> (Self, Ui) {
        let (calls, requests) = Calls::channel();
        let (events, ui) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(calls::serve_setup(events, requests));
        let setup = Self {
            registry,
            credentials: Credentials::new(store),
            calls,
        };
        (setup, Ui::new(ui, draws, Answerer::default()))
    }

    /// Loads the first-party plugin `id` with the config section `config`, which is `{}` for a
    /// plugin that has none yet.
    ///
    /// A plugin that cannot start without config fails with [`StartError::PluginLoad`], whose
    /// error carries the schema of the section it wants.
    ///
    /// # Errors
    ///
    /// Returns [`StartError`] when there is no such plugin or its handshake fails.
    pub async fn load(&self, id: &str, config: Value) -> Result<SetupPlugin, StartError> {
        self.load_entry(&PluginEntry {
            id: id.to_owned(),
            enabled: true,
            source: None,
            hook_timeout: None,
            config,
        })
        .await
    }

    /// Loads the plugin a config `entry` names, wherever it comes from, with the entry's config
    /// section: how a command that is not a run meets the plugins of the config.
    ///
    /// # Errors
    ///
    /// Returns [`StartError`] when the plugin is unknown, cannot be started or fails its
    /// handshake.
    pub async fn load_entry(&self, entry: &PluginEntry) -> Result<SetupPlugin, StartError> {
        let plugin = self.registry.load(entry).await?;
        let manifest = handshake(&plugin, &entry.id, entry.config.clone(), &self.calls).await?;
        let providers = manifest
            .providers
            .iter()
            .map(|declaration| {
                Arc::new(ProviderHandle {
                    plugin: Arc::clone(&plugin),
                    declaration: declaration.clone(),
                })
            })
            .collect();
        Ok(SetupPlugin { providers })
    }

    /// Starts `launch` as a third-party plugin, runs its handshake with the config section
    /// `config` and stops it again. This is how `vx plugin add` meets a plugin
    /// that is not in the config yet, and so whose id is not known before it says it.
    ///
    /// A plugin that cannot start without config fails with [`StartError::PluginLoad`], whose
    /// error carries the schema of the section it wants.
    ///
    /// # Errors
    ///
    /// Returns [`StartError`] when the executable cannot be started or its handshake fails.
    pub async fn probe(&self, launch: &Launch, config: Value) -> Result<Manifest, StartError> {
        let name = launch.name();
        let plugin: Arc<dyn Plugin> =
            Arc::new(SubprocessPlugin::spawn(&name, launch).map_err(|source| {
                StartError::PluginSpawn {
                    id: name.clone(),
                    program: launch.program().to_owned(),
                    source,
                }
            })?);
        initialize(&plugin, &name, config, &self.calls).await
    }

    /// The providers of `plugin` that declare a way to log in, and whether each has a credential.
    ///
    /// # Errors
    ///
    /// Returns [`CredentialError`] when the credential store cannot be read.
    pub fn logins(&self, plugin: &SetupPlugin) -> Result<Vec<ProviderLogin>, CredentialError> {
        plugin
            .providers
            .iter()
            .filter(|provider| provider.declaration.needs_credential())
            .map(|provider| {
                Ok(ProviderLogin {
                    provider: provider.id().to_owned(),
                    methods: provider.declaration.auth.clone(),
                    logged_in: self.credentials.is_stored(provider)?,
                })
            })
            .collect()
    }

    /// Logs in to `provider` of `plugin` by `method` and stores the credential it gives. The
    /// provider talks to the user meanwhile, through the [`Ui`]; `cancel` ends the login.
    ///
    /// # Errors
    ///
    /// Returns [`AuthError`] when the plugin has no such provider or it does not declare
    /// `method`, when the login fails or the user gives up, and when the credential cannot be
    /// stored.
    pub async fn login(
        &self,
        plugin: &SetupPlugin,
        provider: &str,
        method: &AuthMethod,
        cancel: &Cancel,
    ) -> Result<(), AuthError> {
        let handle = plugin
            .providers
            .iter()
            .find(|candidate| candidate.id() == provider)
            .ok_or_else(|| AuthError::UnknownProvider {
                provider: provider.to_owned(),
            })?;
        auth::log_in(&self.credentials, handle, method, cancel).await
    }

    /// The models of the providers of `plugin` that can be used now: those that need no
    /// credential and those that have one.
    pub async fn models(&self, plugin: &SetupPlugin) -> Models {
        let mut models = Models::default();
        for provider in &plugin.providers {
            match self.usable(provider) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    models.problems.push(error.to_string());
                    continue;
                }
            }
            match list_models(provider, &self.credentials).await {
                Ok(listed) => models
                    .choices
                    .extend(listed.into_iter().map(|model| ModelChoice {
                        reference: ModelRef {
                            provider: provider.id().to_owned(),
                            model: model.id.clone(),
                        },
                        model,
                    })),
                Err(error) => models.problems.push(format!(
                    "provider `{}` could not list its models: {error}",
                    provider.id()
                )),
            }
        }
        models
    }

    /// Whether `provider` can be called: it needs no credential, or has one.
    fn usable(&self, provider: &ProviderHandle) -> Result<bool, CredentialError> {
        Ok(!provider.declaration.needs_credential() || self.credentials.is_stored(provider)?)
    }
}
