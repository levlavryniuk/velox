//! The Core: plugin host, working selection, and the Front-end seam.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Mutex, mpsc};
use velox_plugin::Cancel;
use velox_protocol::{
    Answer, AuthMethod, Completion, Delivery, Dialog, DialogKind, DialogOutcome, Input, Message,
    Model, PluginEvent, SessionEndReason, SessionStartReason, ThinkingLevel,
};

use crate::auth::{self, ProviderLogin};
use crate::calls::{self, Calls};

use crate::commands::{CommandError, CommandInfo, CommandKind, split_command};
use crate::config::{Config, Favourite, ModelRef, Selection};
use crate::config_file::ConfigFile;
use crate::control::{Control, RunHandle};
use crate::credentials::{CredentialError, CredentialStore, Credentials};
use crate::display::{self, ToolDisplay};
use crate::error::{
    AmendError, AuthError, ExpandError, FavouriteError, ReloadError, SelectError, StartError,
    SteerError, SubmitError, SwitchError,
};
use crate::event::{Emitter, Events};
use crate::favourites;
use crate::load::{Loaded, Located, Offered, ProviderHandle, Registry};
use crate::notices::Notices;
use crate::prompt::Environment;
use crate::run;
use crate::session::{Session, SessionError, SessionInfo, SessionStore};
use crate::submission::{Choice, Incoming, Submission};
use crate::ui::{Answerer, Ui, UiEvent};

/// How long a reload waits for the plugins it replaces to hear that the session ended, before it
/// tells the new ones that it started.
const SESSION_END_GRACE: Duration = Duration::from_secs(1);

/// A model a provider offers, as the `/model` picker lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelChoice {
    /// The model's address.
    pub reference: ModelRef,
    /// What the provider says about it.
    pub model: Model,
}

/// What an amend leaves: the conversation that was kept, and the run that goes on from the edit.
#[derive(Debug)]
pub struct Amended {
    /// The messages before the amended one, which the Front-end shows again.
    pub kept: Vec<Message>,
    /// The events of the run that started from the edited message.
    pub events: Events,
}

/// The headless Core. A Front-end drives it with [`submit`](Self::submit) and presents the
/// resulting [`Events`].
pub struct Core {
    inner: Arc<Inner>,
    /// The runs the Core started on its own, which [`next_started_run`](Self::next_started_run)
    /// hands out.
    unasked_runs: Mutex<UnboundedReceiver<Events>>,
    /// What plugins show and ask the user, until a Front-end takes it as its [`Ui`].
    ui: StdMutex<Option<UnboundedReceiver<UiEvent>>>,
    warnings: Vec<String>,
    /// Where `/new` and `/resume` find sessions; without one, sessions are not saved.
    store: Option<SessionStore>,
    /// The config file favourites are saved in; without one, they cannot be.
    config_path: Option<PathBuf>,
    preferences: StdMutex<Preferences>,
}

/// What the config file keeps for the Front-end to choose a selection with.
struct Preferences {
    favourites: Vec<Favourite>,
    /// The thinking level of a model that has no level of its own saved.
    default_thinking: ThinkingLevel,
}

impl Preferences {
    fn of(config: &Config) -> Self {
        Self {
            favourites: config.favourites.clone(),
            default_thinking: config.thinking.unwrap_or_default(),
        }
    }
}

/// State shared with the spawned run.
pub(crate) struct Inner {
    pub(crate) credentials: Arc<Credentials>,
    pub(crate) session: Mutex<Session>,
    pub(crate) environment: Environment,
    registry: Registry,
    pub(crate) control: Control,
    /// The agent notices plugins left that no run has taken yet.
    pub(crate) notices: Notices,
    state: StdMutex<State>,
    /// Where the plugins' handles send their requests, which a reload gives to the new plugins.
    pub(crate) calls: Calls,
    /// Where the events of a run the Core started on its own go.
    unasked_runs: UnboundedSender<Events>,
    /// Where what plugins show and ask the user goes.
    pub(crate) ui: UnboundedSender<UiEvent>,
    /// The kinds of dialog the Front-end draws, which decide the tools a turn offers.
    pub(crate) answerer: Answerer,
}

/// What a reload replaces and a run's adopted selection swaps.
struct State {
    session_generation: u64,
    loaded: Arc<Loaded>,
    selected: Selected,
}

/// The working selection: the model and level a run's requests are made with, once the model is
/// known.
#[derive(Clone)]
enum Selected {
    Ready(Arc<Active>),
    /// The model's provider has not listed it yet, which is the case from a launch with nothing
    /// cached until the listing arrives. A run waits for it.
    Listing(Selection),
}

