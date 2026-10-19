//! Costing a request from the token counts a provider reports.

use velox_protocol::{Cost, CostRates, Model, Usage};

const TOKENS_PER_MILLION: f64 = 1_000_000.0;

/// What `usage` cost on `model`, or `None` when the model has no cost rates.
///
/// Providers call this to fill [`Usage::cost`]; the Core never prices anything. When the request
/// read more input than one of the model's tiers starts at, the tier's rates price all of it.
#[must_use]
pub fn calculate(model: &Model, usage: &Usage) -> Option<Cost> {
    let pricing = model.cost.as_ref()?;
    let total_input = usage.total_input();
    let rates = pricing
        .tiers
        .iter()
        .filter(|tier| total_input > tier.above_input_tokens)
        .max_by_key(|tier| tier.above_input_tokens)
        .map_or(&pricing.rates, |tier| &tier.rates);
    Some(price(rates, usage))
}

fn price(rates: &CostRates, usage: &Usage) -> Cost {
    Cost {
        input: dollars(usage.input, rates.input),
        output: dollars(usage.output, rates.output),
        cache_read: dollars(usage.cache_read, rates.cache_read),
        cache_write: dollars(usage.cache_write, rates.cache_write)
            + dollars(usage.cache_write_1h.unwrap_or(0), rates.cache_write_1h),
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "token counts stay far below 2^53, where f64 is exact"
)]
fn dollars(tokens: u64, rate_per_million: f64) -> f64 {
    tokens as f64 * rate_per_million / TOKENS_PER_MILLION
}

#[cfg(test)]
mod tests {
    use velox_protocol::{CostTier, Modality, ModelCost, ThinkingLevel};

    use super::*;

    const RATES: CostRates = CostRates {
        input: 3.0,
        output: 15.0,
        cache_read: 0.3,
        cache_write: 3.75,
        cache_write_1h: 6.0,
    };

    fn model(cost: Option<ModelCost>) -> Model {
        Model {
            id: "m".to_owned(),
            name: "M".to_owned(),
            context_window: 1_000_000,
            max_output: 8_192,
            input: vec![Modality::Text],
            thinking_levels: vec![ThinkingLevel::Off],
            cost,
        }
    }

    fn priced(tiers: Vec<CostTier>) -> Model {
        model(Some(ModelCost {
            rates: RATES,
            tiers,
        }))
    }

    fn close(left: f64, right: f64) {
        assert!((left - right).abs() < 1e-9, "{left} != {right}");
    }

    #[test]
    fn plain_input_and_output_are_priced_per_million() {
        let usage = Usage {
            input: 2_000_000,
            output: 100_000,
            ..Usage::default()
        };

        let cost = calculate(&priced(Vec::new()), &usage).unwrap();

        close(cost.input, 6.0);
        close(cost.output, 1.5);
        close(cost.total(), 7.5);
    }

    #[test]
    fn cache_reads_and_both_kinds_of_cache_writes_have_their_own_rates() {
        let usage = Usage {
            cache_read: 1_000_000,
            cache_write: 1_000_000,
            cache_write_1h: Some(1_000_000),
            ..Usage::default()
        };

        let cost = calculate(&priced(Vec::new()), &usage).unwrap();

        close(cost.cache_read, 0.3);
        close(cost.cache_write, 3.75 + 6.0);
        close(cost.total(), 0.3 + 3.75 + 6.0);
    }

    #[test]
    fn reasoning_is_part_of_output_and_not_charged_twice() {
        let usage = Usage {
            output: 1_000_000,
            reasoning: Some(400_000),
            ..Usage::default()
        };

        close(
            calculate(&priced(Vec::new()), &usage).unwrap().total(),
            15.0,
        );
    }

    #[test]
    fn a_model_without_prices_has_no_cost() {
        assert_eq!(calculate(&model(None), &Usage::default()), None);
    }

    fn long_input_tier(above_input_tokens: u64, input_rate: f64) -> CostTier {
        CostTier {
            above_input_tokens,
            rates: CostRates {
                input: input_rate,
                ..RATES
            },
        }
    }

    #[test]
    fn a_tier_applies_only_above_its_threshold_whichever_kind_of_input_crosses_it() {
        let model = priced(vec![long_input_tier(200_000, 6.0)]);
        let input_cost = |usage: Usage| calculate(&model, &usage).unwrap().input;
        let base = Usage {
            input: 100_000,
            ..Usage::default()
        };

        let at_threshold = Usage {
            cache_read: 50_000,
            cache_write: 25_000,
            cache_write_1h: Some(25_000),
            ..base
        };
        close(input_cost(at_threshold), 0.3);
        for above in [
            Usage {
                cache_read: 100_001,
                ..base
            },
            Usage {
                cache_write: 100_001,
                ..base
            },
            Usage {
                cache_write_1h: Some(100_001),
                ..base
            },
        ] {
            close(input_cost(above), 0.6);
        }
    }

    #[test]
    fn of_several_exceeded_tiers_the_highest_wins_in_any_order() {
        let usage = Usage {
            input: 1_000_000,
            ..Usage::default()
        };
        for tiers in [
            vec![long_input_tier(200_000, 6.0), long_input_tier(500_000, 9.0)],
            vec![long_input_tier(500_000, 9.0), long_input_tier(200_000, 6.0)],
        ] {
            close(calculate(&priced(tiers), &usage).unwrap().input, 9.0);
        }
    }
}
