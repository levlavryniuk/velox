//! One run: provider requests and tool execution, turn after turn, until the model stops.

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::Mutex;
use tokio::sync::mpsc::UnboundedSender;
use velox_plugin::{Cancel, EventSink, ProviderCx};
use velox_protocol::{
    AssistantBlock, AssistantMessage, Credential, Message, Origin, ProviderError,
    ProviderErrorKind, ProviderEvent, Request, StopReason, ThinkingLevel, ToolCall, ToolResult,
    Usage,
};

use crate::core::{BusyGuard, Inner};
use crate::credentials::CredentialError;
use crate::error::RunError;
use crate::event::{Event, RunOutcome, send};
use crate::retry::{Next, Retries, wait};
use crate::session::Session;
use crate::tool_exec;

/// The result of a tool call the model made in a response that failed before the call ran.
const FAILED_BEFORE_RUNNING: &str = "The request failed before this tool call could run.";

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

    /// Saves the partial answer of a request that failed, and answers its tool calls, which
    /// will never run, so the transcript stays valid for every provider.
    async fn push_failed(&self, partial: AssistantMessage) -> Result<(), RunError> {
        let call_ids: Vec<String> = partial.tool_calls().map(|call| call.id.clone()).collect();
        self.push(Message::Assistant(partial)).await?;
        for call_id in call_ids {
            self.push(Message::ToolResult {
                call_id,
                result: ToolResult::error(FAILED_BEFORE_RUNNING),
            })
            .await?;
        }
        Ok(())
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

/// One model request, streamed and assembled into an assistant message.
///
/// The Core owns the retry policy: a failure before the first content event is retried as the
/// policy says, a rejected credential is renewed once. Any other failure ends the request, and
/// the partial answer is saved as an `error` message.
async fn request_answer(
    inner: &Inner,
    context: &Context<'_>,
) -> Result<AssistantMessage, RunError> {
    let provider = &inner.active.provider;
    let request = Request {
        model: inner.active.model.id.clone(),
        system: context.system.clone(),
        messages: context.messages().await,
        tools: inner.tools.declarations(),
        thinking: ThinkingLevel::Off,
        max_output: None,
    };
    let origin = Origin {
        provider: provider.id().to_owned(),
        model: inner.active.model.id.clone(),
    };
    let cancel = Cancel::new();
    let mut retries = Retries::new(&inner.retry);
    let mut credential = inner.credentials.required(provider).await?;

    let (partial, error) = loop {
        let cx = ProviderCx::new(cancel.clone()).with_credential(credential.clone());
        let mut message_assembler = MessageAssembler::new(origin.clone());
        let outcome = stream_once(
            inner,
            request.clone(),
            &cx,
            &mut message_assembler,
            context.events,
        )
        .await;
        let error = match outcome {
            Ok(()) if message_assembler.is_complete() => return Ok(message_assembler.finish()),
            Ok(()) => break (message_assembler.fail(), RunError::IncompleteStream),
            Err(error) => error,
        };
        let error = match retries.after(&error, message_assembler.has_content()) {
            Next::Retry(delay) => {
                if wait(delay, &cancel).await {
                    continue;
                }
                cancelled_while_waiting()
            }
            Next::RenewCredential => match renewed(inner, credential.as_ref()).await {
                Ok(fresh) => {
                    credential = Some(fresh);
                    continue;
                }
                Err(Some(renewal)) => {
                    let failure = format!("{error}; {renewal}");
                    break (message_assembler.fail(), RunError::Credential(failure));
                }
                Err(None) => error,
            },
            Next::GiveUp => error,
        };
        break (message_assembler.fail(), error.into());
    };
    context.push_failed(partial).await?;
    Err(error)
}

/// One attempt: the request, streamed into `message_assembler`.
async fn stream_once(
    inner: &Inner,
    request: Request,
    cx: &ProviderCx,
    message_assembler: &mut MessageAssembler,
    events: &UnboundedSender<Event>,
) -> Result<(), ProviderError> {
    let (sink, mut stream) = EventSink::channel();
    let provider = &inner.active.provider;
    let call = provider.plugin.stream(provider.id(), request, cx, sink);
    stream
        .during(call, |event| message_assembler.handle(event, events))
        .await
}

/// A fresh credential to replace the `rejected` one. Fails with `None` when there was no
/// credential to renew, and with the reason when renewing it failed.
async fn renewed(
    inner: &Inner,
    rejected: Option<&Credential>,
) -> Result<Credential, Option<CredentialError>> {
    let rejected = rejected.ok_or(None)?;
    inner
        .credentials
        .renew(&inner.active.provider, rejected.clone())
        .await
        .map_err(Some)
}

fn cancelled_while_waiting() -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::Cancelled,
        "cancelled while waiting to retry",
    )
}

