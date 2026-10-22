//! Editing the config file keeps what the user wrote.

#![cfg(test)]

use serde_json::json;
use velox_core::{Config, ConfigFile, ModelRef};
use velox_protocol::ThinkingLevel;

fn edit(source: &str, change: impl FnOnce(&mut ConfigFile)) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, source).unwrap();
    let mut file = ConfigFile::open(&path).unwrap();
    change(&mut file);
    file.save().unwrap();
    std::fs::read_to_string(&path).unwrap()
}

fn model() -> ModelRef {
    "anthropic/claude-sonnet".parse().unwrap()
}

#[test]
fn a_first_run_writes_a_whole_config() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deep/er/config.toml");
    let mut file = ConfigFile::open(&path).unwrap();
    file.ensure_plugin("files");
    file.ensure_plugin("shell");
    file.enable_plugin("compat");
    file.set_plugin_config(
        "compat",
        &json!({"providers": [{
            "id": "ollama",
            "base_url": "http://localhost:11434/v1",
            "models": ["llama3.2", "qwen"],
            "requires_api_key": false,
        }]}),
    );
    file.set_default_model(&"ollama/llama3.2".parse().unwrap(), ThinkingLevel::Off);
    file.save().unwrap();

    insta::assert_snapshot!(std::fs::read_to_string(&path).unwrap());
    let config = Config::load(&path).unwrap();
    assert_eq!(config.model.unwrap().to_string(), "ollama/llama3.2");
    assert_eq!(config.thinking, Some(ThinkingLevel::Off));
    assert_eq!(config.plugins.len(), 3);
}

#[test]
fn what_the_user_wrote_survives_a_rerun() {
    let source = r#"# my velox
model = "openai/gpt-5"   # my usual
thinking = "low"

[retry]
attempts = 7

[[plugin]]
id = "shell"
enabled = false   # no shell for me
hook_timeout = "5s"

[[plugin]]
id = "third-party"
source = { crate = "velox-plugin-lint", version = "0.2" }

[[plugin]]
id = "anthropic"
[plugin.config]
cache_retention = "long"
"#;

    let edited = edit(source, |file| {
        file.ensure_plugin("files");
        file.ensure_plugin("shell");
        file.enable_plugin("anthropic");
        file.set_default_model(&model(), ThinkingLevel::High);
    });

    insta::assert_snapshot!(edited);
}

#[test]
fn enabling_a_plugin_turns_on_one_that_was_turned_off() {
    let edited = edit("[[plugin]]\nid = \"openai\"\nenabled = false\n", |file| {
        file.enable_plugin("openai");
    });

    assert_eq!(edited, "[[plugin]]\nid = \"openai\"\nenabled = true\n");
}

#[test]
fn a_file_that_is_not_toml_is_an_error_with_a_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "model = \"a/b\"\n[[plugin\n").unwrap();

    let error = ConfigFile::open(&path).unwrap_err();

    assert!(error.to_string().contains("config.toml:2:"), "{error}");
}
