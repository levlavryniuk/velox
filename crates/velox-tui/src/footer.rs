//! The footer: where you are, what you are talking to, and what it has cost.

use std::path::Path;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use velox_core::ModelRef;
use velox_protocol::{Model, ThinkingLevel, Usage};

use crate::style::{Line, Role, Style};

const SEPARATOR: &str = " · ";
const ELLIPSIS: &str = "…";

/// What the footer says. `cwd · model (level) · context used/window · session cost`.
pub(crate) struct Footer {
    cwd: String,
    model: String,
    /// The thinking level, for a model that reasons.
    thinking: Option<ThinkingLevel>,
    context_window: u32,
    /// Tokens the last request held, which is what the next one starts from.
    context_used: u64,
    /// Dollars spent this session; `None` when the model has no cost rates.
    cost: Option<f64>,
}

impl Footer {
    pub(crate) fn new(
        cwd: &Path,
        home: Option<&Path>,
        reference: &ModelRef,
        model: &Model,
    ) -> Self {
        Self {
            cwd: display_path(cwd, home),
            model: reference.to_string(),
            thinking: (!model.thinking_levels.is_empty()).then(ThinkingLevel::default),
            context_window: model.context_window,
            context_used: 0,
            cost: model.cost.as_ref().map(|_| 0.0),
        }
    }

    /// Counts what a request used.
    pub(crate) fn record(&mut self, usage: &Usage) {
        self.context_used = usage.total_input() + usage.output;
        if let (Some(total), Some(cost)) = (&mut self.cost, &usage.cost) {
            *total += cost.total();
        }
    }

    /// The footer as one line of at most `width` columns.
    pub(crate) fn line(&self, width: usize) -> Line {
        let model = match self.thinking {
            Some(level) => format!("{} ({})", self.model, level_name(level)),
            None => self.model.clone(),
        };
        let context = format!(
            "{}/{}",
            tokens(self.context_used),
            tokens(u64::from(self.context_window))
        );
        let mut segments = vec![self.cwd.clone(), model, context];
        segments.extend(self.cost.map(|cost| format!("${cost:.3}")));
        muted(&truncate(&segments.join(SEPARATOR), width))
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

fn level_name(level: ThinkingLevel) -> &'static str {
    match level {
        ThinkingLevel::Off => "off",
        ThinkingLevel::Minimal => "minimal",
        ThinkingLevel::Low => "low",
        ThinkingLevel::Medium => "medium",
        ThinkingLevel::High => "high",
        ThinkingLevel::Xhigh => "xhigh",
    }
}

/// A token count as `812`, `12.3k`, `200k` or `1.0M`.
#[expect(
    clippy::cast_precision_loss,
    reason = "a count shown to three digits does not need every bit"
)]
fn tokens(count: u64) -> String {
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

    fn footer(model: &Model) -> Footer {
        let reference = ModelRef {
            provider: "p".to_owned(),
            model: "m".to_owned(),
        };
        Footer::new(
            Path::new("/home/me/work/velox"),
            Some(Path::new("/home/me")),
            &reference,
            model,
        )
    }

    #[test]
    fn a_fresh_footer_says_where_and_with_what() {
        let line = footer(&model(true, true)).line(80);

        assert_eq!(line.text(), "~/work/velox · p/m (off) · 0/200k · $0.000");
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
