//! The wire shape of the calls a plugin makes to the Core.

#![cfg(test)]

use std::time::Duration;

use serde_json::json;
use velox_protocol::{
    Answer, Choice, CoreRequest, Delivery, Dialog, DialogKind, DialogOutcome, InputSource,
    ModelSelection, Question, QuestionAnswer, QuestionnaireAnswer, Role, StyledLine,
};

#[test]
fn a_call_is_tagged_by_name_with_its_arguments_beside_the_tag() {
    let request = CoreRequest::SendMessage {
        text: "go".to_owned(),
        delivery: Delivery::NextRun,
        source: InputSource::Command,
        selection: None,
    };

    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        json!({ "call": "send_message", "text": "go", "delivery": "next_run", "source": "command" })
    );
    assert_eq!(
        serde_json::to_value(CoreRequest::Messages { since: 3 }).unwrap(),
        json!({ "call": "messages", "since": 3 })
    );
}

#[test]
fn asking_for_messages_without_since_asks_for_all_of_them() {
    let request: CoreRequest = serde_json::from_value(json!({ "call": "messages" })).unwrap();

    assert_eq!(request, CoreRequest::Messages { since: 0 });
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
            selection: None,
        }
    );
}

#[test]
fn a_message_carries_the_model_it_asks_the_run_to_continue_with() {
    let request: CoreRequest = serde_json::from_value(json!({
        "call": "send_message",
        "text": "go",
        "delivery": "next_run",
        "selection": { "provider": "p", "model": "m" },
    }))
    .unwrap();

    assert_eq!(
        request,
        CoreRequest::SendMessage {
            text: "go".to_owned(),
            delivery: Delivery::NextRun,
            source: InputSource::Plugin,
            selection: Some(ModelSelection {
                provider: "p".to_owned(),
                model: "m".to_owned(),
                thinking: None,
            }),
        },
        "a model without a level keeps the level in use when the message is taken"
    );
}

#[test]
fn the_call_that_switched_the_model_at_once_is_gone() {
    let removed = serde_json::from_value::<CoreRequest>(
        json!({ "call": "set_model", "provider": "p", "model": "m" }),
    );

    assert!(removed.is_err());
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
fn an_outcome_says_how_the_dialog_ended_and_an_answer_is_tagged_by_its_kind() {
    let answered = |value| DialogOutcome::Answered { value };
    let outcomes = [
        (
            answered(Answer::Select { index: 2 }),
            json!({ "outcome": "answered", "value": { "kind": "select", "index": 2 } }),
        ),
        (
            answered(Answer::Confirm { confirmed: false }),
            json!({ "outcome": "answered", "value": { "kind": "confirm", "confirmed": false } }),
        ),
        (
            answered(Answer::Input {
                text: "main".to_owned(),
            }),
            json!({ "outcome": "answered", "value": { "kind": "input", "text": "main" } }),
        ),
        (
            answered(Answer::Secret {
                text: "sk-1".to_owned(),
            }),
            json!({ "outcome": "answered", "value": { "kind": "secret", "text": "sk-1" } }),
        ),
        (DialogOutcome::Cancelled, json!({ "outcome": "cancelled" })),
        (DialogOutcome::NotShown, json!({ "outcome": "not_shown" })),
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
fn an_answer_is_of_the_kind_of_its_dialog() {
    let dialogs = [
        Dialog::Select {
            title: "t".to_owned(),
            options: vec!["a".to_owned()],
        },
        Dialog::Confirm {
            title: "t".to_owned(),
            message: None,
        },
        Dialog::Input {
            title: "t".to_owned(),
            placeholder: None,
        },
        Dialog::Secret {
            title: "t".to_owned(),
        },
        Dialog::Questionnaire {
            questions: Vec::new(),
        },
    ];
    let answers = [
        Answer::Select { index: 0 },
        Answer::Confirm { confirmed: true },
        Answer::Input {
            text: String::new(),
        },
        Answer::Secret {
            text: String::new(),
        },
        Answer::Questionnaire(QuestionnaireAnswer::default()),
    ];

    for (dialog, answer) in dialogs.iter().zip(&answers) {
        let kind = serde_json::to_value(dialog.kind()).unwrap();
        assert_eq!(serde_json::to_value(dialog).unwrap()["kind"], kind);
        assert_eq!(serde_json::to_value(answer).unwrap()["kind"], kind);
    }
    assert_eq!(
        dialogs.iter().map(Dialog::kind).collect::<Vec<_>>(),
        DialogKind::ALL
    );
}

#[test]
fn a_questionnaire_carries_its_questions_and_leaves_out_what_they_do_not_set() {
    let wire = json!({
        "kind": "questionnaire",
        "questions": [
            {
                "question": "Which database?",
                "header": "Database",
                "options": [
                    { "label": "Postgres", "description": "Relational.", "preview": "`pg`" },
                    { "label": "SQLite", "description": "A file." },
                ],
            },
            {
                "question": "Which features?",
                "header": "Features",
                "options": [
                    { "label": "Auth", "description": "Sign-in." },
                    { "label": "Billing", "description": "Payments." },
                ],
                "multi_select": true,
            },
        ],
    });
    let choice = |label: &str, description: &str, preview: Option<&str>| Choice {
        label: label.to_owned(),
        description: description.to_owned(),
        preview: preview.map(str::to_owned),
    };
    let dialog = Dialog::Questionnaire {
        questions: vec![
            Question {
                question: "Which database?".to_owned(),
                header: "Database".to_owned(),
                options: vec![
                    choice("Postgres", "Relational.", Some("`pg`")),
                    choice("SQLite", "A file.", None),
                ],
                multi_select: false,
            },
            Question {
                question: "Which features?".to_owned(),
                header: "Features".to_owned(),
                options: vec![
                    choice("Auth", "Sign-in.", None),
                    choice("Billing", "Payments.", None),
                ],
                multi_select: true,
            },
        ],
    };

    assert_eq!(serde_json::to_value(&dialog).unwrap(), wire);
    assert_eq!(serde_json::from_value::<Dialog>(wire).unwrap(), dialog);
    assert_eq!(dialog.title(), "Which database?");
}

#[test]
fn a_questionnaire_is_answered_question_by_question_with_an_empty_object_for_a_blank_one() {
    let wire = json!({
        "outcome": "answered",
        "value": {
            "kind": "questionnaire",
            "answers": [
                { "selected": ["Auth", "Billing"], "typed": "audit log", "note": "small" },
                {},
            ],
            "note": "by Friday",
        },
    });
    let outcome = DialogOutcome::Answered {
        value: Answer::Questionnaire(QuestionnaireAnswer {
            answers: vec![
                QuestionAnswer {
                    selected: vec!["Auth".to_owned(), "Billing".to_owned()],
                    typed: Some("audit log".to_owned()),
                    note: Some("small".to_owned()),
                },
                QuestionAnswer::default(),
            ],
            note: Some("by Friday".to_owned()),
        }),
    };

    assert_eq!(serde_json::to_value(&outcome).unwrap(), wire);
    assert_eq!(
        serde_json::from_value::<DialogOutcome>(wire).unwrap(),
        outcome
    );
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
