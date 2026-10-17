//! The `read` tool.

use std::path::Path;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use velox_sdk::{Tool, ToolCx, ToolError, ToolOutput};

use crate::io_error;

/// The most lines one call returns.
const MAX_LINES: usize = 2000;
/// The most bytes of text one call returns.
const MAX_BYTES: usize = 50 * 1024;

pub(crate) struct Read;

#[derive(Deserialize, JsonSchema)]
pub(crate) struct ReadArgs {
    /// Path of the file to read, absolute or relative to the working directory.
    path: String,
    /// Line to start from, counting from 1.
    offset: Option<usize>,
    /// Maximum number of lines to return.
    limit: Option<usize>,
}

impl Tool for Read {
    const NAME: &'static str = "read";
    const DESCRIPTION: &'static str = "Read a UTF-8 text file. Output is capped at 2000 lines or \
        50KB; when it is cut off, the result says which lines were shown so you can continue \
        with `offset`.";
    type Args = ReadArgs;

    async fn call(&self, args: ReadArgs, _cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let path = Path::new(&args.path);
        let bytes = tokio::fs::read(path)
            .await
            .map_err(|error| io_error("read", path, &error))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| ToolError::new(format!("{} is not a UTF-8 text file", path.display())))?;
        let window = Window::of(&text, args.offset, args.limit)?;
        Ok(ToolOutput::text(window.render()).with_details(json!({
            "path": args.path,
            "start_line": window.start,
            "end_line": window.end,
            "total_lines": window.total,
            "truncated": window.end < window.total,
        })))
    }
}

/// The part of a file one call returns.
#[derive(Debug, PartialEq, Eq)]
struct Window {
    text: String,
    /// First line returned, counting from 1.
    start: usize,
    /// Last line returned; `start - 1` when none.
    end: usize,
    total: usize,
}

impl Window {
    /// The lines of `text` from `offset` (1-based), at most `limit` of them and within the
    /// size caps. A line over the byte cap on its own is cut at a character boundary.
    fn of(text: &str, offset: Option<usize>, limit: Option<usize>) -> Result<Self, ToolError> {
        let total = text.lines().count();
        let start = offset.unwrap_or(1).max(1);
        if start > total.max(1) {
            return Err(ToolError::new(format!(
                "offset {start} is past the end of the file ({total} lines)"
            )));
        }
        let wanted = limit.unwrap_or(MAX_LINES).min(MAX_LINES);
        let mut shown = String::new();
        let mut end = start - 1;
        for line in text.lines().skip(start - 1).take(wanted) {
            if shown.len() + line.len() + 1 > MAX_BYTES {
                if end < start {
                    shown.extend(line.chars().scan(0, |size, character| {
                        *size += character.len_utf8();
                        (*size <= MAX_BYTES).then_some(character)
                    }));
                    shown.push('\n');
                    end = start;
                }
                break;
            }
            shown.push_str(line);
            shown.push('\n');
            end += 1;
        }
        Ok(Self {
            text: shown,
            start,
            end,
            total,
        })
    }

    /// The text, followed by a note on how to continue when the file was cut off.
    fn render(&self) -> String {
        if self.end >= self.total {
            return self.text.clone();
        }
        format!(
            "{}\n[Showing lines {}-{} of {}. Use offset={} to continue.]",
            self.text,
            self.start,
            self.end,
            self.total,
            self.end + 1,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_BYTES, MAX_LINES, Window};

    fn numbered(count: usize) -> String {
        (1..=count)
            .map(|n| format!("line {n}\n"))
            .collect::<Vec<_>>()
            .concat()
    }

    #[test]
    fn a_small_file_is_returned_whole() {
        let window = Window::of("a\nb\n", None, None).unwrap();
        assert_eq!(window.text, "a\nb\n");
        assert_eq!((window.start, window.end, window.total), (1, 2, 2));
        assert_eq!(window.render(), "a\nb\n");
    }

    #[test]
    fn offset_and_limit_select_lines() {
        let window = Window::of(&numbered(10), Some(3), Some(2)).unwrap();
        assert_eq!(window.text, "line 3\nline 4\n");
        assert_eq!((window.start, window.end), (3, 4));
        assert!(window.render().ends_with("Use offset=5 to continue.]"));
    }

    #[test]
    fn output_is_capped_at_the_line_limit_and_says_how_to_continue() {
        let window = Window::of(&numbered(MAX_LINES + 5), None, None).unwrap();
        assert_eq!(window.end, MAX_LINES);
        assert!(window.render().contains("Use offset=2001 to continue."));
    }

    #[test]
    fn output_is_capped_at_the_byte_limit_on_a_line_boundary() {
        let text = "x".repeat(1000) + "\n";
        let window = Window::of(&text.repeat(100), None, None).unwrap();
        assert!(window.text.len() <= MAX_BYTES);
        assert!(window.text.ends_with("x\n"));
        assert!(window.end < 100);
    }

    #[test]
    fn a_single_huge_line_is_cut_on_a_character_boundary() {
        let window = Window::of(&"é".repeat(MAX_BYTES), None, None).unwrap();
        assert!(window.text.len() <= MAX_BYTES + 1);
        assert_eq!(window.end, 1);
    }

    #[test]
    fn an_offset_past_the_end_is_an_error() {
        let error = Window::of("a\nb\n", Some(3), None).unwrap_err();
        assert_eq!(
            error.message(),
            "offset 3 is past the end of the file (2 lines)"
        );
    }

    #[test]
    fn an_empty_file_reads_as_empty() {
        let window = Window::of("", None, None).unwrap();
        assert_eq!(window.text, "");
        assert_eq!(window.render(), "");
    }
}