impl Selected {
    /// `selection`, as ready as what the provider has listed makes it.
    fn locate(located: Located, selection: Selection) -> Self {
        match located.model {
            Some(model) => Self::Ready(Arc::new(Active::new(
                Offered {
                    provider: located.provider,
                    model,
                },
                selection.level,
            ))),
            None => Self::Listing(selection),
        }
    }

    fn selection(&self) -> Selection {
        match self {
            Self::Ready(active) => active.selection(),
            Self::Listing(selection) => selection.clone(),
        }
    }
}

impl Inner {
    /// What the plugins contribute right now. A run keeps the value it started with.
    pub(crate) fn loaded(&self) -> Arc<Loaded> {
        Arc::clone(&self.state().loaded)
    }

    pub(crate) fn session_generation(&self) -> u64 {
        self.state().session_generation
    }

    /// The working selection, as far as it is known.
    fn selected(&self) -> Selected {
        self.state().selected.clone()
    }

    /// The model and level to make the next request with: `None` until the provider has listed
    /// the model, and for good when it lists the model as not offered.
    pub(crate) fn active(&self) -> Option<Arc<Active>> {
        match self.selected() {
            Selected::Ready(active) => Some(active),
            Selected::Listing(selection) => {
                let located = self.loaded().locate(&selection.model).ok()?;
                let model = located.model?;
                self.settle(
                    &selection,
                    Offered {
                        provider: located.provider,
                        model,
                    },
                )
            }
        }
    }

    /// The model and level to make the next request with, waiting for the provider to list the
    /// model if it has not.
    pub(crate) async fn resolve_active(&self) -> Result<Arc<Active>, SelectError> {
        loop {
            let selection = match self.selected() {
                Selected::Ready(active) => return Ok(active),
                Selected::Listing(selection) => selection,
            };
            match self.loaded().find(&selection.model).await {
                Ok(offered) => {
                    if let Some(active) = self.settle(&selection, offered) {
                        return Ok(active);
                    }
                }
                Err(error) if self.selected().selection() == selection => return Err(error),
                // Another model was chosen meanwhile, which is not the one that failed.
                Err(_) => {}
            }
        }
    }

    /// Makes `offered` the active model, unless what was selected has changed since `selection`
    /// was read, which leaves it as it is and returns `None`.
    fn settle(&self, selection: &Selection, offered: Offered) -> Option<Arc<Active>> {
        let active = Arc::new(Active::new(offered, selection.level));
        let mut state = self.state();
        if matches!(&state.selected, Selected::Listing(now) if now == selection) {
            state.selected = Selected::Ready(Arc::clone(&active));
            Some(active)
        } else {
            None
        }
    }

    /// Tells the plugins a session started, after dropping the agent notices left for the one
    /// before: they were about a conversation that is not the one the plugins now see.
    fn announce_session_start(&self, reason: SessionStartReason) {
        self.notices.drop_all();
        self.state().session_generation += 1;
        self.loaded()
            .events
            .publish(&PluginEvent::SessionStart { reason });
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Each field stays valid even if a holder panics while changing it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the one place a run (or a change a run must not overlap) can be, until the guard
    /// drops. `None` when something holds it.
    pub(crate) fn begin(self: &Arc<Self>) -> Option<(RunHandle, BusyGuard)> {
        let handle = self.control.begin()?;
        Some((handle, BusyGuard(Arc::clone(self))))
    }

    /// Spawns a run from `incoming` in the place `handle` and `busy` hold.
    fn spawn_run(
        self: &Arc<Self>,
        incoming: Incoming,
        handle: RunHandle,
        busy: BusyGuard,
    ) -> Events {
        let (emitter, events) = self.open_events();
        self.start_run(incoming, handle, busy, emitter);
        events
    }

    /// The events a run will report, and where it reports them.
    fn open_events(&self) -> (Emitter, Events) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let emitter = Emitter::new(sender, Arc::clone(&self.loaded().events));
        (emitter, Events::new(receiver))
    }

    /// Spawns a run from `incoming` in the place `handle` and `busy` hold, reporting to
    /// `emitter`.
    fn start_run(
        self: &Arc<Self>,
        incoming: Incoming,
        handle: RunHandle,
        busy: BusyGuard,
        emitter: Emitter,
    ) {
        handle.attach(emitter.clone());
        tokio::spawn(run::run(
            Arc::clone(self),
            self.loaded(),
            incoming,
            emitter,
            handle,
            busy,
        ));
    }

