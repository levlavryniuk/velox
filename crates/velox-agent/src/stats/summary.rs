//! `vx stats`: the sessions summed up as tables.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::Path;

use velox_protocol::{StopReason, Usage};

use super::chart::{QUIET, TITLE, chart, paint};
use super::{Call, Run, Session, Turn, cost_of, sum, total};

/// Everything `vx stats` prints about `sessions`, which is at least one.
pub(super) fn of(cwd: &Path, sessions: &[Session]) -> String {
    let runs: Vec<&Run> = sessions.iter().flat_map(|session| &session.runs).collect();
    let turns: Vec<&Turn> = sessions.iter().flat_map(Session::turns).collect();
    let calls: Vec<&Call> = runs.iter().flat_map(|run| run.calls()).collect();
    let sections = [
        headline(cwd, sessions, &runs, &turns),
        session_spreads(sessions),
        run_spreads(&runs),
        turn_spreads(&turns),
        models(&turns),
        thinking_levels(&turns),
        spending(&turns, &calls),
        tools(&calls),
        skills(&runs),
        endings(&runs),
        weeks(sessions),
    ];
    let shown: Vec<String> = sections
        .into_iter()
        .filter(|section| !section.is_empty())
        .collect();
    shown.join("\n\n")
}

/// The working directory, and under it how much there is of everything.
fn headline(cwd: &Path, sessions: &[Session], runs: &[&Run], turns: &[&Turn]) -> String {
    let counted = |items: usize, noun: &str| {
        let plural = if items == 1 { "" } else { "s" };
        format!("{items} {noun}{plural}")
    };
    let cost = sum(sessions.iter().map(Session::cost));
    let first = sessions.iter().map(|session| session.started).min();
    let facts = [
        Some(counted(sessions.len(), "session")),
        Some(counted(runs.len(), "run")),
        Some(counted(turns.len(), "turn")),
        cost.map(dollars),
        first.map(|first| first.strftime("since %Y-%m-%d").to_string()),
    ];
    let facts: Vec<String> = facts.into_iter().flatten().collect();
    format!(
        "{}\n{}",
        paint(TITLE, &cwd.display().to_string()),
        facts.join(&paint(QUIET, " · ")),
    )
}

fn session_spreads(sessions: &[Session]) -> String {
    let turns = |session: &Session| float(session.turns().count() as u64);
    let contexts = sessions.iter().filter_map(Session::largest_context);
    let active = sessions.iter().filter_map(Session::active_seconds);
    Spreads::default()
        .measure("cost", sessions.iter().filter_map(Session::cost), dollars)
        .measure("runs", sessions.iter().map(|it| length(&it.runs)), count)
        .measure("turns", sessions.iter().map(turns), count)
        .measure("largest context", contexts.map(float), count)
        .measure("active time", active, time)
        .titled("Per session")
}

fn run_spreads(runs: &[&Run]) -> String {
    let each = |of: fn(&Run) -> u64| runs.iter().map(move |run| float(of(run)));
    Spreads::default()
        .measure("cost", runs.iter().filter_map(|run| run.cost()), dollars)
        .measure("turns", runs.iter().map(|run| length(&run.turns)), count)
        .measure("tool calls", each(|run| run.calls().count() as u64), count)
        .measure("input tokens", each(|run| run.usage().total_input()), count)
        .measure("output tokens", each(|run| run.usage().output), count)
        .measure("prompt characters", each(|run| run.prompt_chars), count)
        .measure("time", runs.iter().filter_map(|run| run.seconds()), time)
        .titled("Per run")
}

