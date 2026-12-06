//! The Chat Completions provider: request building, SSE decoding, error classification.

use std::collections::BTreeMap;
use std::sync::{PoisonError, RwLock};
use std::time::Duration;

use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use velox_sdk::{
    AssistantMessage, AuthMethod, ContentBlock, Credential, EventSink, Message, Model, Provider,
    ProviderCx, ProviderError, ProviderErrorKind, ProviderEvent, Request, SseParser, StopReason,
    TextWithImages, ToolCall, ToolDeclaration, ToolResult, Usage, cost, replay,
};

use crate::config::ProviderConfig;
use crate::discovery::Listing;

/// How much of an error body is kept in an error message.
const ERROR_BODY_LIMIT: usize = 500;

/// How long an endpoint has to list its models.
const LISTING_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) struct OpenAiCompat {
    id: String,
    base_url: String,
    requires_api_key: bool,
    /// The models the config names; empty when the endpoint is asked.
    models: Vec<Model>,
    /// Models returned by discovery, retained to price their later streamed usage.
    known_models: RwLock<BTreeMap<String, Model>>,
    client: reqwest::Client,
}

impl OpenAiCompat {
    pub(crate) fn new(config: &ProviderConfig) -> Self {
        let models = config.models();
        let known_models = models
            .iter()
            .cloned()
            .map(|model| (model.id.clone(), model))
            .collect();
        Self {
            id: config.id.clone(),
            base_url: config.base_url.trim_end_matches('/').to_owned(),
            requires_api_key: config.requires_api_key,
            models,
            known_models: RwLock::new(known_models),
            // Building only fails when the TLS backend cannot initialise; the default client
            // then fails the same way on the first request, with a proper `ProviderError`.
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(30))
                .read_timeout(config.stall_timeout())
                .build()
                .unwrap_or_default(),
        }
    }

    /// The models the endpoint says it serves.
    async fn discover_models(&self, api_key: Option<&str>) -> Result<Vec<Model>, ProviderError> {
        let mut call = self
            .client
            .get(format!("{}/models", self.base_url))
            .timeout(LISTING_TIMEOUT);
        if let Some(key) = api_key {
            call = call.bearer_auth(key);
        }
        let response = checked(call.send().await.map_err(|error| network_error(&error))?).await?;
        let listing: Listing = response.json().await.map_err(|error| {
            ProviderError::new(
                ProviderErrorKind::Other,
                format!("the endpoint's model list is not one velox understands: {error}"),
            )
        })?;
        Ok(listing.into_models())
    }

    fn remember_models(&self, models: &[Model]) {
        let mut known_models = self
            .known_models
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        known_models.extend(
            models
                .iter()
                .cloned()
                .map(|model| (model.id.clone(), model)),
        );
    }

    fn model(&self, id: &str) -> Option<Model> {
        self.known_models
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    async fn request(
        &self,
        request: &Request,
        api_key: Option<&str>,
        model: Option<Model>,
        sink: &EventSink,
    ) -> Result<(), ProviderError> {
        let mut call = self
            .client
            .post(format!("{}/chat/completions", self.base_url))
            .json(&body(request));
        if let Some(key) = api_key {
            call = call.bearer_auth(key);
        }
        let response = checked(call.send().await.map_err(|error| network_error(&error))?).await?;

        let mut decoder = Decoder::new(model);
        let mut parser = SseParser::default();
        let mut bytes = response.bytes_stream();
        while let Some(chunk) = bytes.next().await {
            let chunk = chunk.map_err(|error| network_error(&error))?;
            for data in parser.push(&chunk)? {
                if decoder.handle(&data, sink)? {
                    return Ok(());
                }
            }
        }
        for data in parser.finish()? {
            if decoder.handle(&data, sink)? {
                return Ok(());
            }
        }
        decoder.end_of_stream(sink)
    }
}

impl Provider for OpenAiCompat {
    fn id(&self) -> &str {
        &self.id
    }

    fn auth(&self) -> Vec<AuthMethod> {
        if self.requires_api_key {
            vec![AuthMethod::ApiKey {
                env_vars: Vec::new(),
            }]
        } else {
            Vec::new()
        }
    }