    /// Runs `incoming` in the place `handle` holds, for a Front-end that did not ask for it: the
    /// run's events wait for [`Core::next_started_run`].
    pub(crate) fn run_unasked(self: &Arc<Self>, incoming: Incoming, handle: RunHandle) {
        let events = self.spawn_run(incoming, handle, BusyGuard(Arc::clone(self)));
        // The Core holds the receiver for as long as it holds this.
        self.unasked_runs.send(events).ok();
    }

    /// Whether `model` can be selected: a provider offers it and has a credential.
    pub(crate) async fn check_model(&self, model: &ModelRef) -> Result<(), SelectError> {
        let located = self.loaded().locate(model)?;
        self.credentials.required(&located.provider).await?;
        Ok(())
    }

    /// Makes what `choice` names the working selection, at the level in use when it names none.
    /// The run's next request is the first to use it.
    pub(crate) async fn adopt(&self, choice: &Choice) -> Result<(), SelectError> {
        let located = self.loaded().locate(&choice.model)?;
        self.credentials.required(&located.provider).await?;
        let level = choice
            .level
            .unwrap_or_else(|| self.selected().selection().level);
        let selection = Selection {
            model: choice.model.clone(),
            level,
        };
        self.state().selected = Selected::locate(located, selection);
        Ok(())
    }

    /// Steers the run in progress with `input`, once the `input` hooks have seen it. The run
    /// continues with `choice`, if there is one, from the turn that takes the steer.
    pub(crate) async fn steer(&self, incoming: Incoming) -> Result<(), SteerError> {
        let Incoming { input, choice } = incoming;
        let run = self.control.current().ok_or(SteerError::NotRunning)?;
        // A run an amend is still setting up has nowhere to report to yet; it is not running.
        let emit = run.emitter().ok_or(SteerError::NotRunning)?;
        // Asked before the hooks, so that a steer a run is too late for does not pass them twice.
        if !run.takes_steers() {
            return Err(SteerError::NotRunning);
        }
        let loaded = self.loaded();
        match loaded.hooks.input(input.text, input.source, emit).await {
            Some(text) => run.steer(text, choice),
            None => Ok(()),
        }
    }

    /// Delivers a message a plugin sent: it steers the run in progress or waits for the next.
    pub(crate) async fn send_message(self: &Arc<Self>, incoming: Incoming, delivery: Delivery) {
        match delivery {
            Delivery::NextRun => {
                if let Some((handle, incoming)) = self.control.begin_or_queue(incoming) {
                    self.run_unasked(incoming, handle);
                }
            }
            Delivery::Steer => self.steer_or_start(incoming).await,
        }
    }

    /// Steers the run in progress, or starts one when there is none.
    async fn steer_or_start(self: &Arc<Self>, incoming: Incoming) {
        loop {
            // Listen before looking, so an end that comes in between is not missed.
            let ended = self.control.ended();
            tokio::pin!(ended);
            ended.as_mut().enable();
            if let Some(handle) = self.control.begin() {
                return self.run_unasked(incoming, handle);
            }
            match self.steer(incoming.clone()).await {
                Ok(()) | Err(SteerError::Skill(_)) => return,
                // The run is over or about to be: look again once it has ended.
                Err(SteerError::NotRunning) => ended.await,
            }
        }
    }
}

/// The active model, the provider that serves it, and the thinking level it runs at.
pub(crate) struct Active {
    pub(crate) provider: Arc<ProviderHandle>,
    pub(crate) model: Model,
    pub(crate) level: ThinkingLevel,
}

impl Active {
    /// `offered` at `level`, or the nearest level it supports.
    fn new(offered: Offered, level: ThinkingLevel) -> Self {
        Self {
            level: level.clamped_to(&offered.model.thinking_levels),
            provider: offered.provider,
            model: offered.model,
        }
    }

    pub(crate) fn selection(&self) -> Selection {
        Selection {
            model: ModelRef {
                provider: self.provider.id().to_owned(),
                model: self.model.id.clone(),
            },
            level: self.level,
        }
    }
}

/// Marks a run as in progress until dropped.
pub(crate) struct BusyGuard(Arc<Inner>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        if let Some((handle, incoming)) = self.0.control.end() {
            self.0.run_unasked(incoming, handle);
        }
    }
}

