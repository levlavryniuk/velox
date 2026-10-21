//! The plugin's end of its calls to the Core over the pipe: `core` requests out, answers
//! matched back by id.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;
use velox_plugin::{BoxFuture, CoreLink};
use velox_protocol::{CoreRequest, Frame, PluginError, RpcError, method};

type Answer = Result<Value, RpcError>;

#[derive(Default)]
struct State {
    last_id: u64,
    waiting: HashMap<u64, oneshot::Sender<Answer>>,
    /// Set once the Core's end of the pipe is gone: nothing will answer any more.
    closed: bool,
}

/// The [`CoreLink`] of a plugin served over stdio.
pub(crate) struct CoreRpc {
    outgoing: UnboundedSender<Frame>,
    state: Mutex<State>,
}

impl CoreRpc {
    pub(crate) fn new(outgoing: UnboundedSender<Frame>) -> Self {
        Self {
            outgoing,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands the Core's answer to request `id` to the call waiting for it. One nobody waits for
    /// any more, because its call was dropped, is ignored.
    pub(crate) fn answer(&self, id: u64, outcome: Answer) {
        let waiting = self.state().waiting.remove(&id);
        if let Some(waiting) = waiting {
            waiting.send(outcome).ok();
        }
    }

    /// Fails the calls waiting and every later one: the Core has closed the pipe.
    pub(crate) fn close(&self) {
        let mut state = self.state();
        state.closed = true;
        state.waiting.clear();
    }

    fn register(&self) -> Result<(u64, oneshot::Receiver<Answer>), PluginError> {
        let mut state = self.state();
        if state.closed {
            return Err(gone());
        }
        state.last_id += 1;
        let id = state.last_id;
        let (reply, answer) = oneshot::channel();
        state.waiting.insert(id, reply);
        Ok((id, answer))
    }

    async fn request(&self, request: CoreRequest) -> Result<Value, PluginError> {
        let (id, answer) = self.register()?;
        let _forget = Forget { rpc: self, id };
        let frame = Frame::request(id, method::CORE, &request)
            .map_err(|error| PluginError::new(format!("could not encode the request: {error}")))?;
        self.outgoing.send(frame).map_err(|_| gone())?;
        match answer.await {
            Ok(outcome) => outcome.map_err(RpcError::into_plugin_error),
            Err(_) => Err(gone()),
        }
    }
}

impl CoreLink for CoreRpc {
    fn call(&self, request: CoreRequest) -> BoxFuture<'_, Result<Value, PluginError>> {
        Box::pin(self.request(request))
    }
}

fn gone() -> PluginError {
    PluginError::new("the Core is gone")
}

/// Stops waiting for a request when its call ends, however it ends.
struct Forget<'a> {
    rpc: &'a CoreRpc,
    id: u64,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        self.rpc.state().waiting.remove(&self.id);
    }
}
