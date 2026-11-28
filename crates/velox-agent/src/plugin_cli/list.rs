//! `vx plugin list`: the plugins of the config and where each came from.

use velox_engine::{CargoSource, Config, PluginEntry, PluginSource};

use super::Context;
use super::installs::Installs;
use crate::plugins::{EXTRAS, Extra};
use crate::print;
use crate::table::table;

const HEADER: [&str; 4] = ["ID", "SOURCE", "VERSION", "STATE"];

/// Prints a line for each `[[plugin]]` entry, in config order, then one for each first-party
/// Extra the config does not name: the way to learn that a newer velox brought one.
pub(super) fn list(cx: &Context) {
    let available = unnamed_extras(&cx.config);
    let mut rows: Vec<[String; 4]> = cx.config.plugins.iter().map(|e| row(cx, e)).collect();
    rows.extend(available.iter().map(|extra| available_row(extra)));
    print::out(&table(HEADER, &rows));
    if let Some(extra) = available.first() {
        print::out(&format!(
            "\nTurn an available Extra on with `vx plugin enable {}`.",
            extra.id
        ));
    }
}

/// The Extras that no `[[plugin]]` entry of `config` is for.
fn unnamed_extras(config: &Config) -> Vec<&'static Extra> {
    EXTRAS
        .iter()
        .filter(|extra| config.plugins.iter().all(|entry| entry.id != extra.id))
        .collect()
}

fn row(cx: &Context, entry: &PluginEntry) -> [String; 4] {
    let (source, version) = origin(Some(&cx.installs), entry);
    let state = if entry.enabled { "enabled" } else { "disabled" };
    [entry.id.clone(), source, version, state.to_owned()]
}

fn available_row(extra: &Extra) -> [String; 4] {
    [
        extra.id.to_owned(),
        "first-party".to_owned(),
        env!("CARGO_PKG_VERSION").to_owned(),
        "available".to_owned(),
    ]
}

/// Where the plugin of `entry` came from and its version, each as a phrase. `installs` is where
/// third-party plugins are installed, when there is such a place.
pub(crate) fn origin(installs: Option<&Installs>, entry: &PluginEntry) -> (String, String) {
    match &entry.source {
        None => (
            "first-party".to_owned(),
            env!("CARGO_PKG_VERSION").to_owned(),
        ),
        Some(source) => (describe(source), version(installs, &entry.id, source)),
    }
}

/// The version of an installed plugin, which a linked one has no copy of.
fn version(installs: Option<&Installs>, id: &str, source: &PluginSource) -> String {
    match source {
        PluginSource::Cargo(cargo) => installs
            .and_then(|installs| installs.version_of(id, cargo.crate_name.as_deref()))
            .unwrap_or_else(|| "unknown".to_owned()),
        PluginSource::Path { .. } | PluginSource::Command { .. } => "-".to_owned(),
    }
}

/// A source as one phrase: `crate velox-lint 0.2`, `git https://… (tag v1)`, `path ~/lint`,
/// `command python3 lint.py`.
fn describe(source: &PluginSource) -> String {
    match source {
        PluginSource::Cargo(cargo) => describe_cargo(cargo),
        PluginSource::Path { path, .. } => format!("path {}", path.display()),
        PluginSource::Command { program, args } => {
            let words = std::iter::once(program).chain(args);
            format!(
                "command {}",
                words.map(String::as_str).collect::<Vec<_>>().join(" ")
            )
        }
    }
}

fn describe_cargo(source: &CargoSource) -> String {
    let (Some(name), None) = (&source.crate_name, &source.git) else {
        return describe_without_crate(source);
    };
    match &source.version {
        Some(version) => format!("crate {name} {version}"),
        None => format!("crate {name}"),
    }
}

fn describe_without_crate(source: &CargoSource) -> String {
    if let Some(git) = &source.git {
        let reference = [
            ("rev", &source.rev),
            ("tag", &source.tag),
            ("branch", &source.branch),
        ]
        .into_iter()
        .find_map(|(kind, value)| Some(format!(" ({kind} {})", value.as_ref()?)));
        return format!("git {git}{}", reference.unwrap_or_default());
    }
    format!("executable {}", source.bin)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> CargoSource {
        CargoSource {
            crate_name: None,
            version: None,
            git: None,
            rev: None,
            tag: None,
            branch: None,
            bin: "lint".to_owned(),
        }
    }

    #[test]
    fn a_source_reads_as_one_phrase() {
        let cargo = |source| describe(&PluginSource::Cargo(source));
        let krate = CargoSource {
            crate_name: Some("velox-lint".to_owned()),
            version: Some("0.2".to_owned()),
            ..source()
        };
        let git = CargoSource {
            git: Some("https://example.com/lint.git".to_owned()),
            tag: Some("v1".to_owned()),
            ..source()
        };
        let bare = CargoSource {
            crate_name: Some("velox-lint".to_owned()),
            ..source()
        };

        assert_eq!(cargo(krate), "crate velox-lint 0.2");
        assert_eq!(cargo(bare), "crate velox-lint");
        assert_eq!(cargo(git), "git https://example.com/lint.git (tag v1)");
    }

    #[test]
    fn a_linked_source_reads_as_where_it_runs_from() {
        let path = PluginSource::Path {
            path: "/home/me/lint".into(),
            bin: None,
        };
        let command = PluginSource::Command {
            program: "python3".to_owned(),
            args: vec!["/home/me/lint.py".to_owned(), "--fast".to_owned()],
        };

        assert_eq!(describe(&path), "path /home/me/lint");
        assert_eq!(
            describe(&command),
            "command python3 /home/me/lint.py --fast"
        );
    }
}