impl Core {
    /// Loads the configured plugins in config order and selects the active model, at the level
    /// the session last used it, else off. The run's messages are appended to `session`, and
    /// providers get their credentials from `credential_store`.
    ///
    /// # Errors
    ///
    /// Returns [`StartError`] when no model is configured, a plugin is unknown or fails its
    /// handshake, no loaded provider has the selected model's provider, or that provider needs a
    /// credential and has none.
    ///
    /// Models are not listed before this returns: each provider starts from the list it gave
    /// last launch, if the environment has a cache directory, and lists in the background. A
    /// model its provider does not offer is found out by [`await_model`](Self::await_model) or
    /// by the first run.
    pub async fn start(
        config: Config,
        registry: Registry,
        environment: Environment,
        session: Session,
        credential_store: CredentialStore,
    ) -> Result<Self, StartError> {
        let selected = config.model.clone().ok_or(StartError::NoModel)?;
        let level = session
            .model()
            .map(|used| used.level)
            .or(config.thinking)
            .unwrap_or_default();
        let preferences = Preferences::of(&config);
        let credentials = Arc::new(Credentials::new(credential_store));
        let (calls, requests) = Calls::channel();
        let (ui_events, ui) = unbounded_channel();
        let (loaded, mut warnings) = Loaded::load(
            config,
            &registry,
            &environment,
            &credentials,
            &calls,
            &ui_events,
        )
        .await?;
        let located = loaded.locate(&selected)?;
        credentials.required(&located.provider).await?;
        warnings.extend(session.warnings().iter().cloned());
        let reason = if session.messages().is_empty() {
            SessionStartReason::Startup
        } else {
            SessionStartReason::Resume
        };
        loaded.events.publish(&PluginEvent::SessionStart { reason });

        let (unasked_runs, runs) = unbounded_channel();
        let inner = Arc::new(Inner {
            credentials,
            session: Mutex::new(session),
            environment,
            registry,
            control: Control::default(),
            notices: Notices::default(),
            state: StdMutex::new(State {
                session_generation: 0,
                loaded: Arc::new(loaded),
                selected: Selected::locate(
                    located,
                    Selection {
                        model: selected,
                        level,
                    },
                ),
            }),
            calls,
            unasked_runs,
            ui: ui_events,
            answerer: Answerer::default(),
        });
        tokio::spawn(calls::serve(Arc::downgrade(&inner), requests));
        Ok(Self {
            inner,
            unasked_runs: Mutex::new(runs),
            ui: StdMutex::new(Some(ui)),
            warnings,
            store: None,
            config_path: None,
            preferences: StdMutex::new(preferences),
        })
    }

    /// Lets `/new` and `/resume` create and open sessions in `store`. Without one, a new session
    /// is not saved and there is nothing to resume.
    #[must_use]
    pub fn with_session_store(mut self, store: SessionStore) -> Self {
        self.store = Some(store);
        self
    }

    /// Tells the Core which config file it was started from, which is where it saves favourites.
    /// Without one, a favourite cannot be saved.
    #[must_use]
    pub fn with_config_path(mut self, path: PathBuf) -> Self {
        self.config_path = Some(path);
        self
    }

    /// Problems found while starting that did not stop it, such as a dropped provider.
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// What plugins show and ask the user, for a Front-end that draws the dialogs of kinds
    /// `draws` to present. There is one: the first call takes it, and later calls get `None`.
    ///
    /// The Front-end that takes it answers the dialogs. A tool that asks the user is offered
    /// from the next turn on if the Front-end draws every kind in the tool's `asks`, and no
    /// longer once the `Ui` is dropped. A dialog of a kind the Front-end does not draw comes back
    /// not shown. Until a Front-end takes the `Ui`, the dialogs plugins open wait for it; once it
    /// is dropped, those still waiting and any opened later come back not shown.
    #[must_use]
    pub fn take_ui(&self, draws: &[DialogKind]) -> Option<Ui> {
        let events = self
            .ui
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()?;
        Some(Ui::new(events, draws, self.inner.answerer.clone()))
    }

    /// The ids of the loaded plugins, in config order: the order their statuses are shown in.
    #[must_use]
    pub fn plugins(&self) -> Vec<String> {
        self.inner.loaded().plugins.clone()
    }

    /// The active model, as the provider described it. `None` while the provider has not listed
    /// it, which a launch with nothing cached starts with, and if it lists it as not offered;
    /// [`await_model`](Self::await_model) says which.
    #[must_use]
    pub fn model(&self) -> Option<Model> {
        self.inner.active().map(|active| active.model.clone())
    }

    /// The working selection: the model and thinking level the requests of a run are made with,
    /// which changes only when a run takes a message that was submitted with another.
    #[must_use]
    pub fn selection(&self) -> Selection {
        self.inner.selected().selection()
    }

    /// Waits until the provider of the active model has listed it, which is what the first run
    /// does before its first request.
    ///
    /// # Errors
    ///
    /// Returns [`StartError`] when the provider could not list its models or does not offer the
    /// active one.
    pub async fn await_model(&self) -> Result<(), StartError> {
        self.inner.resolve_active().await?;
        Ok(())
    }

