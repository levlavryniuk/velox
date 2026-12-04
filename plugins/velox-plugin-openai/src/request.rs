//! The Responses API request body.

use serde_json::{Map, Value, json};
use velox_sdk::{
    AssistantBlock, AssistantMessage, ContentBlock, Message, Model, Origin, Request, ThinkingLevel,
    ToolCall, ToolDeclaration, ToolResult, replay,
};

use crate::credential::Access;

/// The longest tool-call id the API accepts.
const MAX_ID_LENGTH: usize = 64;

/// The body of `POST /responses` for `request`, which asks for a stream.
///
/// Both backends get the same body, with two differences. The Codex backend refuses an output
/// limit, so only the API is sent one. And history is never stored on the server (`store`
/// is off): the Codex backend requires that, and it makes both behave alike. What the server
/// would have remembered of the model's reasoning comes back encrypted with the answer and is
/// replayed from the session instead.
///
/// `model` is what the catalog knows about the requested model, if anything.
pub(crate) fn body(
    request: &Request,
    origin: &Origin,
    model: Option<&Model>,
    access: &Access,
) -> Value {
    let history = replay::transform(&request.messages, origin, normalize_id);
    let mut body = Map::from_iter([
        ("model".to_owned(), json!(request.model)),
        ("store".to_owned(), json!(false)),
        ("stream".to_owned(), json!(true)),
        ("instructions".to_owned(), json!(request.system)),
        ("input".to_owned(), Value::Array(wire_input(&history))),
        ("include".to_owned(), json!(["reasoning.encrypted_content"])),
    ]);
    if !request.tools.is_empty() {
        body.insert("tools".to_owned(), wire_tools(&request.tools));
        body.insert("tool_choice".to_owned(), json!("auto"));
        body.insert("parallel_tool_calls".to_owned(), json!(true));
    }
    if let Some(reasoning) = reasoning(request.thinking, model) {
        body.insert("reasoning".to_owned(), reasoning);
    }
    if let (Access::ApiKey(_), Some(limit)) = (access, request.max_output) {
        body.insert("max_output_tokens".to_owned(), json!(limit));
    }
    Value::Object(body)
}

/// The `reasoning` field for `level`, or none when the model does not reason.
///
/// A model's levels are exactly the efforts it accepts, and the Core has already clamped `level`
/// to them, so the level goes through as it is.
fn reasoning(level: ThinkingLevel, model: Option<&Model>) -> Option<Value> {
    if model.is_some_and(|model| model.thinking_levels.is_empty()) {
        return None;
    }
    Some(match level {
        ThinkingLevel::Off => json!({ "effort": "none" }),
        ThinkingLevel::Minimal => reasoning_effort("minimal"),
        ThinkingLevel::Low => reasoning_effort("low"),
        ThinkingLevel::Medium => reasoning_effort("medium"),
        ThinkingLevel::High => reasoning_effort("high"),
        ThinkingLevel::Xhigh => reasoning_effort("xhigh"),
    })
}

/// An effort, with the summary of the reasoning that velox shows as the model's thinking.
fn reasoning_effort(effort: &str) -> Value {
    json!({ "effort": effort, "summary": "auto" })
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

fn wire_tools(tools: &[ToolDeclaration]) -> Value {
    tools
        .iter()
        .map(|tool| {
            json!({
                "type": "function",
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.parameters,
                "strict": false,
            })
        })
        .collect()
}

fn wire_input(messages: &[Message]) -> Vec<Value> {
    messages
        .iter()
        .flat_map(|message| match message {
            Message::User { content } => vec![json!({
                "role": "user",
                "content": content.iter().map(wire_block).collect::<Vec<_>>(),
            })],
            Message::AgentNotice { plugin, text } => vec![json!({
                "role": "user",
                "content": [{
                    "type": "input_text",
                    "text": replay::agent_notice_text(plugin, text),
                }],
            })],
            Message::Assistant(assistant) => wire_assistant(assistant),
            Message::ToolResult { call_id, result } => vec![json!({
                "type": "function_call_output",
                "call_id": call_id,
                "output": tool_output(result),
            })],
        })
        .collect()
}

fn tool_output(result: &ToolResult) -> Value {
    let blocks: Vec<Value> = result.content.iter().map(wire_block).collect();
    match blocks.as_slice() {
        [text] if text["type"] == "input_text" => text["text"].clone(),
        _ => Value::Array(blocks),
    }
}

/// A text or image block, as user messages and tool results both carry them.
fn wire_block(block: &ContentBlock) -> Value {
    match block {
        ContentBlock::Text { text } => json!({ "type": "input_text", "text": text }),
        ContentBlock::Image(image) => json!({
            "type": "input_image",
            "image_url": format!("data:{};base64,{}", image.media_type(), image.base64()),
        }),
    }
}

/// The items of one assistant message.
///
/// Items are sent without the ids the server gave them: with nothing stored there is nothing
/// for an id to refer to, and a call is matched to its result by `call_id` alone. A reasoning
/// item that nothing follows is left out, since the API refuses reasoning that did not lead to
/// anything.
fn wire_assistant(assistant: &AssistantMessage) -> Vec<Value> {
    let mut items = Vec::new();
    let mut reasoning = Vec::new();
    for block in &assistant.content {
        let item = match block {
            AssistantBlock::Thinking { provider_data, .. } => {
                reasoning.extend(provider_data.as_ref().and_then(wire_reasoning));
                continue;
            }
            AssistantBlock::Text { text } if text.is_empty() => continue,
            AssistantBlock::Text { text } => json!({
                "type": "message",
                "role": "assistant",
                "content": [{ "type": "output_text", "text": text }],
            }),
            AssistantBlock::ToolCall(call) => wire_call(call),
        };
        items.append(&mut reasoning);
        items.push(item);
    }
    items
}

/// The reasoning item the server sent, which is what `provider_data` holds, without its id.
fn wire_reasoning(provider_data: &Value) -> Option<Value> {
    let mut item = provider_data.as_object()?.clone();
    if item.get("type") != Some(&json!("reasoning")) {
        return None;
    }
    item.remove("id");
    Some(Value::Object(item))
}

fn wire_call(call: &ToolCall) -> Value {
    // Arguments the model sent that were not valid JSON arrive as a string: send the text back.
    let arguments = call
        .args
        .as_str()
        .map_or_else(|| call.args.to_string(), str::to_owned);
    json!({
        "type": "function_call",
        "call_id": call.id,
        "name": call.name,
        "arguments": arguments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_the_api_accepts_are_left_alone() {
        assert_eq!(normalize_id("call_01A-b_9"), "call_01A-b_9");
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