    async fn models(&self, cx: &ProviderCx) -> Result<Vec<Model>, ProviderError> {
        if !self.models.is_empty() {
            return Ok(self.models.clone());
        }
        let models = self
            .discover_models(cx.credential().and_then(Credential::as_api_key))
            .await?;
        self.remember_models(&models);
        Ok(models)
    }

    async fn stream(
        &self,
        request: Request,
        cx: &ProviderCx,
        sink: EventSink,
    ) -> Result<(), ProviderError> {
        let api_key = cx.credential().and_then(Credential::as_api_key);
        let model = self.model(&request.model);
        tokio::select! {
            () = cx.cancel().cancelled() => {
                Err(ProviderError::new(ProviderErrorKind::Cancelled, "cancelled"))
            }
            result = self.request(&request, api_key, model, &sink) => result,
        }
    }
}

/// The Chat Completions request body.
///
/// Thinking levels have no portable wire form here, so `request.thinking` is not sent.
fn body(request: &Request) -> Value {
    let mut messages = Vec::new();
    if !request.system.is_empty() {
        messages.push(json!({ "role": "system", "content": request.system }));
    }
    // A request that failed before the model said anything leaves an empty message behind.
    messages.extend(
        request
            .messages
            .iter()
            .filter(|message| !matches!(message, Message::Assistant(answer) if answer.content.is_empty()))
            .map(wire_message),
    );
    let mut body = json!({
        "model": request.model,
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if let Some(object) = body.as_object_mut() {
        if let Some(max_output) = request.max_output {
            object.insert("max_tokens".to_owned(), json!(max_output));
        }
        if !request.tools.is_empty() {
            object.insert("tools".to_owned(), wire_tools(&request.tools));
        }
    }
    body
}

fn wire_tools(tools: &[ToolDeclaration]) -> Value {
    tools
        .iter()
        .map(|tool| {
            json!({
                "type": "function",
                "function": {
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.parameters,
                },
            })
        })
        .collect()
}

fn wire_message(message: &Message) -> Value {
    match message {
        Message::User { content } => json!({ "role": "user", "content": user_content(content) }),
        Message::AgentNotice { plugin, text } => {
            json!({ "role": "user", "content": replay::agent_notice_text(plugin, text) })
        }
        Message::Assistant(assistant) => wire_assistant(assistant),
        Message::ToolResult { call_id, result } => {
            json!({ "role": "tool", "tool_call_id": call_id, "content": tool_content(result) })
        }
    }
}

/// What the user wrote: a plain string when it has no images, which servers that only take
/// strings need, and the parts in order when it has.
fn user_content(content: &[ContentBlock]) -> Value {
    if content
        .iter()
        .any(|block| matches!(block, ContentBlock::Image(_)))
    {
        return content.iter().map(wire_part).collect();
    }
    json!(TextWithImages::from_blocks(content).text)
}

fn tool_content(result: &ToolResult) -> Value {
    let blocks: Vec<Value> = result.content.iter().map(wire_part).collect();
    match blocks.as_slice() {
        [text] if text["type"] == "text" => text["text"].clone(),
        _ => Value::Array(blocks),
    }
}

/// A text or image part, as user messages and tool results both carry them.
fn wire_part(block: &ContentBlock) -> Value {
    match block {
        ContentBlock::Text { text } => json!({ "type": "text", "text": text }),
        ContentBlock::Image(image) => json!({
            "type": "image_url",
            "image_url": { "url": format!("data:{};base64,{}", image.media_type(), image.base64()) },
        }),
    }
}

fn wire_assistant(assistant: &AssistantMessage) -> Value {
    let text = assistant.text();
    let calls: Vec<Value> = assistant.tool_calls().map(wire_call).collect();
    if calls.is_empty() {
        return json!({ "role": "assistant", "content": text });
    }
    let content = if text.is_empty() {
        Value::Null
    } else {
        json!(text)
    };
    json!({ "role": "assistant", "content": content, "tool_calls": calls })
}

fn wire_call(call: &ToolCall) -> Value {
    // Arguments the model sent that were not valid JSON come back as the raw string; send that
    // text back unchanged rather than a JSON-quoted copy of it.
    let arguments = if let Value::String(raw) = &call.args {
        raw.clone()
    } else {
        call.args.to_string()
    };
    json!({
        "id": call.id,
        "type": "function",
        "function": { "name": call.name, "arguments": arguments },
    })
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(default)]
    choices: Vec<Choice>,
    usage: Option<WireUsage>,
    error: Option<WireError>,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(default)]
    delta: Delta,
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct Delta {
    content: Option<String>,
    /// `DeepSeek`, `Ollama` and `vLLM` name reasoning text `reasoning_content`; `OpenRouter` `reasoning`.
    #[serde(alias = "reasoning")]
    reasoning_content: Option<String>,
    tool_calls: Option<Vec<ToolCallDelta>>,
}

/// A fragment of a tool call; the fragments of one call share an `index`.
#[derive(Deserialize)]
struct ToolCallDelta {
    #[serde(default)]
    index: usize,
    id: Option<String>,
    function: Option<FunctionDelta>,
}

#[derive(Deserialize)]
struct FunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

/// A tool call being assembled from fragments.
#[derive(Default)]
struct PartialCall {
    id: Option<String>,
    name: String,
    arguments: String,
}

impl PartialCall {
    fn add(&mut self, fragment: ToolCallDelta) {
        if let Some(id) = fragment.id.filter(|id| !id.is_empty()) {
            self.id = Some(id);
        }
        if let Some(function) = fragment.function {
            self.name.extend(function.name);
            self.arguments.extend(function.arguments);
        }
    }

    fn into_call(self, index: usize) -> ToolCall {
        ToolCall {
            // Some servers leave the id out; the result only needs to match the call.
            id: self.id.unwrap_or_else(|| format!("call_{index}")),
            name: self.name,
            args: parse_arguments(&self.arguments),
        }
    }
}

/// The model's argument text as JSON; text that is not JSON is passed on as a string, which the
/// Core's schema validation rejects like any other malformed call.
fn parse_arguments(text: &str) -> Value {
    if text.trim().is_empty() {
        return json!({});
    }
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

#[derive(Deserialize)]
struct WireUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    prompt_tokens_details: PromptTokensDetails,
}

#[derive(Default, Deserialize)]
struct PromptTokensDetails {
    #[serde(default)]
    cached_tokens: u64,
}

impl WireUsage {
    fn usage(&self) -> Usage {
        let cache_read = self.prompt_tokens_details.cached_tokens;
        Usage {
            input: self.prompt_tokens.saturating_sub(cache_read),
            output: self.completion_tokens,
            cache_read,
            ..Usage::default()
        }
    }
}

#[derive(Deserialize)]
struct WireError {
    message: Option<String>,
}

/// Turns decoded SSE payloads into provider events, ending with exactly one `Done`.
struct Decoder {
    model: Option<Model>,
    stop_reason: Option<StopReason>,
    calls: BTreeMap<usize, PartialCall>,
}

impl Decoder {
    fn new(model: Option<Model>) -> Self {
        Self {
            model,
            stop_reason: None,
            calls: BTreeMap::new(),
        }
    }

    /// Handles one SSE payload; `Ok(true)` once the stream is complete.
    fn handle(&mut self, data: &str, sink: &EventSink) -> Result<bool, ProviderError> {
        if data.trim() == "[DONE]" {
            self.complete(self.stop_reason.unwrap_or(StopReason::Stop), sink);
            return Ok(true);
        }
        let chunk: Chunk = serde_json::from_str(data).map_err(|error| {
            ProviderError::new(
                ProviderErrorKind::Other,
                format!("malformed stream chunk: {error}"),
            )
        })?;
        if let Some(error) = chunk.error {
            return Err(ProviderError::new(
                ProviderErrorKind::Other,
                error
                    .message
                    .unwrap_or_else(|| "the stream reported an error".to_owned()),
            ));
        }
        for choice in chunk.choices {
            if let Some(text) = choice
                .delta
                .reasoning_content
                .filter(|text| !text.is_empty())
            {
                sink.push(ProviderEvent::ThinkingDelta { text });
            }
            if let Some(text) = choice.delta.content.filter(|text| !text.is_empty()) {
                sink.push(ProviderEvent::TextDelta { text });
            }
            for fragment in choice.delta.tool_calls.into_iter().flatten() {
                self.calls.entry(fragment.index).or_default().add(fragment);
            }
            if let Some(reason) = choice.finish_reason {
                self.stop_reason = Some(stop_reason(&reason));
            }
        }
        if let Some(wire) = chunk.usage {
            let mut usage = wire.usage();
            usage.cost = self
                .model
                .as_ref()
                .and_then(|model| cost::calculate(model, &usage));
            sink.push(ProviderEvent::Usage(usage));
        }
        Ok(false)
    }

    /// The connection closed without `[DONE]`. Some servers do that after the finish reason;
    /// with no finish reason either, the response was cut short.
    fn end_of_stream(&mut self, sink: &EventSink) -> Result<(), ProviderError> {
        let Some(stop_reason) = self.stop_reason else {
            return Err(ProviderError::new(
                ProviderErrorKind::Network,
                "the stream ended before the response completed",
            ));
        };
        self.complete(stop_reason, sink);
        Ok(())
    }

    /// Emits the assembled tool calls, then `Done`.
    fn complete(&mut self, stop_reason: StopReason, sink: &EventSink) {
        let had_calls = !self.calls.is_empty();
        for (index, call) in std::mem::take(&mut self.calls) {
            sink.push(ProviderEvent::ToolCall(call.into_call(index)));
        }
        // Some servers (Ollama) finish a tool-calling response with `stop`.
        let stop_reason = if had_calls && stop_reason == StopReason::Stop {
            StopReason::ToolUse
        } else {
            stop_reason
        };
        sink.push(ProviderEvent::Done { stop_reason });
    }
}

fn stop_reason(finish_reason: &str) -> StopReason {
    match finish_reason {
        "length" => StopReason::Length,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        _ => StopReason::Stop,
    }
}

/// The response itself when it succeeded, else the error its status and body stand for.
async fn checked(response: reqwest::Response) -> Result<reqwest::Response, ProviderError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok())
        .map(Duration::from_secs);
    let text = response.text().await.unwrap_or_default();
    Err(http_error(status.as_u16(), &text, retry_after))
}

