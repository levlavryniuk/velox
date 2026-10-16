//! The channel a provider pushes the events of one stream into.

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

    /// An already-buffered event, without waiting.
    pub fn try_recv(&mut self) -> Option<ProviderEvent> {
        self.receiver.try_recv().ok()
    }
}
