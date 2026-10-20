//! The Core: plugin host, active-model selection, and the Front-end seam.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::{Mutex, mpsc};
use velox_plugin::{Plugin, ProviderCx};
use velox_protocol::{
    Hook, InitializeParams, Message, Model, PROTOCOL_VERSION, ProviderDeclaration, ProviderError,
    ProviderErrorKind, ToolDeclaration,
};

use crate::config::{Config, ModelRef, PluginEntry, PluginSource};
use crate::control::Control;
use crate::credentials::{CredentialStore, Credentials};
use crate::display::{self, ToolDisplay};
use crate::error::{StartError, SteerError, SubmitError};
use crate::event::Events;
use crate::instructions::Instructions;
use crate::prompt::{Environment, PromptHook, PromptPipeline};
use crate::retry::RetryPolicy;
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
    pub(crate) credentials: Credentials,
    pub(crate) retry: RetryPolicy,
    pub(crate) tools: ToolRegistry,
    pub(crate) prompt: PromptPipeline,
    pub(crate) session: Mutex<Session>,
    control: Control,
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

/// The active model and the provider that serves it.
pub(crate) struct Active {
    pub(crate) provider: ProviderHandle,
    pub(crate) model: Model,
}

impl Active {
    pub(crate) fn model_ref(&self) -> ModelRef {
        ModelRef {
            provider: self.provider.id().to_owned(),
            model: self.model.id.clone(),
        }
    }
}

/// Marks a run as in progress until dropped.
pub(crate) struct BusyGuard(Arc<Inner>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.control.end();
    }
}

struct LoadedProvider {
    owner: String,
    handle: ProviderHandle,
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
        credentials: &Credentials,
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
            if let Some(first) = self.providers.get(&declaration.id) {
                self.warnings.push(collision_warning(
                    owner,
                    "provider",
                    &declaration.id,
                    &first.owner,
                ));
                continue;
            }
            let handle = ProviderHandle {
                plugin: Arc::clone(plugin),
                declaration,
            };
            let models = list_models(&handle, credentials).await;
            if let Err(error) = &models {
                self.warnings.push(format!(
                    "provider `{}`: could not list models: {error}",
                    handle.id()
                ));
            }
            self.providers.insert(
                handle.id().to_owned(),
                LoadedProvider {
                    owner: owner.to_owned(),
                    handle,
                    models,
                },
            );
        }
    }

    /// Takes the selected model's provider out of the loaded ones, which must have the
    /// credential it needs.
    async fn select(
        &mut self,
        selected: ModelRef,
        credentials: &Credentials,
    ) -> Result<Active, StartError> {
        let Some(loaded) = self.providers.remove(&selected.provider) else {
            return Err(StartError::UnknownModel { model: selected });
        };
        credentials.required(&loaded.handle).await?;
        let models = loaded.models.map_err(|source| StartError::ModelList {
            provider: selected.provider.clone(),
            source,
        })?;
        let Some(model) = models.into_iter().find(|model| model.id == selected.model) else {
            return Err(StartError::UnknownModel { model: selected });
        };
        Ok(Active {
            provider: loaded.handle,
            model,
        })
    }
}

/// The models `provider` offers, called with its credential when one is stored.
async fn list_models(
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

impl Core {
    /// Loads the configured plugins in config order and selects the active model. The run's
    /// messages are appended to `session`, and providers get their credentials from
    /// `credential_store`.
    ///
    /// # Errors
    ///
    /// Returns [`StartError`] when no model is configured, a plugin is unknown or fails its
    /// handshake, the selected model is not offered by any loaded provider, or its provider
    /// needs a credential and has none.
    pub async fn start(
        config: Config,
        mut registry: Registry,
        environment: Environment,
        session: Session,
        credential_store: CredentialStore,
    ) -> Result<Self, StartError> {
        let selected = config.model.ok_or(StartError::NoModel)?;
        let entries: Vec<PluginEntry> = config.plugins.into_iter().filter(|e| e.enabled).collect();
        reject_repeated_ids(&entries)?;

        let credentials = Credentials::new(credential_store);
        let mut contributions = Contributions::default();
        for entry in entries {
            let plugin = registry.load(&entry)?;
            contributions.load(entry, plugin, &credentials).await?;
        }
        let active = contributions.select(selected, &credentials).await?;
        let (instructions, instruction_warnings) =
            Instructions::discover(&environment, &contributions.tools);
        contributions.warnings.extend(instruction_warnings);
        contributions
            .warnings
            .extend(session.warnings().iter().cloned());

        Ok(Self {
            inner: Arc::new(Inner {
                active,
                credentials,
                retry: config.retry,
                tools: contributions.tools,
                prompt: PromptPipeline::new(environment, contributions.prompt_hooks, instructions),
                session: Mutex::new(session),
                control: Control::default(),
            }),
            warnings: contributions.warnings,
        })
    }

    /// Problems found while starting that did not stop it, such as a dropped provider.
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The active model, as the provider described it.
    #[must_use]
    pub fn model(&self) -> &Model {
        &self.inner.active.model
    }

    /// The active model's address, `provider_id/model_id`.
    #[must_use]
    pub fn model_ref(&self) -> ModelRef {
        self.inner.active.model_ref()
    }

    /// How the plugins render the tool calls and results in `history`, by call id, for a
    /// Front-end that shows a stored session. One round trip per plugin, however long the
    /// history; a call whose tool is not loaded has no entry.
    pub async fn tool_displays(&self, history: &[Message]) -> HashMap<String, ToolDisplay> {
        display::tool_displays(&self.inner.tools, history).await
    }

    /// Starts a run from `text` and returns its events.
    ///
    /// # Errors
    ///
    /// Returns [`SubmitError::Busy`] while another run is in progress.
    pub fn submit(&self, text: impl Into<String>) -> Result<Events, SubmitError> {
        let Some(handle) = self.inner.control.begin() else {
            return Err(SubmitError::Busy);
        };
        let (sender, receiver) = mpsc::unbounded_channel();
        tokio::spawn(run::run(
            Arc::clone(&self.inner),
            text.into(),
            sender,
            handle,
            BusyGuard(Arc::clone(&self.inner)),
        ));
        Ok(Events::new(receiver))
    }

    /// Steers the run in progress with `text`: the run takes it as a user message at its next
    /// boundary, after the tool results of the turn that is under way. Every steer queued by
    /// then is taken, in the order they came.
    ///
    /// # Errors
    ///
    /// Returns [`SteerError::NotRunning`] when there is no run to steer; the text is then
    /// ordinary input for [`submit`](Self::submit).
    pub fn steer(&self, text: impl Into<String>) -> Result<(), SteerError> {
        self.inner
            .control
            .current()
            .ok_or(SteerError::NotRunning)?
            .steer(text.into())
    }

    /// Aborts the run in progress: its request is cancelled at once, running tools are told to
    /// stop, and the run ends with [`RunOutcome::Aborted`](crate::RunOutcome::Aborted).
    /// Steers it had not taken are discarded. Does nothing when no run is in progress.
    pub fn abort(&self) {
        if let Some(run) = self.inner.control.current() {
            run.abort();
        }
    }
}
