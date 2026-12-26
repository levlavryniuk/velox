//! `vx stats`: what the sessions of the working directory took, read back from their files.
//!
//! This module reads each session into a [`Session`]; [`summary`] prints them as tables, and
//! [`export`] writes everything they hold as JSON lines.

mod chart;
mod export;
mod summary;

use std::io::Write as _;
use std::path::Path;

use jiff::Timestamp;
use serde_json::Value;
use velox_engine::{HistoryEntry, Recorded, SessionHistory, split_skill_message};
use velox_protocol::{
    AssistantBlock, AssistantMessage, ContentBlock, Cost, Message, PluginEntry, StopReason,
    ThinkingLevel, ToolCall, ToolResult, Usage,
};

use crate::cli::Cli;
use crate::providers::Exit;
use crate::{print, session};

/// How many characters of a string in a tool call's arguments or details are kept.
const TEXT_LIMIT: usize = 200;

/// `vx stats`: prints a summary of the sessions of the working directory, or with `json`
/// everything known about them as JSON lines.
pub(crate) fn stats(cli: &Cli, json: bool) -> Result<(), Exit> {
    let (config, _) = print::load_config(cli.config.as_deref()).map_err(Exit::usage)?;
    let cwd = std::env::current_dir()
        .map_err(|error| Exit::failure(format!("could not read the working directory: {error}")))?;
    // shortcut: every file is read again on each call, cache per file once that takes seconds.
    let sessions: Vec<Session> = session::store(&config)
        .map_err(Exit::usage)?
        .histories(&cwd)
        .map_err(Exit::failure)?
        .map(Session::of)
        .filter(|session| !session.runs.is_empty())
        .collect();
    if json {
        for row in sessions.iter().flat_map(export::rows) {
            print::out(&row.to_string());
        }
    } else if sessions.is_empty() {
        print::warn("no sessions in this working directory yet");
    } else {
        // Nowhere left to report a failure to write to stdout. The colours go only to a terminal
        // that wants them.
        writeln!(anstream::stdout(), "{}", summary::of(&cwd, &sessions)).ok();
    }
    Ok(())
}

/// One session, as its file shows it.
struct Session {
    id: String,
    started: Timestamp,
    /// When its last entry was written.
    ended: Option<Timestamp>,
    runs: Vec<Run>,
    /// What plugins stored in it.
    notes: Vec<Note>,
}

/// Something a plugin stored in a session.
struct Note {
    /// Which of the session's runs it was stored during, counted from 0; `None` before the
    /// first.
    run: Option<usize>,
    at: Option<Timestamp>,
    plugin: String,
    entry: PluginEntry,
}

/// One run, as far as a session file tells runs apart.
#[derive(Default)]
struct Run {
    /// When its first message was written.
    started: Option<Timestamp>,
    /// When its last message was written.
    ended: Option<Timestamp>,
    /// The user's messages: the one that started it, and any that came before it was answered.
    user_messages: u64,
    /// How long those were, as the user typed them.
    prompt_chars: u64,
    /// The images attached to them.
    images: u64,
    agent_notices: u64,
    /// The skills the user attached.
    attached: Vec<String>,
    turns: Vec<Turn>,
}

/// One model request and the tool calls it made.
struct Turn {
    /// When the answer was complete.
    at: Option<Timestamp>,
    /// How long the request took: from the entry before the answer to the answer.
    request_seconds: Option<f64>,
    /// How long its tool calls took together: from the answer to their results, which are
    /// written at once.
    tools_seconds: Option<f64>,
    /// The model that answered, as `provider/model`.
    model: String,
    /// The thinking level the session had selected.
    thinking: Option<ThinkingLevel>,
    /// What the provider reported, if anything.
    usage: Option<Usage>,
    text_chars: u64,
    thinking_chars: u64,
    stopped: StopReason,
    calls: Vec<Call>,
}

/// A tool call the model made.
struct Call {
    id: String,
    tool: String,
    /// Its arguments, in [brief].
    args: Value,
    /// How long the arguments were, as JSON.
    args_chars: u64,
    /// The skill the call loaded, when it read one.
    skill: Option<String>,
    /// `None` when the session holds no result for it: the run was aborted or velox was killed.
    outcome: Option<Outcome>,
}

/// What a tool call came back with.
struct Outcome {
    failed: bool,
    /// How much text the model got to read.
    chars: u64,
    images: u64,
    /// The details the tool reported, in [brief].
    details: Value,
    /// What the models the tool called took, as a subagent's do.
    usage: Option<Usage>,
}