    /// Every model the loaded providers are known to offer, in config order. Providers list
    /// their models in the background, so one that has not answered offers what the last launch
    /// found, or nothing; one that could not list its models offers what it had, and the notice
    /// it sent says why.
    #[must_use]
    pub fn models(&self) -> Vec<ModelChoice> {
        self.inner
            .loaded()
            .offered()
            .map(|offered| ModelChoice {
                reference: offered.reference(),
                model: offered.model,
            })
            .collect()
    }

    /// Whether `model` can be chosen, so that a Front-end refuses a staged selection the Core
    /// would fail the run for.
    ///
    /// # Errors
    ///
    /// Returns [`SelectError`] when no provider offers the model or its provider has no
    /// credential.
    pub async fn check_model(&self, model: &ModelRef) -> Result<(), SelectError> {
        self.inner.check_model(model).await
    }

    /// The favourite models, in the order they were marked, which is the order cycling visits
    /// them in. The catalog need not offer them all right now.
    #[must_use]
    pub fn favourites(&self) -> Vec<Favourite> {
        self.preferences().favourites.clone()
    }

    /// The thinking level a model has when it has none of its own saved: the one the config asks
    /// for, else off.
    #[must_use]
    pub fn default_thinking(&self) -> ThinkingLevel {
        self.preferences().default_thinking
    }

    /// The favourite `model`, when it is one.
    #[must_use]
    pub fn favourite(&self, model: &ModelRef) -> Option<Favourite> {
        self.preferences()
            .favourites
            .iter()
            .find(|favourite| favourite.model == *model)
            .cloned()
    }

    /// Marks `model` as a favourite, after the ones marked already, and saves it in the config
    /// file at once. A model that is one already stays where it is.
    ///
    /// # Errors
    ///
    /// Returns [`FavouriteError`] when there is no config file, or it does not load or cannot be
    /// written; the favourites are then as they were.
    pub async fn mark_favourite(&self, model: &ModelRef) -> Result<(), FavouriteError> {
        self.edit_favourites(model, |file, model| {
            file.add_favourite(model);
        })
        .await
    }

    /// Takes `model` off the favourites, and forgets the thinking level saved for it, in the
    /// config file at once.
    ///
    /// # Errors
    ///
    /// Returns [`FavouriteError`] as [`mark_favourite`](Self::mark_favourite) does.
    pub async fn unmark_favourite(&self, model: &ModelRef) -> Result<(), FavouriteError> {
        self.edit_favourites(model, |file, model| {
            file.remove_favourite(model);
        })
        .await
    }

    /// Saves `level`, as asked for and not as the model clamps it, to be asked for again when the
    /// user chooses the favourite `model` again. A model that is not a favourite has nowhere to
    /// keep it and nothing happens.
    ///
    /// # Errors
    ///
    /// Returns [`FavouriteError`] as [`mark_favourite`](Self::mark_favourite) does.
    pub async fn set_favourite_thinking(
        &self,
        model: &ModelRef,
        level: ThinkingLevel,
    ) -> Result<(), FavouriteError> {
        self.edit_favourites(model, move |file, model| {
            file.set_favourite_thinking(model, level);
        })
        .await
    }

    /// Makes `change` to `model`'s entry in the config file and takes the favourites the file
    /// holds afterwards as the favourites, which include what another session saved in the
    /// meantime.
    async fn edit_favourites(
        &self,
        model: &ModelRef,
        change: impl FnOnce(&mut ConfigFile, &ModelRef) + Send + 'static,
    ) -> Result<(), FavouriteError> {
        let path = self
            .config_path
            .clone()
            .ok_or(FavouriteError::NoConfigFile)?;
        let model = model.clone();
        let saved = favourites::edit(path, move |file| change(file, &model)).await?;
        self.preferences().favourites = saved;
        Ok(())
    }

    fn preferences(&self) -> MutexGuard<'_, Preferences> {
        // Each field stays valid even if a holder panics while changing it.
        self.preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts `dialog` to the user on the Core's own behalf, through the same [`Ui`] that plugins'
    /// dialogs come through. `None` when the user gives up or never sees it.
    pub async fn ask(&self, dialog: Dialog) -> Option<Answer> {
        match calls::ask_user(&self.inner.ui, "velox", dialog, None).await {
            DialogOutcome::Answered { value } => Some(value),
            DialogOutcome::Cancelled | DialogOutcome::NotShown | DialogOutcome::TimedOut => None,
        }
    }

    /// The providers the user can log in to, in config order: those that declare a way to.
    ///
    /// # Errors
    ///
    /// Returns [`CredentialError`] when the credential store cannot be read.
    pub fn logins(&self) -> Result<Vec<ProviderLogin>, CredentialError> {
        auth::logins(&self.inner)
    }

