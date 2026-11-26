//! `vx -p` through a third-party plugin: the fake provider, installed as an executable in the
//! data directory, which velox runs as a subprocess.

#![cfg(test)]

use std::path::Path;

use assert_cmd::Command;
use serde_json::json;
use tempfile::TempDir;
use velox_test_fakes::example_binary;

const SAYS_HELLO: &str = r#"
[plugin.config]
turns = [{ events = [{ type = "text_delta", text = "Hello" }, { type = "done", stop_reason = "stop" }] }]
"#;

/// `value` as a TOML inline value, which for the JSON a test builds is the same with `=` between
/// keys and values.
fn toml_of(value: &serde_json::Value) -> String {
    use serde_json::Value;
    match value {
        Value::Object(fields) => {
            let fields: Vec<_> = fields
                .iter()
                .map(|(key, value)| format!("{key} = {}", toml_of(value)))
                .collect();
            format!("{{ {} }}", fields.join(", "))
        }
        Value::Array(items) => {
            let items: Vec<_> = items.iter().map(toml_of).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => value.to_string(),
    }
}

/// A model that calls the tools of the UI plugin, one after the other, and then says "Done".
fn calls_ui_tools(calls: &[(&str, serde_json::Value)]) -> String {
    let turn = |events: [serde_json::Value; 2]| toml_of(&json!({ "events": events }));
    let mut turns: Vec<String> = calls
        .iter()
        .enumerate()
        .map(|(index, (name, args))| {
            turn([
                json!({ "type": "tool_call", "id": format!("c{index}"), "name": name, "args": args }),
                json!({ "type": "done", "stop_reason": "tool_use" }),
            ])
        })
        .collect();
    turns.push(turn([
        json!({ "type": "text_delta", "text": "Done" }),
        json!({ "type": "done", "stop_reason": "stop" }),
    ]));
    format!("[plugin.config]\nturns = [{}]\n", turns.join(",\n"))
}

const CRASHES_ON_TOOL_CALL: &str = r#"
[plugin.config]
turns = [
    { events = [
        { type = "tool_call", id = "c1", name = "crash", args = {} },
        { type = "done", stop_reason = "tool_use" },
    ] },
]
"#;

struct Home {
    dir: TempDir,
}

impl Home {
    fn new() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
        }
    }

    fn data_dir(&self) -> std::path::PathBuf {
        self.dir.path().join("data")
    }

    /// Installs the fake plugin where `vx plugin add` would have put a crate `velox-fake`.
    fn install_fake_plugin(&self) {
        let bin = self.data_dir().join("plugins/fake/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::copy(example_binary("fake-provider"), bin.join("velox-fake")).unwrap();
    }

    /// Installs the UI plugin where `vx plugin add` would have put a crate `velox-ui`.
    fn install_ui_plugin(&self) {
        let bin = self.data_dir().join("plugins/ui/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::copy(example_binary("ui-plugin"), bin.join("velox-ui")).unwrap();
    }

    fn write_config(&self, plugin_config: &str) -> std::path::PathBuf {
        self.write_config_after(plugin_config, "")
    }

    /// A config of the fake plugin with `plugin_config`, followed by the entries in `more`.
    fn write_config_after(&self, plugin_config: &str, more: &str) -> std::path::PathBuf {
        let path = self.dir.path().join("config.toml");
        let config = format!(
            "model = \"fake/fake-1\"\n\n[[plugin]]\nid = \"fake\"\nsource = {{ crate = \"velox-fake\" }}\n{plugin_config}\n{more}"
        );
        std::fs::write(&path, config).unwrap();
        path
    }

    fn velox(&self, config: &Path) -> std::process::Output {
        self.velox_with(config, &[])
    }

    fn velox_with(&self, config: &Path, flags: &[&str]) -> std::process::Output {
        Command::cargo_bin("vx")
            .unwrap()
            .args(["-p", "hi", "--no-session"])
            .args(flags)
            .arg("--config")
            .arg(config)
            .env_clear()
            .env("HOME", self.dir.path())
            .env("VELOX_DATA_DIR", self.data_dir())
            .output()
            .unwrap()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn a_third_party_provider_installed_in_the_data_directory_answers() {
    let home = Home::new();
    home.install_fake_plugin();

    let output = home.velox(&home.write_config(SAYS_HELLO));

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "Hello\n");
    assert_eq!(text(&output.stderr), "");
}

#[test]
fn a_third_party_plugin_that_is_not_installed_fails_naming_where_it_looked() {
    let home = Home::new();

    let output = home.velox(&home.write_config(SAYS_HELLO));

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text(&output.stdout), "");
    assert!(
        text(&output.stderr).contains("plugins/fake/bin/velox-fake"),
        "{}",
        text(&output.stderr)
    );
}

#[test]
fn a_plugin_that_crashes_mid_run_fails_the_run_and_says_why() {
    let home = Home::new();
    home.install_fake_plugin();

    let output = home.velox(&home.write_config(CRASHES_ON_TOOL_CALL));

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text(&output.stdout), "");
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("plugin `fake` is disabled for this session"),
        "{stderr}"
    );
    assert!(stderr.contains("crash tool: going down"), "{stderr}");
}

