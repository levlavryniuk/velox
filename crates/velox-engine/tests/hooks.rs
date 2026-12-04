//! The hooks through the Front-end seam: `input`, `context`, `tool_call` and `tool_result` as
//! chains in config order, and what happens when a plugin fails, hangs or blocks.

#![cfg(test)]

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::json;
use tokio::time::Instant;
use velox_engine::{Core, Event, Submission};
use velox_plugin::Plugin;
use velox_protocol::{
    ContentBlock, Hook, Image, InputAction, InputSource, Message, PluginError, TextWithImages,
    ToolCallAction, ToolResult,
};
use velox_test_fakes::{
    FakeProviderHandle, collect, context_plugin, describe_all, failing_hooks_plugin,
    hanging_plugin, input_plugin, start_core, tool_call_plugin, tool_result_plugin,
};

/// `[[plugin]]` entries for plugins that have nothing to configure.
fn entries(ids: &[&str]) -> String {
    let entries: Vec<String> = ids
        .iter()
        .map(|id| format!("[[plugin]]\nid = \"{id}\"\n"))
        .collect();
    entries.concat()
}

/// Starts a Core with `plugins`, which all have default config, in order.
async fn start_with(plugins: Vec<(&str, Arc<dyn Plugin>)>) -> (Core, FakeProviderHandle) {
    let ids: Vec<&str> = plugins.iter().map(|(id, _)| *id).collect();
    start_core("", &entries(&ids), plugins).await
}

/// Runs `input` to the end with a model that answers `ok`, and returns the messages its one
/// request carried and the run's events.
async fn run_once(
    core: &Core,
    provider: &mut FakeProviderHandle,
    input: &str,
) -> (Vec<Message>, Vec<Event>) {
    let events = core.submit(input).unwrap();
    let pending = provider.next_request().await.unwrap();
    let sent = pending.request().messages.clone();
    pending.text("ok");
    pending.finish();
    (sent, collect(events).await)
}

/// Appends `suffix` to the input.
fn append(
    suffix: &'static str,
) -> impl Fn(velox_protocol::Input) -> Result<InputAction, PluginError> {
    move |input| {
        Ok(InputAction::Continue {
            text: format!("{}{suffix}", input.text),
        })
    }
}

/// A model that calls `echo` with `text`, then answers `done`. Returns the messages of the second
/// request.
async fn model_echoes(provider: &mut FakeProviderHandle, text: &str) -> Vec<Message> {
    let first = provider.next_request().await.unwrap();
    first.tool_call("c1", "echo", json!({ "text": text }));
    first.finish_tool_use();
    let second = provider.next_request().await.unwrap();
    let sent = second.request().messages.clone();
    second.text("done");
    second.finish();
    sent
}

fn result_of(messages: &[Message]) -> ToolResult {
    messages
        .iter()
        .find_map(|message| match message {
            Message::ToolResult { result, .. } => Some(result.clone()),
            Message::User { .. } | Message::AgentNotice { .. } | Message::Assistant(_) => None,
        })
        .unwrap()
}

fn counter() -> Arc<Mutex<usize>> {
    Arc::default()
}

fn bump(counter: &Mutex<usize>) {
    *counter.lock().unwrap_or_else(PoisonError::into_inner) += 1;
}

fn count(counter: &Mutex<usize>) -> usize {
    *counter.lock().unwrap_or_else(PoisonError::into_inner)
}

mod input {
    use super::*;

    #[tokio::test]
    async fn the_text_becomes_what_the_hook_returns() {
        let (core, mut provider) =
            start_with(vec![("exclaim", input_plugin("exclaim", append("!")))]).await;

        let (sent, _) = run_once(&core, &mut provider, "hi").await;

        assert_eq!(sent, [Message::user("hi!")]);
        assert_eq!(core.history().await[0], Message::user("hi!"));
    }

    #[tokio::test]
    async fn plugins_chain_in_config_order_each_seeing_the_one_before() {
        // Registered in the opposite order to the config.
        let (core, mut provider) = start_core(
            "",
            &entries(&["first", "second"]),
            vec![
                ("second", input_plugin("second", append("2"))),
                ("first", input_plugin("first", append("1"))),
            ],
        )
        .await;

        let (sent, _) = run_once(&core, &mut provider, "hi").await;

        assert_eq!(sent, [Message::user("hi12")]);
    }

