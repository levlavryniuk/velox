//! `theme.toml` from outside: an invalid file stops startup, with its place in the file.

#![cfg(test)]

use assert_cmd::Command;
use tempfile::TempDir;

/// Runs `vx` with `args`, nothing on stdin and `VELOX_THEME` set to a file holding `theme`.
fn velox_with_theme(home: &TempDir, args: &[&str], theme: &str) -> std::process::Output {
    let file = home.path().join("theme.toml");
    std::fs::write(&file, theme).unwrap();
    Command::cargo_bin("vx")
        .unwrap()
        .args(args)
        .write_stdin("")
        .env_clear()
        .env("HOME", home.path())
        .env("VELOX_THEME", &file)
        .env("VELOX_DATA_DIR", home.path().join("data"))
        .output()
        .unwrap()
}

#[test]
fn an_invalid_theme_file_stops_startup_with_its_file_line_column_and_valid_choices() {
    let home = TempDir::new().unwrap();

    let output = velox_with_theme(
        &home,
        &[],
        "extends = \"nord\"\n[colors]\naccent = \"#12\"\nsparkle = \"red\"\n",
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    let file = home.path().join("theme.toml");
    let file = file.display();
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains(&format!(
            "{file}:1:11: unknown theme `nord`: the bundled themes are"
        )),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("{file}:3:10: `accent`: `#12` is not a colour")),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "{file}:4:1: unknown colour `sparkle`: the colours are"
        )),
        "{stderr}"
    );
}

#[test]
fn print_mode_never_reads_the_theme_file() {
    let home = TempDir::new().unwrap();

    let output = velox_with_theme(&home, &["-p", "hi"], "nonsense");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("theme.toml"), "{stderr}");
}
