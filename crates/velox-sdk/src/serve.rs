//! The plugin side of the stdio transport: [`run`] serves a built plugin to the Core.

use std::collections::HashMap;
use std::future::Future;
use std::io::Write as _;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::JoinSet;
use velox_plugin::stdio::{FrameReader, ReadError, notify, write_frames};
use velox_plugin::{
    Cancel, CommandCx, CoreHandle, EventSink, HookCx, LoginCx, Plugin, ProviderCx, ToolCx,
};
use velox_protocol::{
    AmendParams, CallToolParams, CancelParams, CompleteParams, ContextParams, DisplayParams, Frame,
    InitializeParams, Input, LoginParams, ModelsParams, PROTOCOL_VERSION, PluginError, PluginEvent,
    RefreshParams, RpcError, RunCommandParams, StreamEventParams, StreamParams, ToolCall,
    ToolProgressParams, ToolResultParams, is_compatible, method,
};

use crate::PluginBuilder;
use crate::core_rpc::CoreRpc;

/// How long running calls get to wind down once the Core has closed the pipe.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// Runs the plugin as a subprocess of the Core: serves it over stdin and stdout until the Core
/// closes stdin. Return the result from `main`.
///
/// Stdout carries protocol messages only, so print nothing to it; stderr is for log lines.
#[must_use = "return the exit code from `main`"]
pub fn run<C: 'static>(builder: PluginBuilder<C>) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return fail(&format!("could not start the async runtime: {error}")),
    };
    let outcome = runtime.block_on(serve(
        builder.build(),
        tokio::io::stdin(),
        tokio::io::stdout(),
    ));
    // A read of stdin nobody will answer must not keep the process alive.
    runtime.shutdown_background();
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail(&error.to_string()),
    }
}

fn fail(message: &str) -> ExitCode {
    // Nowhere left to report a failure to write to stderr.
    writeln!(std::io::stderr(), "velox plugin: {message}").ok();
    ExitCode::FAILURE
}

/// Answers the Core's requests on `input` through `plugin`, writing to `output`, until `input`
/// closes.
async fn serve<R, W>(plugin: Arc<dyn Plugin>, input: R, output: W) -> Result<(), ReadError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (outgoing, queue) = unbounded_channel();
    let writer = tokio::spawn(write_frames(output, queue));
    let core = Arc::new(CoreRpc::new(outgoing.clone()));
    plugin.connect(CoreHandle::new(core.clone()));
    let mut calls = JoinSet::new();
    let events = deliver_events(&mut calls, Arc::clone(&plugin));
    let mut server = Server {
        plugin,
        core,
        outgoing,
        in_flight: Arc::default(),
        calls,
        events,
    };
    let ended = server.read_until_closed(&mut FrameReader::new(input)).await;
    server.finish().await;
    // Once every sender is gone the writer has flushed what it had; a failure to write means the
    // Core is gone and has nothing left to be told.
    writer.await.ok();
    ended
}

/// The calls the Core has started and not yet had an answer to, by request id.
type InFlight = Arc<Mutex<HashMap<u64, Cancel>>>;

fn lock(in_flight: &InFlight) -> MutexGuard<'_, HashMap<u64, Cancel>> {
    in_flight.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Server {
    plugin: Arc<dyn Plugin>,
    /// Where the Core's answers to the plugin's own requests go.
    core: Arc<CoreRpc>,
    outgoing: UnboundedSender<Frame>,
    in_flight: InFlight,
    /// The running calls, and the task delivering events.
    calls: JoinSet<()>,
    events: UnboundedSender<PluginEvent>,
}

/// Starts the task that hands the Core's events to the plugin one at a time, in the order they
/// arrived, so a slow handler delays the next event and nothing else. It ends once the returned
/// sender is dropped and the queue is empty.
fn deliver_events(
    calls: &mut JoinSet<()>,
    plugin: Arc<dyn Plugin>,
) -> UnboundedSender<PluginEvent> {
    let (sender, mut queue) = unbounded_channel();
    calls.spawn(async move {
        while let Some(event) = queue.recv().await {
            let plugin = Arc::clone(&plugin);
            // A panic in a handler loses that event, not the ones after it.
            tokio::spawn(async move { plugin.event(event).await })
                .await
                .ok();
        }
    });
    sender
}

