//! `velox -p` end to end: the real binary against a mock Chat Completions endpoint.

#![cfg(test)]

use std::path::PathBuf;

use assert_cmd::Command;
use serde_json::{Value, json};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ANSWER: &str = concat!(
    "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}]}\n\n",
    "data: [DONE]\n\n",
);

struct Env {
    dir: TempDir,
    server: MockServer,
}

/// A model turn that calls `read` on `path`.
fn reads(path: &str) -> ResponseTemplate {
    let arguments = json!({ "path": path }).to_string();
    let call = json!({
        "choices": [{ "delta": { "tool_calls": [{
            "index": 0,
            "id": "call_1",
            "function": { "name": "read", "arguments": arguments },
        }]}}]
    });
    let body = format!(
        "data: {call}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n"
    );
    ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
}

/// A model turn that calls `bash` with `command`.
fn runs(command: &str) -> ResponseTemplate {
    let arguments = json!({ "command": command }).to_string();
    let call = json!({
        "choices": [{ "delta": { "tool_calls": [{
            "index": 0,
            "id": "call_1",
            "function": { "name": "bash", "arguments": arguments },
        }]}}]
    });
    let body = format!(
        "data: {call}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n"
    );
    ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
}

fn answer() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(ANSWER, "text/event-stream")
}

impl Env {
    async fn new(response: ResponseTemplate) -> Self {
        Self::scripted(vec![response]).await
    }

    /// An endpoint that gives its responses to successive requests, in order; the last one is
    /// given to every request after that.
    async fn scripted(responses: Vec<ResponseTemplate>) -> Self {
        let server = MockServer::start().await;
        let last = responses.len().saturating_sub(1);
        for (index, response) in responses.into_iter().enumerate() {
            let mock = Mock::given(method("POST"))
                .and(path("/v1/chat/completions"))
                .respond_with(response)
                .with_priority(u8::try_from(index + 1).unwrap());
            let mock = if index < last {
                mock.up_to_n_times(1)
            } else {
                mock
            };
            mock.mount(&server).await;
        }
        Self {
            dir: TempDir::new().unwrap(),
            server,
        }
    }

    async fn answering() -> Self {
        Self::new(answer()).await
    }

    fn config_path(&self) -> PathBuf {
        self.dir.path().join("config.toml")
    }

    /// Writes the standard config, with `model` as the active model.
    fn write_config(&self, model: &str) {
        let config = format!(
            r#"model = "{model}"

[[plugin]]
id = "files"

[[plugin]]
id = "shell"

[[plugin]]
id = "openai-compat"

[[plugin.config.providers]]
id = "local"
base_url = "{}/v1"
models = ["llama3.2", "other"]
"#,
            self.server.uri()
        );
        std::fs::write(self.config_path(), config).unwrap();
    }

    /// Runs `velox` with the given args and stdin, isolated from the real home directory.
    async fn velox(&self, args: &[&str], stdin: &str) -> std::process::Output {
        let mut command = Command::cargo_bin("velox").unwrap();
        command
            .args(args)
            .write_stdin(stdin)
            .env_clear()
            .env("HOME", self.dir.path())
            .env("VELOX_DATA_DIR", self.dir.path().join("data"));
        tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap()
    }

    /// The JSON bodies the endpoint received.
    async fn bodies(&self) -> Vec<Value> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect()
    }
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

fn config_arg(env: &Env) -> String {
    env.config_path().to_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn prints_the_answer_and_exits_zero() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "Hello\n");
    assert_eq!(stderr(&output), "");
    let bodies = env.bodies().await;
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["model"], "llama3.2");
    assert_eq!(bodies[0]["messages"][0]["role"], "system");
    assert_eq!(
        bodies[0]["messages"][1],
        json!({"role": "user", "content": "hi"})
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_config_path_comes_from_the_flag_then_the_env_then_home() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");
    let broken = env.dir.path().join("broken.toml");
    std::fs::write(&broken, "nope = 1").unwrap();

    // Env alone.
    let mut command = Command::cargo_bin("velox").unwrap();
    command
        .args(["-p", "hi"])
        .env_clear()
        .env("VELOX_CONFIG", env.config_path());
    let output = tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));

    // The flag beats the env var.
    let mut command = Command::cargo_bin("velox").unwrap();
    command
        .args(["-p", "hi", "--config"])
        .arg(env.config_path())
        .env_clear()
        .env("VELOX_CONFIG", &broken);
    let output = tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));

    // Home default.
    let home_config = env.dir.path().join(".config/velox/config.toml");
    std::fs::create_dir_all(home_config.parent().unwrap()).unwrap();
    std::fs::copy(env.config_path(), &home_config).unwrap();
    let output = env.velox(&["-p", "hi"], "").await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_flag_overrides_the_config() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(
            &[
                "-p",
                "hi",
                "--model",
                "local/other",
                "--config",
                &config_arg(&env),
            ],
            "",
        )
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(env.bodies().await[0]["model"], "other");
}

