//! The Core's end of the stdio transport to one plugin: requests out, responses and
//! notifications in.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::AsyncRead;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;
use velox_plugin::stdio::{FrameReader, notify};
use velox_plugin::{Cancel, CoreHandle, EventSink, ToolCx};
use velox_protocol::{
    CancelParams, CoreRequest, Frame, PluginError, ProviderError, ProviderErrorKind, RpcError,
    StreamEventParams, ToolProgressParams, method,
};

/// Why a call to the plugin did not produce a result.
#[derive(Debug, thiserror::Error)]
pub(super) enum CallError {
    /// The plugin is gone, so this and every later call fails.
    #[error("{0}")]
    Closed(String),
    /// The plugin answered with an error.
    #[error("{}", .0.message)]
    Failed(RpcError),
    /// The call could not be encoded or the answer could not be read.
    #[error("{0}")]
    Unreadable(String),
}

impl CallError {
    pub(super) fn into_plugin_error(self) -> PluginError {
        match self {
            Self::Failed(error) => error.into_plugin_error(),
            Self::Closed(message) | Self::Unreadable(message) => PluginError::new(message),
        }
    }

    pub(super) fn into_provider_error(self) -> ProviderError {
        match self {
            Self::Failed(error) => error.into_provider_error(),
            Self::Closed(message) | Self::Unreadable(message) => {
                ProviderError::new(ProviderErrorKind::Other, message)
            }
        }
    }
}

/// Where the notifications a plugin sends while a request runs go.
#[derive(Clone)]
pub(super) enum Listener {
    /// The request produces no notifications.
    Silent,
    /// `stream/event`s are pushed into the sink.
    Events(EventSink),
    /// `tool/progress` is reported through the context.
    Progress(ToolCx),
}

struct Pending {
    reply: oneshot::Sender<Result<Value, CallError>>,
    listener: Listener,
}

#[derive(Default)]
struct State {
    last_id: u64,
    pending: HashMap<u64, Pending>,
    /// Why the plugin is disabled, once it is.
    closed: Option<String>,
    /// What the plugin's own requests are answered through.
    core: CoreHandle,
}

pub(super) struct Connection {
    name: String,
    outgoing: UnboundedSender<Frame>,
    state: Mutex<State>,
}

