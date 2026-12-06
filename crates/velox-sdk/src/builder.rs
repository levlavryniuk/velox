//! The typed builder that erases author-written contributions into a [`Plugin`].

use std::collections::HashSet;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};

use schemars::JsonSchema;
use serde::de::DeserializeOwned;

use velox_plugin::{
    BoxFuture, CommandCx, CoreHandle, EventCx, EventSink, HookCx, LoginCx, Plugin, ProviderCx,
    ToolCx,
};
use velox_protocol::{
    AmendParams, AuthMethod, CommandDeclaration, Completion, Credential, DisplayLines,
    DisplayRequest, InitializeParams, Input, InputAction, Manifest, Message, Model,
    PROTOCOL_VERSION, PluginError, PluginEvent, PromptSection, ProviderDeclaration, ProviderError,
    ProviderErrorKind, Request, ToolCall, ToolCallAction, ToolDeclaration, ToolResult,
};

use crate::command::Command;
use crate::hooks::{
    AmendHook, ContextHook, HookSet, InputHook, Observer, StaticSection, SystemPrompt,
    ToolCallHook, ToolResultHook,
};
use crate::provider::Provider;
use crate::tool::Tool;

type ConfigParser<C> = Box<dyn Fn(serde_json::Value) -> Result<C, PluginError> + Send + Sync>;

/// Takes in the plugin's config at a handshake, for state that is no contribution.
type ConfigReader<C> = Box<dyn Fn(&C) -> Result<(), PluginError> + Send + Sync>;

/// Registers a plugin's contributions and builds the wire [`Plugin`].
///
/// `C` is the plugin's typed config section; it is parsed at `initialize` and handed to the
/// factories registered with [`providers`](Self::providers), [`tools`](Self::tools) and
/// [`commands`](Self::commands), and to [`on_config`](Self::on_config).
#[must_use]
pub struct PluginBuilder<C = ()> {
    id: String,
    parse_config: ConfigParser<C>,
    config_schema: Option<serde_json::Value>,
    config_readers: Vec<ConfigReader<C>>,
    sources: Contributions<C>,
    hooks: HookSet,
}

/// Where the plugin's providers, tools and commands come from.
struct Contributions<C> {
    providers: Sources<C, dyn DynProvider>,
    tools: Sources<C, dyn DynTool>,
    commands: Sources<C, dyn DynCommand>,
}

impl<C> Contributions<C> {
    fn new() -> Self {
        Self {
            providers: Sources::new(),
            tools: Sources::new(),
            commands: Sources::new(),
        }
    }

    /// Runs every source on `config`, refusing a name used twice within a kind.
    fn create(&self, config: &C) -> Result<Created, PluginError> {
        let created = Created {
            providers: self.providers.create(config)?,
            tools: self.tools.create(config)?,
            commands: self.commands.create(config)?,
        };
        reject_repeats(
            "provider",
            created.providers.iter().map(|provider| provider.id()),
        )?;
        reject_repeats("tool", created.tools.iter().map(|tool| tool.name()))?;
        reject_repeats(
            "command",
            created.commands.iter().map(|command| command.name()),
        )?;
        Ok(created)
    }
}

/// The contributions the sources made at the latest handshake.
#[derive(Default)]
struct Created {
    providers: Vec<Arc<dyn DynProvider>>,
    tools: Vec<Arc<dyn DynTool>>,
    commands: Vec<Arc<dyn DynCommand>>,
}

/// Makes contributions from the plugin's config.
type Factory<C, T> = Box<dyn Fn(&C) -> Result<Vec<Arc<T>>, PluginError> + Send + Sync>;

/// Where some of a plugin's contributions of one kind come from, in registration order.
struct Sources<C, T: ?Sized>(Vec<Source<C, T>>);

enum Source<C, T: ?Sized> {
    /// One contribution, built before the handshake.
    Fixed(Arc<T>),
    /// Contributions created from the plugin's config at every handshake.
    FromConfig(Factory<C, T>),
}

impl<C, T: ?Sized> Sources<C, T> {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn fixed(&mut self, contribution: Arc<T>) {
        self.0.push(Source::Fixed(contribution));
    }

