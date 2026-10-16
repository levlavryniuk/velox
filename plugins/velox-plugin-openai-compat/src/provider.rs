//! The Chat Completions provider: request building, SSE decoding, error classification.

use std::future::Future;
use std::time::Duration;

use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use velox_sdk::{
    AssistantBlock, EventSink, Message, Model, Provider, ProviderCx, ProviderError,
    ProviderErrorKind, ProviderEvent, Request, StopReason, Usage,
};

use crate::config::ProviderConfig;
use crate::sse::SseParser;

/// How much of an error body is kept in an error message.
const ERROR_BODY_LIMIT: usize = 500;

pub(crate) struct OpenAiCompat {
    id: String,
    url: String,
    models: Vec<Model>,
    client: reqwest::Client,
}

impl OpenAiCompat {
    pub(crate) fn new(config: &ProviderConfig) -> Self {
        Self {
            id: config.id.clone(),
            url: format!("{}/chat/completions", config.base_url.trim_end_matches('/')),
            models: config.models(),
            // Building only fails when the TLS backend cannot initialise; the default client
            // then fails the same way on the first request, with a proper `ProviderError`.
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
        }
    }

    async fn request(&self, request: &Request, sink: &EventSink) -> Result<(), ProviderError> {
        let response = self
            .client
            .post(&self.url)
            .json(&body(request))
            .send()
            .await
            .map_err(|error| network_error(&error))?;
        let status = response.status();
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse().ok())
                .map(Duration::from_secs);
            let text = response.text().await.unwrap_or_default();
            return Err(http_error(status.as_u16(), &text, retry_after));
        }

        let mut decoder = Decoder::default();
        let mut parser = SseParser::default();
        let mut bytes = response.bytes_stream();
        while let Some(chunk) = bytes.next().await {
            let chunk = chunk.map_err(|error| network_error(&error))?;
            for data in parser.push(&chunk) {
                if decoder.handle(&data, sink)? {
                    return Ok(());
                }
            }
        }
        for data in parser.finish() {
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

    fn models(
        &self,
        _cx: &ProviderCx,
    ) -> impl Future<Output = Result<Vec<Model>, ProviderError>> + Send {
        std::future::ready(Ok(self.models.clone()))
    }

    async fn stream(
        &self,
        request: Request,
        cx: &ProviderCx,
        sink: EventSink,
    ) -> Result<(), ProviderError> {
        tokio::select! {
            () = cx.cancel().cancelled() => {
                Err(ProviderError::new(ProviderErrorKind::Cancelled, "cancelled"))
            }
            result = self.request(&request, &sink) => result,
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
    for message in &request.messages {
        messages.push(match message {
            Message::User { text } => json!({ "role": "user", "content": text }),
            Message::Assistant(assistant) => {
                let text: String = assistant
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        AssistantBlock::Text { text } => Some(text.as_str()),
                        AssistantBlock::Thinking { .. } => None,
                    })
                    .collect();
                json!({ "role": "assistant", "content": text })
            }
        });
    }
    let mut body = json!({
        "model": request.model,
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if let (Some(max_output), Some(object)) = (request.max_output, body.as_object_mut()) {
        object.insert("max_tokens".to_owned(), json!(max_output));
    }
    body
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
}

#[derive(Deserialize)]
struct WireUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
}

#[derive(Deserialize)]
struct WireError {
    message: Option<String>,
}

/// Turns decoded SSE payloads into provider events, ending with exactly one `Done`.
#[derive(Default)]
struct Decoder {
    stop_reason: Option<StopReason>,
}

impl Decoder {
    /// Handles one SSE payload; `Ok(true)` once the stream is complete.
    fn handle(&mut self, data: &str, sink: &EventSink) -> Result<bool, ProviderError> {
        if data.trim() == "[DONE]" {
            sink.push(ProviderEvent::Done {
                stop_reason: self.stop_reason.unwrap_or(StopReason::Stop),
            });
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
            if let Some(reason) = choice.finish_reason {
                self.stop_reason = Some(stop_reason(&reason));
            }
        }
        if let Some(usage) = chunk.usage {
            sink.push(ProviderEvent::Usage(Usage {
                input: usage.prompt_tokens,
                output: usage.completion_tokens,
            }));
        }
        Ok(false)
    }

    /// The connection closed without `[DONE]`. Some servers do that after the finish reason;
    /// with no finish reason either, the response was cut short.
    fn end_of_stream(&self, sink: &EventSink) -> Result<(), ProviderError> {
        let Some(stop_reason) = self.stop_reason else {
            return Err(ProviderError::new(
                ProviderErrorKind::Network,
                "the stream ended before the response completed",
            ));
        };
        sink.push(ProviderEvent::Done { stop_reason });
        Ok(())
    }
}

fn stop_reason(finish_reason: &str) -> StopReason {
    match finish_reason {
        "length" => StopReason::Length,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        _ => StopReason::Stop,
    }
}

fn network_error(error: &reqwest::Error) -> ProviderError {
    ProviderError::new(ProviderErrorKind::Network, error.to_string())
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