    /// Logs in to `provider` by `method`, one it declared, and stores the credential. The
    /// provider talks to the user meanwhile, through the dialogs and notices the Front-end takes
    /// with [`take_ui`](Self::take_ui), so a Front-end keeps presenting them while this runs.
    /// `cancel` ends the login, which then fails.
    ///
    /// Once it is stored, the models the provider offers are listed again.
    ///
    /// # Errors
    ///
    /// Returns [`AuthError`] when the provider is unknown or does not declare `method`, when it
    /// fails or the user gives up, and when the credential cannot be stored.
    pub async fn login(
        &self,
        provider: &str,
        method: &AuthMethod,
        cancel: &Cancel,
    ) -> Result<(), AuthError> {
        auth::login(&self.inner, provider, method, cancel).await
    }

    /// Forgets the credential stored for `provider`, and lists its models again. A run that
    /// needs it fails from then on until the user logs in.
    ///
    /// # Errors
    ///
    /// Returns [`AuthError`] when the provider is unknown or the store cannot be written.
    pub async fn logout(&self, provider: &str) -> Result<(), AuthError> {
        auth::logout(&self.inner, provider).await
    }

    /// Every command the user can type: the reserved ones a Front-end carries out, the plugins',
    /// and the skills. A skill a command of the same name hides is left out.
    #[must_use]
    pub fn commands(&self) -> Vec<CommandInfo> {
        let loaded = self.inner.loaded();
        let skills = loaded
            .prompt
            .instructions()
            .skills()
            .filter(|(name, _)| !loaded.commands.shadows_skill(name))
            .map(|(name, description)| CommandInfo {
                name: name.to_owned(),
                description: description.to_owned(),
                kind: CommandKind::Skill,
                completes: false,
            });
        loaded.commands.list().chain(skills).collect()
    }

    /// Runs the plugin command `name` with `args`, right away, even while a run is in progress.
    /// `cancel` asks it to stop early.
    ///
    /// # Errors
    ///
    /// Returns [`CommandError`] when no plugin has the command or it failed.
    pub async fn run_command(
        &self,
        name: &str,
        args: &str,
        cancel: &Cancel,
    ) -> Result<(), CommandError> {
        let loaded = self.inner.loaded();
        loaded.commands.run(name, args, cancel).await
    }

    /// What the plugin offers to finish `prefix`, the arguments of command `name` typed so far.
    /// Empty for a command that does not complete, and when the plugin is slow or fails.
    pub async fn complete(&self, name: &str, prefix: &str, cancel: &Cancel) -> Vec<Completion> {
        let loaded = self.inner.loaded();
        loaded.commands.complete(name, prefix, cancel).await
    }

    /// How the plugins render the tool calls and results in `history`, by call id, for a
    /// Front-end that shows a stored session. One round trip per plugin, however long the
    /// history; a call whose tool is not loaded has no entry.
    pub async fn tool_displays(&self, history: &[Message]) -> HashMap<String, ToolDisplay> {
        display::tool_displays(&self.inner.loaded().tools, history, &self.inner.ui).await
    }

    /// The path reserved for the open session, including one not yet written.
    pub async fn session_path(&self) -> Option<std::path::PathBuf> {
        self.inner
            .session
            .lock()
            .await
            .file()
            .map(std::path::Path::to_owned)
    }

    /// Makes the open session discoverable before its first message.
    ///
    /// # Errors
    /// Returns an error if the session cannot be saved.
    pub async fn persist_session(&self) -> Result<(), SessionError> {
        self.inner.session.lock().await.persist()
    }

    /// The conversation of the open session.
    pub async fn history(&self) -> Vec<Message> {
        self.inner.session.lock().await.messages().to_vec()
    }

    /// The saved sessions of this working directory other than the open one, most recently
    /// written first. Empty when sessions are not being saved.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] when the sessions directory cannot be read.
    pub async fn sessions(&self) -> Result<Vec<SessionInfo>, SessionError> {
        let Some(store) = &self.store else {
            return Ok(Vec::new());
        };
        let mut sessions = store.list_sessions(&self.inner.environment.cwd)?;
        if let Some(open) = self.inner.session.lock().await.id() {
            sessions.retain(|session| session.id != open);
        }
        Ok(sessions)
    }

    /// Starts a new, empty session. The conversation so far stays in its file.
    ///
    /// # Errors
    ///
    /// Returns [`SwitchError::Busy`] while a run is in progress.
    pub async fn new_session(&self) -> Result<(), SwitchError> {
        let (_run, _busy) = self.inner.begin().ok_or(SwitchError::Busy)?;
        let session = match &self.store {
            Some(store) => store.create(&self.inner.environment.cwd),
            None => Session::ephemeral(),
        };
        self.replace_session(session, SessionEndReason::New, SessionStartReason::New)
            .await;
        Ok(())
    }

