//! `vx -p` end to end: the real binary against a mock Chat Completions endpoint.

#![cfg(test)]

use std::path::PathBuf;
use std::time::Duration;

use assert_cmd::Command;
use serde_json::{Value, json};
use tempfile::TempDir;
use velox_protocol::{Message, StopReason};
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
    calls("read", &json!({ "path": path }))
}

/// A model turn that calls `bash` with `command`.
fn runs(command: &str, timeout_seconds: u32) -> ResponseTemplate {
    calls(
        "bash",
        &json!({ "command": command, "timeout_seconds": timeout_seconds }),
    )
}

/// A model turn that calls the tool `name` with `args`, as the call `call_1`.
fn calls(name: &str, args: &Value) -> ResponseTemplate {
    let call = json!({
        "choices": [{ "delta": { "tool_calls": [{
            "index": 0,
            "id": "call_1",
            "function": { "name": name, "arguments": args.to_string() },
        }]}}]
    });
    let body = format!(
        "data: {call}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n"
    );
    ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
}

/// A model turn that answers `text`.
fn says(text: &str) -> ResponseTemplate {
    let delta = json!({ "choices": [{ "delta": { "content": text }, "finish_reason": "stop" }] });
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {delta}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

/// A model turn that answers `text` and reports spending `input` and `output` tokens.
fn says_spending(text: &str, input: u64, output: u64) -> ResponseTemplate {
    let delta = json!({ "choices": [{ "delta": { "content": text }, "finish_reason": "stop" }] });
    let usage =
        json!({ "choices": [], "usage": { "prompt_tokens": input, "completion_tokens": output } });
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {delta}\n\ndata: {usage}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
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
        self.write_config_with(model, "", "");
    }

    /// Like [`write_config`](Self::write_config), with `top` added to the top level of the file
    /// and `provider` to the `local` provider's table.
    fn write_config_with(&self, model: &str, top: &str, provider: &str) {
        let config = format!(
            r#"model = "{model}"
{top}
[[plugin]]
id = "files"

[[plugin]]
id = "shell"

[[plugin]]
id = "openai-compat"

[[plugin.config.providers]]
id = "local"
base_url = "{}/v1"
{provider}
models = ["llama3.2", "other"]
"#,
            self.server.uri()
        );
        std::fs::write(self.config_path(), config).unwrap();
    }

    /// Runs `velox` with the given args and stdin, isolated from the real home directory.
    async fn velox(&self, args: &[&str], stdin: &str) -> std::process::Output {
        let mut command = Command::cargo_bin("vx").unwrap();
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
    let mut command = Command::cargo_bin("vx").unwrap();
    command
        .args(["-p", "hi"])
        .env_clear()
        .env("VELOX_CONFIG", env.config_path())
        .env("VELOX_DATA_DIR", env.dir.path().join("data"))
        .env("VELOX_CACHE_DIR", env.dir.path().join("cache"));
    let output = tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));

    // The flag beats the env var.
    let mut command = Command::cargo_bin("vx").unwrap();
    command
        .args(["-p", "hi", "--config"])
        .arg(env.config_path())
        .env_clear()
        .env("VELOX_CONFIG", &broken)
        .env("VELOX_DATA_DIR", env.dir.path().join("data"))
        .env("VELOX_CACHE_DIR", env.dir.path().join("cache"));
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
async fn without_a_terminal_interactive_mode_fails_cleanly() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");

    let output = tokio::task::spawn_blocking({
        let home = env.dir.path().to_path_buf();
        let data = home.join("data");
        let config = env.config_path();
        move || {
            Command::cargo_bin("vx")
                .unwrap()
                .args(["hi"])
                .env_clear()
                .env("HOME", home)
                .env("VELOX_CONFIG", config)
                .env("VELOX_DATA_DIR", data)
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();

    // There is no terminal to run the TUI on, so it gives up with a message instead of
    // drawing on a pipe.
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("terminal"), "{}", stderr(&output));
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
    let error = stderr(&output);
    assert!(error.contains("no config found at"), "{error}");
    assert!(error.contains("`vx setup`"), "{error}");
    assert!(error.contains("`vx docs config`"), "{error}");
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
    let env = Env::new(ResponseTemplate::new(400).set_body_string("boom")).await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert!(
        stderr(&output).contains("HTTP 400: boom"),
        "{}",
        stderr(&output)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_credential_the_provider_rejects_exits_two() {
    let env = Env::new(ResponseTemplate::new(401).set_body_string("bad key")).await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("vx login local"),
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
    let env = Env::scripted(vec![runs("echo from bash; exit 4", 10), answer()]).await;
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

#[tokio::test(flavor = "multi_thread")]
async fn a_bash_timeout_returns_output_to_the_model_and_the_run_continues() {
    let env = Env::scripted(vec![runs("echo before; sleep 5", 1), answer()]).await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(&["-p", "go", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "Hello\n");
    let bodies = env.bodies().await;
    assert_eq!(bodies.len(), 2);
    assert_eq!(
        bodies[1]["messages"][3],
        json!({
            "role": "tool",
            "tool_call_id": "call_1",
            "content": "before\n\nCommand timed out after 1s",
        })
    );
}

impl Env {
    fn sessions_dir(&self) -> PathBuf {
        self.dir.path().join("data/sessions")
    }

    /// Every session file written so far.
    fn session_files(&self) -> Vec<PathBuf> {
        let Ok(cwd_dirs) = std::fs::read_dir(self.sessions_dir()) else {
            return Vec::new();
        };
        cwd_dirs
            .flat_map(|dir| std::fs::read_dir(dir.unwrap().path()).unwrap())
            .map(|file| file.unwrap().path())
            .collect()
    }

    /// `role: content` for each non-system message of the `index`th request.
    async fn conversation(&self, index: usize) -> Vec<String> {
        self.bodies().await[index]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .skip(1)
            .map(|message| {
                format!(
                    "{}: {}",
                    message["role"].as_str().unwrap(),
                    message["content"].as_str().unwrap()
                )
            })
            .collect()
    }
}

/// The id in a session file's name, `<time>_<id>.jsonl`.
fn session_id(file: &std::path::Path) -> String {
    let name = file.file_stem().unwrap().to_str().unwrap();
    name.split_once('_').unwrap().1.to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn continue_sends_the_earlier_run_along_with_the_new_prompt() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");
    let config = config_arg(&env);

    env.velox(&["-p", "first", "--config", &config], "").await;
    let output = env
        .velox(&["-p", "-c", "second", "--config", &config], "")
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        env.conversation(1).await,
        ["user: first", "assistant: Hello", "user: second"]
    );
    assert_eq!(env.session_files().len(), 1, "continuing reuses the file");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_continue_every_run_is_its_own_session() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");
    let config = config_arg(&env);

    env.velox(&["-p", "first", "--config", &config], "").await;
    env.velox(&["-p", "second", "--config", &config], "").await;

    assert_eq!(env.conversation(1).await, ["user: second"]);
    assert_eq!(env.session_files().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn continue_in_a_directory_without_sessions_starts_one() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(&["-p", "-c", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(env.session_files().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn session_continues_the_one_with_that_id() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");
    let config = config_arg(&env);
    env.velox(&["-p", "first", "--config", &config], "").await;
    let id = session_id(&env.session_files()[0]);
    env.velox(&["-p", "unrelated", "--config", &config], "")
        .await;

    let output = env
        .velox(&["-p", "--session", &id, "again", "--config", &config], "")
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        env.conversation(2).await,
        ["user: first", "assistant: Hello", "user: again"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn no_session_writes_nothing_and_continue_does_not_see_it() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");
    let config = config_arg(&env);

    let output = env
        .velox(&["-p", "--no-session", "secret", "--config", &config], "")
        .await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(!env.sessions_dir().exists());

    env.velox(&["-p", "-c", "next", "--config", &config], "")
        .await;
    assert_eq!(env.conversation(1).await, ["user: next"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_session_uses_its_model_unless_the_flag_says_otherwise() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");
    let config = config_arg(&env);
    env.velox(
        &["-p", "a", "--model", "local/other", "--config", &config],
        "",
    )
    .await;

    env.velox(&["-p", "-c", "b", "--config", &config], "").await;
    env.velox(
        &[
            "-p",
            "-c",
            "c",
            "--model",
            "local/llama3.2",
            "--config",
            &config,
        ],
        "",
    )
    .await;

    let models: Vec<_> = env
        .bodies()
        .await
        .iter()
        .map(|body| body["model"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(models, ["other", "other", "llama3.2"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_another_process_has_open_is_continued_in_a_copy() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");
    let config = config_arg(&env);
    env.velox(&["-p", "first", "--config", &config], "").await;
    let original = env.session_files().remove(0);
    let held = std::fs::File::options()
        .append(true)
        .open(&original)
        .unwrap();
    held.lock().unwrap();
    let original_bytes = std::fs::read(&original).unwrap();

    let output = env
        .velox(&["-p", "-c", "second", "--config", &config], "")
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "Hello\n");
    assert!(
        stderr(&output).contains("another velox process"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        env.conversation(1).await,
        ["user: first", "assistant: Hello", "user: second"],
        "the copy carries the held session's history"
    );
    assert_eq!(env.session_files().len(), 2);
    assert_eq!(
        std::fs::read(&original).unwrap(),
        original_bytes,
        "the held session is left alone"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_session_id_is_a_usage_error() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(
            &[
                "-p",
                "--session",
                "nope",
                "hi",
                "--config",
                &config_arg(&env),
            ],
            "",
        )
        .await;

    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("no session `nope`"),
        "{}",
        stderr(&output)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_flags_exclude_each_other() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(
            &[
                "-p",
                "-c",
                "--no-session",
                "hi",
                "--config",
                &config_arg(&env),
            ],
            "",
        )
        .await;

    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("cannot be used with"),
        "{}",
        stderr(&output)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_half_written_last_line_is_dropped_with_a_warning_and_the_run_goes_on() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");
    let config = config_arg(&env);
    env.velox(&["-p", "first", "--config", &config], "").await;
    let file = env.session_files().remove(0);
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str("{\"type\":\"mess");
    std::fs::write(&file, text).unwrap();

    let output = env
        .velox(&["-p", "-c", "second", "--config", &config], "")
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("was cut short"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        env.conversation(1).await,
        ["user: first", "assistant: Hello", "user: second"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_without_a_stored_credential_exits_two_before_any_request() {
    let env = Env::answering().await;
    env.write_config_with("local/llama3.2", "", "requires_api_key = true");

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    assert_eq!(
        stderr(&output),
        "vx: no credential for local: run `vx login local`, or /login in the TUI\n"
    );
    assert_eq!(env.bodies().await, Vec::<Value>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_stored_credential_is_sent_to_the_endpoint() {
    let env = Env::answering().await;
    env.write_config_with("local/llama3.2", "", "requires_api_key = true");
    let data = env.dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("credentials.json"),
        r#"{"local": {"api_key": "sk-1"}}"#,
    )
    .unwrap();

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let requests = env.server.received_requests().await.unwrap();
    let authorization = requests[0].headers.get("authorization").unwrap();
    assert_eq!(authorization.to_str().unwrap(), "Bearer sk-1");
}

const QUICK_RETRIES: &str = "\n[retry]\nattempts = 3\nbase_delay = \"10ms\"\n";

#[tokio::test(flavor = "multi_thread")]
async fn a_transient_failure_is_retried_and_the_run_succeeds() {
    let env = Env::scripted(vec![
        ResponseTemplate::new(503).set_body_string("busy"),
        answer(),
    ])
    .await;
    env.write_config_with("local/llama3.2", QUICK_RETRIES, "");

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "Hello\n");
    assert_eq!(env.bodies().await.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_that_outlasts_the_retries_exits_one() {
    let env = Env::new(ResponseTemplate::new(503).set_body_string("busy")).await;
    env.write_config_with("local/llama3.2", QUICK_RETRIES, "");

    let output = env
        .velox(&["-p", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert!(
        stderr(&output).contains("HTTP 503: busy"),
        "{}",
        stderr(&output)
    );
    assert_eq!(env.bodies().await.len(), 3, "one try and two retries");
}

/// Sends the signal `name` to `target`, a pid or, negated, a process group.
fn kill(name: &str, target: &str) {
    let sent = std::process::Command::new("kill")
        .args(["-s", name, "--", target])
        .status()
        .unwrap();
    assert!(sent.success());
}

/// A `vx -p` that is still running, to be sent signals.
struct Running(std::process::Child);

impl Running {
    fn signal(&self, name: &str) {
        kill(name, &self.0.id().to_string());
    }

    /// Sends `name` to every process of the job, as the terminal does on Ctrl+C.
    fn signal_job(&self, name: &str) {
        kill(name, &format!("-{}", self.0.id()));
    }

    /// Waits for the process to exit; it should not take long.
    async fn exit(self) -> std::process::Output {
        let waiting = tokio::task::spawn_blocking(move || self.0.wait_with_output().unwrap());
        tokio::time::timeout(Duration::from_secs(10), waiting)
            .await
            .expect("velox exits after the signal")
            .unwrap()
    }
}

impl Env {
    /// Starts `vx -p go` on the standard config, without waiting for it. It is a job of its own,
    /// in a process group it leads, as a shell starts a command.
    fn start(&self) -> Running {
        use std::os::unix::process::CommandExt as _;

        let program = Command::cargo_bin("vx").unwrap();
        let child = std::process::Command::new(program.get_program())
            .process_group(0)
            .args(["-p", "go", "--config", &config_arg(self)])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .env_clear()
            .env("HOME", self.dir.path())
            .env("VELOX_DATA_DIR", self.dir.path().join("data"))
            .spawn()
            .unwrap();
        Running(child)
    }

    /// The session file's messages, as `role` or `role:stop_reason` for an assistant message.
    fn session_roles(&self) -> Vec<String> {
        let file = std::fs::read_to_string(&self.session_files()[0]).unwrap();
        file.lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|line| line["type"] == "message")
            .map(|line| {
                let message = &line["message"];
                match message["stop_reason"].as_str() {
                    Some(reason) => format!("{}:{reason}", message["role"].as_str().unwrap()),
                    None => message["role"].as_str().unwrap().to_owned(),
                }
            })
            .collect()
    }
}

/// Waits until `check` holds.
async fn eventually(what: &str, check: impl Fn() -> bool) {
    for _ in 0..500 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sigint_aborts_a_request_in_flight_and_exits_130() {
    let env = Env::new(answer().set_delay(Duration::from_mins(1))).await;
    env.write_config("local/llama3.2");
    let running = env.start();
    while env.bodies().await.is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    running.signal("INT");
    let output = running.exit().await;

    assert_eq!(output.status.code(), Some(130), "{}", stderr(&output));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("aborted"), "{}", stderr(&output));
    assert_eq!(env.session_roles(), ["user", "assistant:aborted"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn ctrl_c_during_bash_aborts_the_run_and_leaves_nothing_the_command_started_running() {
    let marker_dir = TempDir::new().unwrap();
    let pid_file = marker_dir.path().join("pid");
    let command = format!("sleep 60 & echo $! > {} && wait", pid_file.display());
    let env = Env::new(runs(&command, 30)).await;
    env.write_config("local/llama3.2");
    let running = env.start();
    let pid = || {
        std::fs::read_to_string(&pid_file)
            .ok()
            .filter(|pid| pid.ends_with('\n'))
    };
    eventually("the command to start", || pid().is_some()).await;
    let sleep = pid().unwrap().trim().to_owned();

    running.signal_job("INT");
    let output = running.exit().await;

    assert_eq!(output.status.code(), Some(130), "{}", stderr(&output));
    assert!(stderr(&output).contains("aborted"), "{}", stderr(&output));
    let is_running = || {
        std::process::Command::new("kill")
            .args(["-0", &sleep])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    eventually("the command's sleep to be gone", || !is_running()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sigterm_stops_a_running_tool_and_leaves_a_valid_session() {
    let marker_dir = TempDir::new().unwrap();
    let started = marker_dir.path().join("started");
    let command = format!("touch {} && sleep 60", started.display());
    let env = Env::new(runs(&command, 10)).await;
    env.write_config("local/llama3.2");
    let running = env.start();
    eventually("the tool to start", || started.exists()).await;

    running.signal("TERM");
    let output = running.exit().await;

    assert_eq!(output.status.code(), Some(130), "{}", stderr(&output));
    assert_eq!(stdout(&output), "");
    assert_eq!(
        env.session_roles(),
        ["user", "assistant:tool_use", "tool_result"],
        "the call the model made is answered"
    );
    assert_eq!(env.bodies().await.len(), 1, "the run did not ask for more");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_naming_a_skill_sends_its_instructions_and_the_rest() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");
    let skill_dir = env.dir.path().join(".agents/skills/review");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: review\ndescription: Reviews code\n---\n\nLook closely.\n",
    )
    .unwrap();

    let output = env
        .velox(
            &["-p", "/review src/lib.rs", "--config", &config_arg(&env)],
            "",
        )
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let sent = env.conversation(0).await;
    let [user] = &sent[..] else {
        panic!("one message: {sent:?}");
    };
    assert!(user.starts_with("user: <skill name=\"review\""), "{user}");
    assert!(
        user.ends_with("Look closely.\n</skill>\n\nsrc/lib.rs"),
        "{user}"
    );
}

/// Each line of `output`'s stdout, parsed as the session file's `Message` form.
fn json_messages(output: &std::process::Output) -> Vec<Message> {
    stdout(output)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn json_prints_one_line_per_message_appended_and_nothing_else() {
    let notes = TempDir::new().unwrap();
    let file = notes.path().join("notes.txt").to_str().unwrap().to_owned();
    std::fs::write(&file, "remember the milk\n").unwrap();
    let env = Env::scripted(vec![reads(&file), answer()]).await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(&["-p", "--json", "go", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let messages = json_messages(&output);
    let [user, call, result, answer] = &messages[..] else {
        panic!("four messages: {messages:?}");
    };
    assert_eq!(user, &Message::user("go"));
    assert!(
        matches!(call, Message::Assistant(message) if message.stop_reason == StopReason::ToolUse)
    );
    assert!(matches!(result, Message::ToolResult { .. }));
    assert!(matches!(answer, Message::Assistant(message) if message.text() == "Hello"));
}

#[tokio::test(flavor = "multi_thread")]
async fn json_keeps_the_exit_code_of_a_failure() {
    let env = Env::new(ResponseTemplate::new(400).set_body_string("boom")).await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(&["-p", "--json", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(json_messages(&output)[0], Message::user("hi"));
    assert!(stderr(&output).contains("HTTP 400: boom"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_appended_system_prompt_comes_after_the_usual_one() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(
            &[
                "-p",
                "--append-system-prompt",
                "You are a scout.",
                "hi",
                "--config",
                &config_arg(&env),
            ],
            "",
        )
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let bodies = env.bodies().await;
    let system = bodies[0]["messages"][0]["content"].as_str().unwrap();
    assert!(system.starts_with("You are velox"), "{system}");
    assert!(system.ends_with("\n\nYou are a scout."), "{system}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_thinking_level_is_a_usage_error() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(
            &[
                "-p",
                "--thinking",
                "lots",
                "hi",
                "--config",
                &config_arg(&env),
            ],
            "",
        )
        .await;

    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("unknown thinking level `lots`"),
        "{}",
        stderr(&output)
    );
    assert_eq!(env.bodies().await, Vec::<Value>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_file_is_written_where_it_says_and_resumed_from_there() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");
    let config = config_arg(&env);
    let file = env.dir.path().join("elsewhere/agent.jsonl");
    let file_arg = file.to_str().unwrap();

    let first = env
        .velox(
            &[
                "-p",
                "--session-file",
                file_arg,
                "first",
                "--config",
                &config,
            ],
            "",
        )
        .await;
    let second = env
        .velox(
            &[
                "-p",
                "--session-file",
                file_arg,
                "second",
                "--config",
                &config,
            ],
            "",
        )
        .await;

    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    assert_eq!(second.status.code(), Some(0), "{}", stderr(&second));
    assert!(file.is_file());
    assert_eq!(
        env.conversation(1).await,
        ["user: first", "assistant: Hello", "user: second"]
    );
    assert_eq!(
        env.session_files(),
        Vec::<PathBuf>::new(),
        "not in the list"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_file_excludes_the_other_session_flags() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(
            &[
                "-p",
                "--session-file",
                "a.jsonl",
                "--no-session",
                "hi",
                "--config",
                &config_arg(&env),
            ],
            "",
        )
        .await;

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("cannot be used with"));
}

#[tokio::test(flavor = "multi_thread")]
async fn choosing_a_session_needs_the_interactive_mode() {
    let env = Env::answering().await;
    env.write_config("local/llama3.2");

    let output = env
        .velox(&["-p", "-r", "hi", "--config", &config_arg(&env)], "")
        .await;

    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("choosing a session needs the interactive mode"),
        "{}",
        stderr(&output)
    );
}

/// The messages saved in the session file at `path`.
fn saved_messages(path: &std::path::Path) -> Vec<Message> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter_map(|line| {
            let entry: Value = serde_json::from_str(line).unwrap();
            let message = entry.get("message")?;
            Some(serde_json::from_value(message.clone()).unwrap())
        })
        .collect()
}

/// The names of the tools a request offered the model.
fn offered(body: &Value) -> Vec<&str> {
    body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_delegates_to_a_scout_that_answers_through_a_child_vx() {
    let task = "Find where retries are decided.";
    let env = Env::scripted(vec![
        calls("subagent", &json!({ "agent": "scout", "task": task })),
        says_spending("Retries are decided in retry.rs.", 10, 5),
        says("The scout found it."),
    ])
    .await;
    env.write_config_with("local/llama3.2", "[[plugin]]\nid = \"subagents\"\n", "");
    let session = env.dir.path().join("parent.jsonl");

    let output = env
        .velox(
            &[
                "-p",
                "--session-file",
                session.to_str().unwrap(),
                "where are retries decided?",
                "--config",
                &config_arg(&env),
            ],
            "",
        )
        .await;

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "The scout found it.\n");
    let bodies = env.bodies().await;
    assert_eq!(bodies.len(), 3, "the parent, the scout, the parent again");
    assert!(offered(&bodies[0]).contains(&"subagent"));
    let scout = &bodies[1];
    assert!(
        !offered(scout).contains(&"subagent"),
        "a subagent can't start subagents"
    );
    let system = scout["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("# You are a subagent"), "{system}");
    assert!(system.contains("# Scout"), "{system}");
    assert_eq!(
        scout["messages"][1],
        json!({ "role": "user", "content": task })
    );
    let returned = bodies[2]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool")
        .unwrap();
    assert_eq!(returned["content"], "Retries are decided in retry.rs.");
    let saved = saved_messages(&session)
        .into_iter()
        .find_map(|message| {
            let Message::ToolResult { result, .. } = message else {
                return None;
            };
            Some(result)
        })
        .unwrap();
    let usage = saved
        .usage
        .expect("the scout's spend is saved with its result");
    assert_eq!((usage.input, usage.output), (10, 5));
    let transcript =
        std::fs::read_to_string(env.dir.path().join("parent.subagents/call_1.jsonl")).unwrap();
    assert!(
        transcript.contains("Retries are decided in retry.rs."),
        "{transcript}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subagent_stops_once_the_velox_that_started_it_is_gone() {
    use std::io::BufRead as _;

    let env = Env::new(answer().set_delay(Duration::from_mins(1))).await;
    env.write_config("local/llama3.2");
    let vx = Command::cargo_bin("vx").unwrap().get_program().to_owned();
    // A stand-in for the velox that starts it: a shell that says the subagent's pid.
    let mut parent = std::process::Command::new("/bin/bash")
        .arg("-c")
        .arg(
            r#""$0" -p go --no-session --config "$1" < /dev/null > /dev/null 2>&1 & echo $!; wait"#,
        )
        .arg(vx)
        .arg(config_arg(&env))
        .stdout(std::process::Stdio::piped())
        .env_clear()
        .env("HOME", env.dir.path())
        .env("VELOX_DATA_DIR", env.dir.path().join("data"))
        .env("VELOX_SUBAGENT", "1")
        .spawn()
        .unwrap();
    let mut pid = String::new();
    std::io::BufReader::new(parent.stdout.take().unwrap())
        .read_line(&mut pid)
        .unwrap();
    let pid = pid.trim().to_owned();
    while env.bodies().await.is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    parent.kill().unwrap();
    parent.wait().unwrap();

    eventually("the subagent to stop", || {
        !std::process::Command::new("kill")
            .args(["-0", &pid])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    })
    .await;
}
