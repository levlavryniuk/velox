//! Linked plugins: crates that velox builds where their source lives, so that an edit takes
//! effect on the next reload.
//!
//! Every linked plugin is built into one cargo target directory, so the SDK and its dependencies
//! compile once however many plugins there are, and a second build only compiles what changed.
//! A build that fails leaves the executable of the last good one where it was.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};

use serde_json::Value;
use tokio::process::Command;

/// The shared target directory, inside the directory plugins are installed in. It starts with a
/// dot, which an installed plugin's directory never does (`velox plugin add` refuses such ids),
/// so the two do not clash.
const TARGET_DIR: &str = ".target";

/// The most lines of cargo's complaint that an error carries. The first errors are the ones to
/// fix, and the rest is usually their echo.
const OUTPUT_LINES: usize = 40;

/// Where cargo's own output goes while a plugin is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildOutput {
    /// Into the [`BuildError`] if the build fails, and nowhere otherwise: for a build that runs
    /// while the process's stdio belongs to something else.
    Captured,
    /// Cargo writes to this process's stderr as it builds, for a build someone waits for and
    /// watches. The [`BuildError`] then carries no output.
    Inherit,
}

/// Builds linked plugins into one target directory.
#[derive(Debug, Clone)]
pub struct Linker {
    target_dir: PathBuf,
}

impl Linker {
    /// A linker whose target directory is inside `plugins_dir`, where plugins are installed.
    #[must_use]
    pub fn in_plugins_dir(plugins_dir: &Path) -> Self {
        Self {
            target_dir: plugins_dir.join(TARGET_DIR),
        }
    }

    /// Builds the crate at `path` and returns the executable it produced. The build is
    /// incremental, so a crate that has not changed is not compiled again.
    ///
    /// `bin` names the executable to build, for a crate that has several.
    ///
    /// # Errors
    ///
    /// Returns [`BuildError`] when cargo is missing, the crate does not build, or it does not
    /// build exactly one executable.
    pub async fn build(
        &self,
        path: &Path,
        bin: Option<&str>,
        output: BuildOutput,
    ) -> Result<PathBuf, BuildError> {
        let mut command = Command::new("cargo");
        command
            .current_dir(path)
            .args([
                "build",
                "--message-format=json-render-diagnostics",
                "--target-dir",
            ])
            .arg(&self.target_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        if let Some(bin) = bin {
            command.args(["--bin", bin]);
        }
        match output {
            BuildOutput::Captured => command
                .args(["--quiet", "--color", "never"])
                .stderr(Stdio::piped()),
            BuildOutput::Inherit => command.stderr(Stdio::inherit()),
        };
        let built = command.output().await.map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                BuildError::CargoMissing
            } else {
                BuildError::Run(error)
            }
        })?;
        if !built.status.success() {
            return Err(BuildError::Failed {
                path: path.to_owned(),
                status: built.status,
                output: excerpt(&String::from_utf8_lossy(&built.stderr)),
            });
        }
        let manifest = path.join("Cargo.toml");
        let manifest = manifest.canonicalize().unwrap_or(manifest);
        let mut executables = executables_of(&String::from_utf8_lossy(&built.stdout), &manifest);
        match executables.len() {
            0 => Err(BuildError::NoExecutable {
                path: path.to_owned(),
            }),
            1 => Ok(executables.remove(0)),
            _ => Err(BuildError::Ambiguous {
                path: path.to_owned(),
                bins: executables
                    .iter()
                    .filter_map(|exe| file_name(exe))
                    .collect(),
            }),
        }
    }
}

/// The executables that the package of `manifest` produced, according to cargo's JSON messages.
/// Other packages are left out: a build in a workspace reports its members' too.
fn executables_of(messages: &str, manifest: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = messages
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| {
            message.get("reason").and_then(Value::as_str) == Some("compiler-artifact")
        })
        .filter(|message| is_manifest(message.get("manifest_path"), manifest))
        .filter(|message| is_bin(message.get("target")))
        .filter_map(|message| message.get("executable")?.as_str().map(PathBuf::from))
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Whether the artifact's `target` is a binary, which leaves out build scripts.
fn is_bin(target: Option<&Value>) -> bool {
    target
        .and_then(|target| target.get("kind")?.as_array())
        .is_some_and(|kinds| kinds.iter().any(|kind| kind.as_str() == Some("bin")))
}