    fn add_factory(
        &mut self,
        build: impl Fn(&C) -> Result<Vec<Arc<T>>, PluginError> + Send + Sync + 'static,
    ) {
        self.0.push(Source::FromConfig(Box::new(build)));
    }

    /// Every contribution, with the factories run on `config`.
    fn create(&self, config: &C) -> Result<Vec<Arc<T>>, PluginError> {
        let mut created = Vec::new();
        for source in &self.0 {
            match source {
                Source::Fixed(contribution) => created.push(Arc::clone(contribution)),
                Source::FromConfig(factory) => created.extend(factory(config)?),
            }
        }
        Ok(created)
    }
}

impl PluginBuilder<()> {
    /// A builder for a plugin that takes no config; a non-empty section is rejected.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            parse_config: Box::new(|value| {
                let empty = match &value {
                    serde_json::Value::Null => true,
                    serde_json::Value::Object(map) => map.is_empty(),
                    serde_json::Value::Bool(_)
                    | serde_json::Value::Number(_)
                    | serde_json::Value::String(_)
                    | serde_json::Value::Array(_) => false,
                };
                if empty {
                    Ok(())
                } else {
                    Err(PluginError::new("this plugin takes no config"))
                }
            }),
            config_schema: None,
            config_readers: Vec::new(),
            sources: Contributions::new(),
            hooks: HookSet::default(),
        }
    }
}

impl<C: DeserializeOwned + JsonSchema + 'static> PluginBuilder<C> {
    /// A builder for a plugin whose `[plugin.config]` section deserializes into `C`. The schema
    /// of `C` goes out in the handshake.
    ///
    /// Put `#[serde(deny_unknown_fields)]` on `C` so typos are errors.
    pub fn with_config(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            parse_config: Box::new(|value| {
                serde_json::from_value(value)
                    .map_err(|error| PluginError::new(format!("invalid config: {error}")))
            }),
            config_schema: Some(schemars::schema_for!(C).to_value()),
            config_readers: Vec::new(),
            sources: Contributions::new(),
            hooks: HookSet::default(),
        }
    }
}

