//! The `read` tool.

use std::path::Path;

use schemars::JsonSchema;
use serde::Deserialize;
use velox_picture::Picture;
use velox_sdk::{ContentBlock, Role, StyledLine, StyledSpan, Tool, ToolCx, ToolError, ToolOutput};

use crate::ledger::Ledger;
use crate::load::load_existing;

/// The most lines one call returns.
const MAX_LINES: usize = 2000;
/// The most bytes of text one call returns.
const MAX_BYTES: usize = 50 * 1024;
/// The file a skill is defined in.
const SKILL_FILE: &str = "SKILL.md";

pub(crate) struct Read {
    ledger: Ledger,
}

impl Read {
    pub(crate) fn new(ledger: Ledger) -> Self {
        Self { ledger }
    }
}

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
    const DESCRIPTION: &'static str = "Read a UTF-8 text file, or look at an image (png, jpeg, \
        gif, webp). Text output is capped at 2000 lines or 50KB; when it is cut off, the result \
        says which lines were shown so you can continue with `offset`.";
    type Args = ReadArgs;

    async fn call(&self, args: ReadArgs, _cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let path = Path::new(&args.path);
        let bytes = load_existing(path).await?;
        if Picture::is_readable(&bytes) {
            return look_at(&self.ledger, &args.path, bytes).await;
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| ToolError::new(format!("{} is not a UTF-8 text file", path.display())))?;
        let slice = LineSlice::of(&text, args.offset, args.limit)?;
        let seen = self.ledger.record(path, text.as_bytes()).await;
        Ok(ToolOutput::text(slice.render()).with_details(seen.details([
            ("start_line", slice.start.into()),
            ("end_line", slice.end.into()),
            ("total_lines", slice.total.into()),
            ("truncated", (slice.end < slice.total).into()),
        ])))
    }

    fn display_call(&self, args: &ReadArgs) -> Option<Vec<StyledLine>> {
        let mut spans = match skill_name(&args.path) {
            Some(name) => vec![
                StyledSpan::new("skill").role(Role::Accent).bold(),
                StyledSpan::new(format!(" {name}")).bold(),
            ],
            None => vec![
                StyledSpan::new("read").role(Role::Accent).bold(),
                StyledSpan::new(format!(" {}", args.path)),
            ],
        };
        let range = requested_range(args.offset, args.limit);
        spans.push(StyledSpan::new(range).role(Role::Muted));
        Some(vec![StyledLine::from(spans)])
    }
}

/// The name of the skill whose `SKILL.md` is at `path`: the name of its directory, as pi names
/// a skill. `None` for any other file.
fn skill_name(path: &str) -> Option<&str> {
    let path = Path::new(path);
    if path.file_name()? != SKILL_FILE {
        return None;
    }
    path.parent()?.file_name()?.to_str()
}

/// What `read` returns for an image file: the image, and a line saying what it is. The file is
/// only remembered as read once it decoded, so a broken image does not unlock it for changes.
async fn look_at(ledger: &Ledger, path: &str, bytes: Vec<u8>) -> Result<ToolOutput, ToolError> {
    let undecodable =
        |error: &dyn std::fmt::Display| ToolError::new(format!("could not decode {path}: {error}"));
    let (bytes, picture) = tokio::task::spawn_blocking(move || {
        let picture = Picture::from_file(&bytes);
        (bytes, picture)
    })
    .await
    .map_err(|error| undecodable(&error))?;
    let picture = picture.map_err(|error| undecodable(&error))?;
    let seen = ledger.record(Path::new(path), &bytes).await;
    Ok(ToolOutput {
        content: vec![
            ContentBlock::text(picture.caption(path)),
            ContentBlock::image(picture.png),
        ],
        details: seen.details([
            ("width", picture.width.into()),
            ("height", picture.height.into()),
        ]),
        usage: None,
    })
}

/// The line range a call asks for, as `:first-last`, `:first-` or nothing. The last line is the
/// last one the call can return, which is less than asked for when `limit` is over the line cap.
fn requested_range(offset: Option<usize>, limit: Option<usize>) -> String {
    let first = first_line(offset);
    match (offset, limit) {
        (None, None) => String::new(),
        (_, None) => format!(":{first}-"),
        (_, Some(limit)) => format!(":{first}-{}", first.saturating_add(line_count(limit) - 1)),
    }
}

