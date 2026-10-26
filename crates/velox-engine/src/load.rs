//! Loading the plugins a config names: the handshakes, and what the plugins contribute.
//!
//! Starting the Core and reloading it both do this, so the result is one value, [`Loaded`], that
//! a reload can build aside and swap in whole.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use velox_plugin::{Plugin, ProviderCx};
use velox_protocol::{
    InitializeParams, Manifest, Model, PROTOCOL_VERSION, ProviderDeclaration, ProviderError,
    ProviderErrorKind, ToolDeclaration,
};

use crate::calls::Calls;
use crate::commands::Commands;
use crate::config::{Config, ModelRef, PluginEntry, PluginSource};
use crate::credentials::Credentials;
use crate::error::{SelectError, StartError};
use crate::hooks::Hooks;
use crate::instructions::Instructions;
use crate::linked::{BuildOutput, Linker};
use crate::plugin_events::PluginEvents;
use crate::prompt::{Environment, PromptPipeline};
use crate::retry::RetryPolicy;
use crate::subprocess::{Launch, SubprocessPlugin};
use crate::tools::ToolRegistry;

/// Where the Core finds the plugins a config names: the first-party plugins a binary was built
/// with, by id, and the directory third-party plugins are installed in.
///
/// A `[[plugin]]` entry without a `source` is looked up among the first-party plugins. One with
/// a `source` is started as a subprocess: from `<installed dir>/<id>/bin/` if it was installed,
/// and from where it lives if it is linked, a crate being built first.
#[derive(Default)]
pub struct Registry {
    plugins: HashMap<String, Arc<dyn Plugin>>,
    installed: Option<Installed>,
}

/// Where third-party plugins are, and the means to build the linked ones.
struct Installed {
    dir: PathBuf,
    linker: Linker,
}

impl Registry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a plugin under the id its config entry uses.
    #[must_use]
    pub fn with(mut self, id: impl Into<String>, plugin: Arc<dyn Plugin>) -> Self {
        self.plugins.insert(id.into(), plugin);
        self
    }

    /// Sets the directory third-party plugins are installed in, which linked plugins are built
    /// in too.
    #[must_use]
    pub fn installed_in(mut self, dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        self.installed = Some(Installed {
            linker: Linker::in_plugins_dir(&dir),
            dir,
        });
        self
    }

    /// The plugin `entry` names: started if it is third-party, taken from the first-party ones
    /// otherwise. A reload asks again, so a third-party plugin gets a fresh process, a linked
    /// one is built again first, and a first-party one is handshaken a second time.
    pub(crate) async fn load(&self, entry: &PluginEntry) -> Result<Arc<dyn Plugin>, StartError> {
        let Some(source) = &entry.source else {
            return self
                .plugins
                .get(&entry.id)
                .cloned()
                .ok_or_else(|| StartError::UnknownPlugin {
                    id: entry.id.clone(),
                });
        };
        let launch = self.launch(&entry.id, source).await?;
        match SubprocessPlugin::spawn(&entry.id, &launch) {
            Ok(plugin) => Ok(Arc::new(plugin)),
            Err(error) => Err(StartError::PluginSpawn {
                id: entry.id.clone(),
                program: launch.program().to_owned(),
                source: error,
            }),
        }
    }

    /// What to run to start the third-party plugin `id` from `source`.
    async fn launch(&self, id: &str, source: &PluginSource) -> Result<Launch, StartError> {
        match source {
            PluginSource::Command { program, args } => {
                Ok(Launch::new(program).with_args(args.iter().cloned()))
            }
            PluginSource::Cargo(cargo) => {
                let installed = self.installed(id)?;
                Ok(Launch::new(cargo.program_in(&installed.dir, id)))
            }
            PluginSource::Path { path, bin } => {
                let installed = self.installed(id)?;
                let program = installed
                    .linker
                    .build(path, bin.as_deref(), BuildOutput::Captured)
                    .await
                    .map_err(|source| StartError::PluginBuild {
                        id: id.to_owned(),
                        source,
                    })?;
                Ok(Launch::new(program))
            }
        }
    }

    fn installed(&self, id: &str) -> Result<&Installed, StartError> {
        self.installed
            .as_ref()
            .ok_or_else(|| StartError::NoPluginsDir { id: id.to_owned() })
    }
}

