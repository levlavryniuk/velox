//! What a model's tokens cost. The models API reports no prices, so this holds them.

use std::collections::BTreeMap;

use velox_sdk::{CostRates, CostTier, ModelCost};

/// One row of the built-in table: a model id, and the rates of its requests.
struct Row {
    id: &'static str,
    rates: CostRates,
    /// Rates that replace `rates` when a request reads more input than this.
    long_input: Option<(u64, CostRates)>,
}

const fn rates(
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
    cache_write_1h: f64,
) -> CostRates {
    CostRates {
        input,
        output,
        cache_read,
        cache_write,
        cache_write_1h,
    }
}

const fn row(id: &'static str, rates: CostRates) -> Row {
    Row {
        id,
        rates,
        long_input: None,
    }
}

/// Dollars per million tokens, from <https://platform.claude.com/docs/en/about-claude/pricing>.
/// Retired models are left out: the models API does not list them.
const BUILT_IN: &[Row] = &[
    row("claude-fable-5-1", rates(10.0, 50.0, 0.25, 12.5, 20.0)),
    row("claude-mythos-5-1", rates(10.0, 50.0, 0.25, 12.5, 20.0)),
    row("claude-fable-5", rates(10.0, 50.0, 1.0, 12.5, 20.0)),
    row("claude-mythos-5", rates(10.0, 50.0, 1.0, 12.5, 20.0)),
    row("claude-opus-5-5", rates(4.0, 20.0, 0.2, 5.0, 8.0)),
    row("claude-opus-5", rates(5.0, 25.0, 0.5, 6.25, 10.0)),
    row("claude-opus-4-8", rates(5.0, 25.0, 0.5, 6.25, 10.0)),
    row("claude-opus-4-7", rates(5.0, 25.0, 0.5, 6.25, 10.0)),
    row("claude-opus-4-6", rates(5.0, 25.0, 0.5, 6.25, 10.0)),
    row("claude-opus-4-5", rates(5.0, 25.0, 0.5, 6.25, 10.0)),
    row("claude-sonnet-5-5", rates(2.0, 10.0, 0.1, 2.5, 4.0)),
    row("claude-sonnet-5", rates(2.0, 10.0, 0.2, 2.5, 4.0)),
    row("claude-sonnet-4-6", rates(3.0, 15.0, 0.3, 3.75, 6.0)),
    row("claude-sonnet-4-5", rates(3.0, 15.0, 0.3, 3.75, 6.0)),
    Row {
        id: "claude-haiku-5-5",
        rates: rates(0.1, 0.5, 0.01, 0.125, 0.2),
        long_input: Some((100_000, rates(0.5, 2.5, 0.05, 0.625, 1.0))),
    },
    row("claude-haiku-4-5", rates(1.0, 5.0, 0.1, 1.25, 2.0)),
];

/// The cost rates of `model_id`: `overrides` first, then the built-in table; `None` for a model
/// in neither.
pub(crate) fn lookup(overrides: &BTreeMap<String, ModelCost>, model_id: &str) -> Option<ModelCost> {
    overrides
        .iter()
        .find(|(id, _)| names(id, model_id))
        .map(|(_, cost)| cost.clone())
        .or_else(|| {
            BUILT_IN
                .iter()
                .find(|row| names(row.id, model_id))
                .map(Row::cost)
        })
}

impl Row {
    fn cost(&self) -> ModelCost {
        ModelCost {
            rates: self.rates,
            tiers: self
                .long_input
                .map(|(above_input_tokens, rates)| CostTier {
                    above_input_tokens,
                    rates,
                })
                .into_iter()
                .collect(),
        }
    }
}

/// Whether `model_id` is the model `id`, or a dated snapshot of it (`<id>-20251101`). Matching
/// anything longer would price `claude-opus-5-6` as `claude-opus-5`.
fn names(id: &str, model_id: &str) -> bool {
    model_id.strip_prefix(id).is_some_and(|rest| {
        rest.is_empty()
            || rest.strip_prefix('-').is_some_and(|date| {
                date.len() == 8 && date.bytes().all(|byte| byte.is_ascii_digit())
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input_rate(overrides: &BTreeMap<String, ModelCost>, model_id: &str) -> Option<f64> {
        lookup(overrides, model_id).map(|cost| cost.rates.input)
    }

    #[test]
    fn a_model_and_its_dated_snapshots_share_a_price() {
        let none = BTreeMap::new();

        assert_eq!(input_rate(&none, "claude-opus-4-5"), Some(5.0));
        assert_eq!(input_rate(&none, "claude-opus-4-5-20251101"), Some(5.0));
    }

    #[test]
    fn a_longer_name_is_not_taken_for_a_shorter_model() {
        let none = BTreeMap::new();

        assert_eq!(input_rate(&none, "claude-opus-5-5"), Some(4.0));
        assert_eq!(input_rate(&none, "claude-opus-5-6"), None);
        assert_eq!(input_rate(&none, "claude-opus-5-20260101"), Some(5.0));
        assert_eq!(input_rate(&none, "claude-opus-5-latest"), None);
    }

    #[test]
    fn an_unknown_model_has_no_price() {
        assert_eq!(input_rate(&BTreeMap::new(), "gpt-9"), None);
    }

    #[test]
    fn a_configured_price_beats_the_built_in_one() {
        let custom = ModelCost {
            rates: rates(1.0, 2.0, 0.0, 0.0, 0.0),
            tiers: Vec::new(),
        };
        let overrides = BTreeMap::from([("claude-opus-4-5".to_owned(), custom.clone())]);

        assert_eq!(
            lookup(&overrides, "claude-opus-4-5-20251101"),
            Some(custom.clone())
        );
        assert_eq!(input_rate(&overrides, "claude-opus-4-6"), Some(5.0));
        let brand_new = BTreeMap::from([("claude-new-1".to_owned(), custom.clone())]);
        assert_eq!(lookup(&brand_new, "claude-new-1"), Some(custom));
    }

    #[test]
    fn a_long_input_tier_comes_with_the_model_that_has_one() {
        let cost = lookup(&BTreeMap::new(), "claude-haiku-5-5").unwrap();

        assert_eq!(cost.tiers.len(), 1);
        assert_eq!(cost.tiers[0].above_input_tokens, 100_000);
        assert!(
            lookup(&BTreeMap::new(), "claude-haiku-4-5")
                .unwrap()
                .tiers
                .is_empty()
        );
    }
}