impl<C: 'static> PluginBuilder<C> {
    /// Contributes one provider.
    pub fn provider(mut self, provider: impl Provider) -> Self {
        self.sources.providers.fixed(Arc::new(provider));
        self
    }

    /// Contributes the providers `build` creates from the plugin's config.
    pub fn providers<P: Provider>(
        mut self,
        build: impl Fn(&C) -> Result<Vec<P>, PluginError> + Send + Sync + 'static,
    ) -> Self {
        self.sources.providers.add_factory(move |config| {
            Ok(build(config)?
                .into_iter()
                .map(|provider| Arc::new(provider) as Arc<dyn DynProvider>)
                .collect())
        });
        self
    }

    /// Contributes a tool. Its name must be unique within the plugin, or the handshake fails.
    pub fn tool(mut self, tool: impl Tool) -> Self {
        self.sources.tools.fixed(Arc::new(tool));
        self
    }

    /// Contributes the tools `build` creates from the plugin's config. It runs at every
    /// handshake, so a reload with other config rebuilds them. A name shared with another tool,
    /// fixed or made by a factory, fails the handshake.
    pub fn tools<T: Tool>(
        mut self,
        build: impl Fn(&C) -> Result<Vec<T>, PluginError> + Send + Sync + 'static,
    ) -> Self {
        self.sources.tools.add_factory(move |config| {
            Ok(build(config)?
                .into_iter()
                .map(|tool| Arc::new(tool) as Arc<dyn DynTool>)
                .collect())
        });
        self
    }

    /// Contributes a command. Its name must be unique within the plugin, or the handshake fails.
    pub fn command(mut self, command: impl Command) -> Self {
        self.sources.commands.fixed(Arc::new(command));
        self
    }

    /// Contributes the commands `build` creates from the plugin's config. It runs at every
    /// handshake, so a reload with other config rebuilds them. A name shared with another
    /// command, fixed or made by a factory, fails the handshake.
    pub fn commands<K: Command>(
        mut self,
        build: impl Fn(&C) -> Result<Vec<K>, PluginError> + Send + Sync + 'static,
    ) -> Self {
        self.sources.commands.add_factory(move |config| {
            Ok(build(config)?
                .into_iter()
                .map(|command| Arc::new(command) as Arc<dyn DynCommand>)
                .collect())
        });
        self
    }

    /// Subscribes to the `system_prompt` hook. Handlers added more than once all contribute, in
    /// the order they were added.
    pub fn system_prompt(mut self, hook: impl SystemPrompt) -> Self {
        self.hooks.add_system_prompt(hook);
        self
    }

    /// Subscribes to the `input` hook. A plugin has at most one, or the handshake fails.
    pub fn input(mut self, hook: impl InputHook) -> Self {
        self.hooks.add_input(hook);
        self
    }

    /// Subscribes to the `context` hook. A plugin has at most one, or the handshake fails.
    pub fn context(mut self, hook: impl ContextHook) -> Self {
        self.hooks.add_context(hook);
        self
    }

    /// Subscribes to the `tool_call` hook. A plugin has at most one, or the handshake fails.
    pub fn tool_call(mut self, hook: impl ToolCallHook) -> Self {
        self.hooks.add_tool_call(hook);
        self
    }

    /// Subscribes to the `tool_result` hook. A plugin has at most one, or the handshake fails.
    pub fn tool_result(mut self, hook: impl ToolResultHook) -> Self {
        self.hooks.add_tool_result(hook);
        self
    }

    /// Subscribes to the `amend` hook. A plugin has at most one, or the handshake fails.
    pub fn amend(mut self, hook: impl AmendHook) -> Self {
        self.hooks.add_amend(hook);
        self
    }

    /// Observes the plugin events named in the observer's [`EVENTS`](Observer::EVENTS). Observers
    /// added more than once all receive the events they subscribed to, in the order they were
    /// added.
    pub fn observe(mut self, observer: impl Observer) -> Self {
        self.hooks.add_observer(observer);
        self
    }

    /// Hands the plugin's config to `read` at every handshake, before the factories run: for
    /// state that is no contribution, such as what a hook goes by. An error refuses the
    /// handshake.
    pub fn on_config(
        mut self,
        read: impl Fn(&C) -> Result<(), PluginError> + Send + Sync + 'static,
    ) -> Self {
        self.config_readers.push(Box::new(read));
        self
    }

    /// Adds a section to the system prompt that never changes.
    pub fn prompt_section(self, id: impl Into<String>, text: impl Into<String>) -> Self {
        self.system_prompt(StaticSection(PromptSection::new(id, text)))
    }

    /// Erases the contributions into the wire [`Plugin`].
    #[must_use]
    pub fn build(self) -> Arc<dyn Plugin> {
        Arc::new(Built {
            id: self.id,
            parse_config: self.parse_config,
            config_schema: self.config_schema,
            config_readers: self.config_readers,
            sources: self.sources,
            created: RwLock::default(),
            core: RwLock::default(),
            hooks: self.hooks,
        })
    }
}

struct Built<C> {
    id: String,
    parse_config: ConfigParser<C>,
    config_schema: Option<serde_json::Value>,
    config_readers: Vec<ConfigReader<C>>,
    sources: Contributions<C>,
    created: RwLock<Created>,
    /// The connection to the Core, which the contexts of the plugin's handlers carry.
    core: RwLock<CoreHandle>,
    hooks: HookSet,
}

