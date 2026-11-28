//! Building and installing with `cargo install`: plugins, and velox itself.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Command;

use crate::ask::Stop;
use crate::cli::Origin;

/// Why a plugin needs cargo, and where to get it.
const CARGO_MISSING: &str = "cargo is not installed, and velox builds plugins with it: install \
                             Rust from https://rustup.rs and try again";

/// Installs what `origin` names into `root`, which gets the executables in `root/bin`; without a
/// `root`, cargo's own is used. With `bin`, only that executable is built. Cargo's own output
/// goes to the terminal, as a build can take a while.
pub(crate) fn install(origin: &Origin, bin: Option<&str>, root: Option<&Path>) -> Result<(), Stop> {
    let mut cargo = Command::new("cargo");
    cargo.args(install_args(origin, bin, root));
    if let Some(root) = root {
        cargo.env("PATH", path_with(&root.join("bin")));
    }
    let status = match cargo.status() {
        Ok(status) => status,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(Stop::Failed(CARGO_MISSING.to_owned()));
        }
        Err(error) => return Err(Stop::failed(format!("could not run cargo: {error}"))),
    };
    if status.success() {
        Ok(())
    } else {
        Err(Stop::failed(format!("cargo install failed ({status})")))
    }
}

/// The `PATH` of this process with `dir` in it. Cargo warns that the executables it installed
/// are not on the `PATH`, which is true and does not matter: velox runs them by their path.
fn path_with(dir: &Path) -> OsString {
    let existing = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::iter::once(dir.to_owned()).chain(std::env::split_paths(&existing));
    std::env::join_paths(paths).unwrap_or(existing)
}

fn install_args(origin: &Origin, bin: Option<&str>, root: Option<&Path>) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["install".into()];
    if let Some(root) = root {
        args.extend(["--root".into(), root.into()]);
    }
    let flags = [
        ("--git", &origin.git),
        ("--rev", &origin.rev),
        ("--tag", &origin.tag),
        ("--branch", &origin.branch),
        ("--version", &origin.version),
    ];
    for (flag, value) in flags {
        if let Some(value) = value {
            args.extend([flag.into(), value.into()]);
        }
    }
    if let Some(bin) = bin {
        args.extend(["--bin".into(), bin.into()]);
    }
    args.extend(origin.crate_name.iter().map(OsString::from));
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(origin: &Origin, bin: Option<&str>) -> Vec<String> {
        install_args(origin, bin, Some(Path::new("/data/plugins/.staging")))
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_crate_is_installed_into_the_root_at_the_version_asked_for() {
        let origin = Origin {
            crate_name: Some("velox-lint".to_owned()),
            version: Some("0.2".to_owned()),
            ..Origin::default()
        };

        assert_eq!(
            args(&origin, None),
            [
                "install",
                "--root",
                "/data/plugins/.staging",
                "--version",
                "0.2",
                "velox-lint"
            ]
        );
    }

    #[test]
    fn without_a_root_cargo_installs_where_it_always_does() {
        let origin = Origin {
            crate_name: Some("velox-agent".to_owned()),
            ..Origin::default()
        };

        assert_eq!(
            install_args(&origin, None, None),
            ["install", "velox-agent"]
        );
    }

    #[test]
    fn a_git_source_passes_its_ref_and_the_executable_through() {
        let origin = Origin {
            git: Some("https://example.com/lint.git".to_owned()),
            tag: Some("v1".to_owned()),
            ..Origin::default()
        };

        assert_eq!(
            args(&origin, Some("lint")),
            [
                "install",
                "--root",
                "/data/plugins/.staging",
                "--git",
                "https://example.com/lint.git",
                "--tag",
                "v1",
                "--bin",
                "lint"
            ]
        );
    }
}
