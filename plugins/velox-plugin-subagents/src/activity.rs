//! What a subagent has done so far, across all its runs: its turns, its tool calls, what it spent
//! and what it last said. Every change is reported to its card as it happens.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use velox_sdk::{
    Cost, Message, Role, StopReason, StyledLine, StyledSpan, ThinkingLevel, ToolCx, ToolOutput,
    Usage,
};

use crate::child::Launch;

/// The most characters of a line in the activity: a longer one loses its middle.
const LINE_WIDTH: usize = 80;
/// Between the parts of the status line.
const SEPARATOR: &str = " · ";

/// What a subagent's card shows, worked out as each message arrives and stored in the result's
/// details, so that showing it again needs nothing but the result.
#[derive(Serialize, Deserialize)]
pub(crate) struct Details {
    /// A line per tool call and per warning, in the order they happened.
    pub(crate) activity: Vec<StyledLine>,
    /// While running, the turn, spend, time and model; once finished, the same as a summary.
    pub(crate) status: String,
    /// Where its session is, with home as `~`, when it outlives the call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) transcript: Option<String>,
}

impl Details {
    /// The details stored in a result, if it has them.
    pub(crate) fn of(details: &Value) -> Option<Self> {
        Self::deserialize(details).ok()
    }
}

pub(crate) struct Activity<'a> {
    cx: &'a ToolCx,
    started: Instant,
    /// `provider/model`, and the thinking level when it is on.
    model: String,
    places: Places,
    lines: Vec<StyledLine>,
    /// Where each call whose result has not come back is in `lines`.
    pending: HashMap<String, usize>,
    turns: usize,
    usage: Usage,
    answer: Option<String>,
}

impl<'a> Activity<'a> {
    /// The activity of the subagent `launch` starts, which reports through `cx`.
    pub(crate) fn new(cx: &'a ToolCx, launch: &Launch<'_>) -> Self {
        let model = if launch.thinking == ThinkingLevel::Off {
            launch.model.to_owned()
        } else {
            format!("{}{SEPARATOR}{}", launch.model, launch.thinking.name())
        };
        Self {
            cx,
            started: Instant::now(),
            model,
            places: Places::new(launch.cwd, std::env::home_dir().as_deref()),
            lines: Vec::new(),
            pending: HashMap::new(),
            turns: 0,
            usage: Usage::default(),
            answer: None,
        }
    }

    /// Takes in a message the subagent added to its conversation, and returns whether it was a
    /// turn that asked for tools.
    pub(crate) fn take(&mut self, message: &Message) -> bool {
        let asked_for_tools = match message {
            Message::Assistant(message) => {
                self.turns += 1;
                self.answer = Some(message.text());
                if let Some(usage) = &message.usage {
                    add(&mut self.usage, usage);
                }
                for call in message.tool_calls() {
                    self.pending.insert(call.id.clone(), self.lines.len());
                    let text = format!("{} {}", call.name, compact(&call.args));
                    self.lines
                        .push(call_line(Mark::Pending, &self.places.shape(&text)));
                }
                message.stop_reason == StopReason::ToolUse
            }
            Message::ToolResult { call_id, result } => {
                if let Some(at) = self.pending.remove(call_id)
                    && let Some(line) = self.lines.get_mut(at)
                {
                    let mark = if result.is_error {
                        Mark::Failed
                    } else {
                        Mark::Done
                    };
                    mark.set(line);
                }
                false
            }
            Message::User { .. } | Message::AgentNotice { .. } => false,
        };
        self.report();
        asked_for_tools
    }

    /// Adds a warning, such as a restart, where it happened.
    pub(crate) fn warn(&mut self, warning: &str) {
        let line = middle_cut(&format!("⚠ {warning}"), LINE_WIDTH);
        self.lines.push(StyledLine::with_role(Role::Warning, line));
        self.report();
    }

    /// How many turns it has taken.
    pub(crate) fn turns(&self) -> usize {
        self.turns
    }

    /// The text of the last assistant message it added, if it added one.
    pub(crate) fn answer(&self) -> Option<&str> {
        self.answer.as_deref()
    }

    /// What its models used, summed over every turn.
    pub(crate) fn usage(&self) -> Usage {
        self.usage
    }

    /// The details of the finished call, whose session is `transcript` when it outlives the call.
    pub(crate) fn finished(&self, transcript: Option<&Path>) -> Value {
        let turns = match self.turns {
            1 => "1 turn".to_owned(),
            turns => format!("{turns} turns"),
        };
        let transcript = transcript.map(|path| self.places.home(&path.display().to_string()));
        self.details(turns, transcript)
    }

    fn report(&self) {
        let status = self.details(format!("turn {}", self.turns), None);
        self.cx.progress(ToolOutput::default().with_details(status));
    }

    fn details(&self, turns: String, transcript: Option<String>) -> Value {
        let status = [
            turns,
            spent(&self.usage),
            elapsed(self.started.elapsed()),
            self.model.clone(),
        ]
        .join(SEPARATOR);
        let details = Details {
            activity: self.lines.clone(),
            status,
            transcript,
        };
        serde_json::to_value(details).unwrap_or_default()
    }
}

/// How a tool call stands.
#[derive(Clone, Copy)]
enum Mark {
    /// Asked for, its result not back yet.
    Pending,
    Done,
    Failed,
}