    /// Opens the saved session `id` in place of the open one, and goes back to the model and
    /// thinking level it last used. The warnings say what could not be restored.
    ///
    /// # Errors
    ///
    /// Returns [`SwitchError`] while a run is in progress, when sessions are not being saved,
    /// and when the session cannot be opened; the open session is then kept. A session another
    /// velox process has open is continued in a copy, and the warnings say so.
    pub async fn resume(&self, id: &str) -> Result<Vec<String>, SwitchError> {
        let (_run, _busy) = self.inner.begin().ok_or(SwitchError::Busy)?;
        let store = self.store.as_ref().ok_or(SwitchError::NotSaving)?;
        if self.inner.session.lock().await.id() == Some(id) {
            return Ok(Vec::new());
        }
        let session = store.open(id)?;
        let mut warnings = session.warnings().to_vec();
        if let Some(used) = session.model() {
            warnings.extend(self.restore(used).await);
        }
        self.replace_session(
            session,
            SessionEndReason::Resume,
            SessionStartReason::Resume,
        )
        .await;
        Ok(warnings)
    }

    /// Ends the open session and starts `session` in its place, telling the plugins.
    async fn replace_session(
        &self,
        session: Session,
        ended: SessionEndReason,
        started: SessionStartReason,
    ) {
        let events = Arc::clone(&self.inner.loaded().events);
        events.publish(&PluginEvent::SessionEnd { reason: ended });
        *self.inner.session.lock().await = session;
        self.inner.announce_session_start(started);
    }

    /// Goes back to the model a resumed session used; a warning says why it could not.
    async fn restore(&self, used: &Selection) -> Option<String> {
        let restored = self.inner.adopt(&Choice::from(used.clone())).await;
        restored.err().map(|error| {
            format!(
                "the session used {}, which is not available ({error}); keeping the current model",
                used.model
            )
        })
    }

    /// Loads the plugins again from `config` and swaps them in: the tools, commands, providers,
    /// models, skills and retry policy it describes take effect from the next run. The active
    /// model stays, at its level, and must still be offered: a provider with no cached models
    /// is waited for. The warnings say what was dropped.
    ///
    /// Nothing changes unless everything loads, so a config that fails keeps the plugins that
    /// were running. The data directory and where sessions are kept do not change.
    ///
    /// # Errors
    ///
    /// Returns [`ReloadError::Busy`] while a run is in progress, and [`ReloadError::Failed`] when
    /// a plugin fails its handshake or the active model is no longer offered.
    pub async fn reload(&self, config: Config) -> Result<Vec<String>, ReloadError> {
        let (_run, _busy) = self.inner.begin().ok_or(ReloadError::Busy)?;
        let preferences = Preferences::of(&config);
        let (loaded, warnings) = Loaded::load(
            config,
            &self.inner.registry,
            &self.inner.environment,
            &self.inner.credentials,
            &self.inner.calls,
            &self.inner.ui,
        )
        .await?;
        let previous = self.swap_in(loaded).await?;
        *self.preferences() = preferences;
        previous.events.publish(&PluginEvent::SessionEnd {
            reason: SessionEndReason::Reload,
        });
        previous.events.flush(SESSION_END_GRACE).await;
        self.inner
            .announce_session_start(SessionStartReason::Reload);
        Ok(warnings)
    }

    /// Makes `loaded` what the Core runs on, with the model in use now taken from it: waited for
    /// when its provider has not listed it. Returns what it replaces.
    ///
    /// A model chosen while that waits is the one that is kept, so the wait starts again from it.
    async fn swap_in(&self, loaded: Loaded) -> Result<Arc<Loaded>, StartError> {
        loop {
            let current = self.inner.selected().selection();
            let offered = loaded.find(&current.model).await?;
            let mut state = self.inner.state();
            if state.selected.selection() == current {
                state.selected = Selected::Ready(Arc::new(Active::new(offered, current.level)));
                return Ok(std::mem::replace(&mut state.loaded, Arc::new(loaded)));
            }
        }
    }

    /// Starts a run from `submission` and returns its events. A `/skill-name` is first expanded
    /// to the skill's instructions. The run adopts the selection the submission carries, if any,
    /// as its working selection before its first request.
    ///
    /// # Errors
    ///
    /// Returns [`SubmitError::Busy`] while another run is in progress, and
    /// [`SubmitError::Skill`] when a skill's file cannot be read.
    pub fn submit(&self, submission: impl Into<Submission>) -> Result<Events, SubmitError> {
        let incoming = self.expand(submission.into())?;
        let Some((handle, busy)) = self.inner.begin() else {
            return Err(SubmitError::Busy);
        };
        Ok(self.inner.spawn_run(incoming, handle, busy))
    }

