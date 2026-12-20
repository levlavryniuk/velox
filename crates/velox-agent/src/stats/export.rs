//! `vx stats --json`: everything the sessions hold, as JSON lines to explore with other tools.
//!
//! A line is a row of one `type`: a `session`, a `run`, a `turn`, a `tool_call` or a
//! `plugin_entry`. Each row names the rows it belongs to (`session`, then `run`, `turn` and
//! `call`, counted from 1), and all but a plugin's carry the same token and cost fields.
//! `docs/user/stats.md` describes every field.

use jiff::Timestamp;
use serde_json::{Value, json};
use velox_protocol::Usage;

use super::{Call, Note, Run, Session, Turn, cost_of, sum, total};

/// The rows of `session`: its own, then each run's followed by its turns and their tool calls,
/// then what plugins stored.
pub(super) fn rows(session: &Session) -> Vec<Value> {
    let mut rows = vec![session_row(session)];
    for (index, run) in session.runs.iter().enumerate() {
        let place = json!({ "session": session.id, "run": index + 1 });
        rows.push(with(&place, run_row(run)));
        for (index, turn) in run.turns.iter().enumerate() {
            let place = with(&place, json!({ "turn": index + 1 }));
            rows.push(with(&place, turn_row(turn)));
            let calls = turn.calls.iter().enumerate();
            rows.extend(calls.map(|(index, call)| with(&place, call_row(index + 1, call))));
        }
    }
    rows.extend(session.notes.iter().map(|note| note_row(session, note)));
    rows
}

fn session_row(session: &Session) -> Value {
    let runs = &session.runs;
    let usage = total(session.turns().filter_map(|turn| turn.usage.as_ref()));
    let tools = total(runs.iter().flat_map(Run::calls).filter_map(Call::usage));
    let mut models: Vec<&str> = session.turns().map(|turn| turn.model.as_str()).collect();
    models.sort_unstable();
    models.dedup();
    let fields = json!({
        "type": "session",
        "session": session.id,
        "started": session.started.to_string(),
        "ended": when(session.ended),
        "active_seconds": session.active_seconds(),
        "runs": runs.len(),
        "turns": session.turns().count(),
        "tool_calls": runs.iter().flat_map(Run::calls).count(),
        "failed_tool_calls": runs.iter().flat_map(Run::calls).filter(|call| call.failed()).count(),
        "user_messages": runs.iter().map(|run| run.user_messages).sum::<u64>(),
        "plugin_entries": session.notes.len(),
        "models": models,
        "largest_context_tokens": session.largest_context(),
        "tools_cost": cost_of(&tools),
        "total_cost": session.cost(),
    });
    with(&fields, usage_fields(Some(&usage)))
}

fn run_row(run: &Run) -> Value {
    let last = run.turns.last();
    let loaded: Vec<&String> = run.calls().filter_map(|call| call.skill.as_ref()).collect();
    let fields = json!({
        "type": "run",
        "started": when(run.started),
        "ended": when(run.ended),
        "seconds": run.seconds(),
        "request_seconds": sum(run.turns.iter().map(|turn| turn.request_seconds)),
        "tools_seconds": sum(run.turns.iter().map(|turn| turn.tools_seconds)),
        "model": last.map(|turn| &turn.model),
        "thinking": last.and_then(|turn| turn.thinking),
        "stop_reason": last.map(|turn| turn.stopped),
        "answer_chars": last.map(|turn| turn.text_chars),
        "turns": run.turns.len(),
        "tool_calls": run.calls().count(),
        "failed_tool_calls": run.calls().filter(|call| call.failed()).count(),
        "user_messages": run.user_messages,
        "prompt_chars": run.prompt_chars,
        "images": run.images,
        "agent_notices": run.agent_notices,
        "skills_attached": run.attached,
        "skills_loaded": loaded,
        "largest_context_tokens": run.turns.iter().filter_map(Turn::context).max(),
        "tools_cost": cost_of(&run.tools_usage()),
        "total_cost": run.cost(),
    });
    with(&fields, usage_fields(Some(&run.usage())))
}

fn turn_row(turn: &Turn) -> Value {
    let fields = json!({
        "type": "turn",
        "at": when(turn.at),
        "request_seconds": turn.request_seconds,
        "tools_seconds": turn.tools_seconds,
        "model": turn.model,
        "thinking": turn.thinking,
        "stop_reason": turn.stopped,
        "text_chars": turn.text_chars,
        "thinking_chars": turn.thinking_chars,
        "tool_calls": turn.calls.len(),
        "context_tokens": turn.context(),
    });
    with(&fields, usage_fields(turn.usage.as_ref()))
}

fn call_row(index: usize, call: &Call) -> Value {
    let outcome = call.outcome.as_ref();
    let fields = json!({
        "type": "tool_call",
        "call": index,
        "tool": call.tool,
        "args": call.args,
        "args_chars": call.args_chars,
        "skill_loaded": call.skill,
        "failed": outcome.map(|outcome| outcome.failed),
        "result_chars": outcome.map(|outcome| outcome.chars),
        "result_images": outcome.map(|outcome| outcome.images),
        "details": outcome.map(|outcome| &outcome.details),
    });
    with(&fields, usage_fields(call.usage()))
}

fn note_row(session: &Session, note: &Note) -> Value {
    json!({
        "type": "plugin_entry",
        "session": session.id,
        "run": note.run.map(|index| index + 1),
        "at": when(note.at),
        "plugin": note.plugin,
        "kind": note.entry.kind,
        "data": super::brief(&note.entry.data),
    })
}

/// The token and cost fields that rows share. A field is null where nobody said: no usage was
/// reported, or the model has no cost rates.
fn usage_fields(usage: Option<&Usage>) -> Value {
    let cost = usage.and_then(|usage| usage.cost);
    json!({
        "input_tokens": usage.map(|usage| usage.input),
        "cache_read_tokens": usage.map(|usage| usage.cache_read),
        "cache_write_tokens": usage.map(|usage| usage.cache_write),
        "cache_write_1h_tokens": usage.and_then(|usage| usage.cache_write_1h),
        "total_input_tokens": usage.map(Usage::total_input),
        "output_tokens": usage.map(|usage| usage.output),
        "reasoning_tokens": usage.and_then(|usage| usage.reasoning),
        "cost_input": cost.map(|cost| cost.input),
        "cost_cache_read": cost.map(|cost| cost.cache_read),
        "cost_cache_write": cost.map(|cost| cost.cache_write),
        "cost_output": cost.map(|cost| cost.output),
        "cost": cost.map(|cost| cost.total()),
    })
}

/// The fields of `first` and of `more` in one row.
fn with(first: &Value, mut more: Value) -> Value {
    if let (Some(first), Some(more)) = (first.as_object(), more.as_object_mut()) {
        more.extend(first.clone());
    }
    more
}

fn when(at: Option<Timestamp>) -> Option<String> {
    at.map(|at| at.to_string())
}
