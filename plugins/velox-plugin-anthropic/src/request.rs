//! The Messages API request body.

use serde_json::{Map, Value, json};
use velox_sdk::{
    AssistantBlock, AssistantMessage, ContentBlock, Message, Origin, Request, ToolCall,
    ToolDeclaration, ToolResult, replay,
};

use crate::access::ToolNameMapping;
use crate::catalog::Entry;
use crate::config::CacheRetention;
use crate::thinking::ThinkingData;

/// `max_tokens` when the request names none and the model's own maximum is unknown.
const FALLBACK_MAX_TOKENS: u32 = 8192;
/// The most output a request asks for when it names no limit. Output is only billed once
/// produced, but the API also reserves rate limit for the whole of `max_tokens`.
const DEFAULT_MAX_TOKENS_CAP: u32 = 32_000;
/// The longest tool-call id the API accepts.
const MAX_ID_LENGTH: usize = 64;

/// What a request to `origin`'s model needs beyond the Core's [`Request`].
pub(crate) struct Settings<'a> {
    /// The provider and model the request goes to.
    pub(crate) origin: &'a Origin,
    /// What the models API said about the model, when it listed it.
    pub(crate) entry: Option<&'a Entry>,
    /// Whether and how long to cache the prompt.
    pub(crate) cache: CacheRetention,
    /// The name the API is given for a tool, from the name velox knows it by.
    pub(crate) tool_name: ToolNameMapping<'a>,
}

/// The body of `POST /v1/messages` for `request`, which asks for a stream.
pub(crate) fn body(request: &Request, settings: &Settings<'_>) -> Value {
    let max_tokens = max_tokens(request, settings.entry);
    let history = replay::transform(&request.messages, settings.origin, normalize_id);
    let mut body = Map::from_iter([
        ("model".to_owned(), json!(request.model)),
        ("max_tokens".to_owned(), json!(max_tokens)),
        ("stream".to_owned(), json!(true)),
        (
            "messages".to_owned(),
            Value::Array(wire_messages(&history, settings.tool_name)),
        ),
    ]);
    if !request.system.is_empty() {
        body.insert("system".to_owned(), json!(request.system));
    }
    if !request.tools.is_empty() {
        body.insert(
            "tools".to_owned(),
            wire_tools(&request.tools, settings.tool_name),
        );
    }
    if let Some(cache_control) = settings.cache.cache_control() {
        body.insert("cache_control".to_owned(), cache_control);
    }
    if let Some(entry) = settings.entry {
        let params = entry.thinking.params(request.thinking, max_tokens);
        if let Some(thinking) = params.thinking {
            body.insert("thinking".to_owned(), thinking);
        }
        if let Some(effort) = params.effort {
            body.insert("output_config".to_owned(), json!({ "effort": effort }));
        }
    }
    Value::Object(body)
}

fn max_tokens(request: &Request, entry: Option<&Entry>) -> u32 {
    request.max_output.unwrap_or_else(|| {
        entry.map_or(FALLBACK_MAX_TOKENS, |entry| {
            entry.model.max_output.min(DEFAULT_MAX_TOKENS_CAP)
        })
    })
}

/// A tool-call id the API accepts: `[a-zA-Z0-9_-]{1,64}`. Ids it produced itself pass through.
/// Two ids that differ only after their 64th character come out the same.
fn normalize_id(id: &str) -> String {
    let id: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(MAX_ID_LENGTH)
        .collect();
    if id.is_empty() { "call".to_owned() } else { id }
}

fn wire_tools(tools: &[ToolDeclaration], tool_name: ToolNameMapping<'_>) -> Value {
    tools
        .iter()
        .map(|tool| {
            json!({
                "name": tool_name(&tool.name),
                "description": tool.description,
                "input_schema": tool.parameters,
            })
        })
        .collect()
}

/// A wire message under construction: the API wants one `user` message holding every result of
/// a turn's tool calls, where the Core keeps one message per result.
struct WireMessage {
    role: &'static str,
    content: Vec<Value>,
}

