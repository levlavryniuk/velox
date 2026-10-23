//! `velox plugin list`: the plugins of the config and where each came from.

use std::fmt::Write as _;

use velox_core::{PluginEntry, PluginSource};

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
        Some(source) => (
            describe(source),
            cx.installs
                .version_of(&entry.id, source.crate_name.as_deref())
                .unwrap_or_else(|| "unknown".to_owned()),
        ),
    };
    let state = if entry.enabled { "enabled" } else { "disabled" };
    [entry.id.clone(), source, version, state.to_owned()]
}

/// A source as one phrase: `crate velox-lint 0.2`, `git https://… (tag v1)`.
fn describe(source: &PluginSource) -> String {
    let (Some(name), None) = (&source.crate_name, &source.git) else {
        return describe_other(source);
    };
    match &source.version {
        Some(version) => format!("crate {name} {version}"),
        None => format!("crate {name}"),
    }
}

fn describe_other(source: &PluginSource) -> String {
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
    match &source.path {
        Some(path) => format!("path {}", path.display()),
        None => format!("executable {}", source.bin),
    }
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

    fn source() -> PluginSource {
        PluginSource {
            crate_name: None,
            version: None,
            git: None,
            rev: None,
            tag: None,
            branch: None,
            path: None,
            bin: "lint".to_owned(),
        }
    }

    #[test]
    fn a_source_reads_as_one_phrase() {
        let krate = PluginSource {
            crate_name: Some("velox-lint".to_owned()),
            version: Some("0.2".to_owned()),
            ..source()
        };
        let git = PluginSource {
            git: Some("https://example.com/lint.git".to_owned()),
            tag: Some("v1".to_owned()),
            ..source()
        };
        let bare = PluginSource {
            crate_name: Some("velox-lint".to_owned()),
            ..source()
        };

        assert_eq!(describe(&krate), "crate velox-lint 0.2");
        assert_eq!(describe(&bare), "crate velox-lint");
        assert_eq!(describe(&git), "git https://example.com/lint.git (tag v1)");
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
