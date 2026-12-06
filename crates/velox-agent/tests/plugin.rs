//! `vx plugin add | update | remove | list` from outside: a real `cargo install` of a tiny
//! plugin from a git repository made for the test.

#![cfg(test)]

use std::path::{Path, PathBuf};
use std::process::Output;

use assert_cmd::Command;
use tempfile::TempDir;
use velox_engine::{Config, PluginSource};

const PLUGIN_SOURCE: &str = include_str!("fixtures/plugin.rs");

/// The executables of the fixture crate, each a way for the plugin to behave.
const BINS: [(&str, &str); 3] = [
    ("velox-fixture", "good"),
    ("velox-fixture-old", "old"),
    ("token-plugin", "token"),
];

/// A git repository holding the fixture crate, at version 0.1.0.
struct Repo {
    dir: PathBuf,
}

impl Repo {
    fn new(parent: &Path) -> Self {
        let repo = Self {
            dir: parent.join("fixture-repo"),
        };
        std::fs::create_dir_all(repo.dir.join("src")).unwrap();
        std::fs::write(repo.dir.join("src/plugin.rs"), PLUGIN_SOURCE).unwrap();
        for (bin, kind) in BINS {
            let main = format!(
                "#[path = \"plugin.rs\"]\nmod plugin;\nfn main() {{ plugin::run({kind:?}) }}\n"
            );
            std::fs::write(repo.dir.join(format!("src/{bin}.rs")), main).unwrap();
        }
        repo.write_manifest("0.1.0");
        repo.git(&["init", "--quiet", "--initial-branch=main"]);
        repo.commit("0.1.0");
        repo
    }

    fn url(&self) -> String {
        format!("file://{}", self.dir.display())
    }

    fn write_manifest(&self, version: &str) {
        let bins = BINS
            .iter()
            .map(|(bin, _)| format!("[[bin]]\nname = \"{bin}\"\npath = \"src/{bin}.rs\"\n"))
            .collect::<Vec<_>>()
            .concat();
        let manifest = format!(
            "[package]\nname = \"velox-fixture\"\nversion = \"{version}\"\nedition = \"2021\"\n\n[workspace]\n\n{bins}"
        );
        std::fs::write(self.dir.join("Cargo.toml"), manifest).unwrap();
    }

    /// Releases `version`.
    fn release(&self, version: &str) {
        self.write_manifest(version);
        self.commit(version);
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "."]);
        self.git(&[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            message,
        ]);
    }

    fn git(&self, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&self.dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
}

/// A machine with velox's config and data directory, and a repository to install plugins from.
struct Home {
    dir: TempDir,
    repo: Repo,
}

impl Home {
    /// A config with the first-party plugin `files` in it.
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let repo = Repo::new(dir.path());
        let home = Self { dir, repo };
        std::fs::write(home.config(), "[[plugin]]\nid = \"files\"\n").unwrap();
        home
    }

    fn config(&self) -> PathBuf {
        self.dir.path().join("config.toml")
    }

    fn data_dir(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn installed(&self, id: &str) -> PathBuf {
        self.data_dir().join("plugins").join(id)
    }

    fn config_text(&self) -> String {
        std::fs::read_to_string(self.config()).unwrap()
    }

    fn plugin_ids(&self) -> Vec<String> {
        let config = Config::load(&self.config()).unwrap();
        config.plugins.into_iter().map(|entry| entry.id).collect()
    }

    /// `vx plugin <args>`, with nobody at the terminal.
    fn plugin(&self, args: &[&str]) -> Output {
        Command::cargo_bin("vx")
            .unwrap()
            .arg("plugin")
            .args(args)
            .arg("--config")
            .arg(self.config())
            .write_stdin("")
            .env("VELOX_DATA_DIR", self.data_dir())
            .env("VELOX_CACHE_DIR", self.dir.path().join("cache"))
            .output()
            .unwrap()
    }

    /// `vx plugin add` of the fixture, from its git repository.
    fn add(&self, more: &[&str]) -> Output {
        let url = self.repo.url();
        let mut args = vec!["add", "--git", &url];
        args.extend(more);
        self.plugin(&args)
    }

    /// Nothing in the data directory is left over from a failed install, but the lock file that
    /// installs take.
    fn assert_no_leftovers(&self) {
        let plugins = self.data_dir().join("plugins");
        let left: Vec<_> = std::fs::read_dir(plugins)
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name != ".lock")
            .collect();
        assert!(left.is_empty(), "left over: {left:?}");
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn succeeded(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(0), "{}", stderr(output));
    stdout(output)
}

fn failed(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1), "{}", stdout(output));
    stderr(output)
}

