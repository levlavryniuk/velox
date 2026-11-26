//! `ask_user_question` end to end: the model calls it, a scripted user answers the questionnaire,
//! and the model reads what came of it in its next request.

#![cfg(test)]

use serde_json::{Value, json};
use velox_plugin_questionnaire::{ID, plugin};
use velox_sdk::{
    Choice, Dialog, DialogKind, ExecutionMode, Message, Question, QuestionAnswer,
    QuestionnaireAnswer, Request, ToolDeclaration, ToolResult,
};
use velox_test_fakes::{Harness, Respond, ScriptedUi, Transport, collect};

const TOOL: &str = "ask_user_question";

const DECLINED: &str = "User declined to answer your questions. Don't ask them again; carry on \
without the answers, or stop and say what you need if you can't.";

const NOT_SHOWN: &str = "The questions couldn't be shown, so nobody answered them. This is not a \
decline. Ask them in plain text in your reply instead.";

/// The kinds of dialog a Front-end that predates questionnaires draws.
const WITHOUT_QUESTIONNAIRES: [DialogKind; 4] = [
    DialogKind::Select,
    DialogKind::Confirm,
    DialogKind::Input,
    DialogKind::Secret,
];

async fn harness(transport: Transport) -> Harness {
    let plugin = transport.load(plugin(), env!("CARGO_BIN_EXE_velox-plugin-questionnaire"));
    Harness::with_plugins(vec![(ID, plugin)]).await
}

/// The result the model reads after it calls the tool with `args` and the user responds as
/// `script` says, and the user who did.
async fn ask(
    transport: Transport,
    args: Value,
    script: impl IntoIterator<Item = Respond>,
) -> (ToolResult, ScriptedUi) {
    let mut harness = harness(transport).await;
    let mut ui = harness.script_ui(script);
    let events = harness.submit("decide").unwrap();
    let provider = &mut harness.provider;
    let result = ui
        .serve(async {
            let pending = provider.next_request().await.unwrap();
            pending.tool_call("c0", TOOL, args);
            pending.finish_tool_use();
            let pending = provider.next_request().await.unwrap();
            let result = tool_result(pending.request());
            pending.text("ok");
            pending.finish();
            collect(events).await;
            result
        })
        .await;
    (result, ui)
}

/// The result of the one tool call in `request`.
fn tool_result(request: &Request) -> ToolResult {
    let results: Vec<_> = request
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::ToolResult { result, .. } => Some(result.clone()),
            Message::User { .. } | Message::AgentNotice { .. } | Message::Assistant(_) => None,
        })
        .collect();
    let [result] = results.as_slice() else {
        panic!("one tool result: {results:?}");
    };
    result.clone()
}

/// The tool as the first request offers it to a model whose user's Front-end draws `draws`, or
/// to a model nobody is there to answer for when `draws` is `None`.
async fn offered(transport: Transport, draws: Option<&[DialogKind]>) -> Option<ToolDeclaration> {
    let mut harness = harness(transport).await;
    let _ui = draws.map(|draws| harness.script_ui_drawing(draws, []));
    let events = harness.submit("decide").unwrap();
    let pending = harness.provider.next_request().await.unwrap();
    let tool = pending
        .request()
        .tools
        .iter()
        .find(|tool| tool.name == TOOL)
        .cloned();
    pending.text("ok");
    pending.finish();
    collect(events).await;
    tool
}

/// Three questions: a single-select one with previews, a multi-select one, and a plain one.
fn decision() -> Value {
    json!({ "questions": [
        {
            "question": "Which database?",
            "header": "Database",
            "options": [
                {
                    "label": "Postgres (Recommended)",
                    "description": "Relational; the team knows it.",
                    "preview": "```sql\ncreate table users ();\n```",
                },
                { "label": "SQLite", "description": "One file, no server." },
            ],
        },
        {
            "question": "Which features?",
            "header": "Features",
            "multi_select": true,
            "options": [
                { "label": "Auth", "description": "Sign-in." },
                { "label": "Billing", "description": "Payments." },
                { "label": "Search", "description": "Full text." },
            ],
        },
        {
            "question": "Deploy where?",
            "header": "Deploy",
            "options": [
                { "label": "Fly", "description": "Simple." },
                { "label": "AWS", "description": "Everything." },
            ],
        },
    ]})
}

/// One question, with two options.
fn one_question() -> Value {
    json!({ "questions": [{
        "question": "Which database?",
        "header": "Database",
        "options": [
            { "label": "Postgres", "description": "Relational." },
            { "label": "SQLite", "description": "A file." },
        ],
    }]})
}