fn turn_spreads(turns: &[&Turn]) -> String {
    let usages = || turns.iter().filter_map(|turn| turn.usage.as_ref());
    let input = usages().map(|usage| float(usage.total_input()));
    let output = usages().map(|usage| float(usage.output));
    let reasoning = usages().filter_map(|usage| usage.reasoning).map(float);
    let requests = turns.iter().filter_map(|turn| turn.request_seconds);
    let tools = turns.iter().filter_map(|turn| turn.tools_seconds);
    let rates = turns.iter().filter_map(|turn| output_rate(turn));
    Spreads::default()
        .measure("cost", usages().filter_map(cost_of), dollars)
        .measure("input tokens", input, count)
        .measure("output tokens", output, count)
        .measure("reasoning tokens", reasoning, count)
        .measure("request time", requests, time)
        .measure("tools time", tools, time)
        .measure("output tokens/s", rates, count)
        .titled("Per turn")
}

/// How many tokens a second the model wrote, over the whole request.
fn output_rate(turn: &Turn) -> Option<f64> {
    let seconds = turn.request_seconds.filter(|seconds| *seconds > 0.0)?;
    Some(float(turn.usage?.output) / seconds)
}

/// The rows of a table of how measures are spread. A measure that nothing was measured for, such
/// as a time in sessions from before entries were dated, has no row.
#[derive(Default)]
struct Spreads(Vec<[String; 5]>);

impl Spreads {
    fn titled(self, title: &str) -> String {
        chart([title, "median", "mean", "p90", "max"], &self.0, &[])
    }

    /// Adds the median, mean, 90th percentile and maximum of `values`, each written with
    /// `show`; nothing when there are no values.
    fn measure(
        mut self,
        label: &str,
        values: impl Iterator<Item = f64>,
        show: fn(f64) -> String,
    ) -> Self {
        let values = sorted(values);
        if !values.is_empty() {
            self.0.push([
                label.to_owned(),
                percentile(&values, 50).map_or_default(show),
                show(values.iter().sum::<f64>() / length(&values)),
                percentile(&values, 90).map_or_default(show),
                percentile(&values, 100).map_or_default(show),
            ]);
        }
        self
    }
}

fn sorted(values: impl Iterator<Item = f64>) -> Vec<f64> {
    let mut values: Vec<f64> = values.collect();
    values.sort_by(f64::total_cmp);
    values
}

/// The smallest of the `sorted` values that `percent` of them do not exceed: a value that
/// occurred.
fn percentile(sorted: &[f64], percent: usize) -> Option<f64> {
    let rank = (sorted.len() * percent).div_ceil(100);
    sorted.get(rank.saturating_sub(1)).copied()
}

/// The turns that share each key, with what they took together.
fn grouped<'a, K: Ord>(turns: &[&'a Turn], key: impl Fn(&'a Turn) -> K) -> Vec<(K, usize, Usage)> {
    let mut groups: BTreeMap<K, Vec<&Turn>> = BTreeMap::new();
    for turn in turns {
        groups.entry(key(turn)).or_default().push(turn);
    }
    let summed = groups.into_iter().map(|(key, turns)| {
        let usage = total(turns.iter().filter_map(|turn| turn.usage.as_ref()));
        (key, turns.len(), usage)
    });
    summed.collect()
}

fn models(turns: &[&Turn]) -> String {
    let mut models = grouped(turns, |turn| turn.model.as_str());
    models.sort_by(|(_, a_turns, a), (_, b_turns, b)| {
        let (a_cost, b_cost) = (
            cost_of(a).unwrap_or_default(),
            cost_of(b).unwrap_or_default(),
        );
        b_cost.total_cmp(&a_cost).then(b_turns.cmp(a_turns))
    });
    let (bars, rows): (Vec<_>, Vec<_>) = models
        .into_iter()
        .map(|(model, turns, usage)| {
            let row = [
                model.to_owned(),
                turns.to_string(),
                count(float(usage.total_input())),
                share(float(usage.cache_read), float(usage.total_input())),
                count(float(usage.output)),
                cost_of(&usage).map_or_default(dollars),
            ];
            (float(turns as u64), row)
        })
        .unzip();
    chart(
        ["Models", "turns", "input", "cached", "output", "cost"],
        &rows,
        &bars,
    )
}