impl Server {
    async fn read_until_closed<R: AsyncRead + Unpin>(
        &mut self,
        reader: &mut FrameReader<R>,
    ) -> Result<(), ReadError> {
        while let Some(frame) = reader.next().await? {
            match frame {
                Frame::Request { id, method, params } => self.start(id, method, params),
                Frame::Notification { method, params } if method == method::CANCEL => {
                    self.cancel(params);
                }
                Frame::Notification { method, params } if method == method::EVENT => {
                    self.event(params);
                }
                Frame::Response { id, outcome } => self.core.answer(id, outcome),
                // A notification this plugin does not know is from a newer minor version.
                Frame::Notification { .. } => {}
            }
            while self.calls.try_join_next().is_some() {}
        }
        Ok(())
    }

    fn start(&mut self, id: u64, name: String, params: Value) {
        let cancel = Cancel::new();
        lock(&self.in_flight).insert(id, cancel.clone());
        let call = Call {
            plugin: Arc::clone(&self.plugin),
            id,
            cancel,
            outgoing: self.outgoing.clone(),
        };
        let in_flight = Arc::clone(&self.in_flight);
        let outgoing = self.outgoing.clone();
        self.calls.spawn(async move {
            // A panic in the plugin fails its call, not the process, and still gets an answer.
            let outcome = tokio::spawn(async move { call.handle(&name, params).await })
                .await
                .unwrap_or_else(|_| Err(RpcError::internal("the plugin panicked in this call")));
            lock(&in_flight).remove(&id);
            outgoing.send(Frame::Response { id, outcome }).ok();
        });
    }

    fn cancel(&self, params: Value) {
        let Ok(CancelParams { id }) = serde_json::from_value(params) else {
            return;
        };
        if let Some(cancel) = lock(&self.in_flight).get(&id) {
            cancel.cancel();
        }
    }

    fn event(&self, params: Value) {
        // An event of a kind this plugin does not know is from a newer minor version.
        if let Ok(event) = serde_json::from_value(params) {
            self.events.send(event).ok();
        }
    }

    /// Cancels what is still running and gives it, and the events already received, a moment to
    /// wind down.
    async fn finish(self) {
        let Self {
            in_flight,
            mut calls,
            events,
            core,
            ..
        } = self;
        // Nothing will answer a call to the Core now, so the calls waiting on one give up.
        core.close();
        for cancel in lock(&in_flight).values() {
            cancel.cancel();
        }
        drop(events);
        let drained = async { while calls.join_next().await.is_some() {} };
        tokio::time::timeout(SHUTDOWN_GRACE, drained).await.ok();
    }
}

/// One request being answered.
struct Call {
    plugin: Arc<dyn Plugin>,
    id: u64,
    cancel: Cancel,
    outgoing: UnboundedSender<Frame>,
}

impl Call {
    async fn handle(&self, name: &str, params: Value) -> Result<Value, RpcError> {
        match name {
            method::INITIALIZE => self.initialize(decode(params)?).await,
            method::MODELS => self.models(decode(params)?).await,
            method::LOGIN => self.login(decode(params)?).await,
            method::REFRESH => self.refresh(decode(params)?).await,
            method::STREAM => self.stream(decode(params)?).await,
            method::CALL_TOOL => self.call_tool(decode(params)?).await,
            method::DISPLAY => self.display(decode(params)?).await,
            method::RUN_COMMAND => self.run_command(decode(params)?).await,
            method::COMPLETE => self.complete(decode(params)?).await,
            method::SYSTEM_PROMPT => self.system_prompt().await,
            method::INPUT => self.input(decode(params)?).await,
            method::CONTEXT => self.context(decode(params)?).await,
            method::TOOL_CALL => self.tool_call(decode(params)?).await,
            method::TOOL_RESULT => self.tool_result(decode(params)?).await,
            method::AMEND => self.amend(decode(params)?).await,
            other => Err(RpcError::method_not_found(other)),
        }
    }

    async fn initialize(&self, params: InitializeParams) -> Result<Value, RpcError> {
        if !is_compatible(&params.protocol) {
            return Err(RpcError::from_plugin(&PluginError::new(format!(
                "the Core speaks protocol {}, this plugin speaks {PROTOCOL_VERSION}: \
                 the major versions must match",
                params.protocol
            ))));
        }
        let manifest = self
            .plugin
            .initialize(params)
            .await
            .map_err(|error| RpcError::from_plugin(&error))?;
        encode(&manifest)
    }

    async fn models(&self, params: ModelsParams) -> Result<Value, RpcError> {
        let cx = ProviderCx::new(self.cancel.clone()).with_credential(params.credential);
        let models = self
            .plugin
            .models(&params.provider, &cx)
            .await
            .map_err(|error| RpcError::from_provider(&error))?;
        encode(&models)
    }

