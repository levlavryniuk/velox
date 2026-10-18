//! The channel a provider pushes the events of one stream into.

use std::future::Future;

use tokio::sync::mpsc;
use velox_protocol::ProviderEvent;

/// Where a provider pushes the events of one stream.
#[derive(Debug, Clone)]
pub struct EventSink {
    sender: mpsc::UnboundedSender<ProviderEvent>,
}

impl EventSink {
    /// A sink and the stream that receives what is pushed into it.
    #[must_use]
    pub fn channel() -> (Self, EventStream) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self { sender }, EventStream { receiver })
    }

    /// Pushes an event. If nobody is listening any more the event is dropped: the Core ends a
    /// run by cancelling, not by closing the stream.
    pub fn push(&self, event: ProviderEvent) {
        self.sender.send(event).ok();
    }
}

/// The receiving end of an [`EventSink`].
#[derive(Debug)]
pub struct EventStream {
    receiver: mpsc::UnboundedReceiver<ProviderEvent>,
}

impl EventStream {
    /// The next event, or `None` once every sink is dropped and the buffer is drained.
    pub async fn recv(&mut self) -> Option<ProviderEvent> {
        self.receiver.recv().await
    }

    /// Hands every event to `on_event` as it arrives while `call` runs, then the ones it left
    /// buffered, and returns what `call` returned. Events are never handled after this returns,
    /// so a caller that acts on `call`'s result sees all of them first.
    pub async fn during<T>(
        &mut self,
        call: impl Future<Output = T>,
        mut on_event: impl FnMut(ProviderEvent),
    ) -> T {
        tokio::pin!(call);
        let result = loop {
            tokio::select! {
                biased;
                Some(event) = self.recv() => on_event(event),
                result = &mut call => break result,
            }
        };
        while let Some(event) = self.try_recv() {
            on_event(event);
        }
        result
    }

    /// An already-buffered event, without waiting.
    pub fn try_recv(&mut self) -> Option<ProviderEvent> {
        self.receiver.try_recv().ok()
    }
}
