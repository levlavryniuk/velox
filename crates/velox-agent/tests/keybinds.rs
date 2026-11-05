//! `keybinds.toml` from outside: an invalid file stops startup, with its place in the file.

#![cfg(test)]

use assert_cmd::Command;
use tempfile::TempDir;

/// Runs interactive `vx` with nothing on stdin and `VELOX_KEYBINDS` set to `keybinds`.
fn velox_with_keybinds(home: &TempDir, keybinds: &str) -> std::process::Output {
    let file = home.path().join("keybinds.toml");
    std::fs::write(&file, keybinds).unwrap();
    Command::cargo_bin("vx")
        .unwrap()
        .write_stdin("")
        .env_clear()
        .env("HOME", home.path())
        .env("VELOX_KEYBINDS", &file)
        .env("VELOX_DATA_DIR", home.path().join("data"))
        .output()
        .unwrap()
}

#[test]
fn an_invalid_keybinds_file_stops_startup_with_its_file_line_and_column() {
    let home = TempDir::new().unwrap();

    let output = velox_with_keybinds(&home, "[input]\nline_end = \"ctrl+E\"\nbogus = \"alt+x\"\n");

    let stderr = String::from_utf8_lossy(&output.stderr);
    let file = home.path().join("keybinds.toml");
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains(&format!("{}:2:12: `ctrl+E`", file.display())),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("{}:3:1: unknown action `bogus`", file.display())),
        "{stderr}"
    );
}

#[test]
fn print_mode_never_reads_the_keybinds_file() {
    let home = TempDir::new().unwrap();
    let file = home.path().join("keybinds.toml");
    std::fs::write(&file, "nonsense").unwrap();

    let output = Command::cargo_bin("vx")
        .unwrap()
        .args(["-p", "hi"])
        .write_stdin("")
        .env_clear()
        .env("HOME", home.path())
        .env("VELOX_KEYBINDS", &file)
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("keybinds.toml"), "{stderr}");
}