/// When the entry being read was written, and what the session was at by then.
#[derive(Clone, Copy, Default)]
struct Moment {
    written: Option<Timestamp>,
    /// When the entry before it was written.
    previous: Option<Timestamp>,
    /// The thinking level last selected.
    thinking: Option<ThinkingLevel>,
}

impl Session {
    fn of(history: SessionHistory) -> Self {
        let mut session = Self {
            id: history.id,
            started: history.started,
            ended: None,
            runs: Vec::new(),
            notes: Vec::new(),
        };
        let mut moment = Moment::default();
        for HistoryEntry { written, recorded } in history.entries {
            moment.written = written;
            match recorded {
                Recorded::Message(message) => session.record(&message, moment),
                Recorded::Selection(selection) => moment.thinking = Some(selection.level),
                Recorded::Plugin { plugin, entry } => session.notes.push(Note {
                    run: session.runs.len().checked_sub(1),
                    at: written,
                    plugin,
                    entry,
                }),
            }
            moment.previous = written;
        }
        session.ended = moment.previous;
        session
    }

    fn record(&mut self, message: &Message, moment: Moment) {
        // shortcut: a steer that follows an answer counts as a new run, because the file does
        // not tell the two apart; record where runs end if that skews the numbers.
        let answered = self.runs.last().is_none_or(|run| !run.turns.is_empty());
        if matches!(message, Message::User { .. }) && answered {
            self.runs.push(Run {
                started: moment.written,
                ..Run::default()
            });
        }
        if let Some(run) = self.runs.last_mut() {
            run.ended = moment.written;
            run.record(message, moment);
        }
    }

    fn turns(&self) -> impl Iterator<Item = &Turn> {
        self.runs.iter().flat_map(|run| &run.turns)
    }

    /// What its runs cost, tools included; `None` when nothing in it was priced.
    fn cost(&self) -> Option<f64> {
        sum(self.runs.iter().map(Run::cost))
    }

    /// How long its runs took together; `None` when none of them is dated.
    fn active_seconds(&self) -> Option<f64> {
        sum(self.runs.iter().map(Run::seconds))
    }

    /// The most tokens its context held after an answer.
    fn largest_context(&self) -> Option<u64> {
        self.turns().filter_map(Turn::context).max()
    }
}

impl Run {
    fn record(&mut self, message: &Message, moment: Moment) {
        match message {
            Message::User { content } => {
                let text = message.user_text().unwrap_or_default();
                let attached = split_skill_message(&text);
                let typed = attached.as_ref().map_or(text.as_str(), |(_, typed)| typed);
                self.user_messages += 1;
                self.prompt_chars += chars(typed);
                self.images += images(content);
                let skills = attached.iter().flat_map(|(skills, _)| skills);
                self.attached
                    .extend(skills.map(|skill| (*skill).to_owned()));
            }
            Message::Assistant(answer) => self.turns.push(Turn::of(answer, moment)),
            Message::ToolResult { call_id, result } => {
                let Some(turn) = self.turns.last_mut() else {
                    return;
                };
                turn.tools_seconds = seconds_between(turn.at, moment.written);
                if let Some(call) = turn.calls.iter_mut().find(|call| call.id == *call_id) {
                    call.outcome = Some(Outcome::of(result));
                }
            }
            Message::AgentNotice { .. } => self.agent_notices += 1,
        }
    }

    fn calls(&self) -> impl Iterator<Item = &Call> {
        self.turns.iter().flat_map(|turn| &turn.calls)
    }

    /// What its requests took together.
    fn usage(&self) -> Usage {
        total(self.turns.iter().filter_map(|turn| turn.usage.as_ref()))
    }

    /// What the models its tools called took together.
    fn tools_usage(&self) -> Usage {
        total(self.calls().filter_map(Call::usage))
    }

    /// What its requests cost, and the models its tools called; `None` when neither was priced.
    fn cost(&self) -> Option<f64> {
        sum([cost_of(&self.usage()), cost_of(&self.tools_usage())])
    }

    fn seconds(&self) -> Option<f64> {
        seconds_between(self.started, self.ended)
    }
}

impl Turn {
    fn of(answer: &AssistantMessage, moment: Moment) -> Self {
        let (mut text_chars, mut thinking_chars) = (0, 0);
        for block in &answer.content {
            match block {
                AssistantBlock::Text { text } => text_chars += chars(text),
                AssistantBlock::Thinking { text, .. } => thinking_chars += chars(text),
                AssistantBlock::ToolCall(_) => {}
            }
        }
        Self {
            at: moment.written,
            request_seconds: seconds_between(moment.previous, moment.written),
            tools_seconds: None,
            model: format!("{}/{}", answer.origin.provider, answer.origin.model),
            thinking: moment.thinking,
            usage: answer.usage,
            text_chars,
            thinking_chars,
            stopped: answer.stop_reason,
            calls: answer.tool_calls().map(Call::of).collect(),
        }
    }

