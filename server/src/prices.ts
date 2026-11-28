export const MODEL = "claude-haiku-5-5";

// Anthropic's list price for claude-haiku-5-5 (models.md, read 2026-11-28): $0.10 in and $0.50 out
// per million tokens for prompts of 100K tokens or fewer, $0.50 and $2.50 above that. Written as
// nano-dollars per token so the sums stay whole numbers.
const LONG_PROMPT = 100_000;
const SHORT = { input: 100, output: 500 };
const LONG = { input: 500, output: 2500 };

// Millionths of a US dollar, rounded up.
export function costMicro(input: number, output: number): number {
  const p = input > LONG_PROMPT ? LONG : SHORT;
  return Math.ceil((input * p.input + output * p.output) / 1000);
}

// TODO: the rate is a placeholder; Aytu has not given one. Read it from the bank's rate when he does.
export const USD_PER_CAD = 0.72; // as of 2026-11-28
export const FREE_CAD = 0.5;
export const FREE_MICRO = Math.round(FREE_CAD * USD_PER_CAD * 1_000_000);
