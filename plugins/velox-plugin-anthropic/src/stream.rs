//! Decoding the Messages API's event stream into provider events.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Value, json};
use velox_sdk::{
    EventSink, Model, ProviderError, ProviderErrorKind, ProviderEvent, StopReason, ToolCall, Usage,
    cost,
};

use crate::access::ToolNameMapping;
use crate::error::{WireError, stream_error};
use crate::thinking::ThinkingData;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    MessageStart {
        message: StartedMessage,
    },
    ContentBlockStart {
        index: usize,
        content_block: BlockStart,
    },
    ContentBlockDelta {
        index: usize,
        delta: Delta,
    },
    ContentBlockStop {
        index: usize,
    },
    MessageDelta {
        delta: MessageDelta,
        #[serde(default)]
        usage: WireUsage,
    },
    MessageStop,
    Ping,
    Error {
        error: WireError,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize)]
struct StartedMessage {
    #[serde(default)]
    usage: WireUsage,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum BlockStart {
    Text {
        #[serde(default)]
        text: String,
    },
    Thinking,
    RedactedThinking {
        data: String,
    },
    ToolUse {
        id: String,
        name: String,
    },
    /// Anything else, such as a server tool's block, which velox never asks for.
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Delta {
    #[serde(rename = "text_delta")]
    Text { text: String },
    #[serde(rename = "thinking_delta")]
    Thinking { thinking: String },
    #[serde(rename = "signature_delta")]
    Signature { signature: String },
    #[serde(rename = "input_json_delta")]
    InputJson { partial_json: String },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct MessageDelta {
    stop_reason: Option<String>,
}

/// The token counts of a `message_start` or `message_delta`. A `message_delta` repeats the
/// counts that changed, and only those.
#[derive(Debug, Default, Deserialize)]
struct WireUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_creation: Option<CacheCreation>,
}

#[derive(Debug, Deserialize)]
struct CacheCreation {
    #[serde(default)]
    ephemeral_5m_input_tokens: u64,
    #[serde(default)]
    ephemeral_1h_input_tokens: u64,
}

impl WireUsage {
    /// Overwrites the counts of `usage` that this reports.
    fn apply_to(&self, usage: &mut Usage) {
        if let Some(input) = self.input_tokens {
            usage.input = input;
        }
        if let Some(output) = self.output_tokens {
            usage.output = output;
        }
        if let Some(read) = self.cache_read_input_tokens {
            usage.cache_read = read;
        }
        match (&self.cache_creation, self.cache_creation_input_tokens) {
            (Some(split), _) => {
                usage.cache_write = split.ephemeral_5m_input_tokens;
                usage.cache_write_1h = Some(split.ephemeral_1h_input_tokens);
            }
            (None, Some(written)) => usage.cache_write = written,
            (None, None) => {}
        }
    }
}

/// A content block being streamed, by its index in the message.
enum Block {
    Text,
    Thinking {
        signature: String,
    },
    ToolUse {
        id: String,
        name: String,
        json: String,
    },
    Ignored,
}

/// Turns the events of one response into provider events. A response that completes ends with
/// one `Done`; one that fails ends in an error instead.
pub(crate) struct Decoder<'a> {
    /// The model, for the cost of the usage it reports.
    model: Option<&'a Model>,
    blocks: HashMap<usize, Block>,
    usage: Usage,
    stop_reason: Option<StopReason>,
    /// The name of the tool a call is for, from the name the API gave it.
    declared_tool_name: ToolNameMapping<'a>,
}

impl<'a> Decoder<'a> {
    pub(crate) fn new(model: Option<&'a Model>, declared_tool_name: ToolNameMapping<'a>) -> Self {
        Self {
            declared_tool_name,
            model,
            blocks: HashMap::new(),
            usage: Usage::default(),
            stop_reason: None,
        }
    }

