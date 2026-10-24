//! The crate `velox plugin new` writes: a plugin with one tool, to edit into the one you want.

use std::fs;
use std::io;
use std::path::Path;

use crate::ask::Stop;

/// The crate's manifest. The empty `[workspace]` keeps it a crate of its own, so a `Cargo.toml`
/// above the directory it was written to does not claim it.
const MANIFEST: &str = r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"

[dependencies]
schemars = "1"
serde = { version = "1", features = ["derive"] }
velox-sdk = "{sdk}"

[workspace]
"#;

/// The plugin: one tool, and the `main` that serves it to velox.
const MAIN: &str = r#"//! {name}, a velox plugin.
//!
//! velox builds this crate where it lives. Edit it, then run `/reload` in velox to build it again
//! and start the new version.

use std::process::ExitCode;

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{PluginBuilder, Tool, ToolCx, ToolError, ToolOutput};

/// The plugin's id: the `id` of its `[[plugin]]` entry in velox's config.
const ID: &str = "{name}";

struct Hello;

#[derive(Deserialize, JsonSchema)]
struct HelloArgs {
    /// Who to greet.
    name: String,
}

impl Tool for Hello {
    const NAME: &'static str = "hello";
    const DESCRIPTION: &'static str = "Greet someone by name.";
    type Args = HelloArgs;

    async fn call(&self, args: HelloArgs, _cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::text(format!("Hello, {}!", args.name)))
    }
}

fn main() -> ExitCode {
    velox_sdk::run(PluginBuilder::new(ID).tool(Hello))
}
"#;

/// A plugin's name is its id, its crate's name and its executable's, so it has to be good for all
/// three: lowercase letters, digits, `-` and `_`, starting with a letter.
pub(super) fn check_name(name: &str) -> Result<(), Stop> {
    let mut chars = name.chars();
    let starts_well = chars.next().is_some_and(|c| c.is_ascii_lowercase());
    let rest_is_plain =
        chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if starts_well && rest_is_plain {
        Ok(())
    } else {
        Err(Stop::failed(format!(
            "`{name}` cannot name a plugin: use lowercase letters, digits, `-` and `_`, and start \
             with a letter"
        )))
    }
}

/// Writes the crate called `name` into `dir`, which must not hold anything yet.
pub(super) fn write(dir: &Path, name: &str) -> Result<(), Stop> {
    let failed = |error: io::Error| Stop::failed(format!("{}: {error}", dir.display()));
    if fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some()) {
        return Err(Stop::failed(format!(
            "{} is not empty: choose another place with `--dir`",
            dir.display()
        )));
    }
    fs::create_dir_all(dir.join("src")).map_err(failed)?;
    let fill = |template: &str| {
        template
            .replace("{name}", name)
            .replace("{sdk}", env!("CARGO_PKG_VERSION"))
    };
    fs::write(dir.join("Cargo.toml"), fill(MANIFEST)).map_err(failed)?;
    fs::write(dir.join("src/main.rs"), fill(MAIN)).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_has_to_be_good_for_an_id_a_crate_and_an_executable() {
        for good in ["lint", "my-lint_2", "a"] {
            assert!(check_name(good).is_ok(), "{good}");
        }
        for bad in [
            "", "Lint", "2lint", "-lint", "my lint", "../lint", "lint.rs",
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_crate_is_written_under_the_name_and_into_an_empty_directory_only() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("lint");

        write(&target, "lint").unwrap();

        let manifest = fs::read_to_string(target.join("Cargo.toml")).unwrap();
        assert!(manifest.contains("name = \"lint\""), "{manifest}");
        assert!(manifest.contains(&format!("velox-sdk = \"{}\"", env!("CARGO_PKG_VERSION"))));
        let main = fs::read_to_string(target.join("src/main.rs")).unwrap();
        assert!(main.contains("const ID: &str = \"lint\";"), "{main}");
        let again = write(&target, "lint").unwrap_err();
        assert!(
            matches!(&again, Stop::Failed(m) if m.contains("not empty")),
            "{again:?}"
        );
    }
}