#[tokio::test(flavor = "multi_thread")]
async fn piped_stdin_comes_before_the_argument() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");
    let config = config_arg(&env);

    env.velox(&["-p", "--config", &config], "just stdin\n")
        .await;
    env.velox(
        &["-p", "the question", "--config", &config],
        "some context\n",
    )
    .await;

    let prompts: Vec<_> = env
        .bodies()
        .await
        .iter()
        .map(|body| body["messages"][1]["content"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(prompts, ["just stdin", "some context\n\nthe question"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_prompt_is_a_usage_error() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");

    let output = env.velox(&["-p", "--config", &config_arg(&env)], "").await;

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("no prompt"), "{}", stderr(&output));
    assert_eq!(env.bodies().await, Vec::<Value>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_print_flag_it_is_a_usage_error() {
    let env = Env::answering().await;

    let output = env.velox(&["hi"], "").await;

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("-p"), "{}", stderr(&output));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_config_exits_two_with_file_and_line() {
    let env = Env::answering().await;
    std::fs::write(
        env.config_path(),
        "model = \"local/llama3.2\"\n\nbogus = 1\n",
    )
    .unwrap();

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    let expected = format!("{}:3:1: unknown field `bogus`", env.config_path().display());
    assert!(stderr(&output).contains(&expected), "{}", stderr(&output));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_config_exits_two() {
    let env = Env::answering().await;

    let output = env.velox(&["-p", "hi"], "").await;

    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("no config found at"),
        "{}",
        stderr(&output)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_nobody_offers_exits_two() {
    let env = Env::answering().await;
    env.write_config("local/missing");

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("unknown model `local/missing`"),
        "{}",
        stderr(&output)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_malformed_model_flag_exits_two() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(
            &["-p", "hi", "--model", "nope", "--config", &config_arg(&env)],
            "",
        )
        .await;

    assert_eq!(output.status.code(), Some(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_failure_exits_one_with_empty_stdout() {
    let env = Env::new(ResponseTemplate::new(500).set_body_string("boom")).await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert!(
        stderr(&output).contains("HTTP 500: boom"),
        "{}",
        stderr(&output)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_that_fails_to_load_exits_one() {
    let env = Env::answering().await;
    std::fs::write(
        env.config_path(),
        "model = \"local/llama3.2\"\n[[plugin]]\nid = \"openai-compat\"\n[plugin.config]\nproviders = 3\n",
    )
    .unwrap();

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("plugin `openai-compat` failed to load"),
        "{}",
        stderr(&output)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_velox_does_not_have_exits_one() {
    let env = Env::answering().await;
    std::fs::write(
        env.config_path(),
        "model = \"local/llama3.2\"\n[[plugin]]\nid = \"ghost\"\n",
    )
    .unwrap();

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("unknown plugin `ghost`"),
        "{}",
        stderr(&output)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_listed_twice_is_a_config_error() {
    let env = Env::answering().await;
    std::fs::write(
        env.config_path(),
        "model = \"local/llama3.2\"\n[[plugin]]\nid = \"openai-compat\"\n[[plugin]]\nid = \"openai-compat\"\n",
    )
    .unwrap();

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("listed more than once"),
        "{}",
        stderr(&output)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_call_runs_and_verbose_prints_a_line_for_it() {
    let notes = TempDir::new().unwrap();
    let file = notes.path().join("notes.txt").to_str().unwrap().to_owned();
    std::fs::write(&file, "remember the milk\n").unwrap();
    let env = Env::scripted(vec![reads(&file), answer()]).await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(
            &[
                "-p",
                "-v",
                "what do my notes say?",
                "--config",
                &config_arg(&env),
            ],
            "",
        )
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "Hello\n");
    assert_eq!(
        stderr(&output),
        format!("read {}\n", json!({ "path": file }))
    );
    let bodies = env.bodies().await;
    assert_eq!(bodies.len(), 2);
    let messages = bodies[1]["messages"].as_array().unwrap();
    assert_eq!(messages[2]["tool_calls"][0]["id"], "call_1");
    assert_eq!(
        messages[3],
        json!({ "role": "tool", "tool_call_id": "call_1", "content": "remember the milk\n" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn tool_calls_are_silent_on_stderr_without_verbose() {
    let notes = TempDir::new().unwrap();
    let file = notes.path().join("notes.txt").to_str().unwrap().to_owned();
    std::fs::write(&file, "x").unwrap();
    let env = Env::scripted(vec![reads(&file), answer()]).await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(&["-p", "go", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "Hello\n");
    assert_eq!(stderr(&output), "");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_system_prompt_lists_the_enabled_plugins_and_bash_runs() {
    let env = Env::scripted(vec![runs("echo from bash; exit 4"), answer()]).await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(&["-p", "go", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let bodies = env.bodies().await;
    let system = bodies[0]["messages"][0]["content"].as_str().unwrap();
    assert_eq!(bodies[0]["messages"][0]["role"], "system");
    assert!(system.starts_with("You are velox"), "{system}");
    assert!(system.contains(&format!(
        "Current working directory: {}",
        std::env::current_dir().unwrap().display()
    )));
    let files = system.find("Use `read` to look at a file").unwrap();
    let shell = system.find("`bash` runs a command").unwrap();
    assert!(files < shell, "sections follow config order");
    assert_eq!(
        bodies[1]["messages"][3],
        json!({
            "role": "tool",
            "tool_call_id": "call_1",
            "content": "from bash\n\nCommand exited with code 4",
        })
    );
}
