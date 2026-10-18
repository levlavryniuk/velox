//! `velox -p` through a third-party plugin: the fake provider, installed as an executable in the
//! data directory, which velox runs as a subprocess.

#![cfg(test)]

use std::path::Path;

use assert_cmd::Command;
use tempfile::TempDir;
use velox_test_fakes::example_binary;

const SAYS_HELLO: &str = r#"
[plugin.config]
turns = [{ events = [{ type = "text_delta", text = "Hello" }, { type = "done", stop_reason = "stop" }] }]
"#;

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

    /// Installs the fake plugin where `velox plugin add` would have put a crate `velox-fake`.
    fn install_fake_plugin(&self) {
        let bin = self.data_dir().join("plugins/fake/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::copy(example_binary("fake-provider"), bin.join("velox-fake")).unwrap();
    }

    fn write_config(&self, plugin_config: &str) -> std::path::PathBuf {
        let path = self.dir.path().join("config.toml");
        let config = format!(
            "model = \"fake/fake-1\"\n\n[[plugin]]\nid = \"fake\"\nsource = {{ crate = \"velox-fake\" }}\n{plugin_config}"
        );
        std::fs::write(&path, config).unwrap();
        path
    }

    fn velox(&self, config: &Path) -> std::process::Output {
        Command::cargo_bin("velox")
            .unwrap()
            .args(["-p", "hi", "--no-session", "--config"])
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