#[test]
fn a_plugin_is_added_listed_updated_and_removed() {
    let home = Home::new();

    let added = succeeded(&home.add(&["--bin", "velox-fixture"]));

    assert!(added.contains("Added plugin `fixture`"), "{added}");
    assert!(added.contains("tools: ping"), "{added}");
    assert!(added.contains("commands: pong"), "{added}");
    assert!(added.contains("hooks: input"), "{added}");
    assert!(
        home.installed("fixture").join("bin/velox-fixture").exists(),
        "installed where velox looks for it"
    );
    assert_eq!(home.plugin_ids(), ["files", "fixture"]);
    let config = Config::load(&home.config()).unwrap();
    let Some(PluginSource::Cargo(source)) = config.plugins[1].source.as_ref() else {
        panic!("not an installed plugin: {:?}", config.plugins[1].source);
    };
    assert_eq!(source.git.as_deref(), Some(home.repo.url().as_str()));
    assert_eq!(source.bin, "velox-fixture");

    let listed = succeeded(&home.plugin(&["list"]));
    let line = listed.lines().find(|l| l.starts_with("fixture")).unwrap();
    assert!(
        line.contains(&format!("git {}", home.repo.url())),
        "{listed}"
    );
    assert!(
        line.contains("0.1.0") && line.contains("enabled"),
        "{listed}"
    );
    assert!(
        listed
            .lines()
            .any(|l| l.starts_with("files") && l.contains("first-party")),
        "{listed}"
    );

    home.repo.release("0.1.1");
    let updated = succeeded(&home.plugin(&["update"]));
    assert!(
        updated.contains("fixture: updated from 0.1.0 to 0.1.1"),
        "{updated}"
    );
    assert!(succeeded(&home.plugin(&["list"])).contains("0.1.1"));

    let removed = succeeded(&home.plugin(&["remove", "fixture"]));
    assert!(removed.contains("Removed plugin `fixture`"), "{removed}");
    assert_eq!(home.plugin_ids(), ["files"]);
    assert!(!home.installed("fixture").exists());
    home.assert_no_leftovers();
}

#[test]
fn adding_the_same_plugin_twice_is_refused_and_changes_nothing() {
    let home = Home::new();
    succeeded(&home.add(&["--bin", "velox-fixture"]));
    let config = home.config_text();

    let again = failed(&home.add(&["--bin", "velox-fixture"]));

    assert!(again.contains("vx plugin update fixture"), "{again}");
    assert_eq!(home.config_text(), config);
    assert!(home.installed("fixture").join("bin/velox-fixture").exists());
}

#[test]
fn a_plugin_that_fails_its_handshake_is_rolled_back() {
    let home = Home::new();
    let config = home.config_text();

    let error = failed(&home.add(&["--bin", "velox-fixture-old"]));

    assert!(error.contains("major versions must match"), "{error}");
    assert_eq!(home.config_text(), config);
    home.assert_no_leftovers();
}

#[test]
fn a_plugin_that_needs_config_fails_without_a_terminal_and_names_the_fields() {
    let home = Home::new();
    let config = home.config_text();

    let error = failed(&home.add(&["--bin", "token-plugin"]));

    assert!(error.contains("token"), "{error}");
    assert!(error.contains("vx docs config"), "{error}");
    assert_eq!(home.config_text(), config);
    home.assert_no_leftovers();
}

#[test]
fn a_crate_with_several_executables_needs_to_be_told_which_is_the_plugin() {
    let home = Home::new();
    let config = home.config_text();

    let error = failed(&home.add(&[]));

    assert!(error.contains("--bin"), "{error}");
    assert_eq!(home.config_text(), config);
    home.assert_no_leftovers();
}

#[test]
fn removing_a_first_party_plugin_turns_it_off() {
    let home = Home::new();

    let said = succeeded(&home.plugin(&["remove", "files"]));

    assert!(said.contains("turned off"), "{said}");
    assert_eq!(
        home.config_text(),
        "[[plugin]]\nid = \"files\"\nenabled = false\n"
    );
    assert!(succeeded(&home.plugin(&["list"])).contains("disabled"));
}

#[test]
fn an_extra_the_config_does_not_name_is_listed_and_enabled_without_setup() {
    let home = Home::new();

    let listed = succeeded(&home.plugin(&["list"]));
    assert!(listed.contains("questionnaire"), "{listed}");
    assert!(listed.contains("vx plugin enable"), "{listed}");

    let said = succeeded(&home.plugin(&["enable", "questionnaire"]));
    assert!(said.contains("Enabled `questionnaire`"), "{said}");
    assert_eq!(home.plugin_ids(), ["files", "questionnaire"]);
    let relisted = succeeded(&home.plugin(&["list"]));
    let line = relisted
        .lines()
        .find(|l| l.starts_with("questionnaire"))
        .unwrap();
    assert!(line.contains("enabled"), "{line}");
}

#[test]
fn a_plugin_is_disabled_and_enabled_again_in_place() {
    let home = Home::new();

    succeeded(&home.plugin(&["disable", "files"]));
    assert_eq!(
        home.config_text(),
        "[[plugin]]\nid = \"files\"\nenabled = false\n"
    );

    succeeded(&home.plugin(&["enable", "files"]));
    assert_eq!(
        home.config_text(),
        "[[plugin]]\nid = \"files\"\nenabled = true\n"
    );
}

#[test]
fn a_plugin_that_is_neither_in_the_config_nor_an_extra_cannot_be_enabled_or_disabled() {
    let home = Home::new();

    let enable = failed(&home.plugin(&["enable", "ghost"]));
    let disable = failed(&home.plugin(&["disable", "ghost"]));

    assert!(enable.contains("no plugin `ghost`"), "{enable}");
    assert!(disable.contains("no plugin `ghost`"), "{disable}");
    assert_eq!(home.plugin_ids(), ["files"]);
}

#[test]
fn a_plugin_the_config_does_not_have_cannot_be_removed_or_updated() {
    let home = Home::new();

    for command in [&["remove", "ghost"][..], &["update", "ghost"][..]] {
        let error = failed(&home.plugin(command));
        assert!(error.contains("no plugin `ghost`"), "{error}");
    }
    let first_party = failed(&home.plugin(&["update", "files"]));
    assert!(first_party.contains("first-party"), "{first_party}");
}

#[test]
fn plugins_are_managed_in_a_config_that_exists() {
    let home = Home::new();
    std::fs::remove_file(home.config()).unwrap();

    let error = failed(&home.plugin(&["list"]));

    assert!(error.contains("vx setup"), "{error}");
}