    /// Replaces the user message numbered `user_message` (counting from 0, in the order of
    /// [`history`](Self::history)) with `text` and runs again from there: that message and
    /// everything after it is discarded from the session, and its file is cut back. Cannot be
    /// undone. A `/skill-name` is first expanded to the skill's instructions.
    ///
    /// A run in progress is aborted and waited for, and the steers it had not taken are
    /// discarded. The run that starts adopts the selection the submission carries; without one,
    /// the model and thinking level in use stay.
    ///
    /// # Errors
    ///
    /// Returns [`AmendError::Skill`] when a skill's file cannot be read, and
    /// [`AmendError::Session`] when there is no such message or the session file cannot be cut.
    pub async fn amend(
        &self,
        user_message: usize,
        submission: impl Into<Submission>,
    ) -> Result<Amended, AmendError> {
        let incoming = self.expand(submission.into())?;
        let handle = self.inner.control.take_over().await;
        let busy = BusyGuard(Arc::clone(&self.inner));
        let (kept, discarded) = {
            let mut session = self.inner.session.lock().await;
            let discarded = session.amend(user_message)?;
            (session.messages().to_vec(), discarded)
        };
        // Told with the session unlocked, so that a plugin can read the session it is told about.
        let (emitter, events) = self.inner.open_events();
        self.inner.loaded().hooks.amend(&discarded, &emitter).await;
        self.inner.announce_session_start(SessionStartReason::Amend);
        self.inner.start_run(incoming, handle, busy, emitter);
        Ok(Amended { kept, events })
    }

    /// The events of the next run the Core started on its own: one a plugin started by sending a
    /// message while the agent was idle, or by queueing one for after the run in progress. A
    /// Front-end waits on this next to its own runs and presents what comes the way it does for
    /// [`submit`](Self::submit), which fails with [`SubmitError::Busy`] meanwhile.
    ///
    /// Runs wait for their turn here, so a Front-end that does not call this never sees them, but
    /// they run all the same.
    pub async fn next_started_run(&self) -> Events {
        match self.unasked_runs.lock().await.recv().await {
            Some(events) => events,
            // The Core holds the sender for as long as it holds the receiver.
            None => std::future::pending().await,
        }
    }

    /// Steers the run in progress with `submission`: the run takes it as a user message at its
    /// next boundary, after the tool results of the turn that is under way. Every steer queued
    /// by then is taken together, in the order they came, for the same next turn, and the
    /// selection of the latest one that carries any becomes the working selection from that
    /// turn on. A `/skill-name` is first expanded to the skill's instructions, and the plugins'
    /// `input` hooks see the text before it is queued; one that consumes it leaves nothing to
    /// take.
    ///
    /// # Errors
    ///
    /// Returns [`SteerError::NotRunning`] when there is no run to steer; the text is then
    /// ordinary input for [`submit`](Self::submit). Returns [`SteerError::Skill`] when a skill's
    /// file cannot be read.
    pub async fn steer(&self, submission: impl Into<Submission>) -> Result<(), SteerError> {
        self.inner.steer(self.expand(submission.into())?).await
    }

    /// Aborts the run in progress: its request is cancelled at once, running tools are told to
    /// stop, and the run ends with [`RunOutcome::Aborted`](crate::RunOutcome::Aborted).
    /// Steers it had not taken are discarded. Does nothing when no run is in progress.
    pub fn abort(&self) {
        if let Some(run) = self.inner.control.current() {
            run.abort();
        }
    }

    /// `submission` as the message it stands for: the instructions of the skill its text names,
    /// when it is `/skill-name arguments`, and the text itself otherwise. Expanding the result
    /// changes nothing.
    fn expand(&self, submission: Submission) -> Result<Incoming, ExpandError> {
        let Submission { text, selection } = submission;
        Ok(Incoming {
            input: Input::user(self.expand_text(text)?),
            choice: selection.map(Choice::from),
        })
    }

    fn expand_text(&self, text: String) -> Result<String, ExpandError> {
        let Some((name, args)) = split_command(&text) else {
            return Ok(text);
        };
        let loaded = self.inner.loaded();
        if loaded.commands.shadows_skill(name) {
            return Ok(text);
        }
        match loaded.prompt.instructions().expand(name, args) {
            Some(expanded) => expanded,
            None => Ok(text),
        }
    }
}