/// One provider of a loaded plugin: the plugin that serves it and what it declared.
pub(crate) struct ProviderHandle {
    pub(crate) plugin: Arc<dyn Plugin>,
    pub(crate) declaration: ProviderDeclaration,
}

impl ProviderHandle {
    pub(crate) fn id(&self) -> &str {
        &self.declaration.id
    }
}

/// A provider and the models it listed, or why it could not.
struct LoadedProvider {
    owner: String,
    handle: Arc<ProviderHandle>,
    /// Listed again when the user logs in or out, since what a provider offers may depend on its
    /// credential.
    models: Mutex<Result<Vec<Model>, ProviderError>>,
}

impl LoadedProvider {
    fn models(&self) -> Result<Vec<Model>, ProviderError> {
        // The list is replaced whole, so it is valid whatever a panicking holder was doing.
        self.models
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// A model and the provider that serves it.
pub(crate) struct Offered {
    pub(crate) provider: Arc<ProviderHandle>,
    pub(crate) model: Model,
}

impl Offered {
    pub(crate) fn reference(&self) -> ModelRef {
        ModelRef {
            provider: self.provider.id().to_owned(),
            model: self.model.id.clone(),
        }
    }
}

/// What the loaded plugins contribute, which a run reads and a reload replaces.
pub(crate) struct Loaded {
    pub(crate) retry: RetryPolicy,
    pub(crate) tools: ToolRegistry,
    pub(crate) prompt: PromptPipeline,
    pub(crate) commands: Commands,
    pub(crate) hooks: Hooks,
    pub(crate) events: Arc<PluginEvents>,
    /// The ids of the plugins that were loaded, in config order.
    pub(crate) plugins: Vec<String>,
    providers: Vec<LoadedProvider>,
}

impl Loaded {
    /// Runs the handshake of every enabled plugin of `config`, in order, and registers what they
    /// contribute. The warnings say what was dropped or skipped.
    pub(crate) async fn load(
        config: Config,
        registry: &Registry,
        environment: &Environment,
        credentials: &Credentials,
        calls: &Calls,
    ) -> Result<(Self, Vec<String>), StartError> {
        let entries: Vec<PluginEntry> = config.plugins.into_iter().filter(|e| e.enabled).collect();
        reject_repeated_ids(&entries)?;
        let plugins = entries.iter().map(|entry| entry.id.clone()).collect();

        let mut contributions = Contributions::new(config.hook_timeout, calls.clone());
        for entry in entries {
            let plugin = registry.load(&entry).await?;
            contributions.load(entry, plugin, credentials).await?;
        }
        let (instructions, instruction_warnings) =
            Instructions::discover(environment, &contributions.tools);
        let mut warnings = contributions.warnings;
        warnings.extend(instruction_warnings);
        warnings.extend(shadowed_skills(&instructions, &contributions.commands));
        let loaded = Self {
            retry: config.retry,
            tools: contributions.tools,
            prompt: PromptPipeline::new(environment.clone(), instructions),
            commands: contributions.commands,
            hooks: contributions.hooks,
            events: Arc::new(contributions.events),
            plugins,
            providers: contributions.providers,
        };
        Ok((loaded, warnings))
    }

    /// The model `selected` names, when a loaded provider lists it.
    pub(crate) fn find(&self, selected: &ModelRef) -> Result<Offered, SelectError> {
        let unknown = || SelectError::Unknown {
            model: selected.clone(),
        };
        let provider = self
            .providers
            .iter()
            .find(|provider| provider.handle.id() == selected.provider)
            .ok_or_else(unknown)?;
        let models = provider.models().map_err(|source| SelectError::ModelList {
            provider: selected.provider.clone(),
            source,
        })?;
        let model = models
            .into_iter()
            .find(|model| model.id == selected.model)
            .ok_or_else(unknown)?;
        Ok(Offered {
            provider: Arc::clone(&provider.handle),
            model,
        })
    }

    /// Every model the loaded providers list, in config order.
    pub(crate) fn offered(&self) -> impl Iterator<Item = Offered> {
        self.providers.iter().flat_map(|provider| {
            provider
                .models()
                .into_iter()
                .flatten()
                .map(|model| Offered {
                    provider: Arc::clone(&provider.handle),
                    model,
                })
        })
    }

    /// The loaded provider with this id.
    pub(crate) fn provider(&self, id: &str) -> Option<Arc<ProviderHandle>> {
        self.providers
            .iter()
            .find(|provider| provider.handle.id() == id)
            .map(|provider| Arc::clone(&provider.handle))
    }

    /// The providers that can be logged in to, which are those that declare a way to.
    pub(crate) fn loginable(&self) -> impl Iterator<Item = &Arc<ProviderHandle>> {
        self.providers
            .iter()
            .map(|provider| &provider.handle)
            .filter(|handle| handle.declaration.needs_credential())
    }

    /// Asks `provider` for its models again, with the credential it has now.
    pub(crate) async fn relist_models(&self, provider: &ProviderHandle, credentials: &Credentials) {
        let Some(listed) = self
            .providers
            .iter()
            .find(|listed| listed.handle.id() == provider.id())
        else {
            return;
        };
        let models = list_models(provider, credentials).await;
        *listed.models.lock().unwrap_or_else(PoisonError::into_inner) = models;
    }
}

/// A warning for each skill that a command of the same name hides.
fn shadowed_skills(instructions: &Instructions, commands: &Commands) -> Vec<String> {
    instructions
        .skills()
        .filter(|(name, _)| commands.shadows_skill(name))
        .map(|(name, _)| {
            format!("skill `{name}` cannot be typed as `/{name}`, a command has the name")
        })
        .collect()
}

/// A repeated id is a config error, so it is reported before any plugin runs.
fn reject_repeated_ids(entries: &[PluginEntry]) -> Result<(), StartError> {
    let mut seen = HashSet::new();
    match entries.iter().find(|entry| !seen.insert(entry.id.as_str())) {
        Some(entry) => Err(StartError::DuplicatePlugin {
            id: entry.id.clone(),
        }),
        None => Ok(()),
    }
}

/// The warning for a contribution dropped because an earlier plugin already offers the name.
pub(crate) fn collision_warning(owner: &str, kind: &str, name: &str, first: &str) -> String {
    format!("plugin `{owner}`: {kind} `{name}` dropped, plugin `{first}` already contributes it")
}

/// What the plugins loaded so far contribute, first in config order winning.
struct Contributions {
    providers: Vec<LoadedProvider>,
    tools: ToolRegistry,
    commands: Commands,
    hooks: Hooks,
    events: PluginEvents,
    /// How long the hooks of a plugin that does not set `hook_timeout` get to answer.
    hook_timeout: Duration,
    /// Where the plugins' calls to the Core go.
    calls: Calls,
    warnings: Vec<String>,
}

impl Contributions {
    fn new(hook_timeout: Duration, calls: Calls) -> Self {
        Self {
            providers: Vec::new(),
            tools: ToolRegistry::default(),
            commands: Commands::default(),
            hooks: Hooks::default(),
            events: PluginEvents::default(),
            hook_timeout,
            calls,
            warnings: Vec::new(),
        }
    }

    /// Runs the handshake for `entry` and registers what it contributes.
    async fn load(
        &mut self,
        entry: PluginEntry,
        plugin: Arc<dyn Plugin>,
        credentials: &Credentials,
    ) -> Result<(), StartError> {
        let manifest = handshake(&plugin, &entry.id, entry.config, &self.calls).await?;
        self.add_tools(&entry.id, &plugin, manifest.tools)?;
        for declaration in manifest.commands {
            let dropped = self.commands.register(&entry.id, &plugin, declaration);
            self.warnings.extend(dropped);
        }
        let timeout = entry.hook_timeout.unwrap_or(self.hook_timeout);
        let dialogs = self.calls.dialogs_of(&entry.id);
        self.hooks
            .subscribe(&entry.id, &plugin, &manifest.hooks, timeout, &dialogs);
        self.events.subscribe(Arc::clone(&plugin), manifest.events);
        self.add_providers(&entry.id, &plugin, manifest.providers, credentials)
            .await;
        Ok(())
    }

    fn add_tools(
        &mut self,
        owner: &str,
        plugin: &Arc<dyn Plugin>,
        declarations: Vec<ToolDeclaration>,
    ) -> Result<(), StartError> {
        for declaration in declarations {
            let dropped = self
                .tools
                .register(owner, plugin, declaration)
                .map_err(|source| StartError::PluginLoad {
                    id: owner.to_owned(),
                    source,
                })?;
            self.warnings.extend(dropped);
        }
        Ok(())
    }

    async fn add_providers(
        &mut self,
        owner: &str,
        plugin: &Arc<dyn Plugin>,
        declarations: Vec<ProviderDeclaration>,
        credentials: &Credentials,
    ) {
        for declaration in declarations {
            if let Some(first) = self
                .providers
                .iter()
                .find(|loaded| loaded.handle.id() == declaration.id)
            {
                self.warnings.push(collision_warning(
                    owner,
                    "provider",
                    &declaration.id,
                    &first.owner,
                ));
                continue;
            }
            let handle = Arc::new(ProviderHandle {
                plugin: Arc::clone(plugin),
                declaration,
            });
            let models = list_models(&handle, credentials).await;
            if let Err(error) = &models {
                self.warnings.push(format!(
                    "provider `{}`: could not list models: {error}",
                    handle.id()
                ));
            }
            self.providers.push(LoadedProvider {
                owner: owner.to_owned(),
                handle,
                models: Mutex::new(models),
            });
        }
    }
}

/// Connects `plugin` to the Core and runs its handshake with the config section `config`. The
/// plugin must report `id`, the id of its entry.
pub(crate) async fn handshake(
    plugin: &Arc<dyn Plugin>,
    id: &str,
    config: serde_json::Value,
    calls: &Calls,
) -> Result<Manifest, StartError> {
    let manifest = initialize(plugin, id, config, calls).await?;
    if manifest.id != id {
        return Err(StartError::PluginIdMismatch {
            entry: id.to_owned(),
            reported: manifest.id,
        });
    }
    Ok(manifest)
}

/// Connects `plugin` to the Core as `id`, which is what its calls to the Core are attributed to,
/// and runs its handshake with the config section `config`, whatever id it reports.
pub(crate) async fn initialize(
    plugin: &Arc<dyn Plugin>,
    id: &str,
    config: serde_json::Value,
    calls: &Calls,
) -> Result<Manifest, StartError> {
    plugin.connect(calls.handle_for(id));
    plugin
        .initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config,
        })
        .await
        .map_err(|source| StartError::PluginLoad {
            id: id.to_owned(),
            source,
        })
}

/// The models `provider` offers, called with its credential when one is stored.
pub(crate) async fn list_models(
    provider: &ProviderHandle,
    credentials: &Credentials,
) -> Result<Vec<Model>, ProviderError> {
    let credential = credentials
        .current(provider)
        .await
        .map_err(|error| ProviderError::new(ProviderErrorKind::Auth, error.to_string()))?;
    let cx = ProviderCx::default().with_credential(credential);
    provider.plugin.models(provider.id(), &cx).await
}