fn is_manifest(reported: Option<&Value>, manifest: &Path) -> bool {
    reported.and_then(Value::as_str).is_some_and(|reported| {
        let reported = Path::new(reported);
        reported
            .canonicalize()
            .is_ok_and(|reported| reported == manifest)
    })
}

fn file_name(path: &Path) -> Option<String> {
    Some(path.file_name()?.to_string_lossy().into_owned())
}

/// The start of what cargo printed, with a note on how much was left out.
fn excerpt(output: &str) -> String {
    let lines: Vec<&str> = output.trim().lines().collect();
    let shown = lines.iter().take(OUTPUT_LINES).copied().collect::<Vec<_>>();
    let mut text = shown.join("\n");
    if let Some(left_out) = lines.len().checked_sub(OUTPUT_LINES).filter(|n| *n > 0) {
        // Formatting into a string cannot fail.
        write!(text, "\n... and {left_out} more lines").ok();
    }
    text
}

/// Why a linked plugin could not be built.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    /// There is no `cargo` to run.
    #[error(
        "cargo is not installed, and velox builds linked plugins with it: install Rust from \
         https://rustup.rs and try again"
    )]
    CargoMissing,
    /// Cargo could not be started for another reason.
    #[error("could not run cargo: {0}")]
    Run(io::Error),
    /// Cargo ran and the crate did not build. `output` is what cargo said, which is empty when it
    /// printed it to stderr itself.
    #[error("cargo could not build {} ({status}){}", .path.display(), colon(.output))]
    Failed {
        /// The crate that was built.
        path: PathBuf,
        /// How cargo ended.
        status: ExitStatus,
        /// What cargo printed.
        output: String,
    },
    /// The crate built, and has no executable to run.
    #[error(
        "{} builds no executable: a linked plugin is a crate with a `src/main.rs` or a `[[bin]]`",
        .path.display()
    )]
    NoExecutable {
        /// The crate that was built.
        path: PathBuf,
    },
    /// The crate has several executables and nothing says which is the plugin.
    #[error(
        "{} builds several executables ({}): say which is the plugin with `bin`",
        .path.display(), .bins.join(", ")
    )]
    Ambiguous {
        /// The crate that was built.
        path: PathBuf,
        /// The names of its executables.
        bins: Vec<String>,
    },
}

/// `output` after a colon and a line break, or nothing when there is none.
fn colon(output: &str) -> String {
    if output.is_empty() {
        String::new()
    } else {
        format!(":\n{output}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artifact(manifest: &Path, kind: &str, executable: Option<&str>) -> String {
        serde_json::json!({
            "reason": "compiler-artifact",
            "manifest_path": manifest,
            "target": { "kind": [kind] },
            "executable": executable,
        })
        .to_string()
    }

    #[test]
    fn the_executables_are_those_of_the_package_that_was_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join("ours/Cargo.toml");
        let theirs = dir.path().join("theirs/Cargo.toml");
        for manifest in [&ours, &theirs] {
            std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
            std::fs::write(manifest, "").unwrap();
        }
        let messages = [
            artifact(&ours, "bin", None),
            artifact(&theirs, "bin", Some("/t/theirs")),
            artifact(&ours, "custom-build", Some("/t/build-script")),
            artifact(&ours, "bin", Some("/t/ours")),
            r#"{"reason":"build-finished","success":true}"#.to_owned(),
            "not json".to_owned(),
        ]
        .join("\n");

        let found = executables_of(&messages, &ours.canonicalize().unwrap());

        assert_eq!(found, [PathBuf::from("/t/ours")]);
    }

    #[test]
    fn long_output_is_cut_to_its_first_lines() {
        let output = (1..=50)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");

        let shown = excerpt(&output);

        assert!(shown.starts_with("line 1\n"));
        assert!(shown.contains("line 40\n"));
        assert!(!shown.contains("line 41"));
        assert!(shown.ends_with("... and 10 more lines"));
        assert_eq!(excerpt("  short\n"), "short");
    }
}