fn thinking_levels(turns: &[&Turn]) -> String {
    let (bars, rows): (Vec<_>, Vec<_>) = grouped(turns, |turn| turn.thinking)
        .into_iter()
        .map(|(level, turns, usage)| {
            let row = [
                level.map_or("unknown", |level| level.name()).to_owned(),
                turns.to_string(),
                count(float(usage.output)),
                usage
                    .reasoning
                    .map_or_default(|tokens| count(float(tokens))),
                cost_of(&usage).map_or_default(dollars),
            ];
            (float(turns as u64), row)
        })
        .unzip();
    chart(
        ["Thinking", "turns", "output", "reasoning", "cost"],
        &rows,
        &bars,
    )
}

/// What the money went on, by kind of token; nothing when nothing was priced.
fn spending(turns: &[&Turn], calls: &[&Call]) -> String {
    let usage = total(turns.iter().filter_map(|turn| turn.usage.as_ref()));
    let tools = total(calls.iter().filter_map(|call| call.usage()));
    let Some(whole) = sum([cost_of(&usage), cost_of(&tools)]).filter(|whole| *whole > 0.0) else {
        return String::new();
    };
    let cost = usage.cost.unwrap_or_default();
    let written = usage.cache_write + usage.cache_write_1h.unwrap_or_default();
    let kinds = [
        ("uncached input", usage.input, cost.input),
        ("cache writes", written, cost.cache_write),
        ("cache reads", usage.cache_read, cost.cache_read),
        ("output", usage.output, cost.output),
        (
            "models that tools called",
            tools.total_input() + tools.output,
            cost_of(&tools).unwrap_or_default(),
        ),
    ];
    let bars = kinds.map(|(_, _, cost)| cost);
    let rows = kinds.map(|(kind, tokens, cost)| {
        [
            kind.to_owned(),
            dollars(cost),
            share(cost, whole),
            count(float(tokens)),
        ]
    });
    chart(["Spent on", "cost", "share", "tokens"], &rows, &bars)
}

fn tools(calls: &[&Call]) -> String {
    let mut by_tool: BTreeMap<&str, Vec<&Call>> = BTreeMap::new();
    for call in calls {
        by_tool.entry(&call.tool).or_default().push(call);
    }
    let mut tools: Vec<_> = by_tool.into_iter().collect();
    tools.sort_by_key(|(_, calls)| Reverse(calls.len()));
    let (bars, rows): (Vec<_>, Vec<_>) = tools
        .into_iter()
        .map(|(name, calls)| {
            let outcomes = || calls.iter().filter_map(|call| call.outcome.as_ref());
            let failed = outcomes().filter(|outcome| outcome.failed).count();
            let sizes = sorted(outcomes().map(|outcome| float(outcome.chars)));
            let spent = cost_of(&total(calls.iter().filter_map(|call| call.usage())));
            let row = [
                name.to_owned(),
                calls.len().to_string(),
                format!("{failed} ({})", share(float(failed as u64), length(&calls))),
                percentile(&sizes, 50).map_or_default(count),
                spent.map_or_default(dollars),
            ];
            (length(&calls), row)
        })
        .unzip();
    chart(
        ["Tools", "calls", "failed", "median chars", "model cost"],
        &rows,
        &bars,
    )
}

fn skills(runs: &[&Run]) -> String {
    let mut by_skill: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    for run in runs {
        for skill in &run.attached {
            by_skill.entry(skill).or_default().0 += 1;
        }
        for skill in run.calls().filter_map(|call| call.skill.as_ref()) {
            by_skill.entry(skill).or_default().1 += 1;
        }
    }
    let mut skills: Vec<_> = by_skill.into_iter().collect();
    skills.sort_by_key(|(_, (attached, loaded))| Reverse(attached + loaded));
    let rows: Vec<_> = skills
        .into_iter()
        .map(|(skill, (attached, loaded))| {
            [skill.to_owned(), attached.to_string(), loaded.to_string()]
        })
        .collect();
    chart(["Skills", "you attached", "model loaded"], &rows, &[])
}

