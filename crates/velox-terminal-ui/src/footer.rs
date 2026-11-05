//! The footer: where you are, what you are talking to, and what it has cost.

use std::path::Path;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use velox_engine::Selection;
use velox_protocol::{Model, ThinkingLevel, Usage};

use crate::style::{Line, Role, Span, Style};

const SEPARATOR: &str = " · ";
const ELLIPSIS: &str = "…";

/// What the footer says. `cwd · model (level) · context used/window · session cost`, then what
/// plugins say. While the user has staged another selection for their next message it follows the
/// model: `cwd · model (level) · next: other (level) · ...`.
pub(crate) struct Footer {
    cwd: String,
    model: String,
    /// The thinking level, for a model that reasons.
    thinking: Option<ThinkingLevel>,
    /// What the user has chosen for their next message, when that differs from the above.
    staged: Option<String>,
    context_window: u32,
    /// Tokens the last request held, which is what the next one starts from.
    context_used: u64,
    /// Dollars spent this session.
    cost: f64,
    /// Whether the model has cost rates; a session on one that has none shows no cost until
    /// something it used was priced.
    priced: bool,
    /// What plugins say, which follows the rest.
    statuses: Vec<String>,
}

impl Footer {
    pub(crate) fn new(
        cwd: &Path,
        home: Option<&Path>,
        selection: &Selection,
        model: Option<&Model>,
    ) -> Self {
        let mut footer = Self {
            cwd: display_path(cwd, home),
            model: String::new(),
            thinking: None,
            staged: None,
            context_window: 0,
            context_used: 0,
            cost: 0.0,
            priced: false,
            statuses: Vec::new(),
        };
        footer.select(selection, model);
        footer
    }

    /// Shows that requests now go to `model` at `selection`'s level. What was spent stays spent.
    /// A model its provider has not listed yet shows by name alone.
    pub(crate) fn select(&mut self, selection: &Selection, model: Option<&Model>) {
        self.model = selection.model.to_string();
        self.thinking = model
            .filter(|model| !model.thinking_levels.is_empty())
            .map(|_| selection.level);
        self.context_window = model.map_or(0, |model| model.context_window);
        self.priced = model.is_some_and(|model| model.cost.is_some());
    }

    /// Shows what the user has staged for their next message beside the model in use, or nothing
    /// for `None`. A level the model does not support shows as the nearest one it does, with what
    /// was asked for beside it; a model its provider has not listed yet shows by name alone.
    pub(crate) fn stage(&mut self, staged: Option<&Selection>, model: Option<&Model>) {
        self.staged = staged.map(|staged| format!("next: {}", describe(staged, model)));
    }

    /// Shows `statuses` after the rest, where they are cut first when there is no room.
    pub(crate) fn show_statuses(&mut self, statuses: Vec<String>) {
        self.statuses = statuses;
    }

    /// Starts counting from nothing, for a session that has just begun.
    pub(crate) fn reset_usage(&mut self) {
        self.context_used = 0;
        self.cost = 0.0;
    }

    /// Counts what a request used.
    pub(crate) fn record(&mut self, usage: &Usage) {
        self.context_used = usage.total_input() + usage.output;
        if let Some(cost) = &usage.cost {
            self.cost += cost.total();
        }
    }

    /// The footer as one line of at most `width` columns.
    pub(crate) fn line(&self, width: usize) -> Line {
        let model = match self.thinking {
            Some(level) => format!("{} ({})", self.model, level.name()),
            None => self.model.clone(),
        };
        let context = format!(
            "{}/{}",
            tokens(self.context_used),
            tokens(u64::from(self.context_window))
        );
        let mut segments = vec![self.cwd.clone(), model];
        segments.extend(self.staged.clone());
        segments.push(context);
        if self.priced || self.cost > 0.0 {
            segments.push(format!("${:.3}", self.cost));
        }
        segments.extend(self.statuses.iter().cloned());
        muted(&truncate(&segments.join(SEPARATOR), width))
    }
}