    /// Handles one SSE payload; `Ok(true)` once the response is complete.
    pub(crate) fn handle(&mut self, data: &str, sink: &EventSink) -> Result<bool, ProviderError> {
        let event: Event = serde_json::from_str(data).map_err(|error| {
            ProviderError::new(
                ProviderErrorKind::Other,
                format!("malformed stream event: {error}"),
            )
        })?;
        match event {
            Event::MessageStart { message } => self.report_usage(&message.usage, sink),
            Event::ContentBlockStart {
                index,
                content_block,
            } => self.start_block(index, content_block, sink),
            Event::ContentBlockDelta { index, delta } => self.delta(index, delta, sink),
            Event::ContentBlockStop { index } => self.stop_block(index, sink),
            Event::MessageDelta { delta, usage } => {
                self.report_usage(&usage, sink);
                if let Some(reason) = delta.stop_reason {
                    self.stop_reason = Some(stop_reason(&reason)?);
                }
            }
            Event::MessageStop => {
                let stop_reason = self.stop_reason.unwrap_or(StopReason::Stop);
                sink.push(ProviderEvent::Done { stop_reason });
                return Ok(true);
            }
            Event::Error { error } => return Err(stream_error(&error)),
            Event::Ping | Event::Unknown => {}
        }
        Ok(false)
    }

    /// The connection closed before `message_stop`: the response was cut short.
    pub(crate) fn end_of_stream() -> ProviderError {
        ProviderError::new(
            ProviderErrorKind::Network,
            "the stream ended before the response completed",
        )
    }

    fn report_usage(&mut self, wire: &WireUsage, sink: &EventSink) {
        wire.apply_to(&mut self.usage);
        self.usage.cost = self
            .model
            .and_then(|model| cost::calculate(model, &self.usage));
        sink.push(ProviderEvent::Usage(self.usage));
    }

    fn start_block(&mut self, index: usize, start: BlockStart, sink: &EventSink) {
        let block = match start {
            BlockStart::Text { text } => {
                if !text.is_empty() {
                    sink.push(ProviderEvent::TextDelta { text });
                }
                Block::Text
            }
            BlockStart::Thinking => Block::Thinking {
                signature: String::new(),
            },
            BlockStart::RedactedThinking { data } => {
                sink.push(ProviderEvent::ThinkingEnd {
                    provider_data: Some(ThinkingData::Redacted { data }.to_value()),
                });
                Block::Ignored
            }
            BlockStart::ToolUse { id, name } => Block::ToolUse {
                id,
                name: (self.declared_tool_name)(&name),
                json: String::new(),
            },
            BlockStart::Other => Block::Ignored,
        };
        self.blocks.insert(index, block);
    }

    fn delta(&mut self, index: usize, delta: Delta, sink: &EventSink) {
        let block = self.blocks.get_mut(&index);
        match (block, delta) {
            (Some(Block::Text), Delta::Text { text }) => {
                sink.push(ProviderEvent::TextDelta { text });
            }
            (Some(Block::Thinking { .. }), Delta::Thinking { thinking }) => {
                sink.push(ProviderEvent::ThinkingDelta { text: thinking });
            }
            (Some(Block::Thinking { signature }), Delta::Signature { signature: more }) => {
                signature.push_str(&more);
            }
            (Some(Block::ToolUse { json, .. }), Delta::InputJson { partial_json }) => {
                json.push_str(&partial_json);
            }
            // A delta the block it targets does not take, or a block that is ignored.
            _ => {}
        }
    }

    fn stop_block(&mut self, index: usize, sink: &EventSink) {
        match self.blocks.remove(&index) {
            Some(Block::Thinking { signature }) => {
                let provider_data = (!signature.is_empty())
                    .then(|| ThinkingData::Signature { signature }.to_value());
                sink.push(ProviderEvent::ThinkingEnd { provider_data });
            }
            Some(Block::ToolUse { id, name, json }) => {
                sink.push(ProviderEvent::ToolCall(ToolCall {
                    id,
                    name,
                    args: parse_arguments(&json),
                }));
            }
            Some(Block::Text | Block::Ignored) | None => {}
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

/// What the API's `stop_reason` means for the Core.
fn stop_reason(reason: &str) -> Result<StopReason, ProviderError> {
    match reason {
        "tool_use" => Ok(StopReason::ToolUse),
        "max_tokens" | "model_context_window_exceeded" => Ok(StopReason::Length),
        // The refusal is the whole answer, and it says nothing, so make it visible.
        "refusal" => Err(ProviderError::new(
            ProviderErrorKind::Other,
            "the model declined to answer (stop reason `refusal`)",
        )),
        _ => Ok(StopReason::Stop),
    }
}