const UI_PLUGIN: &str = "[[plugin]]\nid = \"ui\"\nsource = { crate = \"velox-ui\" }\n";

fn with_ui_plugin(home: &Home, calls: &[(&str, serde_json::Value)]) -> std::path::PathBuf {
    home.install_fake_plugin();
    home.install_ui_plugin();
    home.write_config_after(&calls_ui_tools(calls), UI_PLUGIN)
}

#[test]
fn print_mode_offers_no_tool_that_asks_the_user() {
    let home = Home::new();
    home.install_fake_plugin();
    home.install_ui_plugin();
    let turns = "[plugin.config]\nturns = [\"echo_tools\"]\n";
    let config = home.write_config_after(turns, UI_PLUGIN);

    let output = home.velox(&config);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let offered = text(&output.stdout);
    let offered: Vec<_> = offered.trim_end().split(',').collect();
    assert!(offered.contains(&"notify"), "{offered:?}");
    for asks in ["ask", "confirm", "input", "select"] {
        assert!(!offered.contains(&asks), "{asks} is offered: {offered:?}");
    }
}

#[test]
fn print_mode_does_not_show_a_dialog_says_so_and_the_run_goes_on() {
    let home = Home::new();
    let config = with_ui_plugin(
        &home,
        &[(
            "select",
            json!({ "title": "Pick a branch", "options": ["main", "dev"] }),
        )],
    );

    let output = home.velox(&config);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "Done\n");
    assert_eq!(
        text(&output.stderr),
        "note: plugin `ui` asked \"Pick a branch\": not shown, print mode cannot ask\n"
    );
}

#[test]
fn print_mode_reports_warnings_and_errors_and_ignores_status_and_widgets() {
    let home = Home::new();
    let config = with_ui_plugin(
        &home,
        &[
            ("notify", json!({ "level": "info", "text": "fyi" })),
            ("notify", json!({ "level": "warning", "text": "careful" })),
            ("status", json!({ "key": "git", "text": "main" })),
            ("widget", json!({ "key": "todo", "lines": ["one"] })),
            ("notify", json!({ "level": "error", "text": "broke" })),
        ],
    );

    let output = home.velox(&config);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "Done\n");
    assert_eq!(text(&output.stderr), "warning: careful\nerror: broke\n");
}

#[test]
fn verbose_print_mode_reports_every_level() {
    let home = Home::new();
    let config = with_ui_plugin(
        &home,
        &[
            ("notify", json!({ "level": "info", "text": "fyi" })),
            ("status", json!({ "key": "git", "text": "main" })),
        ],
    );

    let output = home.velox_with(&config, &["-v"]);

    let stderr = text(&output.stderr);
    assert!(stderr.contains("info: fyi\n"), "{stderr}");
    assert!(
        !stderr.contains("main\n"),
        "a status is not a line: {stderr}"
    );
}
