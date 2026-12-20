#![cfg(test)]

use std::path::Path;

use assert_cmd::Command;
use tempfile::tempdir;

fn docs(topic: &str) -> String {
    let home = tempdir().unwrap();
    let output = Command::cargo_bin("vx")
        .unwrap()
        .env("VELOX_CONFIG", home.path().join("missing.toml"))
        .env("VELOX_DATA_DIR", home.path().join("data"))
        .args(["docs", topic])
        .assert()
        .success()
        .get_output()
        .clone();
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    assert!(
        !home.path().join("data").exists(),
        "docs must not initialize velox"
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn every_listed_topic_prints_without_config_credentials_or_a_terminal() {
    let listed = docs("list");
    let topics: Vec<_> = listed.lines().collect();
    assert_eq!(
        topics,
        [
            "readme",
            "sdk",
            "protocol",
            "schema",
            "config",
            "keybinds",
            "theme",
            "skills",
            "providers",
            "stats",
            "skill",
            "examples/rust-tool",
            "examples/rust-hook",
            "examples/rust-provider",
            "examples/python",
        ]
    );
    for topic in topics {
        assert!(!docs(topic).trim().is_empty(), "{topic}");
    }
}

#[test]
fn examples_print_every_source_file_verbatim_with_its_path() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/user/examples");
    for example in ["rust-tool", "rust-hook", "rust-provider", "python"] {
        let printed = docs(&format!("examples/{example}"));
        let files = if example == "python" {
            vec!["README.md", "plugin.py"]
        } else {
            vec!["README.md", "Cargo.toml", "src/main.rs"]
        };
        for file in files {
            let source = std::fs::read_to_string(root.join(example).join(file)).unwrap();
            assert!(printed.contains(&format!("### {file}\n")), "{printed}");
            assert!(
                printed.contains(&source),
                "{example}/{file} was not printed verbatim"
            );
        }
    }
}

#[test]
fn guides_and_schema_are_embedded_verbatim_from_the_user_docs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/user");
    for (topic, file) in [
        ("readme", "README.md"),
        ("sdk", "sdk.md"),
        ("protocol", "protocol.md"),
        ("schema", "schema.json"),
        ("config", "config.md"),
        ("keybinds", "keybinds.md"),
        ("theme", "theme.md"),
        ("skills", "skills.md"),
        ("providers", "providers.md"),
        ("stats", "stats.md"),
        ("skill", "skills/velox/SKILL.md"),
    ] {
        assert_eq!(
            docs(topic),
            std::fs::read_to_string(root.join(file)).unwrap(),
            "{topic}"
        );
    }
}

/// What the keybinds docs say each action has out of the box: the rows of the default table, in
/// the order they are written, as `(focus, action, keys, description)`.
fn documented_defaults(page: &str) -> Vec<(String, String, Vec<String>, String)> {
    let unticked = |cell: &str| cell.trim().trim_matches('`').to_owned();
    page.lines()
        .filter(|line| line.starts_with("| `"))
        .filter_map(|line| {
            let cells: Vec<&str> = line.trim_matches('|').split('|').collect();
            let [focus, action, keys, description] = cells.as_slice() else {
                return None;
            };
            let keys = match keys.trim() {
                "—" => Vec::new(),
                keys => keys.split(", ").map(unticked).collect(),
            };
            Some((
                unticked(focus),
                unticked(action),
                keys,
                description.trim().to_owned(),
            ))
        })
        .collect()
}

#[test]
fn the_default_table_in_the_keybinds_docs_is_the_built_in_keymap() {
    let documented = documented_defaults(&docs("keybinds"));

    let built_in: Vec<_> = velox_terminal_ui::default_bindings()
        .into_iter()
        .map(|binding| {
            let keys = binding.keys.iter().map(ToString::to_string).collect();
            (
                binding.focus.to_owned(),
                binding.action.to_owned(),
                keys,
                binding.description.to_owned(),
            )
        })
        .collect();
    assert_eq!(documented, built_in);
}

#[test]
fn version_output_uses_the_installed_command_name() {
    let output = Command::cargo_bin("vx")
        .unwrap()
        .arg("--version")
        .assert()
        .success()
        .get_output()
        .clone();

    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("vx {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn an_unknown_topic_is_a_usage_error_with_a_way_to_discover_topics() {
    let output = Command::cargo_bin("vx")
        .unwrap()
        .args(["docs", "missing"])
        .assert()
        .code(2)
        .stdout("")
        .get_output()
        .clone();
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("vx docs list"), "{error}");
}