impl Mark {
    fn span(self) -> StyledSpan {
        match self {
            Self::Pending => StyledSpan::new("·").role(Role::Muted),
            Self::Done => StyledSpan::new("✓").role(Role::Success),
            Self::Failed => StyledSpan::new("✗").role(Role::Error),
        }
    }

    fn set(self, line: &mut StyledLine) {
        if let Some(first) = line.spans.first_mut() {
            *first = self.span();
        }
    }
}

/// A tool call as `<mark> <text>`, its text cut so that the line fits [`LINE_WIDTH`].
fn call_line(mark: Mark, text: &str) -> StyledLine {
    let text = middle_cut(text, LINE_WIDTH - 2);
    StyledLine::from(vec![mark.span(), StyledSpan::new(format!(" {text}"))])
}

/// The working directory and home, which paths are shown relative to.
struct Places {
    cwd: String,
    home: Option<String>,
}

impl Places {
    fn new(cwd: &Path, home: Option<&Path>) -> Self {
        Self {
            cwd: format!("{}/", cwd.display()),
            home: home.map(|home| format!("{}/", home.display())),
        }
    }

    /// `text` with paths under the working directory made relative, and home written `~`.
    fn shape(&self, text: &str) -> String {
        self.home(&text.replace(&self.cwd, ""))
    }

    /// `text` with home written `~`.
    fn home(&self, text: &str) -> String {
        match &self.home {
            Some(home) => text.replace(home, "~/"),
            None => text.to_owned(),
        }
    }
}

/// `text` within `width` characters: a longer one keeps its start and its end around `…`, so a
/// tool's name and the file it works on both show.
// shortcut: counts characters, not terminal columns, so wide characters make a line wider; measure
// with unicode-width if cards with them wrap.
fn middle_cut(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        return text.to_owned();
    }
    let head = (width - 1) / 2;
    let tail = width - 1 - head;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

/// Arguments on one line: the value alone when there is only one string, `key=value` pairs
/// otherwise, as the card's default header has them.
fn compact(args: &Value) -> String {
    match args {
        Value::Object(fields) => match fields.iter().collect::<Vec<_>>().as_slice() {
            [(_, value @ Value::String(_))] => one_line(value),
            fields => fields
                .iter()
                .map(|(key, value)| format!("{key}={}", one_line(value)))
                .collect::<Vec<_>>()
                .join(" "),
        },
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            one_line(args)
        }
    }
}

/// `value` as text with no line break in it: a string as it is, anything else as JSON.
fn one_line(value: &Value) -> String {
    match value {
        Value::String(text) => text.replace('\n', "↵"),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            value.to_string()
        }
    }
}

/// Adds `more` to `total`.
fn add(total: &mut Usage, more: &Usage) {
    total.input += more.input;
    total.output += more.output;
    total.cache_read += more.cache_read;
    total.cache_write += more.cache_write;
    total.cache_write_1h = sum(total.cache_write_1h, more.cache_write_1h);
    total.reasoning = sum(total.reasoning, more.reasoning);
    total.cost = match (total.cost, more.cost) {
        (None, None) => None,
        (sum, more) => {
            let (sum, more) = (sum.unwrap_or_default(), more.unwrap_or_default());
            Some(Cost {
                input: sum.input + more.input,
                output: sum.output + more.output,
                cache_read: sum.cache_read + more.cache_read,
                cache_write: sum.cache_write + more.cache_write,
            })
        }
    };
}

fn sum(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
    }
}

/// What was spent: dollars when anything was priced, tokens otherwise.
fn spent(usage: &Usage) -> String {
    match &usage.cost {
        Some(cost) => format!("${:.3}", cost.total()),
        None => format!("{} tokens", tokens(usage.total_input() + usage.output)),
    }
}

/// A token count as `812`, `12.3k` or `1.0M`.
#[expect(
    clippy::cast_precision_loss,
    reason = "a count shown to three digits does not need every bit"
)]
fn tokens(count: u64) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..1_000_000 => format!("{:.1}k", count as f64 / 1_000.0),
        _ => format!("{:.1}M", count as f64 / 1_000_000.0),
    }
}

/// A duration as `2m 05s`.
fn elapsed(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!("{}m {:02}s", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_line_keeps_its_start_and_its_end() {
        let line = format!("read {}/main.rs", "very/deep".repeat(10));

        let cut = middle_cut(&line, 30);

        assert_eq!(cut.chars().count(), 30);
        assert_eq!(cut, "read very/deep…ry/deep/main.rs");
    }

    #[test]
    fn paths_under_the_working_directory_are_relative_and_home_is_a_tilde() {
        let places = Places::new(Path::new("/home/me/project"), Some(Path::new("/home/me")));

        assert_eq!(
            places.shape("diff /home/me/project/src/a.rs /home/me/.cargo/b.rs"),
            "diff src/a.rs ~/.cargo/b.rs"
        );
    }

    #[test]
    fn usage_adds_up_and_is_priced_once_any_of_it_is() {
        let priced = Usage {
            input: 10,
            output: 5,
            cost: Some(Cost {
                input: 0.5,
                ..Cost::default()
            }),
            ..Usage::default()
        };
        let mut total = Usage {
            input: 1,
            reasoning: Some(2),
            ..Usage::default()
        };

        add(&mut total, &priced);

        assert_eq!(total.input, 11);
        assert_eq!(total.output, 5);
        assert_eq!(total.reasoning, Some(2));
        assert_eq!(total.cost.map(|cost| cost.total()), Some(0.5));
    }
}
