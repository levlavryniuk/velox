//! One run: provider requests and tool execution, turn after turn, until the model stops.

use std::sync::Arc;

use tokio::sync::Mutex;
use tokio::sync::mpsc::UnboundedSender;
use velox_plugin::{EventSink, ProviderCx};
use velox_protocol::{
    AssistantBlock, AssistantMessage, Message, Origin, ProviderEvent, Request, StopReason,
    ThinkingLevel, ToolCall, Usage,
};

use crate::core::{BusyGuard, Inner};
use crate::error::RunError;
use crate::event::{Event, RunOutcome, send};
use crate::session::Session;
use crate::tool_exec;

pub(crate) async fn run(
    inner: Arc<Inner>,
    text: String,
    events: UnboundedSender<Event>,
    busy: BusyGuard,
) {
    let outcome = match run_turns(&inner, text, &events).await {
        Ok(()) => RunOutcome::Completed,
        Err(error) => RunOutcome::Failed(error),
    };
    // Free the Core before announcing the end, so a Front-end that submits on `RunEnd` is not
    // told the Core is busy, and one that drops the Core after `RunEnd` has released the
    // session file's lock.
    drop(busy);
    drop(inner);
    send(&events, Event::RunEnd(outcome));
}

/// What the next request sends to the model: the system prompt and the session's messages.
struct Context<'a> {
    system: String,
    session: &'a Mutex<Session>,
    events: &'a UnboundedSender<Event>,
}

impl Context<'_> {
    /// Saves `message` to the session, then announces it to the Front-end.
    async fn push(&self, message: Message) -> Result<(), RunError> {
        self.session.lock().await.append_message(message.clone())?;
        send(self.events, Event::MessageEnd(message));
        Ok(())
    }

    async fn messages(&self) -> Vec<Message> {
        self.session.lock().await.messages().to_vec()
    }
}

/// Takes turns until the model answers without calling a tool.
async fn run_turns(
    inner: &Inner,
    text: String,
    events: &UnboundedSender<Event>,
) -> Result<(), RunError> {
    send(events, Event::RunStart);
    let context = Context {
        system: inner.prompt.build(events).await,
        session: &inner.session,
        events,
    };
    inner
        .session
        .lock()
        .await
        .record_model(&inner.active.model_ref())?;
    context.push(Message::user(text)).await?;
    loop {
        let answer = request_answer(inner, &context).await?;
        let calls: Vec<ToolCall> = answer.tool_calls().cloned().collect();
        context.push(Message::Assistant(answer)).await?;
        if calls.is_empty() {
            return Ok(());
        }
        for result in tool_exec::execute(&inner.tools, calls, events).await {
            context.push(result).await?;
        }
    }
}

/// One provider request, streamed and assembled into an assistant message.
async fn request_answer(
    inner: &Inner,
    context: &Context<'_>,
) -> Result<AssistantMessage, RunError> {
    let active = &inner.active;
    let events = context.events;
    let request = Request {
        model: active.model.id.clone(),
        system: context.system.clone(),
        messages: context.messages().await,
        tools: inner.tools.declarations(),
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
    result?;
    assembler.finish().ok_or(RunError::IncompleteStream)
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
            ProviderEvent::ToolCall(call) => self.content.push(AssistantBlock::ToolCall(call)),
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