    #[tokio::test]
    async fn a_hook_sees_that_the_user_typed_the_text() {
        let sources = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&sources);
        let plugin = input_plugin("spy", move |input| {
            seen.lock().unwrap().push(input.source);
            Ok(InputAction::Continue { text: input.text })
        });
        let (core, mut provider) = start_with(vec![("spy", plugin)]).await;

        let events = core.submit("go").unwrap();
        let first = provider.next_request().await.unwrap();
        core.steer("more").await.unwrap();
        first.finish();
        provider.next_request().await.unwrap().finish();
        collect(events).await;

        assert_eq!(
            *sources.lock().unwrap(),
            [InputSource::User, InputSource::User]
        );
    }

    #[tokio::test]
    async fn consumed_input_starts_no_run_and_stops_the_chain() {
        let asked = counter();
        let later = Arc::clone(&asked);
        let (core, provider) = start_core(
            "",
            &entries(&["swallow", "later"]),
            vec![
                (
                    "swallow",
                    input_plugin("swallow", |_| Ok(InputAction::Consume)),
                ),
                (
                    "later",
                    input_plugin("later", move |input| {
                        bump(&later);
                        Ok(InputAction::Continue { text: input.text })
                    }),
                ),
            ],
        )
        .await;

        let events = collect(core.submit("hi").unwrap()).await;

        assert_eq!(describe_all(&events), ["run_end completed"]);
        assert_eq!(count(&asked), 0, "no later plugin saw the input");
        assert_eq!(provider.recorded().await, []);
        assert_eq!(core.history().await, []);
        core.submit("again").unwrap();
    }

    #[tokio::test]
    async fn a_steer_goes_through_the_hook_before_it_is_queued() {
        let plugin = input_plugin("shout", |input| {
            Ok(if input.text == "drop me" {
                InputAction::Consume
            } else {
                InputAction::Continue {
                    text: input.text.to_uppercase(),
                }
            })
        });
        let (core, mut provider) = start_with(vec![("shout", plugin)]).await;

        let events = core.submit("go").unwrap();
        let first = provider.next_request().await.unwrap();
        core.steer("more").await.unwrap();
        core.steer("drop me").await.unwrap();
        first.finish();
        let second = provider.next_request().await.unwrap();
        let sent = second.request().messages.clone();
        second.finish();
        collect(events).await;

        assert_eq!(sent.last(), Some(&Message::user("MORE")));
        assert_eq!(
            sent.len(),
            3,
            "the user message, the answer, one steer: {sent:?}"
        );
    }

    #[tokio::test]
    async fn a_hook_sees_only_the_text_and_an_image_whose_token_it_deletes_is_dropped() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let spy = Arc::clone(&seen);
        let plugin = input_plugin("trim", move |input| {
            spy.lock().unwrap().push(input.text.clone());
            Ok(InputAction::Continue {
                text: input.text.replace(" and [image 1]", ""),
            })
        });
        let (core, mut provider) = start_with(vec![("trim", plugin)]).await;
        let image = |byte| Image { data: vec![byte] };
        let prompt = TextWithImages::new("[image 2] and [image 1]")
            .with_image(1, image(1))
            .with_image(2, image(2));

        let events = core.submit(Submission::new(prompt)).unwrap();
        let pending = provider.next_request().await.unwrap();
        let sent = pending.request().messages.clone();
        pending.finish();
        collect(events).await;

        assert_eq!(*seen.lock().unwrap(), ["[image 2] and [image 1]"]);
        assert_eq!(
            sent,
            [Message::User {
                content: vec![
                    ContentBlock::text("[image 2]"),
                    ContentBlock::Image(image(2))
                ],
            }]
        );
    }

    #[tokio::test]
    async fn a_failing_hook_is_skipped_and_the_user_is_told() {
        let (core, mut provider) = start_core(
            "",
            &entries(&["broken", "ok"]),
            vec![
                ("broken", failing_hooks_plugin("broken", &[Hook::Input])),
                ("ok", input_plugin("ok", append("!"))),
            ],
        )
        .await;

        let (sent, events) = run_once(&core, &mut provider, "hi").await;

        assert_eq!(sent, [Message::user("hi!")]);
        assert_eq!(
            describe_all(&events)[0..2],
            [
                "warning plugin `broken`: input hook failed, it is skipped for this input: hook broke",
                "run_start"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_hook_that_does_not_answer_in_time_is_skipped_and_the_user_is_told() {
        let (core, mut provider) = start_core(
            "[hooks]\ntimeout = \"2s\"",
            &entries(&["stuck", "ok"]),
            vec![
                ("stuck", hanging_plugin("stuck", &[Hook::Input])),
                ("ok", input_plugin("ok", append("!"))),
            ],
        )
        .await;
        let started = Instant::now();

        let (sent, events) = run_once(&core, &mut provider, "hi").await;

        assert_eq!(sent, [Message::user("hi!")]);
        assert_eq!(started.elapsed(), Duration::from_secs(2));
        assert_eq!(
            describe_all(&events)[0],
            "warning plugin `stuck`: input hook failed, it is skipped for this input: no answer within 2s"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_plugin_can_ask_for_a_timeout_of_its_own() {
        let (core, mut provider) = start_core(
            "[hooks]\ntimeout = \"30s\"",
            "[[plugin]]\nid = \"stuck\"\nhook_timeout = \"1s\"\n",
            vec![("stuck", hanging_plugin("stuck", &[Hook::Input]))],
        )
        .await;
        let started = Instant::now();

        run_once(&core, &mut provider, "hi").await;

        assert_eq!(started.elapsed(), Duration::from_secs(1));
    }
}

mod context {
    use super::*;

    fn note(text: &'static str) -> impl Fn(Vec<Message>) -> Result<Vec<Message>, PluginError> {
        move |mut messages| {
            messages.push(Message::user(text));
            Ok(messages)
        }
    }

    #[tokio::test]
    async fn the_request_carries_what_the_hook_returns_and_the_session_keeps_its_own() {
        let (core, mut provider) =
            start_with(vec![("note", context_plugin("note", note("[note]")))]).await;

        let (sent, _) = run_once(&core, &mut provider, "hi").await;

        assert_eq!(sent, [Message::user("hi"), Message::user("[note]")]);
        assert_eq!(
            core.history().await.len(),
            2,
            "the user message and the answer, not the note"
        );
    }

    #[tokio::test]
    async fn it_runs_before_every_request_of_a_run() {
        let asked = counter();
        let seen = Arc::clone(&asked);
        let plugin = context_plugin("spy", move |messages| {
            bump(&seen);
            Ok(messages)
        });
        let (core, mut provider) = start_with(vec![("spy", plugin)]).await;

        let events = core.submit("hi").unwrap();
        model_echoes(&mut provider, "x").await;
        collect(events).await;

        assert_eq!(count(&asked), 2);
    }

    #[tokio::test]
    async fn plugins_chain_in_config_order() {
        let (core, mut provider) = start_core(
            "",
            &entries(&["first", "second"]),
            vec![
                ("second", context_plugin("second", note("2"))),
                ("first", context_plugin("first", note("1"))),
            ],
        )
        .await;

        let (sent, _) = run_once(&core, &mut provider, "hi").await;

        assert_eq!(
            sent,
            [Message::user("hi"), Message::user("1"), Message::user("2")]
        );
    }

    #[tokio::test]
    async fn a_failing_hook_is_skipped_and_the_user_is_told() {
        let (core, mut provider) = start_with(vec![(
            "broken",
            failing_hooks_plugin("broken", &[Hook::Context]),
        )])
        .await;

        let (sent, events) = run_once(&core, &mut provider, "hi").await;

        assert_eq!(sent, [Message::user("hi")]);
        assert!(
            describe_all(&events).contains(
                &"warning plugin `broken`: context hook failed, it is skipped for this request: hook broke"
                    .to_owned()
            ),
            "{events:?}"
        );
    }
}

mod tool_call {
    use super::*;

    fn upper() -> impl Fn(velox_protocol::ToolCall) -> Result<ToolCallAction, PluginError> {
        |call| {
            let text = call.args["text"]
                .as_str()
                .unwrap_or_default()
                .to_uppercase();
            Ok(ToolCallAction::Continue {
                args: json!({ "text": text }),
            })
        }
    }

    #[tokio::test]
    async fn the_tool_runs_with_the_rewritten_arguments() {
        let (core, mut provider) =
            start_with(vec![("upper", tool_call_plugin("upper", upper()))]).await;

        let events = core.submit("go").unwrap();
        let sent = model_echoes(&mut provider, "hi").await;
        let events = collect(events).await;

        assert_eq!(result_of(&sent).text(), "HI");
        let started = events.iter().find_map(|event| {
            if let Event::ToolStart { call, .. } = event {
                Some(call.args.clone())
            } else {
                None
            }
        });
        assert_eq!(
            started,
            Some(json!({ "text": "HI" })),
            "the Front-end sees what runs"
        );
        let Some(Message::Assistant(said)) = core.history().await.get(1).cloned() else {
            panic!("the model's message follows the user's");
        };
        assert_eq!(
            said.tool_calls().next().unwrap().args,
            json!({ "text": "hi" }),
            "the conversation keeps what the model said"
        );
    }

    #[tokio::test]
    async fn rewritten_arguments_are_validated_again() {
        let plugin = tool_call_plugin("break", |_| {
            Ok(ToolCallAction::Continue {
                args: json!({ "text": 5 }),
            })
        });
        let (core, mut provider) = start_with(vec![("break", plugin)]).await;

        let events = core.submit("go").unwrap();
        let sent = model_echoes(&mut provider, "hi").await;
        collect(events).await;

        let result = result_of(&sent);
        assert!(result.is_error);
        assert!(
            result.text().starts_with("invalid arguments for `echo`"),
            "{}",
            result.text()
        );
    }

    #[tokio::test]
    async fn a_block_becomes_the_error_result_and_ends_the_chain() {
        let asked = counter();
        let later = Arc::clone(&asked);
        let (core, mut provider) = start_core(
            "",
            &entries(&["guard", "later"]),
            vec![
                (
                    "guard",
                    tool_call_plugin("guard", |_| {
                        Ok(ToolCallAction::Block {
                            reason: "not on my watch".to_owned(),
                        })
                    }),
                ),
                (
                    "later",
                    tool_call_plugin("later", move |call| {
                        bump(&later);
                        Ok(ToolCallAction::Continue { args: call.args })
                    }),
                ),
            ],
        )
        .await;

        let events = core.submit("go").unwrap();
        let sent = model_echoes(&mut provider, "hi").await;
        let events = collect(events).await;

        let result = result_of(&sent);
        assert!(result.is_error);
        assert_eq!(result.text(), "not on my watch");
        assert_eq!(count(&asked), 0);
        assert!(
            describe_all(&events).contains(&"tool_end c1".to_owned()),
            "a blocked call is still announced and ended"
        );
    }

    #[tokio::test]
    async fn plugins_chain_in_config_order_each_seeing_the_arguments_before() {
        let (core, mut provider) = start_core(
            "",
            &entries(&["first", "second"]),
            vec![
                (
                    "second",
                    tool_call_plugin("second", |call| {
                        let text = call.args["text"].as_str().unwrap_or_default();
                        Ok(ToolCallAction::Continue {
                            args: json!({ "text": format!("{text}2") }),
                        })
                    }),
                ),
                (
                    "first",
                    tool_call_plugin("first", |call| {
                        let text = call.args["text"].as_str().unwrap_or_default();
                        Ok(ToolCallAction::Continue {
                            args: json!({ "text": format!("{text}1") }),
                        })
                    }),
                ),
            ],
        )
        .await;

        let events = core.submit("go").unwrap();
        let sent = model_echoes(&mut provider, "hi").await;
        collect(events).await;

        assert_eq!(result_of(&sent).text(), "hi12");
    }

    #[tokio::test]
    async fn a_guard_that_fails_blocks_the_call() {
        let (core, mut provider) = start_with(vec![(
            "guard",
            failing_hooks_plugin("guard", &[Hook::ToolCall]),
        )])
        .await;

        let events = core.submit("go").unwrap();
        let sent = model_echoes(&mut provider, "hi").await;
        let events = collect(events).await;

        let result = result_of(&sent);
        assert!(result.is_error);
        assert_eq!(
            result.text(),
            "blocked: the `guard` plugin guards tool calls and could not answer (hook broke)"
        );
        assert!(
            describe_all(&events).contains(
                &"warning plugin `guard`: tool_call hook failed, the call is blocked: hook broke"
                    .to_owned()
            )
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_guard_that_does_not_answer_in_time_blocks_the_call() {
        let (core, mut provider) = start_core(
            "[hooks]\ntimeout = \"3s\"",
            &entries(&["guard"]),
            vec![("guard", hanging_plugin("guard", &[Hook::ToolCall]))],
        )
        .await;
        let started = Instant::now();

        let events = core.submit("go").unwrap();
        let sent = model_echoes(&mut provider, "hi").await;
        collect(events).await;

        assert!(result_of(&sent).text().starts_with("blocked:"));
        assert_eq!(started.elapsed(), Duration::from_secs(3));
    }

    #[tokio::test]
    async fn a_call_that_fails_validation_never_reaches_the_hook() {
        let asked = counter();
        let seen = Arc::clone(&asked);
        let plugin = tool_call_plugin("spy", move |call| {
            bump(&seen);
            Ok(ToolCallAction::Continue { args: call.args })
        });
        let (core, mut provider) = start_with(vec![("spy", plugin)]).await;

        let events = core.submit("go").unwrap();
        let first = provider.next_request().await.unwrap();
        first.tool_call("bad", "echo", json!({ "wrong": 1 }));
        first.tool_call("unknown", "nonesuch", json!({}));
        first.finish_tool_use();
        provider.next_request().await.unwrap().finish();
        collect(events).await;

        assert_eq!(count(&asked), 0);
    }
}

mod tool_result {
    use super::*;

    fn append_text(
        suffix: &'static str,
    ) -> impl Fn(velox_protocol::ToolCall, ToolResult) -> Result<ToolResult, PluginError> {
        move |_, result| {
            Ok(ToolResult::success(velox_protocol::ToolOutput::text(
                format!("{}{suffix}", result.text()),
            )))
        }
    }

    #[tokio::test]
    async fn the_model_and_the_front_end_get_the_rewritten_result() {
        let (core, mut provider) = start_with(vec![(
            "trim",
            tool_result_plugin("trim", append_text(" (checked)")),
        )])
        .await;

        let events = core.submit("go").unwrap();
        let sent = model_echoes(&mut provider, "hi").await;
        let events = collect(events).await;

        assert_eq!(result_of(&sent).text(), "hi (checked)");
        let ended = events.iter().find_map(|event| {
            if let Event::ToolEnd { result, .. } = event {
                Some(result.text())
            } else {
                None
            }
        });
        assert_eq!(ended.as_deref(), Some("hi (checked)"));
    }

    #[tokio::test]
    async fn plugins_chain_in_config_order() {
        let (core, mut provider) = start_core(
            "",
            &entries(&["first", "second"]),
            vec![
                ("second", tool_result_plugin("second", append_text("2"))),
                ("first", tool_result_plugin("first", append_text("1"))),
            ],
        )
        .await;

        let events = core.submit("go").unwrap();
        let sent = model_echoes(&mut provider, "hi").await;
        collect(events).await;

        assert_eq!(result_of(&sent).text(), "hi12");
    }

    #[tokio::test]
    async fn a_failing_hook_is_skipped_and_the_user_is_told() {
        let (core, mut provider) = start_with(vec![(
            "broken",
            failing_hooks_plugin("broken", &[Hook::ToolResult]),
        )])
        .await;

        let events = core.submit("go").unwrap();
        let sent = model_echoes(&mut provider, "hi").await;
        let events = collect(events).await;

        assert_eq!(result_of(&sent).text(), "hi");
        assert!(
            describe_all(&events).contains(
                &"warning plugin `broken`: tool_result hook failed, it is skipped for this result: hook broke"
                    .to_owned()
            )
        );
    }

    #[tokio::test]
    async fn a_call_that_never_ran_has_no_result_to_hook() {
        let asked = counter();
        let seen = Arc::clone(&asked);
        let plugin = tool_result_plugin("spy", move |_, result| {
            bump(&seen);
            Ok(result)
        });
        let (core, mut provider) = start_with(vec![("spy", plugin)]).await;

        let events = core.submit("go").unwrap();
        let first = provider.next_request().await.unwrap();
        first.tool_call("unknown", "nonesuch", json!({}));
        first.finish_tool_use();
        provider.next_request().await.unwrap().finish();
        collect(events).await;

        assert_eq!(count(&asked), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn a_system_prompt_hook_has_the_same_timeout() {
    let (core, mut provider) = start_core(
        "[hooks]\ntimeout = \"1s\"",
        &entries(&["stuck"]),
        vec![("stuck", hanging_plugin("stuck", &[Hook::SystemPrompt]))],
    )
    .await;

    let (_, events) = run_once(&core, &mut provider, "hi").await;

    assert_eq!(
        describe_all(&events)[1],
        "warning plugin `stuck`: system_prompt hook failed, its sections are left out of this run: no answer within 1s"
    );
}