impl Footer {
    /// The footer as one line of at most `width` columns, led by the user message being amended,
    /// numbered from 0 as the Core numbers it, and by the key that leaves amending if there is one.
    pub(crate) fn amending_line(&self, index: usize, width: usize, leave: Option<&str>) -> Line {
        let leave = leave.map_or_else(String::new, |key| {
            format!(" ({} to leave)", key.to_lowercase())
        });
        let tag = format!("amending message {}{leave}", index + 1);
        let room = width.saturating_sub(tag.width() + SEPARATOR.width());
        let mut spans = vec![
            Span::new(&tag, Style::of(Role::Warning).bold()),
            Span::new(SEPARATOR, Style::of(Role::Muted)),
        ];
        spans.extend(self.line(room).spans);
        Line::new(spans)
    }
}

/// The level `selection` runs at: what was asked for, as far as the model can, or as asked when
/// its provider has not listed it yet.
pub(crate) fn effective_level(selection: &Selection, model: Option<&Model>) -> ThinkingLevel {
    match model {
        Some(model) => selection.level.clamped_to(&model.thinking_levels),
        None => selection.level,
    }
}

/// `selection` as the screen says it: the model and, when it reasons, the level it runs at, with
/// what was asked for beside it if the model could not run at that. A model its provider has not
/// listed yet shows by name alone.
pub(crate) fn describe(selection: &Selection, model: Option<&Model>) -> String {
    if model.is_none_or(|model| model.thinking_levels.is_empty()) {
        return selection.model.to_string();
    }
    let effective = effective_level(selection, model);
    if effective == selection.level {
        format!("{} ({})", selection.model, effective.name())
    } else {
        format!(
            "{} ({}, {} requested)",
            selection.model,
            effective.name(),
            selection.level.name()
        )
    }
}

/// A one-line message in the footer's place.
pub(crate) fn notice(text: &str, width: usize) -> Line {
    Line::styled(&truncate(text, width), Style::of(Role::Warning))
}

fn muted(text: &str) -> Line {
    Line::styled(text, Style::of(Role::Muted))
}

/// `path` with the home directory written as `~`.
fn display_path(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// A token count as `812`, `12.3k`, `200k` or `1.0M`.
#[expect(
    clippy::cast_precision_loss,
    reason = "a count shown to three digits does not need every bit"
)]
pub(crate) fn tokens(count: u64) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..100_000 => format!("{:.1}k", count as f64 / 1_000.0),
        100_000..1_000_000 => format!("{}k", count / 1_000),
        _ => format!("{:.1}M", count as f64 / 1_000_000.0),
    }
}

/// `text` cut to `width` columns, with an ellipsis where it was cut.
fn truncate(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let room = width.saturating_sub(ELLIPSIS.width());
    let mut kept = String::new();
    let mut used = 0;
    for grapheme in text.graphemes(true) {
        used += grapheme.width();
        if used > room {
            break;
        }
        kept.push_str(grapheme);
    }
    kept + ELLIPSIS
}

#[cfg(test)]
mod tests {
    use velox_engine::ModelRef;
    use velox_protocol::{Cost, CostRates, Modality, ModelCost};

    use super::*;

    fn model(thinking: bool, priced: bool) -> Model {
        Model {
            id: "m".to_owned(),
            name: "M".to_owned(),
            context_window: 200_000,
            max_output: 8_000,
            input: vec![Modality::Text],
            thinking_levels: if thinking {
                vec![ThinkingLevel::Low]
            } else {
                vec![]
            },
            cost: priced.then(|| ModelCost {
                rates: CostRates::default(),
                tiers: vec![],
            }),
        }
    }

    fn selection(level: ThinkingLevel) -> Selection {
        Selection {
            model: ModelRef {
                provider: "p".to_owned(),
                model: "m".to_owned(),
            },
            level,
        }
    }

    fn footer(model: &Model) -> Footer {
        Footer::new(
            Path::new("/home/me/work/velox"),
            Some(Path::new("/home/me")),
            &selection(ThinkingLevel::Off),
            Some(model),
        )
    }

    #[test]
    fn a_fresh_footer_says_where_and_with_what() {
        let line = footer(&model(true, true)).line(80);

        assert_eq!(line.text(), "~/work/velox · p/m (off) · 0/200k · $0.000");
    }

