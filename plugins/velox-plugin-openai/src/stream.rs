//! Decoding the Responses API's event stream into provider events.

use serde::Deserialize;
use serde_json::{Value, json};
use velox_sdk::{
    EventSink, Model, ProviderError, ProviderErrorKind, ProviderEvent, StopReason, ToolCall, Usage,
    cost,
};

use crate::error::{WireError, stream_error};

/// The events that matter; every other kind of event is skipped.
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum Event {
    #[serde(
        rename = "response.output_text.delta",
        alias = "response.refusal.delta"
    )]
    Text { delta: String },
    #[serde(rename = "response.reasoning_summary_text.delta")]
    SummaryText { delta: String },
    #[serde(rename = "response.reasoning_summary_part.added")]
    SummaryPartAdded,
    #[serde(rename = "response.output_item.done")]
    ItemDone { item: Item },
    #[serde(rename = "response.completed", alias = "response.done")]
    Completed { response: Finished },
    #[serde(rename = "response.incomplete")]
    Incomplete { response: Finished },
    #[serde(rename = "response.failed")]
    Failed { response: Failed },
    #[serde(rename = "error")]
    Error(WireError),
    #[serde(other)]
    Other,
}

/// An output item the model has finished.
#[derive(Debug)]
enum Item {
    /// Reasoning, whole as the server sent it: what a later request must send back.
    Reasoning(Value),
    FunctionCall {
        call_id: String,
        name: String,
        arguments: String,
    },
    /// A message, whose text was streamed as it came, or an item velox never asks for.
    Other,
}

impl<'de> Deserialize<'de> for Item {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct FunctionCall {
            call_id: String,
            name: String,
            #[serde(default)]
            arguments: String,
        }
        let item = Value::deserialize(deserializer)?;
        match item.get("type").and_then(Value::as_str) {
            Some("reasoning") => Ok(Self::Reasoning(item)),
            Some("function_call") => {
                let call: FunctionCall =
                    serde_json::from_value(item).map_err(serde::de::Error::custom)?;
                Ok(Self::FunctionCall {
                    call_id: call.call_id,
                    name: call.name,
                    arguments: call.arguments,
                })
            }
            _ => Ok(Self::Other),
        }
    }
}

/// The `response` of an event that ends the stream without an error.
#[derive(Debug, Default, Deserialize)]
struct Finished {
    usage: Option<WireUsage>,
    incomplete_details: Option<IncompleteDetails>,
}

#[derive(Debug, Deserialize)]
struct IncompleteDetails {
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Failed {
    error: Option<WireError>,
}

#[derive(Debug, Deserialize)]
struct WireUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    input_tokens_details: Option<InputDetails>,
    output_tokens_details: Option<OutputDetails>,
}

#[derive(Debug, Deserialize)]
struct InputDetails {
    #[serde(default)]
    cached_tokens: u64,
}

#[derive(Debug, Deserialize)]
struct OutputDetails {
    reasoning_tokens: Option<u64>,
}

impl WireUsage {
    /// The counts in velox's terms: the API counts cached tokens as part of the input, velox
    /// counts them apart.
    fn usage(&self) -> Usage {
        let cached = self
            .input_tokens_details
            .as_ref()
            .map_or(0, |details| details.cached_tokens);
        Usage {
            input: self.input_tokens.saturating_sub(cached),
            output: self.output_tokens,
            cache_read: cached,
            reasoning: self
                .output_tokens_details
                .as_ref()
                .and_then(|details| details.reasoning_tokens),
            ..Usage::default()
        }
    }
}

/// Turns the events of one response into provider events. A response that completes ends with
/// one `Done`; one that fails ends in an error instead.
pub(crate) struct Decoder<'a> {
    /// The model, for the cost of the usage it reports.
    model: Option<&'a Model>,
    /// Whether the reasoning being streamed has shown a summary part already.
    summary_started: bool,
    /// Whether the model called a tool, which is why it stopped.
    called_tool: bool,
}

impl<'a> Decoder<'a> {
    pub(crate) fn new(model: Option<&'a Model>) -> Self {
        Self {
            model,
            summary_started: false,
            called_tool: false,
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
            Event::Text { delta } => sink.push(ProviderEvent::TextDelta { text: delta }),
            Event::SummaryText { delta } => {
                self.summary_started = true;
                sink.push(ProviderEvent::ThinkingDelta { text: delta });
            }
            Event::SummaryPartAdded => {
                // Parts of one summary are paragraphs of one block of thinking.
                if self.summary_started {
                    sink.push(ProviderEvent::ThinkingDelta {
                        text: "\n\n".to_owned(),
                    });
                }
            }
            Event::ItemDone { item } => self.finish_item(item, sink),
            Event::Completed { response } => {
                self.finish(&response, StopReason::Stop, sink);
                return Ok(true);
            }
            Event::Incomplete { response } => {
                let reason = response
                    .incomplete_details
                    .as_ref()
                    .and_then(|details| details.reason.as_deref());
                if reason == Some("content_filter") {
                    return Err(ProviderError::new(
                        ProviderErrorKind::Other,
                        "the response was cut off by the content filter",
                    ));
                }
                self.finish(&response, StopReason::Length, sink);
                return Ok(true);
            }
            Event::Failed { response } => {
                return Err(response.error.as_ref().map_or_else(
                    || ProviderError::new(ProviderErrorKind::Other, "the response failed"),
                    stream_error,
                ));
            }
            Event::Error(wire) => return Err(stream_error(&wire)),
            Event::Other => {}
        }
        Ok(false)
    }

    /// The connection closed before the response completed: it was cut short.
    pub(crate) fn end_of_stream() -> ProviderError {
        ProviderError::new(
            ProviderErrorKind::Network,
            "the stream ended before the response completed",
        )
    }

    fn finish_item(&mut self, item: Item, sink: &EventSink) {
        match item {
            Item::Reasoning(item) => {
                self.summary_started = false;
                sink.push(ProviderEvent::ThinkingEnd {
                    provider_data: Some(item),
                });
            }
            Item::FunctionCall {
                call_id,
                name,
                arguments,
            } => {
                self.called_tool = true;
                sink.push(ProviderEvent::ToolCall(ToolCall {
                    id: call_id,
                    name,
                    args: parse_arguments(&arguments),
                }));
            }
            Item::Other => {}
        }
    }

    /// Reports the usage and ends the stream. `stop_reason` is why the model stopped unless it
    /// called a tool.
    fn finish(&self, response: &Finished, stop_reason: StopReason, sink: &EventSink) {
        if let Some(wire) = &response.usage {
            let mut usage = wire.usage();
            usage.cost = self.model.and_then(|model| cost::calculate(model, &usage));
            sink.push(ProviderEvent::Usage(usage));
        }
        let stop_reason = if stop_reason == StopReason::Stop && self.called_tool {
            StopReason::ToolUse
        } else {
            stop_reason
        };
        sink.push(ProviderEvent::Done { stop_reason });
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
