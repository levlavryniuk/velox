//! Loading the plugins a config names: the handshakes, and what the plugins contribute.
//!
//! Starting the Core and reloading it both do this, so the result is one value, [`Loaded`], that
//! a reload can build aside and swap in whole.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;
use velox_plugin::{Plugin, ProviderCx};
use velox_protocol::{
    InitializeParams, Manifest, Model, PROTOCOL_VERSION, ProviderDeclaration, ProviderError,
    ProviderErrorKind, ToolDeclaration,
};

use crate::calls::Calls;
use crate::catalog::{Lister, ProviderCatalog, Unoffered};
use crate::commands::Commands;
use crate::config::{Config, ModelRef, PluginEntry, PluginSource};
use crate::credentials::Credentials;
use crate::error::{SelectError, StartError};
use crate::hooks::Hooks;
use crate::instructions::Instructions;
use crate::linked::{BuildOutput, Linker};
use crate::model_cache::ModelCache;
use crate::plugin_events::PluginEvents;
use crate::prompt::{Environment, PromptPipeline};
use crate::retry::RetryPolicy;
use crate::subprocess::{Launch, SubprocessPlugin};
use crate::tools::ToolRegistry;
use crate::ui::UiEvent;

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

/// A provider and the models it offers, which are listed in the background.
struct LoadedProvider {
    owner: String,
    handle: Arc<ProviderHandle>,
    /// Listed again when the user logs in or out, since what a provider offers may depend on its
    /// credential.
    models: ProviderCatalog,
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

/// A model's provider, and the model once the provider has listed it.
pub(crate) struct Located {
    pub(crate) provider: Arc<ProviderHandle>,
    /// `None` while the provider may still list it.
    pub(crate) model: Option<Model>,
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
    ///
    /// The providers' models are not waited for: each starts from the cache and is listed in the
    /// background, and a failure to list is reported to `notices`.
    pub(crate) async fn load(
        config: Config,
        registry: &Registry,
        environment: &Environment,
        credentials: &Arc<Credentials>,
        calls: &Calls,
        notices: &UnboundedSender<UiEvent>,
    ) -> Result<(Self, Vec<String>), StartError> {
        let entries: Vec<PluginEntry> = config.plugins.into_iter().filter(|e| e.enabled).collect();
        reject_repeated_ids(&entries)?;
        let plugins = entries.iter().map(|entry| entry.id.clone()).collect();

        let lister = Lister {
            credentials: Arc::clone(credentials),
            cache: ModelCache::in_dir(environment.cache_dir.as_deref()),
            notices: notices.clone(),
        };
        let mut contributions = Contributions::new(config.hook_timeout, calls.clone(), lister);
        for entry in entries {
            let plugin = registry.load(&entry).await?;
            contributions.load(entry, plugin).await?;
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

    /// The provider of `selected` and, when it is listed, the model.
    ///
    /// # Errors
    ///
    /// Returns [`SelectError`] when no loaded provider has that id, or its listing says the model
    /// is not offered.
    pub(crate) fn locate(&self, selected: &ModelRef) -> Result<Located, SelectError> {
        let provider = self.provider_of(selected)?;
        let model = provider
            .models
            .lookup(&selected.model)
            .map_err(|why| unoffered(selected, why))?;
        Ok(Located {
            provider: Arc::clone(&provider.handle),
            model,
        })
    }

    /// The model `selected` names, once its provider has listed it: waits while the provider has
    /// not answered and the model is not in what is known.
    pub(crate) async fn find(&self, selected: &ModelRef) -> Result<Offered, SelectError> {
        let provider = self.provider_of(selected)?;
        let model = provider
            .models
            .find(&selected.model)
            .await
            .map_err(|why| unoffered(selected, why))?;
        Ok(Offered {
            provider: Arc::clone(&provider.handle),
            model,
        })
    }

    fn provider_of(&self, selected: &ModelRef) -> Result<&LoadedProvider, SelectError> {
        self.providers
            .iter()
            .find(|provider| provider.handle.id() == selected.provider)
            .ok_or_else(|| SelectError::Unknown {
                model: selected.clone(),
            })
    }

    /// Every model the loaded providers are known to offer, in config order.
    pub(crate) fn offered(&self) -> impl Iterator<Item = Offered> {
        self.providers.iter().flat_map(|provider| {
            provider.models.models().into_iter().map(|model| Offered {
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
    pub(crate) async fn relist_models(&self, provider: &ProviderHandle) {
        if let Some(listed) = self
            .providers
            .iter()
            .find(|listed| listed.handle.id() == provider.id())
        {
            listed.models.relist().await;
        }
    }
}

/// Why `selected` is not offered, as the error to report.
fn unoffered(selected: &ModelRef, why: Unoffered) -> SelectError {
    match why {
        Unoffered::ListFailed(source) => SelectError::ModelList {
            provider: selected.provider.clone(),
            source,
        },
        Unoffered::Missing => SelectError::Unknown {
            model: selected.clone(),
        },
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
    /// Lists the models of the providers as they are registered.
    lister: Lister,
    warnings: Vec<String>,
}

impl Contributions {
    fn new(hook_timeout: Duration, calls: Calls, lister: Lister) -> Self {
        Self {
            providers: Vec::new(),
            tools: ToolRegistry::default(),
            commands: Commands::default(),
            hooks: Hooks::default(),
            events: PluginEvents::default(),
            hook_timeout,
            calls,
            lister,
            warnings: Vec::new(),
        }
    }

    /// Runs the handshake for `entry` and registers what it contributes.
    async fn load(
        &mut self,
        entry: PluginEntry,
        plugin: Arc<dyn Plugin>,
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
        self.add_providers(&entry.id, &plugin, manifest.providers);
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

    fn add_providers(
        &mut self,
        owner: &str,
        plugin: &Arc<dyn Plugin>,
        declarations: Vec<ProviderDeclaration>,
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
            let models = ProviderCatalog::start(Arc::clone(&handle), &self.lister);
            self.providers.push(LoadedProvider {
                owner: owner.to_owned(),
                handle,
                models,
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
