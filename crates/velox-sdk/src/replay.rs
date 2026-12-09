//! Preparing the session's history for a provider whose model did not write all of it.
//!
//! The Core keeps history exactly as each model produced it. Before building a request, a
//! provider runs it through [`transform`], so that what it sends is something its own model and
//! wire format accept.

use velox_protocol::{AssistantBlock, AssistantMessage, Message, Origin};

/// The longest tool-call id [`normalize_id`] answers.
const MAX_ID_LENGTH: usize = 64;

/// `id` as a tool-call id the Anthropic and `OpenAI` APIs both accept, `[a-zA-Z0-9_-]{1,64}`:
/// what a provider for either hands to [`transform`]. An id either API produced passes through.
/// Two ids that differ only after their 64th character come out the same.
#[must_use]
pub fn normalize_id(id: &str) -> String {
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

/// The text of the user-role message that carries an agent notice from `plugin` to a model:
/// the shared mapping, for a provider whose API has nothing better.
///
/// [`transform`] leaves a [`Message::AgentNotice`] as it is, so each provider decides how to send
/// it and the ones that use this mapping all say it the same way.
#[must_use]
pub fn agent_notice_text(plugin: &str, text: &str) -> String {
    format!("<agent-notice from=\"{plugin}\">{text}</agent-notice>")
}

/// `messages`, rewritten for a request to `target`.
///
/// - Tool-call ids, in calls and in the results that answer them, go through `normalize_id`. It
///   must give the same output for the same input, and leave ids this provider produced as they
///   are.
/// - Thinking written by `target` keeps its `provider_data`. Thinking from any other origin
///   becomes plain text, since another model's reasoning cannot be replayed as reasoning, and is
///   dropped when it has no text (a redacted block).
/// - Thinking from `target` that carries no `provider_data` is plain text too, because it is
///   missing what the provider needs to accept it as thinking.
/// - An assistant message left with no content, such as one from a request that failed before
///   the model said anything, is dropped.
#[must_use]
pub fn transform(
    messages: &[Message],
    target: &Origin,
    normalize_id: impl Fn(&str) -> String,
) -> Vec<Message> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::User { .. } | Message::AgentNotice { .. } => Some(message.clone()),
            Message::Assistant(assistant) => {
                replay_assistant(assistant, target, &normalize_id).map(Message::Assistant)
            }
            Message::ToolResult { call_id, result } => Some(Message::ToolResult {
                call_id: normalize_id(call_id),
                result: result.clone(),
            }),
        })
        .collect()
}

fn replay_assistant(
    assistant: &AssistantMessage,
    target: &Origin,
    normalize_id: &impl Fn(&str) -> String,
) -> Option<AssistantMessage> {
    let same_origin = assistant.origin == *target;
    let content: Vec<AssistantBlock> = assistant
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantBlock::Text { .. } => Some(block.clone()),
            AssistantBlock::Thinking {
                text,
                provider_data,
            } => replay_thinking(text, provider_data.as_ref(), same_origin),
            AssistantBlock::ToolCall(call) => {
                let mut call = call.clone();
                call.id = normalize_id(&call.id);
                Some(AssistantBlock::ToolCall(call))
            }
        })
        .collect();
    if content.is_empty() {
        return None;
    }
    Some(AssistantMessage {
        content,
        ..assistant.clone()
    })
}

