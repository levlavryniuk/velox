//! The `subagent` tool: one call, one child `vx`, one answer.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use serde_json::json;
use tempfile::TempDir;
use velox_sdk::{Role, StyledLine, StyledSpan, Tool, ToolCx, ToolError, ToolOutput, ToolResult};

use crate::agents::{AGENTS, Agent};
use crate::child::{Launch, Limits};
use crate::supervise::{Outcome, Supervised, supervise};

/// The most lines of an answer the model is given.
const MAX_LINES: usize = 2000;
/// The most bytes of an answer the model is given.
const MAX_BYTES: usize = 50 * 1024;
/// What starts an answer given at the turn limit.
const OUT_OF_TURNS: &str = "[The subagent reached its turn limit and was told to answer, so this \
                            answer may be incomplete.]";
/// How many characters of the task the card's header shows.
const HEADER_WIDTH: usize = 80;

pub(crate) struct Subagent {
    /// The velox binary each subagent runs as.
    vx: PathBuf,
    /// How long a subagent may add nothing to its conversation before it is started again.
    watchdog: Duration,
}

impl Subagent {
    pub(crate) fn new(vx: PathBuf, watchdog: Duration) -> Self {
        Self { vx, watchdog }
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct SubagentArgs {
    /// The agent to delegate to.
    #[schemars(schema_with = "agent_names")]
    agent: String,
    /// The whole brief, standing on its own: what to find or check and why, what you already
    /// know, and what to return.
    task: String,
}

fn agent_names(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "type": "string", "enum": AGENTS.map(|agent| agent.name) })
}

impl Tool for Subagent {
    const NAME: &'static str = "subagent";
    const DESCRIPTION: &'static str = include_str!("tool.md");
    type Args = SubagentArgs;

    async fn call(&self, args: SubagentArgs, cx: &ToolCx) -> Result<ToolOutput, ToolError> {
        let agent = Agent::named(&args.agent)
            .ok_or_else(|| ToolError::new(format!("there is no agent `{}`", args.agent)))?;
        let info = cx.core().info().await?;
        let active = cx.core().model().await?;
        let transcript =
            Transcript::for_call(info.session_file.as_deref(), cx.call_id()).map_err(|error| {
                ToolError::new(format!("cannot make the subagent's session: {error}"))
            })?;
        let launch = Launch {
            vx: &self.vx,
            cwd: &info.cwd,
            config: info.config_path.as_deref(),
            session: &transcript.path,
            system_prompt: &agent.system_prompt(),
            model: &format!("{}/{}", active.provider, active.model.id),
            thinking: active.thinking,
        };
        let limits = Limits {
            watchdog: self.watchdog,
            max_turns: agent.max_turns,
        };
        let mut warnings = Vec::new();
        let on_warning = |warning: String| {
            warnings.push(format!("⚠ {warning}"));
            cx.progress(ToolOutput::text(warnings.join("\n")));
        };
        let supervised = supervise(&launch, &args.task, limits, cx.cancel(), on_warning)
            .await
            .map_err(|error| {
                ToolError::new(format!(
                    "cannot start the subagent with {}: {error}",
                    self.vx.display()
                ))
            })?;
        outcome(&supervised, &transcript)
    }

    fn display_call(&self, args: &SubagentArgs) -> Option<Vec<StyledLine>> {
        let first = args.task.lines().next().unwrap_or_default();
        Some(vec![StyledLine::from(vec![
            StyledSpan::new(args.agent.clone())
                .role(Role::Accent)
                .bold(),
            StyledSpan::new(format!(" {}", shortened(first, HEADER_WIDTH))),
        ])])
    }

    fn display_result(
        &self,
        _args: &SubagentArgs,
        result: &ToolResult,
        _partial: bool,
    ) -> Option<Vec<StyledLine>> {
        if result.is_error {
            return None;
        }
        let text = result.text();
        let transcript = result
            .details
            .get("transcript")
            .and_then(serde_json::Value::as_str)
            .map(|path| StyledLine::with_role(Role::Muted, format!("transcript {path}")));
        Some(
            text.lines()
                .map(StyledLine::plain)
                .chain(transcript)
                .collect(),
        )
    }
}

/// Where a subagent's session is kept: beside the parent's, or, when the parent's session is not
/// saved, in a temporary directory that goes away with the call.
struct Transcript {
    path: PathBuf,
    temporary: Option<TempDir>,
}

