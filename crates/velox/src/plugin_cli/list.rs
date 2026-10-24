//! `velox plugin list`: the plugins of the config and where each came from.

use std::fmt::Write as _;

use velox_core::{CargoSource, PluginEntry, PluginSource};

use super::Context;
use crate::print;

const HEADER: [&str; 4] = ["ID", "SOURCE", "VERSION", "STATE"];

/// Prints a line for each `[[plugin]]` entry, in config order.
pub(super) fn list(cx: &Context) {
    if cx.config.plugins.is_empty() {
        print::out("No plugins in the config.");
        return;
    }
    let rows: Vec<[String; 4]> = cx.config.plugins.iter().map(|e| row(cx, e)).collect();
    print::out(&table(&rows));
}

fn row(cx: &Context, entry: &PluginEntry) -> [String; 4] {
    let (source, version) = match &entry.source {
        None => (
            "first-party".to_owned(),
            env!("CARGO_PKG_VERSION").to_owned(),
        ),
        Some(source) => (describe(source), version(cx, &entry.id, source)),
    };
    let state = if entry.enabled { "enabled" } else { "disabled" };
    [entry.id.clone(), source, version, state.to_owned()]
}

/// The version of an installed plugin, which a linked one has no copy of.
fn version(cx: &Context, id: &str, source: &PluginSource) -> String {
    match source {
        PluginSource::Cargo(cargo) => cx
            .installs
            .version_of(id, cargo.crate_name.as_deref())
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

/// The rows under a header, the columns padded to line up.
fn table(rows: &[[String; 4]]) -> String {
    let header = HEADER.map(str::to_owned);
    let widths: [usize; 4] = std::array::from_fn(|column| {
        std::iter::once(&header)
            .chain(rows)
            .filter_map(|row| row.get(column))
            .map(|cell| cell.chars().count())
            .max()
            .unwrap_or_default()
    });
    let mut text = String::new();
    for row in std::iter::once(&header).chain(rows) {
        let cells: Vec<String> = row
            .iter()
            .zip(widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        // Formatting into a string cannot fail.
        writeln!(text, "{}", cells.join("  ").trim_end()).ok();
    }
    text.trim_end().to_owned()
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

    #[test]
    fn the_table_lines_its_columns_up() {
        let rows = [
            ["files", "first-party", "0.1.0", "enabled"].map(str::to_owned),
            ["lint", "crate velox-lint 0.2", "0.2.1", "disabled"].map(str::to_owned),
        ];

        assert_eq!(
            table(&rows),
            "ID     SOURCE                VERSION  STATE\n\
             files  first-party           0.1.0    enabled\n\
             lint   crate velox-lint 0.2  0.2.1    disabled"
        );
    }
}
