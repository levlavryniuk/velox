//! `vx stats`: what the sessions of the working directory took, read back from their files.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde_json::json;
use velox_engine::{SessionHistory, split_skill_message};
use velox_protocol::{Message, StopReason, ToolCall, Usage};

use crate::cli::Cli;
use crate::providers::Exit;
use crate::table::table;
use crate::{print, session};

/// `vx stats`: prints a summary of the sessions of the working directory, or with `json` one
/// JSON line per run, oldest first.
pub(crate) fn stats(cli: &Cli, json: bool) -> Result<(), Exit> {
    let (config, _) = print::load_config(cli.config.as_deref()).map_err(Exit::usage)?;
    let cwd = std::env::current_dir()
        .map_err(|error| Exit::failure(format!("could not read the working directory: {error}")))?;
    // shortcut: every file is read again on each call, cache per file once that takes seconds.
    let sessions: Vec<SessionStats> = session::store(&config)
        .map_err(Exit::usage)?
        .histories(&cwd)
        .map_err(Exit::failure)?
        .map(|history| SessionStats::of(&history))
        .filter(|session| !session.runs.is_empty())
        .collect();
    if json {
        for session in &sessions {
            for run in &session.runs {
                print::out(&run_json(session, run));
            }
        }
    } else if sessions.is_empty() {
        print::warn("no sessions in this working directory yet");
    } else {
        print::out(&summary(&cwd, &sessions));
    }
    Ok(())
}

/// What some turns took: tokens as their providers counted them, and dollars.
#[derive(Clone, Copy, Default)]
struct Spend {
    turns: u64,
    /// Every token the model read, cached or not.
    input: u64,
    /// The part of `input` that was read from the cache.
    cache_read: u64,
    output: u64,
    cost: f64,
}

impl Spend {
    /// One turn, with what its provider reported, if anything.
    fn of_turn(usage: Option<&Usage>) -> Self {
        Self {
            turns: 1,
            input: usage.map_or(0, Usage::total_input),
            cache_read: usage.map_or(0, |usage| usage.cache_read),
            output: usage.map_or(0, |usage| usage.output),
            cost: usage.map_or(0.0, cost_of),
        }
    }

    fn add(&mut self, other: &Self) {
        self.turns += other.turns;
        self.input += other.input;
        self.cache_read += other.cache_read;
        self.output += other.output;
        self.cost += other.cost;
    }

    fn sum<'a>(spends: impl Iterator<Item = &'a Self>) -> Self {
        let mut total = Self::default();
        spends.for_each(|spend| total.add(spend));
        total
    }
}

/// What `usage` cost; nothing when its provider did not price it.
fn cost_of(usage: &Usage) -> f64 {
    usage.cost.map_or(0.0, |cost| cost.total())
}

/// One model request of a run.
struct Turn {
    /// The model that answered, as `provider/model`.
    model: String,
    spend: Spend,
}

impl Turn {
    /// How many tokens the context held once the model had answered.
    fn context(&self) -> u64 {
        self.spend.input + self.spend.output
    }
}

/// The calls a run made to one tool.
#[derive(Clone, Copy, Default)]
struct ToolTally {
    calls: u64,
    failed: u64,
    /// What the models the tool called cost, as a subagent's do.
    cost: f64,
}

impl ToolTally {
    fn add(&mut self, other: &Self) {
        self.calls += other.calls;
        self.failed += other.failed;
        self.cost += other.cost;
    }
}

/// One run, as a session file shows it.
#[derive(Default)]
struct Run {
    turns: Vec<Turn>,
    tools: BTreeMap<String, ToolTally>,
    /// The skills the user attached to the messages of the run.
    attached: Vec<String>,
    /// The skills the model loaded by reading their file.
    loaded: Vec<String>,
    /// Why the last answer stopped; `None` when the run got no answer.
    ended: Option<StopReason>,
}