impl<C> Built<C> {
    fn core(&self) -> CoreHandle {
        self.core
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn created(&self) -> RwLockReadGuard<'_, Created> {
        self.created.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn provider(&self, id: &str) -> Result<Arc<dyn DynProvider>, ProviderError> {
        self.created()
            .providers
            .iter()
            .find(|provider| provider.id() == id)
            .cloned()
            .ok_or_else(|| {
                ProviderError::new(
                    ProviderErrorKind::Other,
                    format!("plugin `{}` has no provider `{id}`", self.id),
                )
            })
    }

    fn tool(&self, name: &str) -> Option<Arc<dyn DynTool>> {
        self.created()
            .tools
            .iter()
            .find(|candidate| candidate.name() == name)
            .cloned()
    }

    fn call_tool_now<'a>(
        &'a self,
        tool: &'a str,
        args: serde_json::Value,
        cx: &'a ToolCx,
    ) -> BoxFuture<'a, ToolResult> {
        let Some(found) = self.tool(tool) else {
            let message = format!("plugin `{}` has no tool `{tool}`", self.id);
            return Box::pin(std::future::ready(ToolResult::error(message)));
        };
        Box::pin(async move {
            let cx = cx.clone().with_core(self.core());
            found.call(args, &cx).await
        })
    }

    fn command(&self, name: &str) -> Result<Arc<dyn DynCommand>, PluginError> {
        self.created()
            .commands
            .iter()
            .find(|candidate| candidate.name() == name)
            .cloned()
            .ok_or_else(|| {
                PluginError::new(format!("plugin `{}` has no command `{name}`", self.id))
            })
    }

    fn display_now(&self, request: &DisplayRequest) -> DisplayLines {
        let (DisplayRequest::Call { tool, .. } | DisplayRequest::Result { tool, .. }) = request;
        self.tool(tool)?.display(request)
    }

    /// `error` that says what config the plugin wants, when it takes any.
    fn with_schema(&self, error: PluginError) -> PluginError {
        match &self.config_schema {
            Some(schema) => error.with_config_schema(schema.clone()),
            None => error,
        }
    }

    fn initialize_now(&self, params: InitializeParams) -> Result<Manifest, PluginError> {
        let config = (self.parse_config)(params.config).map_err(|error| self.with_schema(error))?;
        self.hooks.check()?;
        for read in &self.config_readers {
            read(&config)?;
        }
        let created = self.sources.create(&config)?;
        let manifest = Manifest {
            id: self.id.clone(),
            protocol: PROTOCOL_VERSION.to_owned(),
            providers: created
                .providers
                .iter()
                .map(|provider| ProviderDeclaration {
                    id: provider.id().to_owned(),
                    auth: provider.auth(),
                })
                .collect(),
            tools: created
                .tools
                .iter()
                .map(|tool| tool.declaration())
                .collect(),
            commands: created
                .commands
                .iter()
                .map(|command| command.declaration())
                .collect(),
            hooks: self.hooks.subscribed(),
            events: self.hooks.subscribed_events(),
            config_schema: self.config_schema.clone(),
        };
        *self.created.write().unwrap_or_else(PoisonError::into_inner) = created;
        Ok(manifest)
    }
}

/// A repeated id within one plugin is a bug in the plugin, caught at the handshake.
fn reject_repeats<'a>(kind: &str, ids: impl Iterator<Item = &'a str>) -> Result<(), PluginError> {
    let mut seen = HashSet::new();
    match ids.into_iter().find(|id| !seen.insert(*id)) {
        Some(id) => Err(PluginError::new(format!("duplicate {kind} id `{id}`"))),
        None => Ok(()),
    }
}