/// A request that failed on the way. One that timed out once connected got nothing for the
/// stall timeout, which reqwest's own message does not say.
fn network_error(error: &reqwest::Error) -> ProviderError {
    let message = if error.is_timeout() && !error.is_connect() {
        format!("{error}: the stream stalled, sending nothing for too long")
    } else {
        error.to_string()
    };
    ProviderError::new(ProviderErrorKind::Network, message)
}

fn http_error(status: u16, body: &str, retry_after: Option<Duration>) -> ProviderError {
    let message = serde_json::from_str::<Chunk>(body)
        .ok()
        .and_then(|chunk| chunk.error)
        .and_then(|error| error.message)
        .unwrap_or_else(|| body.chars().take(ERROR_BODY_LIMIT).collect());
    let message = format!("HTTP {status}: {message}");
    let overflow = {
        let lower = message.to_lowercase();
        [
            "context_length_exceeded",
            "context length",
            "context window",
            "too many tokens",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
    };
    let error = match status {
        401 | 403 => ProviderError::new(ProviderErrorKind::Auth, message),
        429 => ProviderError::new(ProviderErrorKind::RateLimit, message),
        503 | 529 => ProviderError::new(ProviderErrorKind::Overloaded, message),
        400 | 413 | 422 if overflow => {
            ProviderError::new(ProviderErrorKind::ContextOverflow, message)
        }
        408 | 500 | 502 | 504 => {
            let mut error = ProviderError::new(ProviderErrorKind::Other, message);
            error.retryable = true;
            error
        }
        _ => ProviderError::new(ProviderErrorKind::InvalidRequest, message),
    };
    match retry_after {
        Some(delay) => error.with_retry_after(delay),
        None => error,
    }
}