fn chose(labels: &[&str]) -> QuestionAnswer {
    QuestionAnswer {
        selected: labels.iter().map(|label| (*label).to_owned()).collect(),
        ..QuestionAnswer::default()
    }
}

fn submits(answers: Vec<QuestionAnswer>, note: Option<&str>) -> Respond {
    Respond::Questionnaire(QuestionnaireAnswer {
        answers,
        note: note.map(str::to_owned),
    })
}

/// `args` with `edit` applied to them.
fn changed(mut args: Value, edit: impl FnOnce(&mut Value)) -> Value {
    edit(&mut args);
    args
}

fn assert_declined(result: &ToolResult) {
    assert!(!result.is_error, "a decline is no error: {result:?}");
    assert_eq!(result.text(), DECLINED);
    assert_eq!(
        result.details,
        json!({ "outcome": "declined", "answers": [] })
    );
}

velox_test_fakes::over_both_transports! {
    async fn the_answers_read_as_one_line_per_question_with_the_notes_under_them(transport) {
        let answers = vec![
            chose(&["Postgres (Recommended)"]),
            QuestionAnswer {
                typed: Some("audit log".to_owned()),
                note: Some("keep the schema small".to_owned()),
                ..chose(&["Auth", "Billing"])
            },
            QuestionAnswer {
                note: Some("depends on the budget call".to_owned()),
                ..QuestionAnswer::default()
            },
        ];
        let script = [submits(answers, Some("let's ship by Friday"))];

        let (result, _) = ask(transport, decision(), script).await;

        assert!(!result.is_error, "{result:?}");
        assert_eq!(
            result.text(),
            "User has answered your questions:\n\
             - \"Which database?\" = \"Postgres (Recommended)\"\n\
             - \"Which features?\" = \"Auth\", \"Billing\"; typed: \"audit log\"\n\
             \x20 note: keep the schema small\n\
             - \"Deploy where?\": unanswered\n\
             \x20 note: depends on the budget call\n\
             Note on the whole questionnaire: let's ship by Friday\n\
             You can now continue with the user's answers in mind."
        );
        assert_eq!(
            result.details,
            json!({
                "outcome": "answered",
                "answers": [
                    { "selected": ["Postgres (Recommended)"] },
                    {
                        "selected": ["Auth", "Billing"],
                        "typed": "audit log",
                        "note": "keep the schema small",
                    },
                    { "note": "depends on the budget call" },
                ],
                "note": "let's ship by Friday",
            })
        );
    }

    async fn a_typed_answer_is_marked_so_the_model_can_tell_it_from_a_label(transport) {
        let typed = QuestionAnswer {
            typed: Some("We run Keycloak;\nuse that".to_owned()),
            ..QuestionAnswer::default()
        };

        let (result, _) = ask(transport, one_question(), [submits(vec![typed], None)]).await;

        assert_eq!(
            result.text(),
            "User has answered your questions:\n\
             - \"Which database?\" = typed: \"We run Keycloak;\n\
             \x20   use that\"\n\
             You can now continue with the user's answers in mind."
        );
    }

    async fn a_submit_that_answers_nothing_and_notes_nothing_is_a_decline(transport) {
        let blank = vec![QuestionAnswer::default(); 3];

        let (result, _) = ask(transport, decision(), [submits(blank, None)]).await;

        assert_declined(&result);
    }

    async fn closing_the_questions_is_a_decline_and_no_error(transport) {
        let (result, ui) = ask(transport, decision(), [Respond::Cancel]).await;

        assert_declined(&result);
        assert_eq!(ui.asked().len(), 1);
    }

    async fn questions_nobody_saw_are_an_error_that_says_it_is_no_decline(transport) {
        let (result, _) = ask(transport, decision(), [Respond::NotShown]).await;

        assert!(result.is_error);
        assert_eq!(result.text(), NOT_SHOWN);
    }

    async fn the_user_gets_the_questions_as_written_with_lf_line_endings_and_no_time_limit(transport) {
        let args = json!({ "questions": [{
            "question": "Which\r\ndatabase?",
            "header": "Data\rbase",
            "options": [
                { "label": "Postgres", "description": "Rela-\r\ntional.", "preview": "a\r\nb" },
                { "label": "SQLite", "description": "A file." },
            ],
        }]});
        let script = [submits(vec![chose(&["SQLite"])], None)];

        let (_, ui) = ask(transport, args, script).await;

        let [asked] = ui.asked() else {
            panic!("one dialog: {:?}", ui.asked());
        };
        assert_eq!(asked.plugin, ID);
        assert_eq!(asked.timeout, None);
        assert_eq!(
            asked.dialog,
            Dialog::Questionnaire {
                questions: vec![Question {
                    question: "Which\ndatabase?".to_owned(),
                    header: "Database".to_owned(),
                    options: vec![
                        Choice {
                            label: "Postgres".to_owned(),
                            description: "Rela-\ntional.".to_owned(),
                            preview: Some("a\nb".to_owned()),
                        },
                        Choice {
                            label: "SQLite".to_owned(),
                            description: "A file.".to_owned(),
                            preview: None,
                        },
                    ],
                    multi_select: false,
                }],
            }
        );
    }

    async fn a_call_that_breaks_a_rule_names_the_question_and_option_and_asks_nothing(transport) {
        let cases = [
            (
                changed(decision(), |args| {
                    args["questions"][2]["question"] = json!("Which database?");
                }),
                "Question 3 (\"Which database?\") repeats question 1. Ask each question once.",
            ),
            (
                changed(decision(), |args| {
                    args["questions"][2]["options"][1]["label"] = json!("Other");
                }),
                "Question 3 (\"Deploy where?\"), option 2: the label \"Other\" is reserved, \
                 because every question already gets a row for typing an answer. Leave the \
                 option out.",
            ),
            (
                changed(decision(), |args| {
                    args["questions"][1]["options"][2]["label"] = json!("Auth");
                }),
                "Question 2 (\"Which features?\"), option 3: the label \"Auth\" repeats option \
                 1. Give each option its own label.",
            ),
            (
                changed(decision(), |args| {
                    args["questions"][1]["options"][1]["preview"] = json!("`pay()`");
                }),
                "Question 2 (\"Which features?\"), option 2 (\"Billing\"): previews are allowed \
                 on single-select questions only. Drop the preview, or make the question \
                 single-select.",
            ),
        ];

        for (args, message) in cases {
            let (result, ui) = ask(transport, args, []).await;

            assert!(result.is_error, "{message}");
            assert_eq!(result.text(), message);
            assert_eq!(ui.asked(), []);
        }
    }

    async fn a_call_beyond_the_limits_of_the_schema_never_reaches_the_user(transport) {
        let five = changed(decision(), |args| {
            let question = args["questions"][2].clone();
            let questions = args["questions"].as_array_mut().unwrap();
            for asked in ["Why?", "When?"] {
                questions.push(changed(question.clone(), |q| q["question"] = json!(asked)));
            }
        });
        let broken = [
            five,
            changed(decision(), |args| args["questions"] = json!([])),
            changed(decision(), |args| {
                args["questions"][2]["options"].as_array_mut().unwrap().truncate(1);
            }),
            changed(decision(), |args| {
                args["questions"][0]["header"] = json!("Seventeen letters");
            }),
            changed(decision(), |args| {
                args["questions"][0]["options"][0]["label"] = json!("x".repeat(61));
            }),
            changed(decision(), |args| args["questions"][0]["multiSelect"] = json!(true)),
            changed(decision(), |args| {
                args["questions"][0]["options"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("description");
            }),
        ];

        for args in broken {
            let (result, ui) = ask(transport, args.clone(), []).await;

            assert!(result.is_error, "{args}");
            assert_eq!(ui.asked(), []);
        }
    }

    async fn the_limits_count_characters_not_bytes(transport) {
        let args = changed(one_question(), |args| {
            args["questions"][0]["header"] = json!("数".repeat(16));
            args["questions"][0]["options"][0]["label"] = json!("é".repeat(60));
        });
        let script = [submits(vec![chose(&["SQLite"])], None)];

        let (result, ui) = ask(transport, args, script).await;

        assert!(!result.is_error, "{result:?}");
        assert_eq!(ui.asked().len(), 1);
    }

    async fn the_tool_is_offered_where_a_front_end_draws_questionnaires_and_runs_alone(transport) {
        let drawn = offered(transport, Some(&DialogKind::ALL)).await;
        let undrawn = offered(transport, Some(&WITHOUT_QUESTIONNAIRES)).await;
        let unattended = offered(transport, None).await;

        let drawn = drawn.expect("offered where a Front-end draws questionnaires");
        assert_eq!(drawn.mode, ExecutionMode::Sequential);
        assert_eq!(drawn.asks, [DialogKind::Questionnaire]);
        assert_eq!(undrawn, None);
        assert_eq!(unattended, None);
    }
}
