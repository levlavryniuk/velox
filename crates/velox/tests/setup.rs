//! The setup wizard from outside: what a first run does with nobody to ask.

#![cfg(test)]

use assert_cmd::Command;
use tempfile::TempDir;

/// Runs `velox` with `args` and nothing on stdin, in a home directory with no config.
fn velox(home: &TempDir, args: &[&str]) -> std::process::Output {
    Command::cargo_bin("velox")
        .unwrap()
        .args(args)
        .write_stdin("")
        .env_clear()
        .env("HOME", home.path())
        .env("VELOX_DATA_DIR", home.path().join("data"))
        .output()
        .unwrap()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_first_run_without_a_terminal_exits_two_and_points_to_velox_setup() {
    let home = TempDir::new().unwrap();

    for args in [&[][..], &["-p", "hi"]] {
        let output = velox(&home, args);

        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(
            stderr(&output).contains("velox setup"),
            "{}",
            stderr(&output)
        );
    }
    assert!(!home.path().join(".config").exists(), "nothing was written");
}

#[test]
fn velox_setup_needs_a_terminal_to_ask_its_questions() {
    let home = TempDir::new().unwrap();
    let config = home.path().join("elsewhere.toml");

    let output = velox(&home, &["setup", "--config", config.to_str().unwrap()]);

    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("needs a terminal"),
        "{}",
        stderr(&output)
    );
    assert!(!config.exists());
}
