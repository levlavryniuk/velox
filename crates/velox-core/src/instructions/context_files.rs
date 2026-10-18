//! Context files (`AGENTS.md`), discovered as pi does.
//!
//! The global directory's file comes first, then one file from each directory from the
//! filesystem root down to the working directory, so the file nearest the work reads last.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::prompt::Environment;

/// What a directory may hold, in precedence order: the first that exists is its context file.
const CANDIDATES: [&str; 5] = [
    "AGENTS.override.md",
    "AGENTS.md",
    "AGENTS.MD",
    "CLAUDE.md",
    "CLAUDE.MD",
];

/// A context file and what it says.
pub(super) struct ContextFile {
    path: PathBuf,
    content: String,
}

/// The context files that apply to `environment`, and a warning for each one that could not be
/// read.
pub(super) fn discover(environment: &Environment) -> (Vec<ContextFile>, Vec<String>) {
    let mut ancestors: Vec<&Path> = environment.cwd.ancestors().collect();
    ancestors.reverse();
    let global = environment.global_dir();
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let mut warnings = Vec::new();
    for dir in global.iter().map(PathBuf::as_path).chain(ancestors) {
        if seen.insert(dir) {
            found.extend(load_from(dir, &mut warnings));
        }
    }
    (found, warnings)
}

fn load_from(dir: &Path, warnings: &mut Vec<String>) -> Option<ContextFile> {
    for name in CANDIDATES {
        let path = dir.join(name);
        if !path.is_file() {
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                let content = content
                    .strip_prefix('\u{feff}')
                    .unwrap_or(&content)
                    .to_owned();
                return Some(ContextFile { path, content });
            }
            Err(error) => {
                warnings.push(format!("context file {}: {error}, skipped", path.display()));
            }
        }
    }
    None
}

pub(super) fn render(files: &[ContextFile]) -> String {
    let files = files.iter().map(|file| {
        format!(
            "<project_instructions path=\"{}\">\n{}\n</project_instructions>",
            file.path.display(),
            file.content
        )
    });
    std::iter::once("Project-specific instructions and guidelines:".to_owned())
        .chain(files)
        .collect::<Vec<_>>()
        .join("\n\n")
}
