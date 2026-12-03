//! The `subagent` tool: one call, one child `vx`, one answer.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use tempfile::TempDir;
use velox_sdk::{StyledLine, ThinkingLevel, Tool, ToolCx, ToolError, ToolOutput, ToolResult};

use crate::activity::Activity;
use crate::agents::{AGENTS, Agent};
use crate::card;
use crate::child::{Launch, Limits};
use crate::settings::{Choice, Chosen, reference};
use crate::supervise::{Outcome, Supervised, supervise};

/// The most lines of an answer the model is given.
const MAX_LINES: usize = 2000;
/// The most bytes of an answer the model is given.
const MAX_BYTES: usize = 50 * 1024;
/// What starts an answer given at the turn limit.
const OUT_OF_TURNS: &str = "[The subagent reached its turn limit and was told to answer, so this \
                            answer may be incomplete.]";

pub(crate) struct Subagent {
    /// The velox binary each subagent runs as.
    vx: PathBuf,
    /// How long a subagent may add nothing to its conversation before it is started again.
    watchdog: Duration,
    /// The model and level each agent runs with.
    chosen: Chosen,
}

impl Subagent {
    pub(crate) fn new(vx: PathBuf, watchdog: Duration, chosen: Chosen) -> Self {
        Self {
            vx,
            watchdog,
            chosen,
        }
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
        let (model, thinking) = model_for(agent, &self.chosen.get().of(agent.name), cx).await?;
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
            model: &model,
            thinking,
        };
        let limits = Limits {
            watchdog: self.watchdog,
            max_turns: agent.max_turns,
        };
        let mut activity = Activity::new(cx, &launch);
        match supervise(&launch, &args.task, limits, cx.cancel(), &mut activity).await {
            Ok(supervised) => outcome(&supervised, &activity, &transcript),
            Err(error) => Err(failed(
                format!(
                    "cannot start the subagent with {}: {error}",
                    self.vx.display()
                ),
                &activity,
            )),
        }
    }

    fn display_call(&self, args: &SubagentArgs) -> Option<Vec<StyledLine>> {
        Some(card::header(&args.agent, &args.task))
    }

    fn display_result(
        &self,
        args: &SubagentArgs,
        result: &ToolResult,
        partial: bool,
    ) -> Option<Vec<StyledLine>> {
        card::body(&args.task, result, partial)
    }
}

/// The model, as `provider/model`, and the level `agent` runs at: those of its `choice`, and the
/// session's for what that leaves unset. A model of its own that is not available fails rather
/// than falling back to another.
async fn model_for(
    agent: &Agent,
    choice: &Choice,
    cx: &ToolCx,
) -> Result<(String, ThinkingLevel), ToolError> {
    let active = cx.core().model().await?;
    let thinking = choice.thinking.unwrap_or(active.thinking);
    let Some(model) = &choice.model else {
        return Ok((format!("{}/{}", active.provider, active.model.id), thinking));
    };
    let models = cx.core().models().await?;
    if !models.iter().any(|offered| reference(offered) == *model) {
        let name = agent.name;
        return Err(ToolError::new(format!(
            "{model} is not available. {name}'s model is set in [plugin.config.{name}]; \
             /subagents changes it."
        )));
    }
    Ok((model.clone(), thinking))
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

fn outcome(
    supervised: &Supervised,
    activity: &Activity<'_>,
    transcript: &Transcript,
) -> Result<ToolOutput, ToolError> {
    match &supervised.outcome {
        Outcome::Answered { out_of_turns } => {
            let text = answer(activity.answer(), *out_of_turns, transcript);
            Ok(ToolOutput::text(text)
                .with_details(activity.finished(transcript.kept()))
                .with_usage(activity.usage()))
        }
        Outcome::Failed(why) => Err(failed(
            failure(why, supervised, activity, transcript),
            activity,
        )),
    }
}

/// A failed call that says `message`, keeping what the subagent did and spent.
fn failed(message: String, activity: &Activity<'_>) -> ToolError {
    ToolError::new(message)
        .with_details(activity.finished(None))
        .with_usage(activity.usage())
}

/// The answer the model gets, cut to its head when long, and with a note when it was given only
/// because the subagent ran `out_of_turns`.
fn answer(text: Option<&str>, out_of_turns: bool, transcript: &Transcript) -> String {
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
    if out_of_turns {
        format!("{OUT_OF_TURNS}\n\n{text}")
    } else {
        text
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

/// What a failed call says: why, the end of the child's stderr, its last message, and where its
/// session is.
fn failure(
    why: &str,
    supervised: &Supervised,
    activity: &Activity<'_>,
    transcript: &Transcript,
) -> String {
    let stderr = (!supervised.stderr.is_empty())
        .then(|| format!("The end of its stderr:\n{}", supervised.stderr));
    let last = activity
        .answer()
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
    sections.join("\n\n")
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
