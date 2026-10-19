//! `velox -p` against a mock Messages API: the `anthropic` plugin through the real binary,
//! with the API key from the credential store.

#![cfg(test)]

use std::os::unix::fs::PermissionsExt;

use assert_cmd::Command;
use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ANSWER: &str = concat!(
    "event: message_start\n",
    "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":9,\"output_tokens\":1}}}\n\n",
    "event: content_block_start\n",
    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello from Claude\"}}\n\n",
    "event: content_block_stop\n",
    "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\n",
    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n",
    "event: message_stop\n",
    "data: {\"type\":\"message_stop\"}\n\n",
);

#[tokio::test(flavor = "multi_thread")]
async fn claude_answers_with_the_stored_api_key() {
    let server = MockServer::start().await;
    let models = json!({
        "data": [{
            "id": "claude-sonnet-4-6",
            "display_name": "Claude Sonnet 4.6",
            "max_input_tokens": 200_000,
            "max_tokens": 64_000,
            "capabilities": null,
        }],
        "has_more": false,
    });
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("x-api-key", "sk-ant-test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(models))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", "sk-ant-test"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(ANSWER, "text/event-stream"))
        .expect(1)
        .mount(&server)
        .await;
    let dir = TempDir::new().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let credentials = data.join("credentials.json");
    std::fs::write(&credentials, r#"{"anthropic":{"api_key":"sk-ant-test"}}"#).unwrap();
    std::fs::set_permissions(&credentials, std::fs::Permissions::from_mode(0o600)).unwrap();
    let config = dir.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "model = \"anthropic/claude-sonnet-4-6\"\n\n[[plugin]]\nid = \"anthropic\"\n[plugin.config]\nbase_url = \"{}\"\n",
            server.uri()
        ),
    )
    .unwrap();
    let mut command = Command::cargo_bin("velox").unwrap();
    command
        .args(["-p", "hi", "--config"])
        .arg(&config)
        .env_clear()
        .env("HOME", dir.path())
        .env("VELOX_DATA_DIR", &data);

    let output = tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Hello from Claude\n"
    );
    assert_eq!(stderr, "");
}