    async fn login(&self, params: LoginParams) -> Result<Value, RpcError> {
        let cx = LoginCx::new(self.cancel.clone());
        let credential = self
            .plugin
            .login(&params.provider, &params.method, &cx)
            .await
            .map_err(|error| RpcError::from_provider(&error))?;
        encode(&credential)
    }

    async fn refresh(&self, params: RefreshParams) -> Result<Value, RpcError> {
        let credential = self
            .plugin
            .refresh(&params.provider, params.credential)
            .await
            .map_err(|error| RpcError::from_provider(&error))?;
        encode(&credential)
    }

    async fn stream(&self, params: StreamParams) -> Result<Value, RpcError> {
        let (sink, mut events) = EventSink::channel();
        let cx = ProviderCx::new(self.cancel.clone()).with_credential(params.credential);
        let call = self
            .plugin
            .stream(&params.provider, params.request, &cx, sink);
        events
            .during(call, |event| {
                notify(
                    &self.outgoing,
                    method::STREAM_EVENT,
                    &StreamEventParams { id: self.id, event },
                );
            })
            .await
            .map_err(|error| RpcError::from_provider(&error))?;
        Ok(Value::Null)
    }

    async fn call_tool(&self, params: CallToolParams) -> Result<Value, RpcError> {
        let outgoing = self.outgoing.clone();
        let id = self.id;
        let cx = ToolCx::new(self.cancel.clone(), move |output| {
            notify(
                &outgoing,
                method::TOOL_PROGRESS,
                &ToolProgressParams { id, output },
            );
        })
        .with_call_id(params.call_id);
        let result = self.plugin.call_tool(&params.tool, params.args, &cx).await;
        encode(&result)
    }

    async fn display(&self, params: DisplayParams) -> Result<Value, RpcError> {
        encode(&self.plugin.display(params.requests).await)
    }

    async fn run_command(&self, params: RunCommandParams) -> Result<Value, RpcError> {
        let cx = CommandCx::new(self.cancel.clone());
        self.plugin
            .run_command(&params.command, &params.args, &cx)
            .await
            .map_err(|error| RpcError::from_plugin(&error))?;
        Ok(Value::Null)
    }

    async fn complete(&self, params: CompleteParams) -> Result<Value, RpcError> {
        let cx = CommandCx::new(self.cancel.clone());
        encode(
            &self
                .plugin
                .complete(&params.command, &params.prefix, &cx)
                .await,
        )
    }

    async fn system_prompt(&self) -> Result<Value, RpcError> {
        let sections = self
            .plugin
            .system_prompt()
            .await
            .map_err(|error| RpcError::from_plugin(&error))?;
        encode(&sections)
    }
}

impl Call {
    /// A context for a hook; the Core cancels it when it stops waiting.
    fn hook_cx(&self) -> HookCx {
        HookCx::new(self.cancel.clone())
    }

    /// Runs a hook until the Core stops waiting for it, then drops it: its answer would have
    /// nobody to go to.
    async fn until_cancelled<T>(
        &self,
        hook: impl Future<Output = Result<T, PluginError>>,
    ) -> Result<T, RpcError> {
        tokio::select! {
            outcome = hook => outcome.map_err(|error| RpcError::from_plugin(&error)),
            () = self.cancel.cancelled() => Err(RpcError::internal("the Core stopped waiting")),
        }
    }

    async fn input(&self, input: Input) -> Result<Value, RpcError> {
        let cx = self.hook_cx();
        encode(&self.until_cancelled(self.plugin.input(input, &cx)).await?)
    }

    async fn context(&self, params: ContextParams) -> Result<Value, RpcError> {
        let cx = self.hook_cx();
        encode(
            &self
                .until_cancelled(self.plugin.context(params.messages, &cx))
                .await?,
        )
    }

    async fn tool_call(&self, call: ToolCall) -> Result<Value, RpcError> {
        let cx = self.hook_cx();
        encode(
            &self
                .until_cancelled(self.plugin.tool_call(call, &cx))
                .await?,
        )
    }

    async fn tool_result(&self, params: ToolResultParams) -> Result<Value, RpcError> {
        let cx = self.hook_cx();
        encode(
            &self
                .until_cancelled(self.plugin.tool_result(params.call, params.result, &cx))
                .await?,
        )
    }

    async fn amend(&self, params: AmendParams) -> Result<Value, RpcError> {
        let cx = self.hook_cx();
        encode(&self.until_cancelled(self.plugin.amend(params, &cx)).await?)
    }
}

fn decode<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|error| RpcError::invalid_params(error.to_string()))
}

fn encode(value: &impl Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|error| RpcError::internal(error.to_string()))
}
