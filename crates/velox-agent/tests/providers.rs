//! The commands that look at the providers without starting a run: `vx models`, `doctor`,
//! `login`, `logout` and `completions`, against a mock OpenAI-compatible endpoint.

#![cfg(test)]

use std::path::PathBuf;

use assert_cmd::Command;
use serde_json::{Value, json};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A home directory with a config, and an endpoint that lists `a` and `b` as its models.
struct Env {
    dir: TempDir,
    server: MockServer,
}

impl Env {
    async fn new() -> Self {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "data": [{ "id": "a" }, { "id": "b" }] })),
            )
            .mount(&server)
            .await;
        Self {
            dir: TempDir::new().unwrap(),
            server,
        }
    }

    fn config_path(&self) -> PathBuf {
        self.dir.path().join("config.toml")
    }

    fn credentials_path(&self) -> PathBuf {
        self.dir.path().join("data/credentials.json")
    }

    /// A config that has the endpoint as the provider `local`, with `extra` added to the
    /// provider's table and `top` to the top level.
    fn write_config(&self, top: &str, extra: &str) {
        let source = format!(
            "# my config\n{top}\n[[plugin]]\nid = \"files\"\n\n[[plugin]]\nid = \"openai-compat\"\n\n\
             [[plugin.config.providers]]\nid = \"local\"\nbase_url = \"{}/v1\"\n{extra}\n",
            self.server.uri()
        );
        std::fs::write(self.config_path(), source).unwrap();
    }

    /// Makes the config's endpoint one that nobody listens on.
    fn point_at_nothing(&self) {
        let source = std::fs::read_to_string(self.config_path()).unwrap();
        let unreachable = source.replace(&self.server.uri(), "http://127.0.0.1:1");
        std::fs::write(self.config_path(), unreachable).unwrap();
    }

    fn store_credential(&self, provider: &str, key: &str) {
        let path = self.credentials_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, json!({ provider: { "api_key": key } }).to_string()).unwrap();
    }

    fn velox(&self, args: &[&str]) -> Output {
        self.velox_with(args, &[])
    }

    fn velox_with(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut command = Command::cargo_bin("vx").unwrap();
        command
            .args(args)
            .args(["--config", self.config_path().to_str().unwrap()])
            .write_stdin("")
            .env_clear()
            .env("HOME", self.dir.path())
            .env("VELOX_DATA_DIR", self.dir.path().join("data"))
            .envs(env.iter().copied());
        let output = command.output().unwrap();
        Output {
            code: output.status.code(),
            stdout: self.anonymised(&output.stdout),
            stderr: self.anonymised(&output.stderr),
        }
    }

    /// Output with what differs between runs made the same: where the home is, where the endpoint
    /// is and which version this is.
    fn anonymised(&self, bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes)
            .replace(self.dir.path().to_str().unwrap(), "[home]")
            .replace(&self.server.uri(), "http://[endpoint]")
            .replace(env!("CARGO_PKG_VERSION"), "[version]")
    }
}

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

#[tokio::test]
async fn models_lists_what_the_providers_offer() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "");

    let output = env.velox(&["models"]);

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    insta::assert_snapshot!(output.stdout);
}

#[tokio::test]
async fn models_as_json_is_an_array_with_the_address_of_each() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "");

    let output = env.velox(&["models", "--json"]);

    let models: Value = serde_json::from_str(&output.stdout).unwrap();
    let refs: Vec<_> = models
        .as_array()
        .unwrap()
        .iter()
        .map(|model| model["ref"].as_str().unwrap())
        .collect();
    assert_eq!(refs, ["local/a", "local/b"]);
    assert_eq!(models[0]["provider"], "local");
    assert_eq!(models[0]["context_window"], 128_000);
}

#[tokio::test]
async fn models_of_a_provider_the_config_lacks_exit_two() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "");

    let output = env.velox(&["models", "--provider", "nowhere"]);

    assert_eq!(output.code, Some(2));
    assert!(
        output.stderr.contains("no provider `nowhere`"),
        "{}",
        output.stderr
    );
}

#[tokio::test]
async fn models_of_a_provider_that_needs_a_login_exit_two_and_say_how_to_log_in() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "requires_api_key = true");

    let output = env.velox(&["models"]);

    assert_eq!(output.code, Some(2));
    assert_eq!(
        output.stdout,
        "no models to list\n".replace("no models to list\n", "")
    );
    insta::assert_snapshot!(output.stderr);
}

#[tokio::test]
async fn models_of_a_provider_that_cannot_be_reached_exit_one_and_say_why() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "");
    env.point_at_nothing();

    let output = env.velox(&["models"]);

    assert_eq!(output.code, Some(1));
    assert!(
        output
            .stderr
            .contains("provider `local` could not list its models"),
        "{}",
        output.stderr
    );
}

