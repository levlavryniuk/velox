//! Editing the config file keeps what the user wrote.

#![cfg(test)]

use serde_json::json;
use velox_engine::{CargoSource, Config, ConfigError, ConfigFile, ModelRef, PluginSource};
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

#[test]
fn a_file_that_cannot_be_written_is_a_write_error() {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("blocked");
    let mut file = ConfigFile::open(&blocked.join("config.toml")).unwrap();
    file.ensure_plugin("files");
    std::fs::write(&blocked, "a file where the directory should be").unwrap();

    let error = file.save().unwrap_err();

    assert!(matches!(error, ConfigError::Write { .. }), "{error:?}");
    assert!(error.to_string().starts_with("cannot write "), "{error}");
}

fn cargo_source(name: &str, version: Option<&str>) -> CargoSource {
    CargoSource {
        crate_name: Some(name.to_owned()),
        version: version.map(str::to_owned),
        git: None,
        rev: None,
        tag: None,
        branch: None,
        bin: name.to_owned(),
    }
}

fn crate_source(name: &str, version: Option<&str>) -> PluginSource {
    PluginSource::Cargo(cargo_source(name, version))
}

#[test]
fn a_third_party_plugin_is_added_last_with_the_source_it_came_from() {
    let source = "[[plugin]]\nid = \"files\"\n";

    let edited = edit(source, |file| {
        file.set_plugin_source("lint", &crate_source("velox-lint", Some("0.2")));
        file.set_plugin_config("lint", &json!({"strict": true}));
    });

    assert_eq!(
        edited,
        "[[plugin]]\nid = \"files\"\n\n[[plugin]]\nid = \"lint\"\nsource = { crate = \"velox-lint\", version = \"0.2\" }\n\n[plugin.config]\nstrict = true\n"
    );
}

#[test]
fn a_source_names_its_executable_only_when_it_is_not_the_crate() {
    let git = PluginSource::Cargo(CargoSource {
        crate_name: None,
        git: Some("https://example.com/lint.git".to_owned()),
        tag: Some("v1".to_owned()),
        bin: "lint-plugin".to_owned(),
        ..cargo_source("unused", None)
    });

    let edited = edit("", |file| {
        file.set_plugin_source("lint", &git);
        file.set_plugin_source("other", &crate_source("velox-other", None));
    });

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, &edited).unwrap();
    let config = Config::load(&path).unwrap();
    assert_eq!(config.plugins[0].source.as_ref(), Some(&git));
    assert!(edited.contains("source = { git = \"https://example.com/lint.git\", tag = \"v1\", bin = \"lint-plugin\" }"), "{edited}");
    assert!(
        edited.contains("source = { crate = \"velox-other\" }"),
        "{edited}"
    );
}

#[test]
fn removing_a_plugin_deletes_its_entry_and_nothing_else() {
    let source = "model = \"a/b\"\n\n[[plugin]]\nid = \"files\"\n\n[[plugin]]\nid = \"lint\"\n[plugin.config]\nstrict = true\n\n[[plugin]]\nid = \"shell\"\n";

    let mut removed = false;
    let edited = edit(source, |file| {
        removed = file.remove_plugin("lint");
        assert!(!file.remove_plugin("lint"), "there is only one entry");
    });

    assert!(removed);
    assert_eq!(
        edited,
        "model = \"a/b\"\n\n[[plugin]]\nid = \"files\"\n\n[[plugin]]\nid = \"shell\"\n"
    );
}

#[test]
fn disabling_a_plugin_keeps_its_place_and_config() {
    let source = "[[plugin]]\nid = \"shell\"\n[plugin.config]\nshell = \"/bin/zsh\"\n";

    let mut found = (false, false);
    let edited = edit(source, |file| {
        found = (file.disable_plugin("shell"), file.disable_plugin("ghost"));
    });

    assert_eq!(found, (true, false));
    assert_eq!(
        edited,
        "[[plugin]]\nid = \"shell\"\nenabled = false\n[plugin.config]\nshell = \"/bin/zsh\"\n"
    );
}

#[test]
fn a_linked_source_is_written_as_a_path_or_a_command_and_reads_back() {
    let path = PluginSource::Path {
        path: "/home/me/lint".into(),
        bin: None,
    };
    let command = PluginSource::Command {
        program: "python3".to_owned(),
        args: vec!["/home/me/lint.py".to_owned()],
    };

    let edited = edit("", |file| {
        file.set_plugin_source("lint", &path);
        file.set_plugin_source("script", &command);
    });

    assert!(
        edited.contains("source = { path = \"/home/me/lint\" }"),
        "{edited}"
    );
    assert!(
        edited.contains("source = { command = [\"python3\", \"/home/me/lint.py\"] }"),
        "{edited}"
    );
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.toml");
    std::fs::write(&file, &edited).unwrap();
    let config = Config::load(&file).unwrap();
    assert_eq!(config.plugins[0].source.as_ref(), Some(&path));
    assert_eq!(config.plugins[1].source.as_ref(), Some(&command));
}

