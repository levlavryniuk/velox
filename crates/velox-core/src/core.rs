//! The Core: plugin host, active-model selection, and the Front-end seam.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::{Mutex, mpsc};
use velox_plugin::{Plugin, ProviderCx};
use velox_protocol::{
    Hook, InitializeParams, Model, PROTOCOL_VERSION, ProviderError, ToolDeclaration,
};

use crate::config::{Config, ModelRef, PluginEntry, PluginSource};
use crate::error::{StartError, SubmitError};
use crate::event::Events;
use crate::instructions::Instructions;
use crate::prompt::{Environment, PromptHook, PromptPipeline};
use crate::run;
use crate::session::Session;
use crate::subprocess::SubprocessPlugin;
use crate::tools::ToolRegistry;

/// Where the Core finds the plugins a config names: the first-party plugins a binary was built
/// with, by id, and the directory third-party plugins are installed in.
///
/// A `[[plugin]]` entry without a `source` is looked up among the first-party plugins. One with
/// a `source` is started as a subprocess from `<installed dir>/<id>/bin/`.
#[derive(Default)]
pub struct Registry {
    plugins: HashMap<String, Arc<dyn Plugin>>,
    installed_in: Option<PathBuf>,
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

    /// Sets the directory third-party plugins are installed in.
    #[must_use]
    pub fn installed_in(mut self, dir: impl Into<PathBuf>) -> Self {
        self.installed_in = Some(dir.into());
        self
    }

    /// The plugin `entry` names: started if it is third-party, taken from the first-party ones
    /// otherwise.
    fn load(&mut self, entry: &PluginEntry) -> Result<Arc<dyn Plugin>, StartError> {
        match &entry.source {
            Some(source) => self.start_installed(&entry.id, source),
            None => self
                .plugins
                .remove(&entry.id)
                .ok_or_else(|| StartError::UnknownPlugin {
                    id: entry.id.clone(),
                }),
        }
    }

    fn start_installed(
        &self,
        id: &str,
        source: &PluginSource,
    ) -> Result<Arc<dyn Plugin>, StartError> {
        let root = self
            .installed_in
            .as_ref()
            .ok_or_else(|| StartError::NoPluginsDir { id: id.to_owned() })?;
        let program = root.join(id).join("bin").join(&source.bin);
        match SubprocessPlugin::spawn(id, &program) {
            Ok(plugin) => Ok(Arc::new(plugin)),
            Err(error) => Err(StartError::PluginSpawn {
                id: id.to_owned(),
                program,
                source: error,
            }),
        }
    }
}

/// The headless Core. A Front-end drives it with [`submit`](Self::submit) and presents the
/// resulting [`Events`].
pub struct Core {
    inner: Arc<Inner>,
    warnings: Vec<String>,
}

/// State shared with the spawned run.
pub(crate) struct Inner {
    pub(crate) active: Active,
    pub(crate) tools: ToolRegistry,
    pub(crate) prompt: PromptPipeline,
    pub(crate) session: Mutex<Session>,
    busy: AtomicBool,
}

/// The active model and the plugin that serves it.
pub(crate) struct Active {
    pub(crate) plugin: Arc<dyn Plugin>,
    pub(crate) provider: String,
    pub(crate) model: Model,
}

impl Active {
    pub(crate) fn model_ref(&self) -> ModelRef {
        ModelRef {
            provider: self.provider.clone(),
            model: self.model.id.clone(),
        }
    }
}

/// Marks a run as in progress until dropped.
pub(crate) struct BusyGuard(Arc<Inner>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::Release);
    }
}