/// The line a call starts from, counting from 1.
fn first_line(offset: Option<usize>) -> usize {
    offset.unwrap_or(1).max(1)
}

/// How many lines a call returns at most, when it asks for `limit`.
fn line_count(limit: usize) -> usize {
    limit.clamp(1, MAX_LINES)
}

/// The part of a file one call returns.
#[derive(Debug, PartialEq, Eq)]
struct LineSlice {
    text: String,
    /// First line returned, counting from 1.
    start: usize,
    /// Last line returned; `start - 1` when none.
    end: usize,
    total: usize,
}

impl LineSlice {
    /// The lines of `text` from `offset` (1-based), at most `limit` of them and within the
    /// size caps. A line over the byte cap on its own is cut at a character boundary.
    ///
    /// Lines keep their endings as they are in the file, so text taken from them matches it: a
    /// CRLF file reads with its `\r`, and a last line without an ending reads without one.
    fn of(text: &str, offset: Option<usize>, limit: Option<usize>) -> Result<Self, ToolError> {
        let lines = || text.split_inclusive('\n');
        let total = lines().count();
        let start = first_line(offset);
        if start > total.max(1) {
            return Err(ToolError::new(format!(
                "offset {start} is past the end of the file ({total} lines)"
            )));
        }
        let wanted = line_count(limit.unwrap_or(MAX_LINES));
        let mut shown = String::new();
        let mut end = start - 1;
        for line in lines().skip(start - 1).take(wanted) {
            if shown.len() + line.len() > MAX_BYTES {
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
    use super::{LineSlice, MAX_BYTES, MAX_LINES};

    fn numbered(count: usize) -> String {
        (1..=count)
            .map(|n| format!("line {n}\n"))
            .collect::<Vec<_>>()
            .concat()
    }

    #[test]
    fn a_small_file_is_returned_whole() {
        let slice = LineSlice::of("a\nb\n", None, None).unwrap();
        assert_eq!(slice.text, "a\nb\n");
        assert_eq!((slice.start, slice.end, slice.total), (1, 2, 2));
        assert_eq!(slice.render(), "a\nb\n");
    }

    #[test]
    fn offset_and_limit_select_lines() {
        let slice = LineSlice::of(&numbered(10), Some(3), Some(2)).unwrap();
        assert_eq!(slice.text, "line 3\nline 4\n");
        assert_eq!((slice.start, slice.end), (3, 4));
        assert!(slice.render().ends_with("Use offset=5 to continue.]"));
    }

    #[test]
    fn output_is_capped_at_the_line_limit_and_says_how_to_continue() {
        let slice = LineSlice::of(&numbered(MAX_LINES + 5), None, None).unwrap();
        assert_eq!(slice.end, MAX_LINES);
        assert!(slice.render().contains("Use offset=2001 to continue."));
    }

    #[test]
    fn output_is_capped_at_the_byte_limit_on_a_line_boundary() {
        let text = "x".repeat(1000) + "\n";
        let slice = LineSlice::of(&text.repeat(100), None, None).unwrap();
        assert!(slice.text.len() <= MAX_BYTES);
        assert!(slice.text.ends_with("x\n"));
        assert!(slice.end < 100);
    }

    #[test]
    fn a_single_huge_line_is_cut_on_a_character_boundary() {
        let slice = LineSlice::of(&"é".repeat(MAX_BYTES), None, None).unwrap();
        assert!(slice.text.len() <= MAX_BYTES + 1);
        assert_eq!(slice.end, 1);
    }

    #[test]
    fn a_limit_of_zero_still_returns_a_line() {
        let slice = LineSlice::of("a\nb\n", None, Some(0)).unwrap();
        assert_eq!(slice.text, "a\n");
    }

    #[test]
    fn an_offset_past_the_end_is_an_error() {
        let error = LineSlice::of("a\nb\n", Some(3), None).unwrap_err();
        assert_eq!(
            error.message(),
            "offset 3 is past the end of the file (2 lines)"
        );
    }

    #[test]
    fn an_empty_file_reads_as_empty() {
        let slice = LineSlice::of("", None, None).unwrap();
        assert_eq!(slice.text, "");
        assert_eq!(slice.render(), "");
    }
}