#[test]
fn adding_a_provider_to_a_section_the_user_wrote_keeps_its_comments_and_order() {
    let source = r#"[[plugin]]
id = "openai-compat"

# my endpoints
[[plugin.config.providers]]
id = "mine"   # the one at work
base_url = "http://work/v1"
requires_api_key = true
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, source).unwrap();
    let mut file = ConfigFile::open(&path).unwrap();

    file.set_plugin_config(
        "openai-compat",
        &json!({"providers": [
            {"id": "mine", "base_url": "http://work/v1", "requires_api_key": true},
            {"id": "ollama", "base_url": "http://localhost:11434/v1", "requires_api_key": false},
        ]}),
    );

    insta::assert_snapshot!(file.to_toml());
}

const WITH_FAVOURITES: &str = r#"# my velox
model = "openai/gpt-5"

[[favourite]]
model = "openai/gpt-5"   # the daily one
thinking = "low"

[[plugin]]
id = "shell"

[[favourite]]
model = "anthropic/claude-sonnet"
"#;

fn favourites(source: &str) -> Vec<(String, Option<ThinkingLevel>)> {
    Config::parse(source, std::path::Path::new("config.toml"))
        .unwrap()
        .favourites
        .into_iter()
        .map(|favourite| (favourite.model.to_string(), favourite.thinking))
        .collect()
}

#[test]
fn a_marked_model_goes_last_and_the_rest_of_the_file_is_as_it_was() {
    let edited = edit(WITH_FAVOURITES, |file| {
        assert!(file.add_favourite(&"ollama/llama3.2".parse().unwrap()));
    });

    insta::assert_snapshot!(edited);
    assert_eq!(
        favourites(&edited).last(),
        Some(&("ollama/llama3.2".to_owned(), None))
    );
}

#[test]
fn marking_a_favourite_again_changes_nothing() {
    let edited = edit(WITH_FAVOURITES, |file| {
        assert!(!file.add_favourite(&"openai/gpt-5".parse().unwrap()));
    });

    assert_eq!(edited, WITH_FAVOURITES);
}

#[test]
fn an_unmarked_model_takes_its_level_with_it_and_comes_back_last() {
    let unmarked = edit(WITH_FAVOURITES, |file| {
        assert!(file.remove_favourite(&"openai/gpt-5".parse().unwrap()));
        assert!(!file.remove_favourite(&"openai/gpt-5".parse().unwrap()));
    });
    assert_eq!(
        favourites(&unmarked),
        [("anthropic/claude-sonnet".to_owned(), None)]
    );
    assert!(unmarked.contains("# my velox"));

    let remarked = edit(&unmarked, |file| {
        file.add_favourite(&"openai/gpt-5".parse().unwrap());
    });
    assert_eq!(
        favourites(&remarked),
        [
            ("anthropic/claude-sonnet".to_owned(), None),
            ("openai/gpt-5".to_owned(), None),
        ]
    );
}

#[test]
fn a_level_is_saved_in_the_entry_it_is_for() {
    let edited = edit(WITH_FAVOURITES, |file| {
        assert!(file.set_favourite_thinking(&"openai/gpt-5".parse().unwrap(), ThinkingLevel::High));
        assert!(file.set_favourite_thinking(
            &"anthropic/claude-sonnet".parse().unwrap(),
            ThinkingLevel::Medium
        ));
        assert!(!file.set_favourite_thinking(&"not/marked".parse().unwrap(), ThinkingLevel::Low));
    });

    insta::assert_snapshot!(edited);
    assert_eq!(
        favourites(&edited),
        [
            ("openai/gpt-5".to_owned(), Some(ThinkingLevel::High)),
            (
                "anthropic/claude-sonnet".to_owned(),
                Some(ThinkingLevel::Medium)
            ),
        ]
    );
}

#[test]
fn favourites_that_are_not_a_list_of_tables_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "favourite = 3\n").unwrap();

    let error = ConfigFile::open(&path).unwrap_err();

    assert!(
        error
            .to_string()
            .ends_with("`favourite` must be a list of tables"),
        "{error}"
    );
}
