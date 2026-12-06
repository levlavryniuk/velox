//! One run: provider requests and tool execution, turn after turn, until the model stops.

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::Mutex;
use velox_plugin::{EventSink, ProviderCx};
use velox_protocol::{
    AssistantBlock, AssistantMessage, Credential, Message, Origin, PluginEvent, ProviderError,
    ProviderErrorKind, ProviderEvent, Request, StopReason, TextWithImages, ToolCall, ToolResult,
    Usage,
};

use crate::control::{RunHandle, Skip, within_grace};
use crate::core::{Active, BusyGuard, Inner};
use crate::credentials::CredentialError;
use crate::error::RunError;
use crate::event::{Emitter, Event, RunOutcome};
use crate::load::{Loaded, ProviderHandle};
use crate::notices::Notices;
use crate::retry::{Next, Retries, wait};
use crate::session::Session;
use crate::submission::{Choice, Incoming};
use crate::tool_exec;

/// The result of a tool call the model made in a response that failed before the call ran.
const FAILED_BEFORE_RUNNING: &str = "The request failed before this tool call could run.";

/// Why a run stopped before the model was done.
enum Halt {
    Aborted,
    Failed(RunError),
}

impl<E> From<E> for Halt
where
    RunError: From<E>,
{
    fn from(error: E) -> Self {
        Self::Failed(error.into())
    }
}

/// Runs `incoming` as one run of `loaded`, which is what the plugins contribute for all of it.
pub(crate) async fn run(
    inner: Arc<Inner>,
    loaded: Arc<Loaded>,
    incoming: Incoming,
    events: Emitter,
    handle: RunHandle,
    busy: BusyGuard,
) {
    // A plugin may consume the input, which then starts no run and has no events but its end.
    let Incoming {
        message,
        source,
        choice,
    } = incoming;
    let accepted = loaded.hooks.input(message, source, &events).await;
    let outcome = match accepted {
        Some(message) => {
            match run_turns(&inner, &loaded, &handle, message, choice, &events).await {
                Ok(()) => Some(RunOutcome::Completed),
                Err(Halt::Aborted) => Some(RunOutcome::Aborted),
                Err(Halt::Failed(error)) => Some(RunOutcome::Failed(error)),
            }
        }
        None => None,
    };
    // Free the Core before announcing the end, so a Front-end that submits on `RunEnd` is not
    // told the Core is busy, and one that drops the Core after `RunEnd` has released the
    // session file's lock.
    drop(busy);
    drop(inner);
    match outcome {
        Some(outcome) => events.send(Event::RunEnd(outcome)),
        None => events.show(Event::RunEnd(RunOutcome::Completed)),
    }
}

/// What the next request sends to the model: the system prompt and the session's messages.
struct Context<'a> {
    system: String,
    session: &'a Mutex<Session>,
    notices: &'a Notices,
    events: &'a Emitter,
}

impl Context<'_> {
    /// Saves `message` to the session, then announces it to the Front-end.
    async fn push(&self, message: Message) -> Result<(), RunError> {
        self.session.lock().await.append_message(message.clone())?;
        self.events.send(Event::MessageEnd(message));
        Ok(())
    }

    /// Saves and announces the agent notices plugins left since the last boundary.
    async fn push_notices(&self) -> Result<(), RunError> {
        let mut pending = self.notices.take().into_iter();
        while let Some(notice) = pending.next() {
            if let Err(error) = self.push(notice.clone()).await {
                self.notices.restore(std::iter::once(notice).chain(pending));
                return Err(error);
            }
        }
        Ok(())
    }

    async fn messages(&self) -> Vec<Message> {
        self.session.lock().await.messages().to_vec()
    }

    /// Saves the partial answer of a request that did not finish, and answers its tool calls,
    /// which will never run, with `reason`, so the transcript stays valid for every provider.
    async fn push_unfinished(
        &self,
        partial: AssistantMessage,
        reason: &str,
    ) -> Result<(), RunError> {
        let call_ids: Vec<String> = partial.tool_calls().map(|call| call.id.clone()).collect();
        self.push(Message::Assistant(partial)).await?;
        let results = call_ids.into_iter().map(|call_id| Message::ToolResult {
            call_id,
            result: ToolResult::error(reason),
        });
        self.push_results(results).await
    }

    /// Saves the results of the tool calls of the assistant message just saved, one at a time.
    ///
    /// If one cannot be saved, the calls left without a result are answered in the conversation
    /// alone, because the model rejects a call with no result and the next request is made from
    /// what the conversation holds, not from what is on disk.
    async fn push_results(
        &self,
        results: impl IntoIterator<Item = Message>,
    ) -> Result<(), RunError> {
        for result in results {
            if let Err(error) = self.push(result).await {
                self.session.lock().await.answer_orphaned_calls();
                return Err(error);
            }
        }
        Ok(())
    }
}

