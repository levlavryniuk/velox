//! The typed builder that erases author-written contributions into a [`Plugin`].

use std::collections::HashSet;
use std::sync::{Arc, PoisonError, RwLock};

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

type Providers = Vec<Arc<dyn DynProvider>>;
type ProviderFactory<C> = Box<dyn Fn(&C) -> Result<Providers, PluginError> + Send + Sync>;
type ConfigParser<C> = Box<dyn Fn(serde_json::Value) -> Result<C, PluginError> + Send + Sync>;

/// Registers a plugin's contributions and builds the wire [`Plugin`].
///
/// `C` is the plugin's typed config section; it is parsed at `initialize` and handed to the
/// factories registered with [`providers`](Self::providers).
#[must_use]
pub struct PluginBuilder<C = ()> {
    id: String,
    parse_config: ConfigParser<C>,
    config_schema: Option<serde_json::Value>,
    provider_sources: Vec<ProviderSource<C>>,
    tools: Vec<Arc<dyn DynTool>>,
    commands: Vec<Arc<dyn DynCommand>>,
    hooks: HookSet,
}

/// Where some of a plugin's providers come from.
enum ProviderSource<C> {
    /// One provider, built before the handshake.
    Fixed(Arc<dyn DynProvider>),
    /// Providers created from the plugin's config at every handshake.
    FromConfig(ProviderFactory<C>),
}

impl<C> ProviderSource<C> {
    fn create(&self, config: &C) -> Result<Providers, PluginError> {
        match self {
            Self::Fixed(provider) => Ok(vec![Arc::clone(provider)]),
            Self::FromConfig(factory) => factory(config),
        }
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
            provider_sources: Vec::new(),
            tools: Vec::new(),
            commands: Vec::new(),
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
            provider_sources: Vec::new(),
            tools: Vec::new(),
            commands: Vec::new(),
            hooks: HookSet::default(),
        }
    }
}

impl<C: 'static> PluginBuilder<C> {
    /// Contributes one provider.
    pub fn provider(mut self, provider: impl Provider) -> Self {
        self.provider_sources
            .push(ProviderSource::Fixed(Arc::new(provider)));
        self
    }

    /// Contributes the providers `build` creates from the plugin's config.
    pub fn providers<P: Provider>(
        mut self,
        build: impl Fn(&C) -> Result<Vec<P>, PluginError> + Send + Sync + 'static,
    ) -> Self {
        self.provider_sources
            .push(ProviderSource::FromConfig(Box::new(move |config| {
                Ok(build(config)?
                    .into_iter()
                    .map(|provider| Arc::new(provider) as Arc<dyn DynProvider>)
                    .collect())
            })));
        self
    }

    /// Contributes a tool. Its name must be unique within the plugin, or the handshake fails.
    pub fn tool(mut self, tool: impl Tool) -> Self {
        self.tools.push(Arc::new(tool));
        self
    }

    /// Contributes a command. Its name must be unique within the plugin, or the handshake fails.
    pub fn command(mut self, command: impl Command) -> Self {
        self.commands.push(Arc::new(command));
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
            provider_sources: self.provider_sources,
            providers: RwLock::new(Vec::new()),
            core: RwLock::default(),
            tools: self.tools,
            commands: self.commands,
            hooks: self.hooks,
        })
    }
}

struct Built<C> {
    id: String,
    parse_config: ConfigParser<C>,
    config_schema: Option<serde_json::Value>,
    provider_sources: Vec<ProviderSource<C>>,
    providers: RwLock<Providers>,
    /// The connection to the Core, which the contexts of the plugin's handlers carry.
    core: RwLock<CoreHandle>,
    tools: Vec<Arc<dyn DynTool>>,
    commands: Vec<Arc<dyn DynCommand>>,
    hooks: HookSet,
}

impl<C> Built<C> {
    fn core(&self) -> CoreHandle {
        self.core
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn provider(&self, id: &str) -> Result<Arc<dyn DynProvider>, ProviderError> {
        self.providers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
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

    fn call_tool_now<'a>(
        &'a self,
        tool: &'a str,
        args: serde_json::Value,
        cx: &'a ToolCx,
    ) -> BoxFuture<'a, ToolResult> {
        let Some(found) = self.tools.iter().find(|candidate| candidate.name() == tool) else {
            let message = format!("plugin `{}` has no tool `{tool}`", self.id);
            return Box::pin(std::future::ready(ToolResult::error(message)));
        };
        Box::pin(async move {
            let cx = cx.clone().with_core(self.core());
            found.call(args, &cx).await
        })
    }

    fn command(&self, name: &str) -> Result<&Arc<dyn DynCommand>, PluginError> {
        self.commands
            .iter()
            .find(|candidate| candidate.name() == name)
            .ok_or_else(|| {
                PluginError::new(format!("plugin `{}` has no command `{name}`", self.id))
            })
    }

    fn display_now(&self, request: &DisplayRequest) -> DisplayLines {
        let (DisplayRequest::Call { tool, .. } | DisplayRequest::Result { tool, .. }) = request;
        self.tools
            .iter()
            .find(|candidate| candidate.name() == tool)?
            .display(request)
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
        let mut providers = Vec::new();
        for source in &self.provider_sources {
            providers.extend(source.create(&config)?);
        }
        reject_repeats("provider", providers.iter().map(|provider| provider.id()))?;
        reject_repeats("tool", self.tools.iter().map(|tool| tool.name()))?;
        reject_repeats(
            "command",
            self.commands.iter().map(|command| command.name()),
        )?;
        let declarations = providers
            .iter()
            .map(|provider| ProviderDeclaration {
                id: provider.id().to_owned(),
                auth: provider.auth(),
            })
            .collect();
        *self
            .providers
            .write()
            .unwrap_or_else(PoisonError::into_inner) = providers;
        Ok(Manifest {
            id: self.id.clone(),
            protocol: PROTOCOL_VERSION.to_owned(),
            providers: declarations,
            tools: self.tools.iter().map(|tool| tool.declaration()).collect(),
            commands: self
                .commands
                .iter()
                .map(|command| command.declaration())
                .collect(),
            hooks: self.hooks.subscribed(),
            events: self.hooks.subscribed_events(),
            config_schema: self.config_schema.clone(),
        })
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
                Err(error) => ToolResult::error(error.message()),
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