impl Run {
    /// Counts `message` in. `tool_of` names the tool of each call seen so far in the session,
    /// which a result does not say.
    fn record<'a>(&mut self, message: &'a Message, tool_of: &mut HashMap<&'a str, &'a str>) {
        match message {
            Message::User { .. } => {
                let text = message.user_text().unwrap_or_default();
                if let Some((skills, _)) = split_skill_message(&text) {
                    self.attached.extend(skills.into_iter().map(str::to_owned));
                }
            }
            Message::Assistant(answer) => {
                self.turns.push(Turn {
                    model: format!("{}/{}", answer.origin.provider, answer.origin.model),
                    spend: Spend::of_turn(answer.usage.as_ref()),
                });
                self.ended = Some(answer.stop_reason);
                for call in answer.tool_calls() {
                    tool_of.insert(&call.id, &call.name);
                    self.tools.entry(call.name.clone()).or_default().calls += 1;
                    self.loaded.extend(loaded_skill(call));
                }
            }
            Message::ToolResult { call_id, result } => {
                let tool = tool_of.get(call_id.as_str());
                if let Some(tally) = tool.and_then(|name| self.tools.get_mut(*name)) {
                    tally.failed += u64::from(result.is_error);
                    tally.cost += result.usage.as_ref().map_or(0.0, cost_of);
                }
            }
            Message::AgentNotice { .. } => {}
        }
    }

    fn spend(&self) -> Spend {
        Spend::sum(self.turns.iter().map(|turn| &turn.spend))
    }

    fn tool_calls(&self) -> ToolTally {
        let mut total = ToolTally::default();
        self.tools.values().for_each(|tally| total.add(tally));
        total
    }

    /// What its turns cost, and the models its tools called.
    fn cost(&self) -> f64 {
        self.spend().cost + self.tool_calls().cost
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

/// What one session took.
struct SessionStats {
    id: String,
    /// When it started, as RFC 3339. A session file does not date what follows.
    started: String,
    /// The ISO week it started in, as `2026-W47`.
    week: String,
    runs: Vec<Run>,
}

impl SessionStats {
    fn of(history: &SessionHistory) -> Self {
        let mut runs: Vec<Run> = Vec::new();
        let mut tool_of = HashMap::new();
        for message in &history.messages {
            // shortcut: a steer that follows an answer counts as a new run, because the file does
            // not tell the two apart; record where runs end if that skews the numbers.
            let answered = runs.last().is_none_or(|run| !run.turns.is_empty());
            if matches!(message, Message::User { .. }) && answered {
                runs.push(Run::default());
            }
            if let Some(run) = runs.last_mut() {
                run.record(message, &mut tool_of);
            }
        }
        Self {
            id: history.id.clone(),
            started: history.started.to_string(),
            week: history.started.strftime("%G-W%V").to_string(),
            runs,
        }
    }

    fn turns(&self) -> impl Iterator<Item = &Turn> {
        self.runs.iter().flat_map(|run| &run.turns)
    }

    fn cost(&self) -> f64 {
        self.runs.iter().map(Run::cost).sum()
    }
}

/// One run as a JSON line, for other tools to explore.
fn run_json(session: &SessionStats, run: &Run) -> String {
    let spend = run.spend();
    let calls: BTreeMap<&str, u64> = run
        .tools
        .iter()
        .map(|(name, tally)| (name.as_str(), tally.calls))
        .collect();
    json!({
        "session": session.id,
        "session_started": session.started,
        "model": run.turns.last().map(|turn| &turn.model),
        "turns": spend.turns,
        "input_tokens": spend.input,
        "cached_input_tokens": spend.cache_read,
        "output_tokens": spend.output,
        "cost": run.cost(),
        "tool_calls": calls,
        "failed_tool_calls": run.tool_calls().failed,
        "skills_attached": run.attached,
        "skills_loaded": run.loaded,
        "ended": run.ended,
    })
    .to_string()
}

/// Everything `vx stats` prints about `sessions`, which is at least one.
fn summary(cwd: &Path, sessions: &[SessionStats]) -> String {
    let runs: Vec<&Run> = sessions.iter().flat_map(|session| &session.runs).collect();
    let turns: Vec<&Turn> = sessions.iter().flat_map(SessionStats::turns).collect();
    let sections = [
        headline(cwd, sessions, &runs, &turns),
        spreads(sessions, &runs, &turns),
        models(&turns),
        tools(&runs),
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

fn headline(cwd: &Path, sessions: &[SessionStats], runs: &[&Run], turns: &[&Turn]) -> String {
    let since = sessions
        .first()
        .and_then(|first| first.started.split('T').next())
        .unwrap_or_default();
    format!(
        "{}: {} sessions, {} runs, {} turns and {} since {since}",
        cwd.display(),
        sessions.len(),
        runs.len(),
        turns.len(),
        dollars(sessions.iter().map(SessionStats::cost).sum()),
    )
}

/// How each measure is spread over the sessions, the runs and the turns.
fn spreads(sessions: &[SessionStats], runs: &[&Run], turns: &[&Turn]) -> String {
    let largest_context = |session: &SessionStats| session.turns().map(Turn::context).max();
    let rows = [
        label_row("PER SESSION"),
        spread("cost", sessions.iter().map(SessionStats::cost), dollars),
        spread("runs", sessions.iter().map(|it| length(&it.runs)), count),
        spread(
            "turns",
            sessions.iter().map(|it| float(it.turns().count() as u64)),
            count,
        ),
        spread(
            "largest context",
            sessions.iter().filter_map(largest_context).map(float),
            count,
        ),
        label_row("PER RUN"),
        spread("cost", runs.iter().map(|run| run.cost()), dollars),
        spread("turns", runs.iter().map(|run| length(&run.turns)), count),
        spread(
            "tool calls",
            runs.iter().map(|run| float(run.tool_calls().calls)),
            count,
        ),
        spread(
            "input tokens",
            runs.iter().map(|run| float(run.spend().input)),
            count,
        ),
        spread(
            "output tokens",
            runs.iter().map(|run| float(run.spend().output)),
            count,
        ),
        label_row("PER TURN"),
        spread("cost", turns.iter().map(|turn| turn.spend.cost), dollars),
        spread(
            "input tokens",
            turns.iter().map(|turn| float(turn.spend.input)),
            count,
        ),
        spread(
            "output tokens",
            turns.iter().map(|turn| float(turn.spend.output)),
            count,
        ),
    ];
    table(["", "MEDIAN", "MEAN", "P90", "MAX"], &rows)
}

/// A row that holds its label alone: a heading, or a measure nothing was measured for.
fn label_row(label: &str) -> [String; 5] {
    [label, "", "", "", ""].map(str::to_owned)
}

/// The median, mean, 90th percentile and maximum of `values`, each written with `show`. The
/// median and the percentile are values that occurred: the smallest one that the given share of
/// the values does not exceed.
fn spread(label: &str, values: impl Iterator<Item = f64>, show: fn(f64) -> String) -> [String; 5] {
    let mut values: Vec<f64> = values.collect();
    if values.is_empty() {
        return label_row(&format!("  {label}"));
    }
    values.sort_by(f64::total_cmp);
    let percentile = |percent: usize| {
        let rank = (values.len() * percent).div_ceil(100);
        values
            .get(rank.saturating_sub(1))
            .copied()
            .map_or_default(show)
    };
    [
        format!("  {label}"),
        percentile(50),
        show(values.iter().sum::<f64>() / length(&values)),
        percentile(90),
        percentile(100),
    ]
}

fn models(turns: &[&Turn]) -> String {
    let mut by_model: BTreeMap<&str, Spend> = BTreeMap::new();
    for turn in turns {
        by_model.entry(&turn.model).or_default().add(&turn.spend);
    }
    let mut models: Vec<_> = by_model.into_iter().collect();
    models.sort_by(|a, b| {
        b.1.cost
            .total_cmp(&a.1.cost)
            .then(b.1.turns.cmp(&a.1.turns))
    });
    let rows: Vec<_> = models
        .into_iter()
        .map(|(model, spend)| {
            [
                model.to_owned(),
                spend.turns.to_string(),
                count(float(spend.input)),
                share(spend.cache_read, spend.input),
                count(float(spend.output)),
                priced(spend.cost),
            ]
        })
        .collect();
    section(
        ["MODEL", "TURNS", "INPUT", "CACHED", "OUTPUT", "COST"],
        &rows,
    )
}

fn tools(runs: &[&Run]) -> String {
    let mut by_tool: BTreeMap<&str, ToolTally> = BTreeMap::new();
    for (name, tally) in runs.iter().flat_map(|run| &run.tools) {
        by_tool.entry(name).or_default().add(tally);
    }
    let mut tools: Vec<_> = by_tool.into_iter().collect();
    tools.sort_by_key(|(_, tally)| Reverse(tally.calls));
    let rows: Vec<_> = tools
        .into_iter()
        .map(|(name, tally)| {
            [
                name.to_owned(),
                tally.calls.to_string(),
                tally.failed.to_string(),
                priced(tally.cost),
            ]
        })
        .collect();
    section(["TOOL", "CALLS", "FAILED", "SPENT ON MODELS"], &rows)
}

fn skills(runs: &[&Run]) -> String {
    let mut by_skill: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    for run in runs {
        for skill in &run.attached {
            by_skill.entry(skill).or_default().0 += 1;
        }
        for skill in &run.loaded {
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
        *by_ending.entry(ending(run.ended)).or_default() += 1;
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

fn weeks(sessions: &[SessionStats]) -> String {
    let mut by_week: BTreeMap<&str, (u64, usize, f64)> = BTreeMap::new();
    for session in sessions {
        let (count, runs, cost) = by_week.entry(&session.week).or_default();
        *count += 1;
        *runs += session.runs.len();
        *cost += session.cost();
    }
    let rows: Vec<_> = by_week
        .into_iter()
        .map(|(week, (count, runs, cost))| {
            [
                week.to_owned(),
                count.to_string(),
                runs.to_string(),
                dollars(cost),
            ]
        })
        .collect();
    section(["WEEK", "SESSIONS", "RUNS", "COST"], &rows)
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

/// What something cost, left blank when it cost nothing: a model without cost rates, or a tool
/// that calls no model.
fn priced(cost: f64) -> String {
    if cost > 0.0 {
        dollars(cost)
    } else {
        String::new()
    }
}

/// `part` as a percentage of `whole`; nothing when there is no whole.
fn share(part: u64, whole: u64) -> String {
    if whole == 0 {
        String::new()
    } else {
        format!("{:.0}%", 100.0 * float(part) / float(whole))
    }
}