impl<C: 'static> Plugin for Built<C> {
    fn connect(&self, core: CoreHandle) {
        *self.core.write().unwrap_or_else(PoisonError::into_inner) = core;
    }

    fn initialize(&self, params: InitializeParams) -> BoxFuture<'_, Result<Manifest, PluginError>> {
        Box::pin(async move { self.initialize_now(params) })
    }

    fn models<'a>(
        &'a self,
        provider: &'a str,
        cx: &'a ProviderCx,
    ) -> BoxFuture<'a, Result<Vec<Model>, ProviderError>> {
        Box::pin(async move { self.provider(provider)?.models(cx).await })
    }

    fn login<'a>(
        &'a self,
        provider: &'a str,
        method: &'a AuthMethod,
        cx: &'a LoginCx,
    ) -> BoxFuture<'a, Result<Credential, ProviderError>> {
        Box::pin(async move {
            let cx = cx.clone().with_core(self.core());
            self.provider(provider)?.login(method, &cx).await
        })
    }

    fn refresh<'a>(
        &'a self,
        provider: &'a str,
        credential: Credential,
    ) -> BoxFuture<'a, Result<Credential, ProviderError>> {
        Box::pin(async move { self.provider(provider)?.refresh(credential).await })
    }

    fn stream<'a>(
        &'a self,
        provider: &'a str,
        request: Request,
        cx: &'a ProviderCx,
        sink: EventSink,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move { self.provider(provider)?.stream(request, cx, sink).await })
    }

    fn call_tool<'a>(
        &'a self,
        tool: &'a str,
        args: serde_json::Value,
        cx: &'a ToolCx,
    ) -> BoxFuture<'a, ToolResult> {
        self.call_tool_now(tool, args, cx)
    }

    fn display(&self, requests: Vec<DisplayRequest>) -> BoxFuture<'_, Vec<DisplayLines>> {
        let lines = requests
            .iter()
            .map(|request| self.display_now(request))
            .collect();
        Box::pin(std::future::ready(lines))
    }

    fn run_command<'a>(
        &'a self,
        command: &'a str,
        args: &'a str,
        cx: &'a CommandCx,
    ) -> BoxFuture<'a, Result<(), PluginError>> {
        Box::pin(async move {
            let cx = cx.clone().with_core(self.core());
            self.command(command)?.run(args, &cx).await
        })
    }

    fn complete<'a>(
        &'a self,
        command: &'a str,
        prefix: &'a str,
        cx: &'a CommandCx,
    ) -> BoxFuture<'a, Vec<Completion>> {
        Box::pin(async move {
            match self.command(command) {
                Ok(found) => {
                    let cx = cx.clone().with_core(self.core());
                    found.complete(prefix, &cx).await
                }
                Err(_) => Vec::new(),
            }
        })
    }

    fn system_prompt(&self) -> BoxFuture<'_, Result<Vec<PromptSection>, PluginError>> {
        Box::pin(self.hooks.system_prompt())
    }

    fn input<'a>(
        &'a self,
        input: Input,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<InputAction, PluginError>> {
        Box::pin(async move {
            let cx = cx.clone().with_core(self.core());
            self.hooks.input(input, &cx).await
        })
    }

    fn context<'a>(
        &'a self,
        messages: Vec<Message>,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<Vec<Message>, PluginError>> {
        Box::pin(async move {
            let cx = cx.clone().with_core(self.core());
            self.hooks.context(messages, &cx).await
        })
    }

    fn tool_call<'a>(
        &'a self,
        call: ToolCall,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolCallAction, PluginError>> {
        Box::pin(async move {
            let cx = cx.clone().with_core(self.core());
            self.hooks.tool_call(call, &cx).await
        })
    }

    fn tool_result<'a>(
        &'a self,
        call: ToolCall,
        result: ToolResult,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolResult, PluginError>> {
        Box::pin(async move {
            let cx = cx.clone().with_core(self.core());
            self.hooks.tool_result(call, result, &cx).await
        })
    }

    fn amend<'a>(
        &'a self,
        params: AmendParams,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<(), PluginError>> {
        Box::pin(async move {
            let cx = cx.clone().with_core(self.core());
            self.hooks.amend(params, &cx).await
        })
    }

    fn event(&self, event: PluginEvent) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let cx = EventCx::new(self.core());
            self.hooks.observe(event, &cx).await;
        })
    }
}

/// Object-safe twin of [`Provider`].
trait DynProvider: Send + Sync {
    fn id(&self) -> &str;
    fn auth(&self) -> Vec<AuthMethod>;
    fn login<'a>(
        &'a self,
        method: &'a AuthMethod,
        cx: &'a LoginCx,
    ) -> BoxFuture<'a, Result<Credential, ProviderError>>;
    fn refresh(&self, credential: Credential) -> BoxFuture<'_, Result<Credential, ProviderError>>;
    fn models<'a>(&'a self, cx: &'a ProviderCx)
    -> BoxFuture<'a, Result<Vec<Model>, ProviderError>>;
    fn stream<'a>(
        &'a self,
        request: Request,
        cx: &'a ProviderCx,
        sink: EventSink,
    ) -> BoxFuture<'a, Result<(), ProviderError>>;
}

impl<P: Provider> DynProvider for P {
    fn id(&self) -> &str {
        Provider::id(self)
    }