    /// How many tokens the context held once the model had answered.
    fn context(&self) -> Option<u64> {
        self.usage.map(|usage| usage.total_input() + usage.output)
    }
}

impl Call {
    fn of(call: &ToolCall) -> Self {
        Self {
            id: call.id.clone(),
            tool: call.name.clone(),
            args: brief(&call.args),
            args_chars: chars(&call.args.to_string()),
            skill: loaded_skill(call),
            outcome: None,
        }
    }

    fn failed(&self) -> bool {
        self.outcome.as_ref().is_some_and(|outcome| outcome.failed)
    }

    fn usage(&self) -> Option<&Usage> {
        self.outcome.as_ref()?.usage.as_ref()
    }
}

impl Outcome {
    fn of(result: &ToolResult) -> Self {
        let text = result.content.iter().map(|block| match block {
            ContentBlock::Text { text } => chars(text),
            ContentBlock::Image(_) => 0,
        });
        Self {
            failed: result.is_error,
            chars: text.sum(),
            images: images(&result.content),
            details: brief(&result.details),
            usage: result.usage,
        }
    }
}

/// The skill that a `read` of its `SKILL.md` loads, named after its directory as a skill is
/// unless its frontmatter says otherwise.
fn loaded_skill(call: &ToolCall) -> Option<String> {
    if call.name != "read" {
        return None;
    }
    let path = Path::new(call.args.get("path")?.as_str()?);
    if path.file_name()? != "SKILL.md" {
        return None;
    }
    Some(path.parent()?.file_name()?.to_string_lossy().into_owned())
}

/// `value` without what makes it long: of an object, the fields that hold no array or object,
/// with each string cut to [`TEXT_LIMIT`] characters.
fn brief(value: &Value) -> Value {
    let Value::Object(fields) = value else {
        return scalar(value).unwrap_or_default();
    };
    let kept = fields
        .iter()
        .filter_map(|(name, value)| Some((name.clone(), scalar(value)?)));
    Value::Object(kept.collect())
}

fn scalar(value: &Value) -> Option<Value> {
    match value {
        Value::String(text) => Some(Value::String(text.chars().take(TEXT_LIMIT).collect())),
        Value::Null | Value::Bool(_) | Value::Number(_) => Some(value.clone()),
        Value::Array(_) | Value::Object(_) => None,
    }
}

fn chars(text: &str) -> u64 {
    text.chars().count() as u64
}

fn images(content: &[ContentBlock]) -> u64 {
    let images = content
        .iter()
        .filter(|block| matches!(block, ContentBlock::Image(_)));
    images.count() as u64
}

/// Seconds from `earlier` to `later`, when both are known.
fn seconds_between(earlier: Option<Timestamp>, later: Option<Timestamp>) -> Option<f64> {
    Some(later?.duration_since(earlier?).as_secs_f64())
}

/// The sum of `usages`. What none of them says stays unsaid, so requests that no provider priced
/// add up to no cost.
fn total<'a>(usages: impl Iterator<Item = &'a Usage>) -> Usage {
    usages.fold(Usage::default(), |sum, usage| Usage {
        input: sum.input + usage.input,
        output: sum.output + usage.output,
        cache_read: sum.cache_read + usage.cache_read,
        cache_write: sum.cache_write + usage.cache_write,
        cache_write_1h: either(sum.cache_write_1h, usage.cache_write_1h, |a, b| a + b),
        reasoning: either(sum.reasoning, usage.reasoning, |a, b| a + b),
        cost: either(sum.cost, usage.cost, |a, b| Cost {
            input: a.input + b.input,
            output: a.output + b.output,
            cache_read: a.cache_read + b.cache_read,
            cache_write: a.cache_write + b.cache_write,
        }),
    })
}

/// The sum of the `values` that are known; `None` when none is.
fn sum(values: impl IntoIterator<Item = Option<f64>>) -> Option<f64> {
    let add = |sum, value| either(sum, value, |a, b| a + b);
    values.into_iter().fold(None, add)
}

/// `both` of the two when both are known, else the one that is.
fn either<T>(a: Option<T>, b: Option<T>, both: impl FnOnce(T, T) -> T) -> Option<T> {
    match (a, b) {
        (Some(a), Some(b)) => Some(both(a, b)),
        (one, other) => one.or(other),
    }
}

/// What `usage` cost; `None` when its provider did not price it.
fn cost_of(usage: &Usage) -> Option<f64> {
    usage.cost.map(|cost| cost.total())
}