struct LoadedProvider {
    owner: String,
    plugin: Arc<dyn Plugin>,
    models: Result<Vec<Model>, ProviderError>,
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
#[derive(Default)]
struct Contributions {
    providers: HashMap<String, LoadedProvider>,
    tools: ToolRegistry,
    prompt_hooks: Vec<PromptHook>,
    warnings: Vec<String>,
}

impl Contributions {
    /// Runs the handshake for `entry` and registers what it contributes.
    async fn load(
        &mut self,
        entry: PluginEntry,
        plugin: Arc<dyn Plugin>,
    ) -> Result<(), StartError> {
        let manifest = plugin
            .initialize(InitializeParams {
                protocol: PROTOCOL_VERSION.to_owned(),
                config: entry.config,
            })
            .await
            .map_err(|source| StartError::PluginLoad {
                id: entry.id.clone(),
                source,
            })?;
        if manifest.id != entry.id {
            return Err(StartError::PluginIdMismatch {
                entry: entry.id,
                reported: manifest.id,
            });
        }
        self.add_tools(&entry.id, &plugin, manifest.tools)?;
        if manifest.hooks.contains(&Hook::SystemPrompt) {
            self.prompt_hooks.push(PromptHook {
                owner: entry.id.clone(),
                plugin: Arc::clone(&plugin),
            });
        }
        self.add_providers(&entry.id, &plugin, manifest.providers)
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
        provider_ids: Vec<String>,
    ) {
        for provider_id in provider_ids {
            if let Some(first) = self.providers.get(&provider_id) {
                self.warnings.push(collision_warning(
                    owner,
                    "provider",
                    &provider_id,
                    &first.owner,
                ));
                continue;
            }
            let models = plugin.models(&provider_id, &ProviderCx::default()).await;
            if let Err(error) = &models {
                self.warnings.push(format!(
                    "provider `{provider_id}`: could not list models: {error}"
                ));
            }
            self.providers.insert(
                provider_id,
                LoadedProvider {
                    owner: owner.to_owned(),
                    plugin: Arc::clone(plugin),
                    models,
                },
            );
        }
    }

    /// Takes the selected model's provider out of the loaded ones.
    fn select(&mut self, selected: ModelRef) -> Result<Active, StartError> {
        let Some(loaded) = self.providers.remove(&selected.provider) else {
            return Err(StartError::UnknownModel { model: selected });
        };
        let models = loaded.models.map_err(|source| StartError::ModelList {
            provider: selected.provider.clone(),
            source,
        })?;
        let Some(model) = models.into_iter().find(|model| model.id == selected.model) else {
            return Err(StartError::UnknownModel { model: selected });
        };
        Ok(Active {
            plugin: loaded.plugin,
            provider: selected.provider,
            model,
        })
    }
}

impl Core {
    /// Loads the configured plugins in config order and selects the active model. The run's
    /// messages are appended to `session`.
    ///
    /// # Errors
    ///
    /// Returns [`StartError`] when no model is configured, a plugin is unknown or fails its
    /// handshake, or the selected model is not offered by any loaded provider.
    pub async fn start(
        config: Config,
        mut registry: Registry,
        environment: Environment,
        session: Session,
    ) -> Result<Self, StartError> {
        let selected = config.model.ok_or(StartError::NoModel)?;
        let entries: Vec<PluginEntry> = config.plugins.into_iter().filter(|e| e.enabled).collect();
        reject_repeated_ids(&entries)?;

        let mut contributions = Contributions::default();
        for entry in entries {
            let plugin = registry.load(&entry)?;
            contributions.load(entry, plugin).await?;
        }
        let active = contributions.select(selected)?;
        let (instructions, instruction_warnings) =
            Instructions::discover(&environment, &contributions.tools);
        contributions.warnings.extend(instruction_warnings);
        contributions
            .warnings
            .extend(session.warnings().iter().cloned());

        Ok(Self {
            inner: Arc::new(Inner {
                active,
                tools: contributions.tools,
                prompt: PromptPipeline::new(environment, contributions.prompt_hooks, instructions),
                session: Mutex::new(session),
                busy: AtomicBool::new(false),
            }),
            warnings: contributions.warnings,
        })
    }

    /// Problems found while starting that did not stop it, such as a dropped provider.
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Starts a run from `text` and returns its events.
    ///
    /// # Errors
    ///
    /// Returns [`SubmitError::Busy`] while another run is in progress.
    pub fn submit(&self, text: impl Into<String>) -> Result<Events, SubmitError> {
        if self
            .inner
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(SubmitError::Busy);
        }
        let (sender, receiver) = mpsc::unbounded_channel();
        tokio::spawn(run::run(
            Arc::clone(&self.inner),
            text.into(),
            sender,
            BusyGuard(Arc::clone(&self.inner)),
        ));
        Ok(Events::new(receiver))
    }
}
