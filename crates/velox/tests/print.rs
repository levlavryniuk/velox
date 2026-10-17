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

impl Env {
    async fn new(response: ResponseTemplate) -> Self {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(response)
            .mount(&server)
            .await;
        Self {
            dir: TempDir::new().unwrap(),
            server,
        }
    }

    async fn answering() -> Self {
        Self::new(ResponseTemplate::new(200).set_body_raw(ANSWER, "text/event-stream")).await
    }

    fn config_path(&self) -> PathBuf {
        self.dir.path().join("config.toml")
    }

    /// Writes the standard config, with `model` as the active model.
    fn write_config(&self, model: &str) {
        let config = format!(
            r#"model = "{model}"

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
    assert_eq!(
        bodies[0]["messages"],
        json!([{"role": "user", "content": "hi"}])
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
        .map(|body| body["messages"][0]["content"].as_str().unwrap().to_owned())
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