    #[test]
    fn amending_names_the_key_that_leaves_it_when_there_is_one() {
        let footer = footer(&model(true, true));

        let tagged = footer.amending_line(2, 120, Some("Ctrl+G")).text();
        let untagged = footer.amending_line(2, 120, None).text();

        assert!(
            tagged.starts_with("amending message 3 (ctrl+g to leave) · "),
            "{tagged}"
        );
        assert!(untagged.starts_with("amending message 3 · "), "{untagged}");
    }

    #[test]
    fn a_model_not_listed_yet_shows_by_name_alone() {
        let mut footer = footer(&model(true, true));

        footer.select(&selection(ThinkingLevel::High), None);

        assert_eq!(footer.line(80).text(), "~/work/velox · p/m · 0/0");
    }

    #[test]
    fn what_is_staged_for_the_next_message_shows_beside_the_model_in_use() {
        let mut footer = footer(&model(true, true));

        footer.stage(
            Some(&selection(ThinkingLevel::Low)),
            Some(&model(true, true)),
        );

        assert_eq!(
            footer.line(80).text(),
            "~/work/velox · p/m (off) · next: p/m (low) · 0/200k · $0.000"
        );
        footer.stage(None, None);
        assert_eq!(
            footer.line(80).text(),
            "~/work/velox · p/m (off) · 0/200k · $0.000"
        );
    }

    #[test]
    fn a_staged_level_the_model_cannot_run_shows_as_the_nearest_with_the_request_beside_it() {
        let mut footer = footer(&model(true, false));

        footer.stage(
            Some(&selection(ThinkingLevel::High)),
            Some(&model(true, false)),
        );

        assert_eq!(
            footer.line(80).text(),
            "~/work/velox · p/m (off) · next: p/m (low, high requested) · 0/200k"
        );
    }

    #[test]
    fn a_staged_model_that_is_not_listed_yet_shows_by_name_alone() {
        let mut footer = footer(&model(true, false));

        footer.stage(Some(&selection(ThinkingLevel::High)), None);

        assert_eq!(
            footer.line(80).text(),
            "~/work/velox · p/m (off) · next: p/m · 0/200k"
        );
    }

    #[test]
    fn a_model_that_does_not_reason_or_bill_leaves_those_out() {
        let line = footer(&model(false, false)).line(80);

        assert_eq!(line.text(), "~/work/velox · p/m · 0/200k");
    }

    #[test]
    fn usage_updates_the_context_and_adds_to_the_cost() {
        let mut footer = footer(&model(false, true));
        for _ in 0..2 {
            footer.record(&Usage {
                input: 10_000,
                output: 2_345,
                cache_read: 0,
                cache_write: 0,
                cache_write_1h: None,
                reasoning: None,
                cost: Some(Cost {
                    input: 0.01,
                    output: 0.0025,
                    cache_read: 0.0,
                    cache_write: 0.0,
                }),
            });
        }

        assert_eq!(
            footer.line(80).text(),
            "~/work/velox · p/m · 12.3k/200k · $0.025"
        );
    }

    #[test]
    fn switching_model_changes_what_is_shown_and_keeps_what_was_spent() {
        let mut footer = footer(&model(false, true));
        footer.record(&Usage {
            input: 1_000,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            cache_write_1h: None,
            reasoning: None,
            cost: Some(Cost {
                input: 0.5,
                output: 0.0,
                cache_read: 0.0,
                cache_write: 0.0,
            }),
        });

        footer.select(&selection(ThinkingLevel::Low), Some(&model(true, false)));

        assert_eq!(
            footer.line(80).text(),
            "~/work/velox · p/m (low) · 1.0k/200k · $0.500"
        );
        footer.reset_usage();
        assert_eq!(footer.line(80).text(), "~/work/velox · p/m (low) · 0/200k");
    }

    #[test]
    fn a_narrow_terminal_cuts_the_footer_with_an_ellipsis() {
        let line = footer(&model(false, false)).line(20);

        assert_eq!(line.text(), "~/work/velox · p/m …");
        assert!(line.width() <= 20);
    }

    #[test]
    fn token_counts_are_short() {
        let shown: Vec<String> = [0, 999, 1_000, 12_345, 99_000, 200_000, 1_500_000]
            .into_iter()
            .map(tokens)
            .collect();

        assert_eq!(
            shown,
            ["0", "999", "1.0k", "12.3k", "99.0k", "200k", "1.5M"]
        );
    }
}
