//! How an `ask_user_question` call reads in the conversation, through the plugin's `display`,
//! in-process and as a subprocess.

#![cfg(test)]

use serde_json::{Value, json};
use velox_plugin_questionnaire::{ID, plugin};
use velox_sdk::{
    DisplayLines, DisplayRequest, InitializeParams, Message, PROTOCOL_VERSION, Role, ToolOutput,
    ToolResult,
};
use velox_test_fakes::{Harness, Respond, Transport, collect, plain};

const TOOL: &str = "ask_user_question";

/// What the plugin draws for `request`.
async fn rendered(transport: Transport, request: DisplayRequest) -> DisplayLines {
    let plugin = transport.load(plugin(), env!("CARGO_BIN_EXE_velox-plugin-questionnaire"));
    plugin
        .initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config: json!({}),
        })
        .await
        .unwrap();
    plugin.display(vec![request]).await.remove(0)
}

fn result_of(args: Value, result: ToolResult) -> DisplayRequest {
    DisplayRequest::Result {
        tool: TOOL.to_owned(),
        args,
        result,
        partial: false,
    }
}

/// A submitted result whose `details` are as the tool keeps them.
fn answered(details: Value) -> ToolResult {
    ToolResult::success(
        ToolOutput::text("User has answered your questions: …").with_details(details),
    )
}

fn questions(headers: &[&str]) -> Value {
    let questions: Vec<Value> = headers
        .iter()
        .map(|header| {
            json!({
                "question": format!("{header}?"),
                "header": header,
                "options": [
                    { "label": "A", "description": "a" },
                    { "label": "B", "description": "b" },
                ],
            })
        })
        .collect();
    json!({ "questions": questions })
}

velox_test_fakes::over_both_transports! {
    async fn the_call_shows_the_tool_name_and_the_headers_it_asks_about(transport) {
        let request = DisplayRequest::Call {
            tool: TOOL.to_owned(),
            args: questions(&["Database", "Features", "Deploy"]),
        };

        let lines = rendered(transport, request).await.unwrap();

        assert_eq!(plain(&lines), ["ask_user_question Database · Features · Deploy"]);
        let spans = &lines[0].spans;
        assert_eq!((spans[0].role, spans[0].bold), (Role::Accent, true));
        assert_eq!(spans[1].role, Role::Muted);
    }

    async fn the_answers_show_one_line_per_question_and_the_whole_note_last(transport) {
        let args = questions(&["Database", "Features", "Deploy"]);
        let details = json!({
            "outcome": "answered",
            "answers": [
                { "selected": ["Postgres (Recommended)"] },
                { "selected": ["Auth", "Billing"], "typed": "audit log", "note": "keep it small" },
                { "note": "depends on\nthe budget call" },
            ],
            "note": "let's ship by Friday",
        });

        let lines = rendered(transport, result_of(args, answered(details))).await.unwrap();

        assert_eq!(
            plain(&lines),
            [
                "Database  Postgres (Recommended)",
                "Features  Auth, Billing, “audit log” · note: keep it small",
                "Deploy    unanswered · note: depends on…",
                "Note      let's ship by Friday",
            ]
        );
        let unanswered = &lines[2].spans[1];
        assert_eq!((unanswered.text.as_str(), unanswered.role), ("unanswered", Role::Warning));
    }

    async fn headers_line_up_by_how_wide_they_are_on_screen(transport) {
        let args = questions(&["数据库", "Features"]);
        let details = json!({
            "outcome": "answered",
            "answers": [{ "typed": "first line\nsecond line" }, { "selected": ["A"] }],
        });

        let lines = rendered(transport, result_of(args, answered(details))).await.unwrap();

        assert_eq!(plain(&lines), ["数据库    “first line…”", "Features  A"]);
    }

    async fn a_declined_call_shows_that_it_was_declined(transport) {
        let declined = ToolResult::success(
            ToolOutput::text("User declined to answer your questions.")
                .with_details(json!({ "outcome": "declined", "answers": [] })),
        );

        let lines = rendered(transport, result_of(questions(&["Database"]), declined))
            .await
            .unwrap();

        assert_eq!(plain(&lines), ["Declined"]);
        assert_eq!(lines[0].spans[0].role, Role::Warning);
    }

    async fn questions_that_were_never_shown_read_as_the_error_text(transport) {
        let never_shown = ToolResult::error("The questions couldn't be shown.");

        let lines = rendered(transport, result_of(questions(&["Database"]), never_shown)).await;

        assert_eq!(lines, None);
    }
}

#[tokio::test]
async fn a_finished_call_is_drawn_from_what_the_session_kept() {
    let mut harness = Harness::with_plugins(vec![(ID, plugin())]).await;
    let args = questions(&["Database"]);
    let mut ui = harness.script_ui([Respond::Cancel]);
    let events = harness.submit("decide").unwrap();
    let provider = &mut harness.provider;
    ui.serve(async {
        let pending = provider.next_request().await.unwrap();
        pending.tool_call("c0", TOOL, args.clone());
        pending.finish_tool_use();
        let pending = provider.next_request().await.unwrap();
        pending.text("ok");
        pending.finish();
        collect(events).await;
    })
    .await;
    let kept = harness
        .session_messages()
        .into_iter()
        .find_map(|message| match message {
            Message::ToolResult { result, .. } => Some(result),
            Message::User { .. } | Message::AgentNotice { .. } | Message::Assistant(_) => None,
        })
        .unwrap();

    let lines = rendered(Transport::InProcess, result_of(args, kept))
        .await
        .unwrap();

    assert_eq!(plain(&lines), ["Declined"]);
}
