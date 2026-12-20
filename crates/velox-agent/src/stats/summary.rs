//! `vx stats`: the sessions summed up as tables.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::Path;

use velox_protocol::{StopReason, Usage};

use super::{Call, Run, Session, Turn, cost_of, sum, total};
use crate::table::table;

/// Everything `vx stats` prints about `sessions`, which is at least one.
pub(super) fn of(cwd: &Path, sessions: &[Session]) -> String {
    let runs: Vec<&Run> = sessions.iter().flat_map(|session| &session.runs).collect();
    let turns: Vec<&Turn> = sessions.iter().flat_map(Session::turns).collect();
    let calls: Vec<&Call> = runs.iter().flat_map(|run| run.calls()).collect();
    let sections = [
        headline(cwd, sessions, &runs, &turns),
        spreads(sessions, &runs, &turns),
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

fn headline(cwd: &Path, sessions: &[Session], runs: &[&Run], turns: &[&Turn]) -> String {
    let first = sessions.iter().map(|session| session.started).min();
    format!(
        "{}: {} sessions, {} runs, {} turns and {} since {}",
        cwd.display(),
        sessions.len(),
        runs.len(),
        turns.len(),
        dollars(sum(sessions.iter().map(Session::cost)).unwrap_or_default()),
        first.map_or_default(|first| first.strftime("%Y-%m-%d").to_string()),
    )
}

/// How each measure is spread over the sessions, the runs and the turns. A measure that nothing
/// was measured for, such as a time in sessions from before entries were dated, has no row.
fn spreads(sessions: &[Session], runs: &[&Run], turns: &[&Turn]) -> String {
    let rows = Spreads::default()
        .heading("PER SESSION")
        .measure("cost", sessions.iter().filter_map(Session::cost), dollars)
        .measure("runs", sessions.iter().map(|it| length(&it.runs)), count)
        .measure(
            "turns",
            sessions.iter().map(|it| float(it.turns().count() as u64)),
            count,
        )
        .measure(
            "largest context",
            sessions
                .iter()
                .filter_map(Session::largest_context)
                .map(float),
            count,
        )
        .measure(
            "active time",
            sessions.iter().filter_map(Session::active_seconds),
            time,
        )
        .heading("PER RUN")
        .measure("cost", runs.iter().filter_map(|run| run.cost()), dollars)
        .measure("turns", runs.iter().map(|run| length(&run.turns)), count)
        .measure(
            "tool calls",
            runs.iter().map(|run| float(run.calls().count() as u64)),
            count,
        )
        .measure(
            "input tokens",
            runs.iter().map(|run| float(run.usage().total_input())),
            count,
        )
        .measure(
            "output tokens",
            runs.iter().map(|run| float(run.usage().output)),
            count,
        )
        .measure(
            "prompt characters",
            runs.iter().map(|run| float(run.prompt_chars)),
            count,
        )
        .measure("time", runs.iter().filter_map(|run| run.seconds()), time)
        .heading("PER TURN");
    let usages = || turns.iter().filter_map(|turn| turn.usage.as_ref());
    let rows = rows
        .measure("cost", usages().filter_map(cost_of), dollars)
        .measure(
            "input tokens",
            usages().map(|usage| float(usage.total_input())),
            count,
        )
        .measure(
            "output tokens",
            usages().map(|usage| float(usage.output)),
            count,
        )
        .measure(
            "reasoning tokens",
            usages().filter_map(|usage| usage.reasoning).map(float),
            count,
        )
        .measure(
            "request time",
            turns.iter().filter_map(|turn| turn.request_seconds),
            time,
        )
        .measure(
            "tools time",
            turns.iter().filter_map(|turn| turn.tools_seconds),
            time,
        )
        .measure(
            "output tokens/s",
            turns.iter().filter_map(|turn| output_rate(turn)),
            count,
        );
    table(["", "MEDIAN", "MEAN", "P90", "MAX"], &rows.0)
}

/// How many tokens a second the model wrote, over the whole request.
fn output_rate(turn: &Turn) -> Option<f64> {
    let seconds = turn.request_seconds.filter(|seconds| *seconds > 0.0)?;
    Some(float(turn.usage?.output) / seconds)
}

/// The rows of the table of spreads.
#[derive(Default)]
struct Spreads(Vec<[String; 5]>);

impl Spreads {
    fn heading(mut self, label: &str) -> Self {
        self.0.push([label, "", "", "", ""].map(str::to_owned));
        self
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
                format!("  {label}"),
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
    let rows: Vec<_> = models
        .into_iter()
        .map(|(model, turns, usage)| {
            [
                model.to_owned(),
                turns.to_string(),
                count(float(usage.total_input())),
                share(float(usage.cache_read), float(usage.total_input())),
                count(float(usage.output)),
                cost_of(&usage).map_or_default(dollars),
            ]
        })
        .collect();
    section(
        ["MODEL", "TURNS", "INPUT", "CACHED", "OUTPUT", "COST"],
        &rows,
    )
}

fn thinking_levels(turns: &[&Turn]) -> String {
    let rows: Vec<_> = grouped(turns, |turn| turn.thinking)
        .into_iter()
        .map(|(level, turns, usage)| {
            [
                level.map_or("unknown", |level| level.name()).to_owned(),
                turns.to_string(),
                count(float(usage.output)),
                usage
                    .reasoning
                    .map_or_default(|tokens| count(float(tokens))),
                cost_of(&usage).map_or_default(dollars),
            ]
        })
        .collect();
    section(["THINKING", "TURNS", "OUTPUT", "REASONING", "COST"], &rows)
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
    let rows = kinds.map(|(kind, tokens, cost)| {
        [
            kind.to_owned(),
            count(float(tokens)),
            dollars(cost),
            share(cost, whole),
        ]
    });
    table(["SPENT ON", "TOKENS", "COST", "SHARE"], &rows)
}

fn tools(calls: &[&Call]) -> String {
    let mut by_tool: BTreeMap<&str, Vec<&Call>> = BTreeMap::new();
    for call in calls {
        by_tool.entry(&call.tool).or_default().push(call);
    }
    let mut tools: Vec<_> = by_tool.into_iter().collect();
    tools.sort_by_key(|(_, calls)| Reverse(calls.len()));
    let rows: Vec<_> = tools
        .into_iter()
        .map(|(name, calls)| {
            let outcomes = || calls.iter().filter_map(|call| call.outcome.as_ref());
            let failed = outcomes().filter(|outcome| outcome.failed).count();
            let sizes = sorted(outcomes().map(|outcome| float(outcome.chars)));
            let spent = cost_of(&total(calls.iter().filter_map(|call| call.usage())));
            [
                name.to_owned(),
                calls.len().to_string(),
                format!("{failed} ({})", share(float(failed as u64), length(&calls))),
                percentile(&sizes, 50).map_or_default(count),
                spent.map_or_default(dollars),
            ]
        })
        .collect();
    section(
        [
            "TOOL",
            "CALLS",
            "FAILED",
            "MEDIAN RESULT CHARS",
            "SPENT ON MODELS",
        ],
        &rows,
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
    section(["SKILL", "YOU ATTACHED", "MODEL LOADED"], &rows)
}

fn endings(runs: &[&Run]) -> String {
    let mut by_ending: BTreeMap<&str, u64> = BTreeMap::new();
    for run in runs {
        let stopped = run.turns.last().map(|turn| turn.stopped);
        *by_ending.entry(ending(stopped)).or_default() += 1;
    }
    let mut endings: Vec<_> = by_ending.into_iter().collect();
    endings.sort_by_key(|(_, runs)| Reverse(*runs));
    let rows: Vec<_> = endings
        .into_iter()
        .map(|(ending, runs)| [ending.to_owned(), runs.to_string()])
        .collect();
    section(["RUN ENDED", "RUNS"], &rows)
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
    let rows: Vec<_> = by_week
        .into_iter()
        .map(|(week, sessions)| {
            let runs: usize = sessions.iter().map(|session| session.runs.len()).sum();
            let cost = sum(sessions.iter().map(|session| session.cost()));
            let active = sum(sessions.iter().map(|session| session.active_seconds()));
            [
                week,
                sessions.len().to_string(),
                runs.to_string(),
                active.map_or_default(time),
                cost.map_or_default(dollars),
            ]
        })
        .collect();
    section(["WEEK", "SESSIONS", "RUNS", "ACTIVE", "COST"], &rows)
}

/// A table, or nothing when it has no rows.
fn section<const N: usize>(header: [&str; N], rows: &[[String; N]]) -> String {
    if rows.is_empty() {
        String::new()
    } else {
        table(header, rows)
    }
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
