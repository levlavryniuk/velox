//! What plugins ask of the Core: reading the session and driving it.
//!
//! Every plugin gets a [`CoreHandle`] whose requests travel down one queue to a service task, which
//! answers each on a task of its own. The handle is the same for a plugin in this process and one
//! behind a pipe, and it exists before the Core is complete, which is why the requests go through a
//! queue: the service starts once the Core has what it needs to answer, and earlier requests wait.
//!
//! `send_message` is acknowledged as soon as it is in line to be delivered, so a hook that sends
//! a message cannot wait on the hook its message passes through. The other requests that change
//! something (`abort`, `set_model`, `append_entry`) are applied at once and never wait for a run.

use std::sync::{Arc, Weak};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use velox_plugin::{BoxFuture, CoreHandle, CoreLink};
use velox_protocol::{
    ActiveModel, CoreRequest, Delivery, HostInfo, Input, InputSource, PluginError,
};

use crate::config::ModelRef;
use crate::core::Inner;

/// The directory of the Core's data dir where plugins keep their own state, one directory each.
const PLUGIN_DATA: &str = "plugin-data";

/// A request a plugin made, and where the answer goes.
pub(crate) struct Call {
    plugin: String,
    request: CoreRequest,
    reply: oneshot::Sender<Result<Value, PluginError>>,
}

/// Where the handles of all plugins send their requests.
#[derive(Clone)]
pub(crate) struct Calls {
    queue: UnboundedSender<Call>,
}

impl Calls {
    /// The queue the handles send to, and the end the service reads.
    pub(crate) fn channel() -> (Self, UnboundedReceiver<Call>) {
        let (queue, requests) = unbounded_channel();
        (Self { queue }, requests)
    }

    /// The handle of the plugin called `plugin`, which stamps what it writes with that name.
    pub(crate) fn handle_for(&self, plugin: &str) -> CoreHandle {
        CoreHandle::new(Arc::new(PluginLink {
            plugin: plugin.to_owned(),
            calls: self.clone(),
        }))
    }
}

struct PluginLink {
    plugin: String,
    calls: Calls,
}

impl CoreLink for PluginLink {
    fn call(&self, request: CoreRequest) -> BoxFuture<'_, Result<Value, PluginError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            let call = Call {
                plugin: self.plugin.clone(),
                request,
                reply,
            };
            self.calls.queue.send(call).map_err(|_| gone())?;
            answer.await.unwrap_or_else(|_| Err(gone()))
        })
    }
}

fn gone() -> PluginError {
    PluginError::new("the Core is gone")
}

/// Answers the plugins' requests until every handle is gone or the Core is.
pub(crate) async fn serve(inner: Weak<Inner>, mut requests: UnboundedReceiver<Call>) {
    let (messages, delivery) = unbounded_channel();
    tokio::spawn(deliver_messages(Weak::clone(&inner), delivery));
    while let Some(call) = requests.recv().await {
        let Some(inner) = inner.upgrade() else { return };
        let messages = messages.clone();
        tokio::spawn(async move {
            let Call {
                plugin,
                request,
                reply,
            } = call;
            let answer = answer(&inner, &plugin, request, &messages).await;
            reply.send(answer).ok();
        });
    }
}

/// A message a plugin sent, waiting for its turn.
struct Sent {
    input: Input,
    delivery: Delivery,
    /// The amend epoch it was acknowledged in.
    epoch: u64,
}

/// Delivers the messages plugins sent, one at a time and in the order they were acknowledged:
/// a message passes through the `input` hook, which may take its time.
async fn deliver_messages(inner: Weak<Inner>, mut messages: UnboundedReceiver<Sent>) {
    while let Some(Sent {
        input,
        delivery,
        epoch,
    }) = messages.recv().await
    {
        let Some(inner) = inner.upgrade() else { return };
        // An amend discards what was sent before it and not yet delivered.
        if epoch == inner.control.epoch() {
            inner.send_message(input, delivery).await;
        }
    }
}

async fn answer(
    inner: &Arc<Inner>,
    plugin: &str,
    request: CoreRequest,
    messages: &UnboundedSender<Sent>,
) -> Result<Value, PluginError> {
    match request {
        CoreRequest::Messages => encode(&inner.session.lock().await.messages()),
        CoreRequest::Entries => encode(&inner.session.lock().await.plugin_entries(plugin)),
        CoreRequest::Model => encode(&active_model(inner)),
        CoreRequest::Info => encode(&host_info(inner, plugin)?),
        CoreRequest::SendMessage {
            text,
            delivery,
            source,
        } => {
            let source = if source == InputSource::Command {
                InputSource::Command
            } else {
                InputSource::Plugin
            };
            let input = Input { text, source };
            let epoch = inner.control.epoch();
            messages
                .send(Sent {
                    input,
                    delivery,
                    epoch,
                })
                .map_err(|_| gone())?;
            Ok(Value::Null)
        }
        CoreRequest::Abort => {
            if let Some(run) = inner.control.current() {
                run.abort();
            }
            Ok(Value::Null)
        }
        CoreRequest::SetModel {
            provider,
            model,
            thinking,
        } => {
            let model = ModelRef { provider, model };
            inner
                .set_model(&model, thinking)
                .await
                .map_err(|error| PluginError::new(error.to_string()))?;
            Ok(Value::Null)
        }
        CoreRequest::AppendEntry { kind, data } => {
            inner
                .session
                .lock()
                .await
                .append_plugin_entry(plugin, &kind, data)
                .map_err(|error| PluginError::new(error.to_string()))?;
            Ok(Value::Null)
        }
    }
}

fn active_model(inner: &Inner) -> ActiveModel {
    let active = inner.active();
    ActiveModel {
        provider: active.provider.id().to_owned(),
        model: active.model.clone(),
        thinking: active.level,
    }
}

/// Where the Core runs, with the data directory of `plugin` created.
fn host_info(inner: &Inner, plugin: &str) -> Result<HostInfo, PluginError> {
    let data_dir = inner
        .environment
        .data_dir
        .as_ref()
        .map(|root| root.join(PLUGIN_DATA).join(plugin));
    if let Some(dir) = &data_dir {
        std::fs::create_dir_all(dir).map_err(|error| {
            PluginError::new(format!("could not create {}: {error}", dir.display()))
        })?;
    }
    Ok(HostInfo {
        cwd: inner.environment.cwd.clone(),
        velox_version: env!("CARGO_PKG_VERSION").to_owned(),
        data_dir,
    })
}

fn encode(value: &impl Serialize) -> Result<Value, PluginError> {
    serde_json::to_value(value)
        .map_err(|error| PluginError::new(format!("could not encode the answer: {error}")))
}