impl Transcript {
    fn for_call(session_file: Option<&Path>, call_id: &str) -> io::Result<Self> {
        let Some(session_file) = session_file else {
            let temporary = tempfile::tempdir()?;
            return Ok(Self {
                path: temporary.path().join("session.jsonl"),
                temporary: Some(temporary),
            });
        };
        let dir = session_file.with_extension("subagents");
        fs::create_dir_all(&dir)?;
        Ok(Self {
            path: dir.join(format!("{}.jsonl", file_stem(call_id))),
            temporary: None,
        })
    }

    /// Where the session is, when it outlives the call.
    fn kept(&self) -> Option<&Path> {
        self.temporary.is_none().then_some(self.path.as_path())
    }
}

/// `call_id` as a file name: the id comes from the model's provider, so only what can't
/// leave the directory is kept.
fn file_stem(call_id: &str) -> String {
    let stem: String = call_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if stem.is_empty() {
        "call".to_owned()
    } else {
        stem
    }
}

fn outcome(supervised: &Supervised, transcript: &Transcript) -> Result<ToolOutput, ToolError> {
    match &supervised.outcome {
        Outcome::Answered { out_of_turns } => Ok(answer(
            supervised.answer.as_deref(),
            *out_of_turns,
            transcript,
        )),
        Outcome::Failed(why) => Err(failure(why, supervised, transcript)),
    }
}

/// The answer the model gets, cut to its head when long, and with a note when it was given only
/// because the subagent ran `out_of_turns`.
fn answer(text: Option<&str>, out_of_turns: bool, transcript: &Transcript) -> ToolOutput {
    let text = text.map(str::trim).unwrap_or_default();
    let text = match (text.is_empty(), head(text)) {
        (true, _) => "The subagent finished without an answer.".to_owned(),
        (false, None) => text.to_owned(),
        (false, Some(head)) => {
            let whole = transcript
                .kept()
                .map(|path| {
                    format!(
                        " The whole answer is its last message in {}.",
                        path.display()
                    )
                })
                .unwrap_or_default();
            format!(
                "{head}\n\n[The answer was cut here: it is longer than {MAX_LINES} lines or {} KB.{whole}]",
                MAX_BYTES / 1024
            )
        }
    };
    let output = ToolOutput::text(if out_of_turns {
        format!("{OUT_OF_TURNS}\n\n{text}")
    } else {
        text
    });
    match transcript.kept() {
        Some(path) => output.with_details(json!({ "transcript": path })),
        None => output,
    }
}

/// The first [`MAX_LINES`] lines of `text`, within [`MAX_BYTES`]; `None` when that is all of it.
fn head(text: &str) -> Option<&str> {
    let by_lines = text
        .match_indices('\n')
        .nth(MAX_LINES - 1)
        .map_or(text.len(), |(at, _)| at);
    let mut end = by_lines.min(MAX_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (end < text.len()).then(|| text.get(..end)).flatten()
}

/// A failed call: why, the end of the child's stderr, its last message, and where its session is.
fn failure(why: &str, supervised: &Supervised, transcript: &Transcript) -> ToolError {
    let stderr = (!supervised.stderr.is_empty())
        .then(|| format!("The end of its stderr:\n{}", supervised.stderr));
    let last = supervised
        .answer
        .as_deref()
        .map(str::trim)
        .filter(|last| !last.is_empty())
        .map(|last| format!("Its last message:\n{last}"));
    let session = transcript
        .kept()
        .map(|path| format!("Its session: {}", path.display()));
    let sections: Vec<String> = std::iter::once(format!("The subagent failed: {why}."))
        .chain(stderr)
        .chain(last)
        .chain(session)
        .collect();
    ToolError::new(sections.join("\n\n"))
}

/// `text` within `width` characters, ending in `…` when cut.
fn shortened(text: &str, width: usize) -> String {
    match text.char_indices().nth(width) {
        Some(_) => {
            let kept: String = text.chars().take(width - 1).collect();
            format!("{kept}…")
        }
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_answer_is_whole() {
        assert_eq!(head("one\ntwo"), None);
    }

    #[test]
    fn a_long_answer_keeps_its_first_lines() {
        let text = "line\n".repeat(MAX_LINES + 5);
        let kept = head(text.trim_end()).unwrap();
        assert_eq!(kept.lines().count(), MAX_LINES);
    }

    #[test]
    fn a_large_answer_is_cut_on_a_character_boundary() {
        let text = "é".repeat(MAX_BYTES);
        let kept = head(&text).unwrap();
        assert!(kept.len() <= MAX_BYTES);
        assert!(kept.chars().all(|c| c == 'é'));
    }

    #[test]
    fn a_call_id_cannot_leave_the_directory() {
        assert_eq!(file_stem("../../etc/x"), "______etc_x");
        assert_eq!(file_stem("functions.read:0"), "functions_read_0");
        assert_eq!(file_stem(""), "call");
    }
}
