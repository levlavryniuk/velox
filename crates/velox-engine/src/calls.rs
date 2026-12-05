//! What plugins ask of the Core: reading the session and driving it.
//!
//! Every plugin gets a [`CoreHandle`] whose requests travel down one queue to a service task, which
//! answers each on a task of its own. The handle is the same for a plugin in this process and one
//! behind a pipe, and it exists before the Core is complete, which is why the requests go through a
//! queue: the service starts once the Core has what it needs to answer, and earlier requests wait.
//!
//! A dialog is the one request that waits, for the user: it is handed to the Front-end through
//! the [`Ui`](crate::Ui) and answered when the user has. Everything else a plugin shows the user
//! is handed over the same way and answered at once.
//!
//! `send_message` is acknowledged as soon as it is in line to be delivered, so a hook that sends
//! a message cannot wait on the hook its message passes through. The other requests that change
//! something (`abort`, `notify_agent`, `append_entry`) are applied at once and never wait for a
//! run. A model change is not one of them: a plugin asks for one by attaching it to a message,
//! and the run adopts it when it takes that message.

use std::collections::HashMap;
use std::future::Future;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use velox_plugin::{BoxFuture, CoreHandle, CoreLink};
use velox_protocol::{
    ActiveModel, AvailableModel, CoreRequest, Delivery, Dialog, DialogOutcome, HostInfo,
    InputSource, PluginError, TextWithImages,
};

use crate::config_file;
use crate::core::Inner;
use crate::private;
use crate::submission::{Choice, Incoming};
use crate::ui::{DialogRequest, OpenDialogs, UiEvent};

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
    /// The dialogs each plugin has open, by plugin id. A plugin keeps its id across a reload.
    dialogs: Arc<Mutex<HashMap<String, OpenDialogs>>>,
}

impl Calls {
    /// The queue the handles send to, and the end the service reads.
    pub(crate) fn channel() -> (Self, UnboundedReceiver<Call>) {
        let (queue, requests) = unbounded_channel();
        let calls = Self {
            queue,
            dialogs: Arc::default(),
        };
        (calls, requests)
    }

    /// The dialogs the plugin called `plugin` has open.
    pub(crate) fn dialogs_of(&self, plugin: &str) -> OpenDialogs {
        let mut dialogs = self.dialogs.lock().unwrap_or_else(PoisonError::into_inner);
        dialogs.entry(plugin.to_owned()).or_default().clone()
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
            respond(reply, answer(&inner, &plugin, request, &messages)).await;
        });
    }
}

/// Answers the requests of the plugins met during setup until every handle is gone. There is no
/// session to read or run to drive, so all that is answered is what shows or asks the user.
pub(crate) async fn serve_setup(
    ui: UnboundedSender<UiEvent>,
    mut requests: UnboundedReceiver<Call>,
) {
    while let Some(call) = requests.recv().await {
        let ui = ui.clone();
        tokio::spawn(async move {
            let Call {
                plugin,
                request,
                reply,
            } = call;
            respond(reply, answer_setup(&ui, &plugin, request)).await;
        });
    }
}

/// Sends `answer` to the plugin when it is ready, unless the plugin gave up on the call first:
/// then there is no one to answer, and dropping the work closes a dialog it had open.
async fn respond(
    mut reply: oneshot::Sender<Result<Value, PluginError>>,
    answer: impl Future<Output = Result<Value, PluginError>>,
) {
    tokio::select! {
        answer = answer => {
            reply.send(answer).ok();
        }
        () = reply.closed() => {}
    }
}

/// A message a plugin sent, waiting for its turn.
struct Sent {
    incoming: Incoming,
    delivery: Delivery,
    /// The amend epoch it was acknowledged in.
    epoch: u64,
}

