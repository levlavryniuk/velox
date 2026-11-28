//! The `edit` tool.

use std::ops::Range;
use std::path::Path;

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{
    ExecutionMode, Role, StyledLine, StyledSpan, Tool, ToolCx, ToolError, ToolOutput, ToolResult,
};

use crate::change;
use crate::io_error;
use crate::ledger::Ledger;
use crate::overwrite::overwrite;

pub(crate) struct Edit {
    ledger: Ledger,
}

impl Edit {
    pub(crate) fn new(ledger: Ledger) -> Self {
        Self { ledger }
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct EditArgs {
    /// Path of the file to edit, absolute or relative to the working directory.
    path: String,
    /// The replacements to make. Each is matched against the original file, not against the
    /// result of the previous one, so they must not overlap.
    edits: Vec<Replacement>,
}

#[derive(Deserialize, JsonSchema)]
struct Replacement {
    /// The exact text to replace. It must occur exactly once in the file: include enough
    /// surrounding lines to make it unique.
    old_text: String,
    /// The text to put in its place.
    new_text: String,
}

impl Tool for Edit {
    const NAME: &'static str = "edit";
    const DESCRIPTION: &'static str = "Edit a file by replacing exact pieces of text. Every \
        `old_text` must match the file exactly once, whitespace included; if any edit fails, the \
        file is left untouched. You must have `read` the file, and it must not have changed since.";
    // Two edits to one file in a group would each read the original and one would lose.
    const MODE: ExecutionMode = ExecutionMode::Sequential;
    type Args = EditArgs;

    async fn call(&self, args: EditArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let path = Path::new(&args.path);
        let bytes = tokio::fs::read(path)
            .await
            .map_err(|error| io_error("read", path, &error))?;
        self.ledger.ensure_current(path, &bytes).await?;
        let original = String::from_utf8(bytes)
            .map_err(|_| ToolError::new(format!("{} is not a UTF-8 text file", path.display())))?;
        let edited = apply(&original, &args.edits).map_err(ToolError::new)?;
        overwrite(path, Some(original.as_bytes()), edited.as_bytes())
            .await
            .map_err(|error| io_error("write", path, &error))?;
        let seen = self.ledger.record(path, edited.as_bytes()).await;
        change::record(cx.core(), Some(original.as_bytes()), &seen).await;
        let count = args.edits.len();
        Ok(
            ToolOutput::text(format!("Edited {}: {count} replacement(s)", args.path))
                .with_details(seen.details([("edits", count.into())])),
        )
    }

    fn display_call(&self, args: &EditArgs) -> Option<Vec<StyledLine>> {
        let count = args.edits.len();
        let size = format!(" ({count} edit{})", if count == 1 { "" } else { "s" });
        Some(vec![StyledLine::from(vec![
            StyledSpan::new("edit").role(Role::Accent).bold(),
            StyledSpan::new(format!(" {}", args.path)),
            StyledSpan::new(size).role(Role::Muted),
        ])])
    }

    /// What changed, as the lines removed and added by each replacement. A failed edit changed
    /// nothing, so it is left to say why.
    fn display_result(
        &self,
        args: &EditArgs,
        result: &ToolResult,
        partial: bool,
    ) -> Option<Vec<StyledLine>> {
        if partial || result.is_error {
            return None;
        }
        let diff = |marker: &str, role: Role, text: &str| {
            text.lines()
                .map(|line| StyledLine::with_role(role, format!("{marker} {line}")))
                .collect::<Vec<_>>()
        };
        Some(
            args.edits
                .iter()
                .flat_map(|edit| {
                    let removed = diff("-", Role::Error, &edit.old_text);
                    let added = diff("+", Role::Success, &edit.new_text);
                    removed.into_iter().chain(added)
                })
                .collect(),
        )
    }
}

/// Applies every replacement to `original`, or reports the first that cannot be applied.
fn apply(original: &str, edits: &[Replacement]) -> Result<String, String> {
    if edits.is_empty() {
        return Err("no edits given".to_owned());
    }
    let mut spans = Vec::with_capacity(edits.len());
    for (index, edit) in edits.iter().enumerate() {
        let span = locate(original, &edit.old_text)
            .map_err(|problem| format!("edit {}: {problem}", index + 1))?;
        spans.push((span, edit.new_text.as_str()));
    }
    spans.sort_by_key(|(span, _)| span.start);
    let overlapping = spans
        .iter()
        .zip(spans.iter().skip(1))
        .find(|((earlier, _), (later, _))| earlier.end > later.start);
    if let Some((_, (later, _))) = overlapping {
        return Err(format!(
            "edits overlap around byte {}; merge them into one",
            later.start
        ));
    }
    let mut edited = String::with_capacity(original.len());
    let mut copied = 0;
    for (span, new_text) in spans {
        edited.push_str(original.get(copied..span.start).unwrap_or_default());
        edited.push_str(new_text);
        copied = span.end;
    }
    edited.push_str(original.get(copied..).unwrap_or_default());
    Ok(edited)
}

/// Where `needle` occurs in `text`, which must be exactly once.
fn locate(text: &str, needle: &str) -> Result<Range<usize>, String> {
    if needle.is_empty() {
        return Err("old_text is empty".to_owned());
    }
    let mut matches = text.match_indices(needle);
    let Some((start, _)) = matches.next() else {
        return Err("old_text was not found; it must match the file exactly".to_owned());
    };
    if matches.next().is_some() {
        let count = 2 + matches.count();
        return Err(format!(
            "old_text occurs {count} times; add surrounding context to make it unique"
        ));
    }
    Ok(start..start + needle.len())
}

#[cfg(test)]
mod tests {
    use super::{Replacement, apply};

    fn replace(old: &str, new: &str) -> Replacement {
        Replacement {
            old_text: old.to_owned(),
            new_text: new.to_owned(),
        }
    }

    #[test]
    fn replacements_apply_to_the_original_in_any_order() {
        let edited = apply("a b c", &[replace("c", "3"), replace("a", "1")]).unwrap();
        assert_eq!(edited, "1 b 3");
    }

    #[test]
    fn a_missing_match_names_the_edit() {
        let error = apply("abc", &[replace("b", "B"), replace("x", "y")]).unwrap_err();
        assert_eq!(
            error,
            "edit 2: old_text was not found; it must match the file exactly"
        );
    }

    #[test]
    fn an_ambiguous_match_is_rejected_with_its_count() {
        let error = apply("aXaXa", &[replace("a", "b")]).unwrap_err();
        assert!(error.contains("occurs 3 times"), "{error}");
    }

    #[test]
    fn overlapping_edits_are_rejected() {
        let error = apply("abcd", &[replace("abc", "1"), replace("bcd", "2")]).unwrap_err();
        assert!(error.starts_with("edits overlap"), "{error}");
    }

    #[test]
    fn an_empty_old_text_and_an_empty_edit_list_are_rejected() {
        assert_eq!(
            apply("abc", &[replace("", "x")]).unwrap_err(),
            "edit 1: old_text is empty"
        );
        assert_eq!(apply("abc", &[]).unwrap_err(), "no edits given");
    }
}