fn wire_messages(messages: &[Message], tool_name: ToolNameMapping<'_>) -> Vec<Value> {
    let mut wire: Vec<WireMessage> = Vec::new();
    for message in messages {
        let (role, blocks) = match message {
            Message::User { content } => (
                "user",
                content
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } => text_block(text),
                        ContentBlock::Image(_) => Some(wire_block(block)),
                    })
                    .collect(),
            ),
            Message::AgentNotice { plugin, text } => (
                "user",
                vec![json!({
                    "type": "text",
                    "text": replay::agent_notice_text(plugin, text),
                })],
            ),
            Message::Assistant(assistant) => ("assistant", wire_assistant(assistant, tool_name)),
            Message::ToolResult { call_id, result } => (
                "user",
                vec![json!({
                    "type": "tool_result",
                    "tool_use_id": call_id,
                    "content": tool_content(result),
                    "is_error": result.is_error,
                })],
            ),
        };
        if blocks.is_empty() {
            continue;
        }
        match wire.last_mut() {
            Some(last) if last.role == role => last.content.extend(blocks),
            _ => wire.push(WireMessage {
                role,
                content: blocks,
            }),
        }
    }
    wire.into_iter().map(wire_message).collect()
}

fn wire_message(message: WireMessage) -> Value {
    let mut content = message.content;
    // The API wants a user message to open with its tool results.
    content.sort_by_key(|block| block["type"] != "tool_result");
    json!({ "role": message.role, "content": content })
}

/// The contents of a tool result. Anthropic accepts a bare string for text-only output, which
/// preserves existing request bodies; an image needs its structured content blocks.
fn tool_content(result: &ToolResult) -> Value {
    let blocks: Vec<Value> = result.content.iter().map(wire_block).collect();
    match blocks.as_slice() {
        [text] if text["type"] == "text" => text["text"].clone(),
        _ => Value::Array(blocks),
    }
}

/// A text or image block, as user messages and tool results both carry them.
fn wire_block(block: &ContentBlock) -> Value {
    match block {
        ContentBlock::Text { text } => json!({ "type": "text", "text": text }),
        ContentBlock::Image(image) => json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": image.media_type(),
                "data": image.base64(),
            },
        }),
    }
}

/// A text block, or none for empty text, which the API rejects.
fn text_block(text: &str) -> Option<Value> {
    (!text.is_empty()).then(|| json!({ "type": "text", "text": text }))
}

fn wire_assistant(assistant: &AssistantMessage, tool_name: ToolNameMapping<'_>) -> Vec<Value> {
    assistant
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantBlock::Text { text } => text_block(text),
            AssistantBlock::Thinking {
                text,
                provider_data,
            } => wire_thinking(text, provider_data.as_ref()),
            AssistantBlock::ToolCall(call) => Some(wire_call(call, tool_name)),
        })
        .collect()
}

fn wire_thinking(text: &str, provider_data: Option<&Value>) -> Option<Value> {
    match provider_data.and_then(ThinkingData::from_value) {
        Some(ThinkingData::Signature { signature }) => {
            Some(json!({ "type": "thinking", "thinking": text, "signature": signature }))
        }
        Some(ThinkingData::Redacted { data }) => {
            Some(json!({ "type": "redacted_thinking", "data": data }))
        }
        // Not something the API vouches for, so it can only be said as text.
        None => text_block(text),
    }
}

fn wire_call(call: &ToolCall, tool_name: ToolNameMapping<'_>) -> Value {
    // The API wants an object. Arguments the model sent that were not valid JSON arrive as a
    // string and cannot be sent back as they were.
    let input = if call.args.is_object() {
        call.args.clone()
    } else {
        json!({})
    };
    json!({ "type": "tool_use", "id": call.id, "name": tool_name(&call.name), "input": input })
}

#[cfg(test)]
mod tests {
    use super::normalize_id;

    #[test]
    fn ids_the_api_accepts_are_left_alone() {
        assert_eq!(normalize_id("toolu_01A-b_9"), "toolu_01A-b_9");
    }

    #[test]
    fn other_characters_become_underscores_and_the_id_is_cut_to_length() {
        assert_eq!(normalize_id("call|abc.def"), "call_abc_def");
        assert_eq!(normalize_id(&"x".repeat(450)).len(), 64);
    }

    #[test]
    fn an_empty_id_still_names_the_call() {
        assert_eq!(normalize_id(""), "call");
    }
}