/// Builds an assistant message from provider events, forwarding deltas as they arrive.
struct MessageAssembler {
    origin: Origin,
    content: Vec<AssistantBlock>,
    /// Whether the last block is a thinking block the provider has not closed yet.
    thinking_open: bool,
    usage: Option<Usage>,
    stop_reason: Option<StopReason>,
}

impl MessageAssembler {
    fn new(origin: Origin) -> Self {
        Self {
            origin,
            content: Vec::new(),
            thinking_open: false,
            usage: None,
            stop_reason: None,
        }
    }

    fn handle(&mut self, event: ProviderEvent, events: &UnboundedSender<Event>) {
        match event {
            ProviderEvent::TextDelta { text } => {
                self.push_text(&text);
                send(events, Event::TextDelta { text });
            }
            ProviderEvent::ThinkingDelta { text } => {
                self.push_thinking(&text);
                send(events, Event::ThinkingDelta { text });
            }
            ProviderEvent::ThinkingEnd { provider_data } => self.end_thinking(provider_data),
            ProviderEvent::ToolCall(call) => self.push_block(AssistantBlock::ToolCall(call)),
            ProviderEvent::Usage(usage) => self.usage = Some(usage),
            ProviderEvent::Done { stop_reason } => self.stop_reason = Some(stop_reason),
        }
    }

    /// Appends `block`; whatever thinking came before it is over.
    fn push_block(&mut self, block: AssistantBlock) {
        self.thinking_open = false;
        self.content.push(block);
    }

    /// Appends to the last block when it is text, otherwise starts one.
    fn push_text(&mut self, text: &str) {
        match self.content.last_mut() {
            Some(AssistantBlock::Text { text: last }) => last.push_str(text),
            _ => self.push_block(AssistantBlock::Text {
                text: text.to_owned(),
            }),
        }
    }

    /// Appends to the open thinking block, otherwise starts one.
    fn push_thinking(&mut self, text: &str) {
        match self.content.last_mut() {
            Some(AssistantBlock::Thinking { text: last, .. }) if self.thinking_open => {
                last.push_str(text);
            }
            _ => {
                self.push_block(AssistantBlock::Thinking {
                    text: text.to_owned(),
                    provider_data: None,
                });
                self.thinking_open = true;
            }
        }
    }

    /// Closes the open thinking block with `provider_data`. With none open, the data belongs to
    /// a block that has no text, such as a redacted one; with no data either there is nothing to
    /// keep.
    fn end_thinking(&mut self, provider_data: Option<Value>) {
        match self.content.last_mut() {
            Some(AssistantBlock::Thinking {
                provider_data: slot,
                ..
            }) if self.thinking_open => *slot = provider_data,
            _ if provider_data.is_some() => self.push_block(AssistantBlock::Thinking {
                text: String::new(),
                provider_data,
            }),
            _ => {}
        }
        self.thinking_open = false;
    }

    /// Whether the model has started answering; a request is only retried before it has.
    fn has_content(&self) -> bool {
        !self.content.is_empty()
    }

    /// Whether the provider said it was done.
    fn is_complete(&self) -> bool {
        self.stop_reason.is_some()
    }

    /// The message of a request that completed; one that did not counts as failed.
    fn finish(self) -> AssistantMessage {
        let stop_reason = self.stop_reason.unwrap_or(StopReason::Error);
        self.into_message(stop_reason)
    }

    /// What was received of a request that failed, marked as such.
    fn fail(self) -> AssistantMessage {
        self.into_message(StopReason::Error)
    }

    fn into_message(self, stop_reason: StopReason) -> AssistantMessage {
        AssistantMessage {
            content: self.content,
            origin: self.origin,
            usage: self.usage,
            stop_reason,
        }
    }
}
