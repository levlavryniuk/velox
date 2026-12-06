//! Linked plugins from outside: `vx plugin add --path`, `add --command` and `plugin new`,
//! with real cargo builds of small crates written for the test.

#![cfg(test)]

use std::path::{Path, PathBuf};
use std::process::Output;

use assert_cmd::Command;
use tempfile::TempDir;
use velox_engine::{Config, PluginSource};
use velox_test_fakes::write_raw_plugin;

/// A plugin written in shell: it answers the handshake as the plugin `script`.
const SCRIPT: &str = r#"read request
id=$(echo "$request" | sed 's/.*"id":\([0-9]*\).*/\1/')
echo '{"jsonrpc":"2.0","id":'$id',"result":{"id":"script","protocol":"7.0","providers":[],"tools":[{"name":"ping","description":"Pings.","parameters":{"type":"object"}}]}}'
cat > /dev/null
"#;

/// A machine with velox's config and data directory.
struct Home {
    dir: TempDir,
}

impl Home {
    /// A config with the first-party plugin `files` in it.
    fn new() -> Self {
        let home = Self {
            dir: TempDir::new().unwrap(),
        };
        std::fs::write(home.config(), "[[plugin]]\nid = \"files\"\n").unwrap();
        home
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn config(&self) -> PathBuf {
        self.path("config.toml")
    }

    fn config_text(&self) -> String {
        std::fs::read_to_string(self.config()).unwrap()
    }

    fn sources(&self) -> Vec<(String, Option<PluginSource>)> {
        let config = Config::load(&self.config()).unwrap();
        let entries = config.plugins.into_iter();
        entries.map(|entry| (entry.id, entry.source)).collect()
    }

    /// `vx plugin <args>`, with nobody at the terminal. The config is named in the
    /// environment, so that a `--command` that runs to the end of the line does not swallow it.
    fn plugin(&self, args: &[&str]) -> Output {
        self.velox().arg("plugin").args(args).output().unwrap()
    }

    fn velox(&self) -> Command {
        let mut velox = Command::cargo_bin("vx").unwrap();
        velox
            .write_stdin("")
            .env("VELOX_CONFIG", self.config())
            .env("VELOX_DATA_DIR", self.path("data"))
            .env("VELOX_CACHE_DIR", self.path("cache"));
        velox
    }

    /// A crate for the plugin `id` with a tool `tool`, in a directory of its own.
    fn crate_for(&self, name: &str, id: &str, tool: &str) -> PathBuf {
        let dir = self.path(name);
        write_raw_plugin(&dir, name, id, tool);
        dir
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn succeeded(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    text(&output.stdout)
}

fn failed(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stdout));
    text(&output.stderr)
}

fn display(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn a_crate_is_linked_from_where_it_lives_listed_and_removed_without_touching_it() {
    let home = Home::new();
    let source = home.crate_for("lint", "lint", "check");
    let source = source.canonicalize().unwrap();

    let added = succeeded(&home.plugin(&["add", "--path", display(&source)]));

    assert!(added.contains("Added plugin `lint`"), "{added}");
    assert!(added.contains("tools: check"), "{added}");
    assert_eq!(
        home.sources()[1],
        (
            "lint".to_owned(),
            Some(PluginSource::Path {
                path: source.clone(),
                bin: None
            })
        )
    );
    assert!(
        !home.path("data/plugins/lint").exists(),
        "linked, not copied"
    );
    let listed = succeeded(&home.plugin(&["list"]));
    let line = listed.lines().find(|l| l.starts_with("lint")).unwrap();
    assert!(
        line.contains(&format!("path {}", source.display())),
        "{listed}"
    );
    assert!(line.contains("enabled"), "{listed}");

    let updated = succeeded(&home.plugin(&["update"]));
    assert!(updated.contains("lint: linked"), "{updated}");

    let removed = succeeded(&home.plugin(&["remove", "lint"]));
    assert!(removed.contains("Removed plugin `lint`"), "{removed}");
    assert_eq!(home.sources().len(), 1);
    assert!(
        source.join("src/main.rs").exists(),
        "the source is the user's"
    );
}

#[test]
fn a_crate_that_does_not_build_is_not_linked() {
    let home = Home::new();
    let source = home.crate_for("lint", "lint", "check");
    std::fs::write(source.join("src/main.rs"), "fn main() { not rust }").unwrap();
    let config = home.config_text();

    let error = failed(&home.plugin(&["add", "--path", display(&source)]));

    assert!(error.contains("could not build"), "{error}");
    assert_eq!(home.config_text(), config);
}

#[test]
fn a_command_that_speaks_the_protocol_is_a_plugin_whatever_it_is_written_in() {
    let home = Home::new();
    let script = home.path("script.sh");
    std::fs::write(&script, SCRIPT).unwrap();

    let added = succeeded(&home.plugin(&["add", "--command", "sh", display(&script)]));

    assert!(added.contains("Added plugin `script`"), "{added}");
    assert!(added.contains("tools: ping"), "{added}");
    assert_eq!(
        home.sources()[1].1,
        Some(PluginSource::Command {
            program: "sh".to_owned(),
            args: vec![display(&script).to_owned()],
        })
    );
    let listed = succeeded(&home.plugin(&["list"]));
    assert!(
        listed.contains(&format!("command sh {}", script.display())),
        "{listed}"
    );
    assert!(succeeded(&home.plugin(&["update", "script"])).contains("nothing to update"));
    succeeded(&home.plugin(&["remove", "script"]));
    assert_eq!(home.sources().len(), 1);
}

#[test]
fn a_command_that_is_not_a_plugin_is_not_added() {
    let home = Home::new();
    let config = home.config_text();

    let error = failed(&home.plugin(&["add", "--command", "true"]));

    assert!(error.contains("`true`"), "{error}");
    assert_eq!(home.config_text(), config);
}

#[test]
fn a_plugin_id_that_is_taken_is_refused() {
    let home = Home::new();
    let first = home.crate_for("lint", "lint", "check");
    succeeded(&home.plugin(&["add", "--path", display(&first)]));
    let second = home.crate_for("other", "lint", "fix");
    let config = home.config_text();

    let error = failed(&home.plugin(&["add", "--path", display(&second)]));

    assert!(error.contains("installed already"), "{error}");
    assert_eq!(home.config_text(), config);
}

/// Points a crate written under `parent` at the SDK of this workspace, since the version velox
/// writes into a new plugin is not on crates.io yet.
fn use_the_workspace_sdk(parent: &Path) {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../velox-sdk");
    std::fs::create_dir_all(parent.join(".cargo")).unwrap();
    let patch = format!(
        "[patch.crates-io]\nvelox-sdk = {{ path = {:?} }}\n",
        sdk.canonicalize().unwrap()
    );
    std::fs::write(parent.join(".cargo/config.toml"), patch).unwrap();
}

#[test]
fn a_new_plugin_is_written_built_and_linked() {
    let home = Home::new();
    let parent = home.path("plugins");
    use_the_workspace_sdk(&parent);
    let dir = parent.join("greeter");

    let output = home
        .velox()
        .args(["plugin", "new", "greeter", "--dir"])
        .arg(&dir)
        .env("CARGO_NET_OFFLINE", "true")
        .output()
        .unwrap();

    let said = succeeded(&output);
    assert!(said.contains("Added plugin `greeter`"), "{said}");
    assert!(said.contains("tools: hello"), "{said}");
    assert!(dir.join("Cargo.toml").exists() && dir.join("src/main.rs").exists());
    let source = dir.canonicalize().unwrap();
    assert_eq!(
        home.sources()[1],
        (
            "greeter".to_owned(),
            Some(PluginSource::Path {
                path: source,
                bin: None
            })
        )
    );
}

#[test]
fn a_new_plugin_is_written_without_a_config_and_not_linked() {
    let home = Home::new();
    std::fs::remove_file(home.config()).unwrap();
    let dir = home.path("greeter");

    let output = home.plugin(&["new", "greeter", "--dir", display(&dir)]);

    let said = succeeded(&output);
    assert!(said.contains("not linked"), "{said}");
    assert!(said.contains("`vx setup`"), "{said}");
    assert!(dir.join("Cargo.toml").exists() && dir.join("src/main.rs").exists());
    assert!(!home.config().exists());
}

#[test]
fn a_new_plugin_has_a_name_that_suits_an_id_and_a_crate_and_a_place_of_its_own() {
    let home = Home::new();
    let config = home.config_text();

    let bad_name = failed(&home.plugin(&["new", "My Plugin", "--dir", display(&home.path("x"))]));
    assert!(bad_name.contains("cannot name a plugin"), "{bad_name}");

    let taken = home.path("taken");
    std::fs::create_dir_all(&taken).unwrap();
    std::fs::write(taken.join("keep.txt"), "mine").unwrap();
    let in_the_way = failed(&home.plugin(&["new", "lint", "--dir", display(&taken)]));
    assert!(in_the_way.contains("not empty"), "{in_the_way}");
    assert_eq!(
        std::fs::read_to_string(taken.join("keep.txt")).unwrap(),
        "mine"
    );

    let files = failed(&home.plugin(&["new", "files", "--dir", display(&home.path("y"))]));
    assert!(files.contains("`files` already"), "{files}");
    assert!(!home.path("y").exists());
    assert_eq!(home.config_text(), config);
}
