//! The wire shape of the calls a plugin makes to the Core.

#![cfg(test)]

use std::time::Duration;

use serde_json::json;
use velox_protocol::{
    Answer, CoreRequest, Delivery, Dialog, DialogOutcome, InputSource, Role, StyledLine,
};

#[test]
fn a_call_is_tagged_by_name_with_its_arguments_beside_the_tag() {
    let request = CoreRequest::SendMessage {
        text: "go".to_owned(),
        delivery: Delivery::NextRun,
        source: InputSource::Command,
    };

    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        json!({ "call": "send_message", "text": "go", "delivery": "next_run", "source": "command" })
    );
    assert_eq!(
        serde_json::to_value(CoreRequest::Messages).unwrap(),
        json!({ "call": "messages" })
    );
}

#[test]
fn a_message_without_a_source_comes_from_a_plugin() {
    let request: CoreRequest = serde_json::from_value(
        json!({ "call": "send_message", "text": "go", "delivery": "steer" }),
    )
    .unwrap();

    assert_eq!(
        request,
        CoreRequest::SendMessage {
            text: "go".to_owned(),
            delivery: Delivery::Steer,
            source: InputSource::Plugin,
        }
    );
}

#[test]
fn a_model_without_a_level_keeps_the_level_in_use() {
    let request: CoreRequest =
        serde_json::from_value(json!({ "call": "set_model", "provider": "p", "model": "m" }))
            .unwrap();

    assert_eq!(
        request,
        CoreRequest::SetModel {
            provider: "p".to_owned(),
            model: "m".to_owned(),
            thinking: None,
        }
    );
}

#[test]
fn a_dialog_is_asked_with_its_kind_beside_its_fields_and_an_optional_timeout() {
    let request = CoreRequest::Ask {
        dialog: Dialog::Confirm {
            title: "Run it?".to_owned(),
            message: None,
        },
        timeout: Some(Duration::from_secs(30)),
    };

    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        json!({
            "call": "ask",
            "dialog": { "kind": "confirm", "title": "Run it?" },
            "timeout": { "secs": 30, "nanos": 0 },
        })
    );
    let no_timeout: CoreRequest = serde_json::from_value(
        json!({ "call": "ask", "dialog": { "kind": "select", "title": "t", "options": ["a"] } }),
    )
    .unwrap();
    assert_eq!(
        no_timeout,
        CoreRequest::Ask {
            dialog: Dialog::Select {
                title: "t".to_owned(),
                options: vec!["a".to_owned()],
            },
            timeout: None,
        }
    );
}

#[test]
fn an_outcome_says_how_the_dialog_ended_and_an_answer_is_a_bare_value() {
    let outcomes = [
        (
            DialogOutcome::Answered {
                value: Answer::Selected(2),
            },
            json!({ "outcome": "answered", "value": 2 }),
        ),
        (
            DialogOutcome::Answered {
                value: Answer::Confirmed(false),
            },
            json!({ "outcome": "answered", "value": false }),
        ),
        (
            DialogOutcome::Answered {
                value: Answer::Entered("main".to_owned()),
            },
            json!({ "outcome": "answered", "value": "main" }),
        ),
        (DialogOutcome::Cancelled, json!({ "outcome": "cancelled" })),
        (DialogOutcome::TimedOut, json!({ "outcome": "timed_out" })),
    ];

    for (outcome, wire) in outcomes {
        assert_eq!(serde_json::to_value(&outcome).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<DialogOutcome>(wire).unwrap(),
            outcome
        );
    }
}

#[test]
fn a_status_without_text_and_a_widget_without_lines_clear_themselves() {
    let status: CoreRequest =
        serde_json::from_value(json!({ "call": "set_status", "key": "git" })).unwrap();
    let widget = CoreRequest::SetWidget {
        key: "todo".to_owned(),
        lines: vec![StyledLine::with_role(Role::Muted, "2 open")],
    };

    assert_eq!(
        status,
        CoreRequest::SetStatus {
            key: "git".to_owned(),
            text: None,
        }
    );
    assert_eq!(
        serde_json::to_value(&widget).unwrap(),
        json!({
            "call": "set_widget",
            "key": "todo",
            "lines": [{ "spans": [{ "text": "2 open", "role": "muted" }] }],
        })
    );
}
