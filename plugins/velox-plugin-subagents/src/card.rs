//! A subagent's card: its header, and its body built from nothing but the arguments and the
//! stored result, so that a resumed session shows it the same.

use velox_sdk::{Role, StyledLine, StyledSpan, ToolResult};

use crate::activity::Details;

/// How many characters of the task the header shows.
const HEADER_WIDTH: usize = 80;

/// The agent's name, then the first line of the task, cut to [`HEADER_WIDTH`].
pub(crate) fn header(agent: &str, task: &str) -> Vec<StyledLine> {
    let mut lines = task.lines();
    let first = lines.next().unwrap_or_default();
    let first = if first.chars().count() > HEADER_WIDTH {
        let kept: String = first.chars().take(HEADER_WIDTH - 1).collect();
        format!("{kept}…")
    } else if lines.next().is_some() {
        format!("{first}…")
    } else {
        first.to_owned()
    };
    vec![StyledLine::from(vec![
        StyledSpan::new(agent).role(Role::Accent).bold(),
        StyledSpan::new(format!(" {first}")),
    ])]
}

/// While it runs, its activity and status. Once finished, the whole task, the answer, the
/// activity, a summary and where its session is; once failed, the same with the error in place
/// of the answer, last. `None`, for the Front-end to show, when the result has no activity: it
/// failed before the subagent started.
pub(crate) fn body(task: &str, result: &ToolResult, partial: bool) -> Option<Vec<StyledLine>> {
    let details = Details::of(&result.details)?;
    let status = StyledLine::with_role(Role::Muted, details.status);
    if partial {
        return Some(details.activity.into_iter().chain([status]).collect());
    }
    let mut lines = section("Task", task.lines().map(StyledLine::plain));
    let text = result.text();
    if !result.is_error {
        lines.push(StyledLine::default());
        lines.extend(section("Answer", text.lines().map(StyledLine::plain)));
    }
    lines.push(StyledLine::default());
    lines.extend(section("Activity", details.activity));
    lines.push(status);
    if result.is_error {
        lines.push(StyledLine::default());
        lines.extend(
            text.lines()
                .map(|line| StyledLine::with_role(Role::Error, line)),
        );
    } else if let Some(path) = details.transcript {
        lines.push(StyledLine::with_role(
            Role::Muted,
            format!("transcript {path}"),
        ));
    }
    Some(lines)
}

/// `lines` under a bold `title`.
fn section(title: &str, lines: impl IntoIterator<Item = StyledLine>) -> Vec<StyledLine> {
    let heading = StyledLine::from(vec![StyledSpan::new(title).bold()]);
    [heading].into_iter().chain(lines).collect()
}
