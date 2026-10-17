//! One run: a single provider request, streamed and assembled into an assistant message.

use std::sync::Arc;

use tokio::sync::mpsc::UnboundedSender;
use velox_plugin::{EventSink, ProviderCx};
use velox_protocol::{
    AssistantBlock, AssistantMessage, Message, Origin, ProviderEvent, Request, StopReason,
    ThinkingLevel, Usage,
};

use crate::core::{BusyGuard, Inner};
use crate::error::RunError;
use crate::event::{Event, RunOutcome};

pub(crate) async fn run(
    inner: Arc<Inner>,
    text: String,
    events: UnboundedSender<Event>,
    busy: BusyGuard,
) {
    let outcome = single_turn(&inner, text, &events).await;
    // Free the Core before announcing the end, so a Front-end that submits on `RunEnd` is not
    // told the Core is busy.
    drop(busy);
    send(&events, Event::RunEnd(outcome));
}

/// The one provider request a run makes until tools arrive.
async fn single_turn(inner: &Inner, text: String, events: &UnboundedSender<Event>) -> RunOutcome {
    let active = &inner.active;
    send(events, Event::RunStart);
    let user = Message::user(text);
    send(events, Event::MessageEnd(user.clone()));

    let request = Request {
        model: active.model.id.clone(),
        system: String::new(),
        messages: vec![user],
        thinking: ThinkingLevel::Off,
        max_output: None,
    };
    let cx = ProviderCx::default();
    let (sink, mut stream) = EventSink::channel();
    let mut assembler = Assembler::new(Origin {
        provider: active.provider.clone(),
        model: active.model.id.clone(),
    });

    let call = active.plugin.stream(&active.provider, request, &cx, sink);
    tokio::pin!(call);
    let result = loop {
        tokio::select! {
            biased;
            Some(event) = stream.recv() => assembler.handle(event, events),
            result = &mut call => break result,
        }
    };
    while let Some(event) = stream.try_recv() {
        assembler.handle(event, events);
    }

    match result {
        Err(error) => RunOutcome::Failed(RunError::Provider(error)),
        Ok(()) => match assembler.finish() {
            Some(message) => {
                send(events, Event::MessageEnd(Message::Assistant(message)));
                RunOutcome::Completed
            }
            None => RunOutcome::Failed(RunError::IncompleteStream),
        },
    }
}

fn send(events: &UnboundedSender<Event>, event: Event) {
    // A Front-end that stopped listening has nothing left to tell; the run still finishes.
    events.send(event).ok();
}

/// Builds an assistant message from provider events, forwarding deltas as they arrive.
struct Assembler {
    origin: Origin,
    content: Vec<AssistantBlock>,
    usage: Option<Usage>,
    stop_reason: Option<StopReason>,
}

impl Assembler {
    fn new(origin: Origin) -> Self {
        Self {
            origin,
            content: Vec::new(),
            usage: None,
            stop_reason: None,
        }
    }

    fn handle(&mut self, event: ProviderEvent, events: &UnboundedSender<Event>) {
        match event {
            ProviderEvent::TextDelta { text } => {
                self.push_block(AssistantBlock::Text { text: text.clone() });
                send(events, Event::TextDelta { text });
            }
            ProviderEvent::ThinkingDelta { text } => {
                self.push_block(AssistantBlock::Thinking { text: text.clone() });
                send(events, Event::ThinkingDelta { text });
            }
            ProviderEvent::Usage(usage) => self.usage = Some(usage),
            ProviderEvent::Done { stop_reason } => self.stop_reason = Some(stop_reason),
        }
    }

    /// Appends `block`, merging it into the last block when they are the same kind.
    fn push_block(&mut self, block: AssistantBlock) {
        match (self.content.last_mut(), block) {
            (Some(AssistantBlock::Text { text: last }), AssistantBlock::Text { text })
            | (Some(AssistantBlock::Thinking { text: last }), AssistantBlock::Thinking { text }) => {
                last.push_str(&text);
            }
            (_, block) => self.content.push(block),
        }
    }

    /// The finished message, or `None` when the provider never said it was done.
    fn finish(self) -> Option<AssistantMessage> {
        Some(AssistantMessage {
            content: self.content,
            origin: self.origin,
            usage: self.usage,
            stop_reason: self.stop_reason?,
        })
    }
}
