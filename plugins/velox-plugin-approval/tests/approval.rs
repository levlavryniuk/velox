//! The approval plugin end to end: the model calls tools, a scripted user answers the approval
//! questions, and the model reads which calls ran.

#![cfg(test)]

use serde_json::{Value, json};
use velox_plugin_approval::{ID, plugin};
use velox_sdk::{Dialog, QuestionAnswer, QuestionnaireAnswer};
use velox_test_fakes::{
    Harness, Respond, ScriptedUi, Transport, bash_plugin, collect, read_plugin, tool_results,
};

/// What a scripted user does to choose the option labelled `label`.
fn chooses(label: &str) -> Respond {
    Respond::Questionnaire(QuestionnaireAnswer {
        answers: vec![QuestionAnswer {
            selected: vec![label.to_owned()],
            ..QuestionAnswer::default()
        }],
        note: None,
    })
}

fn bash(command: &str) -> (&'static str, Value) {
    ("bash", json!({ "command": command }))
}

fn read(path: &str) -> (&'static str, Value) {
    ("read", json!({ "path": path }))
}

/// A finished run in which the model made `calls` in one turn, the approval plugin had `config`
/// as its `[plugin.config]`, and the user answered as `script` says.
struct Ran {
    /// Per call, in order: whether it failed, and what the model read.
    results: Vec<(bool, String)>,
    ui: ScriptedUi,
    harness: Harness,
}

impl Ran {
    /// The questions the user was asked, in order.
    fn questions(&self) -> Vec<String> {
        self.ui
            .asked()
            .iter()
            .map(|asked| {
                let Dialog::Questionnaire { questions } = &asked.dialog else {
                    panic!("a questionnaire: {:?}", asked.dialog);
                };
                questions[0].question.clone()
            })
            .collect()
    }

    fn ran(&self) -> Vec<bool> {
        self.results.iter().map(|(failed, _)| !failed).collect()
    }
}

async fn run(
    transport: Transport,
    config: &str,
    calls: Vec<(&str, Value)>,
    script: Vec<Respond>,
) -> Ran {
    let approval = transport.load(plugin(), env!("CARGO_BIN_EXE_velox-plugin-approval"));
    let mut harness = Harness::with_configured_plugins(vec![
        (ID, config, approval),
        ("shell", "", bash_plugin("shell")),
        ("files", "", read_plugin("files")),
    ])
    .await;
    let mut ui = harness.script_ui(script);
    let events = harness.submit("go").unwrap();
    let provider = &mut harness.provider;
    let messages = ui
        .serve(async {
            let pending = provider.next_request().await.unwrap();
            for (index, (name, args)) in calls.into_iter().enumerate() {
                pending.tool_call(&format!("c{index}"), name, args);
            }
            pending.finish_tool_use();
            let pending = provider.next_request().await.unwrap();
            let messages = pending.request().messages.clone();
            pending.text("done");
            pending.finish();
            collect(events).await;
            messages
        })
        .await;
    let results = tool_results(&messages)
        .into_iter()
        .map(|(_, failed, text)| (failed, text))
        .collect();
    Ran {
        results,
        ui,
        harness,
    }
}

velox_test_fakes::over_both_transports! {
    async fn a_command_allowed_for_the_session_runs_its_prefix_without_asking_again(transport) {
        let calls = vec![
            bash("cargo test -p a"),
            bash("cargo test -p b"),
            bash("cargo build"),
        ];
        let script = vec![chooses("Allow for this session"), chooses("Allow once")];

        let ran = run(transport, "", calls, script).await;

        assert_eq!(ran.ran(), [true, true, true]);
        assert_eq!(
            ran.questions(),
            [
                "Run this bash command?\n\ncargo test -p a",
                "Run this bash command?\n\ncargo build"
            ]
        );
    }

    async fn a_typed_answer_denies_the_call_and_reaches_the_model(transport) {
        let typed = Respond::Questionnaire(QuestionnaireAnswer {
            answers: vec![QuestionAnswer {
                typed: Some("move it to the trash".to_owned()),
                ..QuestionAnswer::default()
            }],
            note: None,
        });

        let ran = run(transport, "", vec![bash("rm -rf build")], vec![typed]).await;

        assert_eq!(
            ran.results,
            [(
                true,
                "The user denied this `bash` call and said: move it to the trash".to_owned()
            )]
        );
    }

    async fn where_nobody_answers_only_what_the_config_allows_runs(transport) {
        let config = "[plugin.config]\ncommands = [\"cargo test\"]";
        let calls = vec![bash("cargo test"), bash("ls")];

        let ran = run(transport, config, calls, vec![Respond::NotShown]).await;

        assert_eq!(ran.ran(), [true, false]);
        assert!(ran.results[1].1.contains("nobody can give it"), "{:?}", ran.results);
        assert_eq!(ran.questions().len(), 1, "the allowed command asks nothing");
    }

    async fn always_allowing_saves_the_prefix_to_the_config(transport) {
        let calls = vec![bash("cargo test --all"), bash("cargo test")];

        let ran = run(transport, "", calls, vec![chooses("Always allow")]).await;

        assert_eq!(ran.ran(), [true, true]);
        assert_eq!(ran.questions().len(), 1);
        let config = std::fs::read_to_string(ran.harness.config_path()).unwrap();
        assert!(config.contains("commands = [\"cargo test\"]"), "{config}");
    }

    async fn always_allowing_a_chain_saves_every_command_in_it(transport) {
        let calls = vec![
            bash("cargo fmt && cargo test 2>&1 | tail -5"),
            bash("cargo test | tail"),
        ];

        let ran = run(transport, "", calls, vec![chooses("Always allow")]).await;

        assert_eq!(ran.ran(), [true, true]);
        assert_eq!(ran.questions().len(), 1);
        let config = std::fs::read_to_string(ran.harness.config_path()).unwrap();
        assert!(
            config.contains("commands = [\"cargo fmt\", \"cargo test\", \"tail\"]"),
            "{config}"
        );
    }

    async fn only_a_file_outside_the_project_asks(transport) {
        // The harness's Core works in /work/project. /nowhere does not exist, so no symlink
        // (such as macOS's /etc) changes the path the user is shown.
        let calls = vec![read("src/lib.rs"), read("/nowhere/hostname")];

        let ran = run(transport, "", calls, vec![chooses("Deny")]).await;

        assert_eq!(ran.ran(), [true, false]);
        assert_eq!(
            ran.questions(),
            ["Let `read` use this file outside the project?\n\n/nowhere/hostname"]
        );
    }
}