impl Connection {
    pub(super) fn new(name: &str, outgoing: UnboundedSender<Frame>) -> Self {
        Self {
            name: name.to_owned(),
            outgoing,
            state: Mutex::default(),
        }
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// Answers the plugin's requests of the Core through `core` from now on.
    pub(super) fn connect(&self, core: CoreHandle) {
        self.state().core = core;
    }

    /// Tells the plugin something, without waiting for it. A plugin that is gone has nothing
    /// left to be told.
    pub(super) fn notify(&self, name: &str, params: &impl Serialize) {
        notify(&self.outgoing, name, params);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends a request and waits for its answer. When `cancel` fires, tells the plugin and keeps
    /// waiting: the plugin ends the call, with whatever it has by then.
    pub(super) async fn call<R: DeserializeOwned>(
        &self,
        name: &str,
        params: &impl Serialize,
        listener: Listener,
        cancel: Option<&Cancel>,
    ) -> Result<R, CallError> {
        let (id, reply) = self.register(listener)?;
        let _registration = Registration {
            connection: self,
            id,
        };
        let frame = Frame::request(id, name, params).map_err(|error| {
            CallError::Unreadable(format!("could not encode `{name}`: {error}"))
        })?;
        // A pipe that is closed shows up as the plugin ending, which answers this call.
        self.outgoing.send(frame).ok();
        let value = self.wait(id, reply, cancel).await?;
        serde_json::from_value(value)
            .map_err(|error| CallError::Unreadable(format!("unreadable `{name}` result: {error}")))
    }

    fn register(
        &self,
        listener: Listener,
    ) -> Result<(u64, oneshot::Receiver<Result<Value, CallError>>), CallError> {
        let mut state = self.state();
        if let Some(reason) = &state.closed {
            return Err(CallError::Closed(reason.clone()));
        }
        state.last_id += 1;
        let id = state.last_id;
        let (reply, receiver) = oneshot::channel();
        state.pending.insert(id, Pending { reply, listener });
        Ok((id, receiver))
    }

    async fn wait(
        &self,
        id: u64,
        mut reply: oneshot::Receiver<Result<Value, CallError>>,
        cancel: Option<&Cancel>,
    ) -> Result<Value, CallError> {
        let cancelled = async {
            match cancel {
                Some(cancel) => cancel.cancelled().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            answer = &mut reply => return answer.unwrap_or_else(|_| Err(self.torn_down())),
            () = cancelled => {}
        }
        notify(&self.outgoing, method::CANCEL, &CancelParams { id });
        reply.await.unwrap_or_else(|_| Err(self.torn_down()))
    }

    /// The error for a reply that was dropped without an answer.
    fn torn_down(&self) -> CallError {
        CallError::Closed(self.disabled("it was shut down"))
    }

    /// Reads frames from the plugin until its stdout closes, handing each to
    /// [`deliver`](Self::deliver). Returns what the plugin did wrong if it sent something that is
    /// not a message.
    pub(super) async fn read_until_closed<R: AsyncRead + Unpin>(
        &self,
        mut reader: FrameReader<R>,
    ) -> Option<String> {
        loop {
            match reader.next().await {
                Ok(Some(frame)) => self.deliver(frame),
                Ok(None) => return None,
                Err(error) => return Some(error.to_string()),
            }
        }
    }

    fn deliver(&self, frame: Frame) {
        match frame {
            Frame::Response { id, outcome } => {
                let pending = self.state().pending.remove(&id);
                if let Some(pending) = pending {
                    pending.reply.send(outcome.map_err(CallError::Failed)).ok();
                }
            }
            Frame::Notification { method, params } => self.route(&method, params),
            Frame::Request { id, method, params } => self.serve(id, &method, params),
        }
    }

    /// Answers a request of the plugin. A call to the Core can take a while, so it is answered
    /// on a task of its own and the plugin's stdout keeps being read.
    fn serve(&self, id: u64, name: &str, params: Value) {
        let outgoing = self.outgoing.clone();
        if name != method::CORE {
            let outcome = Err(RpcError::method_not_found(name));
            outgoing.send(Frame::Response { id, outcome }).ok();
            return;
        }
        let core = self.state().core.clone();
        tokio::spawn(async move {
            let outcome = call_core(&core, params).await;
            outgoing.send(Frame::Response { id, outcome }).ok();
        });
    }

    /// Hands a notification to whoever is waiting on the request it belongs to.
    fn route(&self, name: &str, params: Value) {
        match name {
            method::STREAM_EVENT => {
                let Ok(StreamEventParams { id, event }) = serde_json::from_value(params) else {
                    return;
                };
                if let Some(Listener::Events(sink)) = self.listener(id) {
                    sink.push(event);
                }
            }
            method::TOOL_PROGRESS => {
                let Ok(ToolProgressParams { id, output }) = serde_json::from_value(params) else {
                    return;
                };
                if let Some(Listener::Progress(cx)) = self.listener(id) {
                    cx.progress(output);
                }
            }
            // A notification from a newer minor version of the protocol.
            _ => {}
        }
    }

    fn listener(&self, id: u64) -> Option<Listener> {
        self.state()
            .pending
            .get(&id)
            .map(|pending| pending.listener.clone())
    }

    /// Disables the plugin for the rest of the session: calls in flight and every later call
    /// fail with a message that says why.
    pub(super) fn close(&self, reason: &str) {
        let message = self.disabled(reason);
        let pending = {
            let mut state = self.state();
            if state.closed.is_some() {
                return;
            }
            state.closed = Some(message.clone());
            std::mem::take(&mut state.pending)
        };
        for pending in pending.into_values() {
            pending
                .reply
                .send(Err(CallError::Closed(message.clone())))
                .ok();
        }
    }

    fn disabled(&self, reason: &str) -> String {
        format!(
            "plugin `{}` is disabled for this session: {reason}",
            self.name
        )
    }
}

/// Makes the call to the Core that `params` describe.
async fn call_core(core: &CoreHandle, params: Value) -> Result<Value, RpcError> {
    let request: CoreRequest = serde_json::from_value(params)
        .map_err(|error| RpcError::invalid_params(error.to_string()))?;
    core.call(request)
        .await
        .map_err(|error| RpcError::from_plugin(&error))
}

/// Forgets a request when its call ends, however it ends, so an answer that comes late has
/// nobody to go to. A call that ends while the plugin has not answered, because its caller gave
/// up on it, tells the plugin to stop.
struct Registration<'a> {
    connection: &'a Connection,
    id: u64,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        let unanswered = self.connection.state().pending.remove(&self.id).is_some();
        if unanswered {
            self.connection
                .notify(method::CANCEL, &CancelParams { id: self.id });
        }
    }
}