/// Delivers the messages plugins sent, one at a time and in the order they were acknowledged:
/// a message passes through the `input` hook, which may take its time.
async fn deliver_messages(inner: Weak<Inner>, mut messages: UnboundedReceiver<Sent>) {
    while let Some(Sent {
        incoming,
        delivery,
        epoch,
    }) = messages.recv().await
    {
        let Some(inner) = inner.upgrade() else { return };
        // An amend discards what was sent before it and not yet delivered.
        if epoch == inner.control.epoch() {
            inner.send_message(incoming, delivery).await;
        }
    }
}

async fn answer(
    inner: &Arc<Inner>,
    plugin: &str,
    request: CoreRequest,
    messages: &UnboundedSender<Sent>,
) -> Result<Value, PluginError> {
    let dialogs = inner.calls.dialogs_of(plugin);
    let request = match answer_ui(&inner.ui, Some(dialogs), plugin, request).await {
        ControlFlow::Break(answer) => return answer,
        ControlFlow::Continue(request) => request,
    };
    match request {
        CoreRequest::Messages { since } => encode(
            &inner
                .session
                .lock()
                .await
                .messages()
                .get(since..)
                .unwrap_or_default(),
        ),
        CoreRequest::Entries => encode(&inner.session.lock().await.plugin_entries(plugin)),
        CoreRequest::Model => encode(&active_model(inner).await?),
        CoreRequest::Info => encode(&host_info(inner, plugin).await?),
        CoreRequest::Models => encode(&available_models(inner)),
        CoreRequest::SetConfig { config } => {
            set_config(inner, plugin, config).await?;
            Ok(Value::Null)
        }
        CoreRequest::SendMessage {
            text,
            delivery,
            source,
            selection,
        } => {
            // A plugin may say a command sent the message, and nothing else about who did.
            let source = if source == InputSource::Command {
                InputSource::Command
            } else {
                InputSource::Plugin
            };
            let incoming = Incoming {
                message: TextWithImages::new(text),
                source,
                choice: selection.map(Choice::from),
            };
            let epoch = inner.control.epoch();
            messages
                .send(Sent {
                    incoming,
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
        CoreRequest::NotifyAgent { text } => {
            inner.notices.leave(plugin, text);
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
        // Taken care of above; here for the match to cover every request.
        CoreRequest::Ask { .. }
        | CoreRequest::NotifyUser { .. }
        | CoreRequest::NotifyLogin { .. }
        | CoreRequest::SetStatus { .. }
        | CoreRequest::SetWidget { .. } => Err(PluginError::new("request for the user not routed")),
    }
}

/// The ways of answering a plugin that need no session: the requests that show something to the
/// user or ask them something, which are the same whatever else the Core is doing. Any other
/// request is handed back.
async fn answer_ui(
    ui: &UnboundedSender<UiEvent>,
    open_dialogs: Option<OpenDialogs>,
    plugin: &str,
    request: CoreRequest,
) -> ControlFlow<Result<Value, PluginError>, CoreRequest> {
    let plugin = plugin.to_owned();
    let event = match request {
        CoreRequest::Ask { dialog, timeout } => {
            let _open = open_dialogs.as_ref().map(OpenDialogs::open);
            let outcome = ask_user(ui, &plugin, dialog, timeout).await;
            return ControlFlow::Break(encode(&outcome));
        }
        CoreRequest::NotifyUser { level, text } => UiEvent::Notify {
            plugin,
            level,
            text,
        },
        CoreRequest::NotifyLogin { notice } => UiEvent::Login { plugin, notice },
        CoreRequest::SetStatus { key, text } => UiEvent::Status { plugin, key, text },
        CoreRequest::SetWidget { key, lines } => UiEvent::Widget { plugin, key, lines },
        other @ (CoreRequest::Messages { .. }
        | CoreRequest::Entries
        | CoreRequest::Model
        | CoreRequest::Info
        | CoreRequest::Models
        | CoreRequest::SetConfig { .. }
        | CoreRequest::SendMessage { .. }
        | CoreRequest::Abort
        | CoreRequest::NotifyAgent { .. }
        | CoreRequest::AppendEntry { .. }) => return ControlFlow::Continue(other),
    };
    // Without a Front-end there is no one to show it to, and that is not the plugin's concern.
    ui.send(event).ok();
    ControlFlow::Break(Ok(Value::Null))
}

/// Answers a request made while velox is being set up: there is a user, and nothing else.
async fn answer_setup(
    ui: &UnboundedSender<UiEvent>,
    plugin: &str,
    request: CoreRequest,
) -> Result<Value, PluginError> {
    match answer_ui(ui, None, plugin, request).await {
        ControlFlow::Break(answer) => answer,
        ControlFlow::Continue(_) => Err(PluginError::new(
            "not available while velox is being set up",
        )),
    }
}

/// Puts `dialog` to the user and waits for the answer. A dialog that no Front-end is there to
/// draw is never shown: the request it was sent as answers so when it is dropped.
pub(crate) async fn ask_user(
    ui: &UnboundedSender<UiEvent>,
    plugin: &str,
    dialog: Dialog,
    timeout: Option<Duration>,
) -> DialogOutcome {
    let (request, outcome) = DialogRequest::new(plugin, dialog, timeout);
    // Once the Front-end has let the `Ui` go, sending fails and drops the request.
    ui.send(UiEvent::Ask(request)).ok();
    outcome.await.unwrap_or(DialogOutcome::NotShown)
}

/// The active model, waiting for its provider to list it if it has not.
async fn active_model(inner: &Inner) -> Result<ActiveModel, PluginError> {
    let active = inner
        .resolve_active()
        .await
        .map_err(|error| PluginError::new(error.to_string()))?;
    Ok(ActiveModel {
        provider: active.provider.id().to_owned(),
        model: active.model.clone(),
        thinking: active.level,
    })
}

/// Every model the loaded providers offer, in config order.
fn available_models(inner: &Inner) -> Vec<AvailableModel> {
    inner
        .loaded()
        .offered()
        .map(|offered| AvailableModel {
            provider: offered.provider.id().to_owned(),
            model: offered.model,
        })
        .collect()
}

/// Makes `config` the whole `[plugin.config]` of `plugin`, and of no other plugin, in the config
/// file the Core loaded.
async fn set_config(inner: &Inner, plugin: &str, config: Value) -> Result<(), PluginError> {
    if !config.is_object() {
        return Err(PluginError::new("a plugin's config is a JSON object"));
    }
    let path =
        inner.environment.config_path.clone().ok_or_else(|| {
            PluginError::new("velox was started without a config file to save to")
        })?;
    let plugin = plugin.to_owned();
    config_file::edit(path, move |file| file.set_plugin_config(&plugin, &config))
        .await
        .map_err(|error| PluginError::new(error.to_string()))?;
    Ok(())
}

/// Where the Core runs, with the data directory of `plugin` created.
async fn host_info(inner: &Inner, plugin: &str) -> Result<HostInfo, PluginError> {
    let data_dir = inner
        .environment
        .data_dir
        .as_ref()
        .map(|root| root.join(PLUGIN_DATA).join(plugin));
    if let Some(dir) = &data_dir {
        private::create_dir_all(dir).map_err(|error| {
            PluginError::new(format!("could not create {}: {error}", dir.display()))
        })?;
    }
    Ok(HostInfo {
        cwd: inner.environment.cwd.clone(),
        velox_version: env!("CARGO_PKG_VERSION").to_owned(),
        plugins: inner.loaded().plugins.clone(),
        session_generation: inner.session_generation(),
        data_dir,
        session_file: inner.session.lock().await.file().map(Path::to_path_buf),
        config_path: inner.environment.config_path.clone(),
    })
}

fn encode(value: &impl Serialize) -> Result<Value, PluginError> {
    serde_json::to_value(value)
        .map_err(|error| PluginError::new(format!("could not encode the answer: {error}")))
}