/// Takes turns until the model answers without calling a tool and nobody has steered it.
///
/// The run starts on `choice`, the model its input asks for, if any. A turn ends at a boundary,
/// where the steers queued so far are taken together as user messages after the tool results,
/// and the agent notices left so far before them; the latest choice among them governs the next
/// turn. A run that is ending takes no notices: they wait for the next run, which takes them
/// right after its input. An abort is noticed at a checkpoint: before a request, after the
/// tools, and mid-request through the provider's cancellation.
async fn run_turns(
    inner: &Inner,
    loaded: &Loaded,
    run: &RunHandle,
    message: TextWithImages,
    choice: Option<Choice>,
    events: &Emitter,
) -> Result<(), Halt> {
    events.send(Event::RunStart);
    // What the plugins contribute is fixed for the run, and so is the model, until the run takes
    // a message that asks for another.
    let context = Context {
        system: loaded.prompt.build(&loaded.hooks, events).await,
        session: &inner.session,
        notices: &inner.notices,
        events,
    };
    adopt(inner, run, choice).await?;
    context.push(Message::user(message)).await?;
    context.push_notices().await?;
    loop {
        checkpoint(run)?;
        let answer = request_answer(inner, loaded, run, &context).await?;
        let calls: Vec<ToolCall> = answer.tool_calls().cloned().collect();
        let answered_without_tools = calls.is_empty();
        context.push(Message::Assistant(answer)).await?;
        if !answered_without_tools {
            let results = tool_exec::execute(loaded, calls, events, run).await;
            context.push_results(results).await?;
        }
        checkpoint(run)?;
        // The turn is over: what it wrote survives a power loss from here on. One sync per turn
        // rather than per message, so that a long tool batch does not pay for each result.
        inner
            .session
            .lock()
            .await
            .persist()
            .map_err(RunError::from)?;
        events.publish(&PluginEvent::TurnEnd);
        // An answer that calls no tool ends the run, unless it was steered: then the run goes on.
        let steers = run.take_steers(answered_without_tools);
        if steers.is_empty() && answered_without_tools {
            return Ok(());
        }
        context.push_notices().await?;
        adopt(inner, run, steers.choice).await?;
        for steer in steers.messages {
            context.push(Message::user(steer)).await?;
        }
    }
}

/// Makes what `choice` names the working selection, if there is one, and notes it in the
/// session: before the messages it applies to. An abort ends the wait for a model that its
/// provider has not listed yet.
async fn adopt(inner: &Inner, run: &RunHandle, choice: Option<Choice>) -> Result<(), Halt> {
    if let Some(choice) = choice {
        until_aborted(run, inner.adopt(&choice))
            .await
            .ok_or(Halt::Aborted)??;
    }
    let active = active_model(inner, run).await?;
    record_selection(inner, &active).await?;
    Ok(())
}

/// The model and level to request with, once the provider has listed the model. An abort ends the
/// wait.
async fn active_model(inner: &Inner, run: &RunHandle) -> Result<Arc<Active>, Halt> {
    let active = until_aborted(run, inner.resolve_active())
        .await
        .ok_or(Halt::Aborted)?;
    Ok(active?)
}

/// Notes in the session which model and level the next request is made with, when that changed:
/// when the run adopts one, so the change comes before the messages it applies to, and again
/// before each request, to catch the model of a provider that had not listed it yet.
async fn record_selection(inner: &Inner, active: &Active) -> Result<(), RunError> {
    inner
        .session
        .lock()
        .await
        .record_model(&active.selection())?;
    Ok(())
}

/// Awaits `work` unless the run is aborted first, which is `None`. `work` is dropped then, so it
/// must be fine to stop waiting for.
async fn until_aborted<T>(run: &RunHandle, work: impl Future<Output = T>) -> Option<T> {
    tokio::select! {
        biased;
        () = run.cancel().cancelled() => None,
        done = work => Some(done),
    }
}

fn checkpoint(run: &RunHandle) -> Result<(), Halt> {
    if run.is_aborted() {
        Err(Halt::Aborted)
    } else {
        Ok(())
    }
}