fn replay_thinking(
    text: &str,
    provider_data: Option<&serde_json::Value>,
    same_origin: bool,
) -> Option<AssistantBlock> {
    if same_origin && provider_data.is_some() {
        return Some(AssistantBlock::Thinking {
            text: text.to_owned(),
            provider_data: provider_data.cloned(),
        });
    }
    (!text.is_empty()).then(|| AssistantBlock::Text {
        text: text.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use velox_protocol::{StopReason, ToolCall, ToolOutput, ToolResult};

    use super::*;

    fn origin(provider: &str, model: &str) -> Origin {
        Origin {
            provider: provider.to_owned(),
            model: model.to_owned(),
        }
    }

    fn target() -> Origin {
        origin("anthropic", "claude-a")
    }

    fn assistant(origin: Origin, content: Vec<AssistantBlock>) -> Message {
        Message::Assistant(AssistantMessage {
            content,
            origin,
            usage: None,
            stop_reason: StopReason::Stop,
        })
    }

    fn thinking(text: &str, data: Option<serde_json::Value>) -> AssistantBlock {
        AssistantBlock::Thinking {
            text: text.to_owned(),
            provider_data: data,
        }
    }

    fn text(text: &str) -> AssistantBlock {
        AssistantBlock::Text {
            text: text.to_owned(),
        }
    }

    fn call(id: &str) -> AssistantBlock {
        AssistantBlock::ToolCall(ToolCall {
            id: id.to_owned(),
            name: "read".to_owned(),
            args: json!({}),
        })
    }

    fn content_of(messages: &[Message]) -> Vec<AssistantBlock> {
        let [Message::Assistant(assistant)] = messages else {
            panic!("expected one assistant message, got {messages:?}");
        };
        assistant.content.clone()
    }

    fn replay_one(origin: Origin, content: Vec<AssistantBlock>) -> Vec<Message> {
        transform(&[assistant(origin, content)], &target(), str::to_owned)
    }

    #[test]
    fn ids_the_apis_accept_are_left_alone() {
        assert_eq!(normalize_id("toolu_01A-b_9"), "toolu_01A-b_9");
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

    #[test]
    fn thinking_from_the_target_keeps_its_provider_data() {
        let signed = thinking("hm", Some(json!({"signature": "sig"})));

        let replayed = replay_one(target(), vec![signed.clone(), text("done")]);

        assert_eq!(content_of(&replayed), [signed, text("done")]);
    }

    #[test]
    fn a_redacted_block_from_the_target_is_kept() {
        let redacted = thinking("", Some(json!({"redacted": "xyz"})));

        let replayed = replay_one(target(), vec![redacted.clone(), text("done")]);

        assert_eq!(content_of(&replayed), [redacted, text("done")]);
    }

    #[test]
    fn an_agent_notice_is_left_for_the_provider_and_has_one_shared_user_text() {
        let notice = Message::AgentNotice {
            plugin: "peers".to_owned(),
            text: "src/lib.rs changed".to_owned(),
        };

        let replayed = transform(std::slice::from_ref(&notice), &target(), str::to_owned);

        assert_eq!(replayed, [notice]);
        assert_eq!(
            agent_notice_text("peers", "src/lib.rs changed"),
            r#"<agent-notice from="peers">src/lib.rs changed</agent-notice>"#
        );
    }

    #[test]
    fn foreign_thinking_becomes_plain_text_without_its_provider_data() {
        let foreign = thinking("their reasoning", Some(json!({"signature": "sig"})));

        for other in [
            origin("openai", "claude-a"),
            origin("anthropic", "claude-b"),
        ] {
            let replayed = replay_one(other, vec![foreign.clone(), text("done")]);

            assert_eq!(
                content_of(&replayed),
                [text("their reasoning"), text("done")]
            );
        }
    }

    #[test]
    fn redacted_thinking_from_another_origin_is_dropped() {
        let redacted = thinking("", Some(json!({"redacted": "xyz"})));

        let replayed = replay_one(
            origin("anthropic", "claude-b"),
            vec![redacted, text("done")],
        );

        assert_eq!(content_of(&replayed), [text("done")]);
    }

    #[test]
    fn unsigned_thinking_from_the_target_is_plain_text_or_dropped() {
        let replayed = replay_one(
            target(),
            vec![thinking("unsigned", None), thinking("", None), text("done")],
        );

        assert_eq!(content_of(&replayed), [text("unsigned"), text("done")]);
    }

    #[test]
    fn tool_call_ids_and_the_results_answering_them_are_normalized() {
        let messages = [
            assistant(origin("openai", "gpt"), vec![call("call|abc")]),
            Message::ToolResult {
                call_id: "call|abc".to_owned(),
                result: ToolResult::success(ToolOutput::text("ok")),
            },
        ];

        let replayed = transform(&messages, &target(), |id| id.replace('|', "_"));

        let [
            Message::Assistant(first),
            Message::ToolResult { call_id, .. },
        ] = replayed.as_slice()
        else {
            panic!("unexpected shape: {replayed:?}");
        };
        assert_eq!(first.tool_calls().next().unwrap().id, "call_abc");
        assert_eq!(call_id, "call_abc");
    }

    #[test]
    fn an_assistant_message_with_nothing_left_is_dropped() {
        let messages = [
            Message::user("hi"),
            assistant(target(), Vec::new()),
            assistant(origin("openai", "gpt"), vec![thinking("", None)]),
            Message::user("again"),
        ];

        let replayed = transform(&messages, &target(), str::to_owned);

        assert_eq!(replayed, [Message::user("hi"), Message::user("again")]);
    }

    #[test]
    fn user_messages_and_the_assistant_metadata_pass_through() {
        let original = AssistantMessage {
            content: vec![text("hi")],
            origin: origin("openai", "gpt"),
            usage: Some(velox_protocol::Usage {
                input: 3,
                ..velox_protocol::Usage::default()
            }),
            stop_reason: StopReason::Length,
        };
        let messages = [Message::user("q"), Message::Assistant(original.clone())];

        let replayed = transform(&messages, &target(), str::to_owned);

        assert_eq!(replayed, [Message::user("q"), Message::Assistant(original)]);
    }
}