#[tokio::test]
async fn doctor_finds_nothing_wrong_with_a_working_setup() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "");

    let output = env.velox(&["doctor"]);

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    insta::assert_snapshot!(output.stdout);
}

#[tokio::test]
async fn doctor_names_each_problem_with_the_command_that_fixes_it() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "requires_api_key = true");

    let output = env.velox(&["doctor"]);

    assert_eq!(output.code, Some(1));
    insta::assert_snapshot!(output.stdout);
}

#[tokio::test]
async fn doctor_says_when_a_provider_cannot_be_reached() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "");
    env.point_at_nothing();

    let output = env.velox(&["doctor"]);

    assert_eq!(output.code, Some(1));
    assert!(
        output
            .stdout
            .contains("provider `local` could not list its models"),
        "{}",
        output.stdout
    );
    assert!(
        output
            .stdout
            .contains("fix: check that the provider is reachable")
    );
}

#[tokio::test]
async fn doctor_without_a_config_points_to_setup() {
    let env = Env::new().await;

    let output = env.velox(&["doctor"]);

    assert_eq!(output.code, Some(1));
    insta::assert_snapshot!(output.stdout);
}

#[tokio::test]
async fn doctor_reports_the_line_of_a_config_that_does_not_parse() {
    let env = Env::new().await;
    std::fs::write(env.config_path(), "model = \"a/b\"\nthinking = [\n").unwrap();

    let output = env.velox(&["doctor"]);

    assert_eq!(output.code, Some(1));
    insta::assert_snapshot!(output.stdout);
}

#[tokio::test]
async fn login_adds_a_preset_to_the_config_and_stores_the_exported_key() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "");

    let output = env.velox_with(&["login", "anthropic"], &[("ANTHROPIC_API_KEY", "sk-ant")]);

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    let credentials: Value =
        serde_json::from_str(&std::fs::read_to_string(env.credentials_path()).unwrap()).unwrap();
    assert_eq!(credentials["anthropic"]["api_key"], "sk-ant");
    insta::assert_snapshot!(
        env.anonymised(
            std::fs::read_to_string(env.config_path())
                .unwrap()
                .as_bytes()
        )
    );
}

#[tokio::test]
async fn login_without_a_terminal_or_an_exported_key_changes_nothing_and_says_what_to_do() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "");
    let before = std::fs::read_to_string(env.config_path()).unwrap();

    let output = env.velox(&["login", "anthropic"]);

    assert_eq!(output.code, Some(1));
    assert!(
        output.stderr.contains("export the API key"),
        "{}",
        output.stderr
    );
    assert_eq!(std::fs::read_to_string(env.config_path()).unwrap(), before);
    assert!(!env.credentials_path().exists());
}

#[tokio::test]
async fn login_to_a_provider_nobody_has_lists_the_ones_to_choose_from() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "");

    let output = env.velox(&["login", "nowhere"]);

    assert_eq!(output.code, Some(2));
    assert!(
        output.stderr.contains("choose one of: anthropic"),
        "{}",
        output.stderr
    );
}

#[tokio::test]
async fn login_without_a_name_and_a_terminal_asks_for_one() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "");

    let output = env.velox(&["login"]);

    assert_eq!(output.code, Some(2));
    assert!(
        output.stderr.contains("vx login anthropic"),
        "{}",
        output.stderr
    );
}

#[tokio::test]
async fn logout_forgets_the_credential_and_a_second_logout_says_there_is_none() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "requires_api_key = true");
    env.store_credential("local", "sk-local");

    let first = env.velox(&["logout", "local"]);
    let second = env.velox(&["logout", "local"]);

    assert_eq!(first.code, Some(0), "{}", first.stderr);
    let credentials: Value =
        serde_json::from_str(&std::fs::read_to_string(env.credentials_path()).unwrap()).unwrap();
    assert_eq!(credentials, json!({}));
    assert_eq!(second.code, Some(2));
    assert!(
        second.stderr.contains("not logged in to local"),
        "{}",
        second.stderr
    );
}

#[tokio::test]
async fn completions_know_the_plugins_and_models_of_the_config() {
    let env = Env::new().await;
    env.write_config("model = \"local/a\"", "");

    let output = env.velox(&["completions", "zsh"]);

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    assert!(
        output.stdout.contains("#compdef vx"),
        "completion must target the vx executable: {}",
        output.stdout
    );
    for wanted in [
        "openai-compat",
        "files",
        "local/a",
        "local/b",
        "anthropic",
        "doctor",
    ] {
        assert!(output.stdout.contains(wanted), "{wanted} is missing");
    }
}

#[tokio::test]
async fn completions_without_a_config_still_complete_the_command_line() {
    let env = Env::new().await;

    let output = env.velox(&["completions", "bash"]);

    assert_eq!(output.code, Some(0));
    assert!(output.stdout.contains("doctor"));
    assert!(
        output.stderr.contains("completing without the config"),
        "{}",
        output.stderr
    );
}