/// One model request, streamed and assembled into an assistant message.
///
/// The Core owns the retry policy: a failure before the first content event is retried as the
/// policy says, a rejected credential is renewed once. Any other failure ends the request, and
/// the partial answer is saved as an `error` message. An abort cancels the request and saves the
/// partial answer as an `aborted` one.
async fn request_answer(
    inner: &Inner,
    loaded: &Loaded,
    run: &RunHandle,
    context: &Context<'_>,
) -> Result<AssistantMessage, Halt> {
    let active = active_model(inner, run).await?;
    let provider = &active.provider;
    record_selection(inner, &active).await?;
    let messages = loaded
        .hooks
        .context(context.messages().await, context.events)
        .await;
    context.events.publish(&PluginEvent::TurnStart);
    let request = Request {
        model: active.model.id.clone(),
        system: context.system.clone(),
        messages,
        tools: loaded.tools.declarations(&inner.answerer),
        thinking: active.level,
        max_output: None,
    };
    let origin = Origin {
        provider: provider.id().to_owned(),
        model: active.model.id.clone(),
    };
    let cancel = run.cancel();
    let mut retries = Retries::new(&loaded.retry);
    let mut credential = until_aborted(run, inner.credentials.required(provider))
        .await
        .ok_or(Halt::Aborted)??;

    let (partial, error) = loop {
        let cx = ProviderCx::new(cancel.clone()).with_credential(credential.clone());
        let mut message_assembler = MessageAssembler::new(origin.clone());
        let outcome = stream_once(
            &active,
            request.clone(),
            &cx,
            &mut message_assembler,
            context.events,
        )
        .await;
        let error = match outcome {
            Ok(()) if message_assembler.is_complete() => return Ok(message_assembler.finish()),
            _ if cancel.is_cancelled() => {
                return Err(save_aborted(context, message_assembler).await);
            }
            Ok(()) => break (message_assembler.fail(), RunError::IncompleteStream),
            Err(error) => error,
        };
        let error = match retries.after(&error, message_assembler.has_content()) {
            Next::Retry(delay) => {
                if wait(delay, cancel).await {
                    continue;
                }
                return Err(save_aborted(context, message_assembler).await);
            }
            Next::RenewCredential => {
                let renewal = until_aborted(run, renewed(inner, provider, credential.as_ref()));
                match renewal.await {
                    None => return Err(save_aborted(context, message_assembler).await),
                    Some(Ok(fresh)) => {
                        credential = Some(fresh);
                        continue;
                    }
                    Some(Err(Some(renewal))) => {
                        let failure = format!("{error}; {renewal}");
                        break (message_assembler.fail(), RunError::Credential(failure));
                    }
                    Some(Err(None)) => error,
                }
            }
            Next::GiveUp => error,
        };
        break (message_assembler.fail(), run_error(error, provider.id()));
    };
    context
        .push_unfinished(partial, FAILED_BEFORE_RUNNING)
        .await?;
    Err(error.into())
}

/// Why a run failed, given the provider's last `error`. A credential the provider rejected says
/// how to log in again.
fn run_error(error: ProviderError, provider: &str) -> RunError {
    if error.kind == ProviderErrorKind::Auth {
        return RunError::Credential(format!(
            "provider error: {error}; log in again with `vx login {provider}`, or /login in \
             the TUI"
        ));
    }
    error.into()
}

/// Saves what `message_assembler` received of an aborted request.
async fn save_aborted(context: &Context<'_>, message_assembler: MessageAssembler) -> Halt {
    match context
        .push_unfinished(message_assembler.abort(), Skip::Aborted.result())
        .await
    {
        Ok(()) => Halt::Aborted,
        Err(error) => error.into(),
    }
}

/// One attempt: the request, streamed into `message_assembler`. After an abort the provider has
/// a moment to return; one that does not is given up on.
async fn stream_once(
    active: &Active,
    request: Request,
    cx: &ProviderCx,
    message_assembler: &mut MessageAssembler,
    events: &Emitter,
) -> Result<(), ProviderError> {
    let (sink, mut stream) = EventSink::channel();
    let provider = &active.provider;
    let call = provider.plugin.stream(provider.id(), request, cx, sink);
    // Once the run is aborted what the provider still sends is not shown: the stream stops at
    // once, and the grace is only for the call to return.
    let streaming = stream.during(call, |event| {
        if !cx.cancel().is_cancelled() {
            message_assembler.handle(event, events);
        }
    });
    within_grace(cx.cancel(), streaming)
        .await
        .unwrap_or_else(|| Err(did_not_stop()))
}

/// A fresh credential to replace the `rejected` one. Fails with `None` when there was no
/// credential to renew, and with the reason when renewing it failed.
async fn renewed(
    inner: &Inner,
    provider: &ProviderHandle,
    rejected: Option<&Credential>,
) -> Result<Credential, Option<CredentialError>> {
    let rejected = rejected.ok_or(None)?;
    inner
        .credentials
        .renew(provider, rejected.clone())
        .await
        .map_err(Some)
}

fn did_not_stop() -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::Cancelled,
        "the provider did not stop when asked",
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

    fn handle(&mut self, event: ProviderEvent, events: &Emitter) {
        match event {
            ProviderEvent::TextDelta { text } => {
                self.push_text(&text);
                events.send(Event::TextDelta { text });
            }
            ProviderEvent::ThinkingDelta { text } => {
                self.push_thinking(&text);
                events.send(Event::ThinkingDelta { text });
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

    /// What was received of a request that was aborted, marked as such.
    fn abort(self) -> AssistantMessage {
        self.into_message(StopReason::Aborted)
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