    fn auth(&self) -> Vec<AuthMethod> {
        Provider::auth(self)
    }

    fn login<'a>(
        &'a self,
        method: &'a AuthMethod,
        cx: &'a LoginCx,
    ) -> BoxFuture<'a, Result<Credential, ProviderError>> {
        Box::pin(Provider::login(self, method, cx))
    }

    fn refresh(&self, credential: Credential) -> BoxFuture<'_, Result<Credential, ProviderError>> {
        Box::pin(Provider::refresh(self, credential))
    }

    fn models<'a>(
        &'a self,
        cx: &'a ProviderCx,
    ) -> BoxFuture<'a, Result<Vec<Model>, ProviderError>> {
        Box::pin(Provider::models(self, cx))
    }

    fn stream<'a>(
        &'a self,
        request: Request,
        cx: &'a ProviderCx,
        sink: EventSink,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(Provider::stream(self, request, cx, sink))
    }
}

/// Object-safe twin of [`Tool`].
trait DynTool: Send + Sync {
    fn name(&self) -> &'static str;
    fn declaration(&self) -> ToolDeclaration;
    fn call<'a>(&'a self, args: serde_json::Value, cx: &'a ToolCx) -> BoxFuture<'a, ToolResult>;
    fn display(&self, request: &DisplayRequest) -> DisplayLines;
}

impl<T: Tool> DynTool for T {
    fn name(&self) -> &'static str {
        T::NAME
    }

    fn declaration(&self) -> ToolDeclaration {
        ToolDeclaration {
            name: T::NAME.to_owned(),
            description: T::DESCRIPTION.to_owned(),
            parameters: schemars::schema_for!(T::Args).to_value(),
            mode: T::MODE,
            asks: T::ASKS.to_vec(),
        }
    }

    fn call<'a>(&'a self, args: serde_json::Value, cx: &'a ToolCx) -> BoxFuture<'a, ToolResult> {
        Box::pin(async move {
            let args = match serde_json::from_value(args) {
                Ok(args) => args,
                Err(error) => return ToolResult::error(format!("invalid arguments: {error}")),
            };
            match Tool::call(self, args, cx).await {
                Ok(output) => ToolResult::success(output),
                Err(error) => error.into(),
            }
        })
    }

    fn display(&self, request: &DisplayRequest) -> DisplayLines {
        match request {
            DisplayRequest::Call { args, .. } => {
                Tool::display_call(self, &serde_json::from_value(args.clone()).ok()?)
            }
            DisplayRequest::Result {
                args,
                result,
                partial,
                ..
            } => Tool::display_result(
                self,
                &serde_json::from_value(args.clone()).ok()?,
                result,
                *partial,
            ),
        }
    }
}

/// Object-safe twin of [`Command`].
trait DynCommand: Send + Sync {
    fn name(&self) -> &'static str;
    fn declaration(&self) -> CommandDeclaration;
    fn run<'a>(
        &'a self,
        args: &'a str,
        cx: &'a CommandCx,
    ) -> BoxFuture<'a, Result<(), PluginError>>;
    fn complete<'a>(&'a self, prefix: &'a str, cx: &'a CommandCx)
    -> BoxFuture<'a, Vec<Completion>>;
}

impl<T: Command> DynCommand for T {
    fn name(&self) -> &'static str {
        T::NAME
    }

    fn declaration(&self) -> CommandDeclaration {
        CommandDeclaration {
            name: T::NAME.to_owned(),
            description: T::DESCRIPTION.to_owned(),
            completes: T::COMPLETES,
        }
    }

    fn run<'a>(
        &'a self,
        args: &'a str,
        cx: &'a CommandCx,
    ) -> BoxFuture<'a, Result<(), PluginError>> {
        Box::pin(async move {
            Command::run(self, args, cx)
                .await
                .map_err(|error| PluginError::new(error.message()))
        })
    }

    fn complete<'a>(
        &'a self,
        prefix: &'a str,
        cx: &'a CommandCx,
    ) -> BoxFuture<'a, Vec<Completion>> {
        Box::pin(Command::complete(self, prefix, cx))
    }
}
