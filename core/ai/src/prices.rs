use crate::engine::Usage;

/// When the Anthropic prices below were last read from Anthropic's published model list.
pub const PRICES_CHECKED: &str = "2026-11-28";

/// US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
}

#[derive(Debug, Clone)]
pub struct ModelPrice {
    pub model: String,
    pub standard: Price,
    /// A dearer rate for prompts longer than the given number of tokens.
    pub long_prompt: Option<(u64, Price)>,
}

#[derive(Debug, Clone)]
pub struct PriceTable {
    entries: Vec<ModelPrice>,
}

const fn p(input: f64, output: f64) -> Price {
    Price { input, output }
}

impl PriceTable {
    /// Only Anthropic's models are listed. OpenAI, Gemini, Mistral and OpenRouter prices were not
    /// checked against their sites, so those models cost "unknown" until `set` gives a price.
    // TODO: enter the other providers' prices once they are read from their price pages.
    pub fn builtin() -> PriceTable {
        let flat = |model: &str, price: Price| ModelPrice {
            model: model.to_string(),
            standard: price,
            long_prompt: None,
        };
        PriceTable {
            entries: vec![
                ModelPrice {
                    model: "claude-haiku-5-5".to_string(),
                    standard: p(0.10, 0.50),
                    long_prompt: Some((100_000, p(0.50, 2.50))),
                },
                flat("claude-haiku-4-5", p(1.0, 5.0)),
                flat("claude-sonnet-5-5", p(2.0, 10.0)),
                flat("claude-sonnet-5", p(2.0, 10.0)),
                flat("claude-opus-5-5", p(4.0, 20.0)),
                flat("claude-opus-5", p(5.0, 25.0)),
                flat("claude-fable-5-2", p(8.0, 40.0)),
                flat("claude-fable-5-1", p(10.0, 50.0)),
            ],
        }
    }

    pub fn set(&mut self, price: ModelPrice) {
        self.entries.retain(|e| e.model != price.model);
        self.entries.push(price);
    }

    pub fn find(&self, model: &str) -> Option<&ModelPrice> {
        self.entries.iter().find(|e| e.model == model)
    }

    /// None when the model is not in the table.
    pub fn cost(&self, model: &str, usage: Usage) -> Option<f64> {
        let entry = self.find(model)?;
        let price = match entry.long_prompt {
            Some((over, long)) if usage.input_tokens > over => long,
            _ => entry.standard,
        };
        Some(
            (usage.input_tokens as f64 * price.input + usage.output_tokens as f64 * price.output)
                / 1_000_000.0,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Estimate {
    pub input_tokens: u64,
    /// The most the request can produce.
    pub output_tokens: u64,
    /// The most the request can cost, a correction call included when the task has a schema;
    /// None for a model with no price.
    pub max_cost_usd: Option<f64>,
}

/// Three bytes to a token is above what English and the newer Anthropic tokenizer need and about
/// right for Chinese, Japanese and Korean, so the estimate errs high.
pub fn estimate_tokens(bytes: usize) -> u64 {
    (bytes as u64).div_ceil(3)
}

/// A wrong schema answer is sent back once with the answer and a short note added.
const CORRECTION_TOKENS: u64 = 200;

pub fn estimate(
    table: &PriceTable,
    model: &str,
    input_bytes: usize,
    max_output: u32,
    may_retry: bool,
) -> Estimate {
    let first = Usage {
        input_tokens: estimate_tokens(input_bytes),
        output_tokens: u64::from(max_output),
    };
    let mut max_cost_usd = table.cost(model, first);
    if may_retry {
        let second = Usage {
            input_tokens: first.input_tokens + first.output_tokens + CORRECTION_TOKENS,
            output_tokens: first.output_tokens,
        };
        max_cost_usd = max_cost_usd
            .zip(table.cost(model, second))
            .map(|(a, b)| a + b);
    }
    Estimate {
        input_tokens: first.input_tokens,
        output_tokens: first.output_tokens,
        max_cost_usd,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(i: u64, o: u64) -> Usage {
        Usage {
            input_tokens: i,
            output_tokens: o,
        }
    }

    #[test]
    fn haiku_5_5_uses_the_short_prompt_rate() {
        let t = PriceTable::builtin();
        let c = t
            .cost("claude-haiku-5-5", usage(100_000, 1_000_000))
            .unwrap();
        assert!((c - (0.10 * 0.1 + 0.50)).abs() < 1e-9);
    }

    #[test]
    fn haiku_5_5_switches_rate_above_100k_prompt_tokens() {
        let t = PriceTable::builtin();
        let c = t
            .cost("claude-haiku-5-5", usage(100_001, 1_000_000))
            .unwrap();
        assert!((c - (0.50 * 0.100_001 + 2.50)).abs() < 1e-9);
    }

    #[test]
    fn unknown_models_have_no_price() {
        let t = PriceTable::builtin();
        assert!(t.cost("gpt-x", usage(10, 10)).is_none());
        assert!(estimate(&t, "gpt-x", 300, 100, false)
            .max_cost_usd
            .is_none());
    }

    #[test]
    fn a_set_price_replaces_the_old_one() {
        let mut t = PriceTable::builtin();
        t.set(ModelPrice {
            model: "claude-opus-5".to_string(),
            standard: p(1.0, 1.0),
            long_prompt: None,
        });
        assert_eq!(t.cost("claude-opus-5", usage(1_000_000, 0)), Some(1.0));
    }

    #[test]
    fn the_estimate_counts_the_full_output_allowance() {
        let t = PriceTable::builtin();
        let e = estimate(&t, "claude-opus-5-5", 3_000, 1_000, false);
        assert_eq!(e.input_tokens, 1_000);
        let want = (1_000.0 * 4.0 + 1_000.0 * 20.0) / 1e6;
        assert!((e.max_cost_usd.unwrap() - want).abs() < 1e-12);
    }

    #[test]
    fn a_schema_task_is_estimated_with_its_retry() {
        let t = PriceTable::builtin();
        let once = estimate(&t, "claude-opus-5-5", 3_000, 1_000, false);
        let twice = estimate(&t, "claude-opus-5-5", 3_000, 1_000, true);
        let second = (2_200.0 * 4.0 + 1_000.0 * 20.0) / 1e6;
        let want = once.max_cost_usd.unwrap() + second;
        assert!((twice.max_cost_usd.unwrap() - want).abs() < 1e-12);
    }
}