fn endings(runs: &[&Run]) -> String {
    let mut by_ending: BTreeMap<&str, u64> = BTreeMap::new();
    for run in runs {
        let stopped = run.turns.last().map(|turn| turn.stopped);
        *by_ending.entry(ending(stopped)).or_default() += 1;
    }
    let mut endings: Vec<_> = by_ending.into_iter().collect();
    endings.sort_by_key(|(_, runs)| Reverse(*runs));
    let (bars, rows): (Vec<_>, Vec<_>) = endings
        .into_iter()
        .map(|(ending, runs)| (float(runs), [ending.to_owned(), runs.to_string()]))
        .unzip();
    chart(["Runs ended", "runs"], &rows, &bars)
}

/// How a run ended, going by why its last answer stopped.
fn ending(stopped: Option<StopReason>) -> &'static str {
    match stopped {
        Some(StopReason::Stop) => "with an answer",
        Some(StopReason::Length) => "at the output limit",
        // The run was aborted while its tools ran, or velox was killed.
        Some(StopReason::ToolUse) => "during tool calls",
        Some(StopReason::Error) => "with an error",
        Some(StopReason::Aborted) => "aborted mid-answer",
        None => "without an answer",
    }
}

/// What each week's sessions took; a session counts in the week it started in.
fn weeks(sessions: &[Session]) -> String {
    let mut by_week: BTreeMap<String, Vec<&Session>> = BTreeMap::new();
    for session in sessions {
        let week = session.started.strftime("%G-W%V").to_string();
        by_week.entry(week).or_default().push(session);
    }
    let (bars, rows): (Vec<_>, Vec<_>) = by_week
        .into_iter()
        .map(|(week, sessions)| {
            let runs: usize = sessions.iter().map(|session| session.runs.len()).sum();
            let cost = sum(sessions.iter().map(|session| session.cost()));
            let active = sum(sessions.iter().map(|session| session.active_seconds()));
            let row = [
                week,
                sessions.len().to_string(),
                runs.to_string(),
                active.map_or_default(time),
                cost.map_or_default(dollars),
            ];
            (length(&sessions), row)
        })
        .unzip();
    chart(
        ["Weeks", "sessions", "runs", "active", "cost"],
        &rows,
        &bars,
    )
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a count shown to a few digits does not need every bit"
)]
fn float(count: u64) -> f64 {
    count as f64
}

fn length<T>(items: &[T]) -> f64 {
    float(items.len() as u64)
}

/// A count, or an average of counts, as `7`, `3.4`, `12.3k` or `1.2M`.
fn count(value: f64) -> String {
    let (scaled, unit) = if value >= 1e6 {
        (value / 1e6, "M")
    } else if value >= 1e3 {
        (value / 1e3, "k")
    } else {
        (value, "")
    };
    let digits = format!("{scaled:.1}");
    format!("{}{unit}", digits.strip_suffix(".0").unwrap_or(&digits))
}

/// Dollars to the cent, or to a tenth of one below a dollar.
fn dollars(value: f64) -> String {
    if value < 1.0 {
        format!("${value:.3}")
    } else {
        format!("${value:.2}")
    }
}

/// A length of time as `4.2s`, `3.5m` or `1.2h`.
fn time(seconds: f64) -> String {
    if seconds < 60.0 {
        format!("{seconds:.1}s")
    } else if seconds < 3600.0 {
        format!("{:.1}m", seconds / 60.0)
    } else {
        format!("{:.1}h", seconds / 3600.0)
    }
}

/// `part` as a percentage of `whole`; nothing when there is no whole.
fn share(part: f64, whole: f64) -> String {
    if whole > 0.0 {
        format!("{:.0}%", 100.0 * part / whole)
    } else {
        String::new()
    }
}
