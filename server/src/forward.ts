import Anthropic from "@anthropic-ai/sdk";
import { MODEL } from "./prices";
import type { Complete } from "./request";

export type Forwarded =
  | { kind: "answer"; text: string; input: number; output: number }
  | { kind: "refused"; category: string; input: number; output: number }
  | { kind: "cut_off"; input: number; output: number }
  | { kind: "bad_request" }
  | { kind: "rate_limited" }
  | { kind: "down"; status: number }
  | { kind: "lost" };

// The model is always Haiku 5.5, whatever the device asked for. No temperature, top_p, top_k, token
// budget or prefill: Haiku 5.5 rejects them. Thinking is off, as the core's own Anthropic engine does,
// so the output limit goes to the answer. No retries: a retry after a timeout would be billed twice
// with nothing to meter it. The timeout covers the largest allowed output. Nothing here logs the request, the answer or the error body.
export async function forward(key: string, r: Complete): Promise<Forwarded> {
  const client = new Anthropic({ apiKey: key, maxRetries: 0, timeout: 120_000, logLevel: "off" });
  try {
    const res = await client.messages.create({
      model: MODEL,
      max_tokens: r.maxOutput,
      system: r.system,
      messages: r.messages.map((m) => ({ role: m.role, content: m.text })),
      thinking: { type: "disabled" },
      ...(r.schema ? { output_config: { format: { type: "json_schema" as const, schema: r.schema } } } : {}),
    });
    const input = res.usage.input_tokens;
    const output = res.usage.output_tokens;
    if (res.stop_reason === "refusal") {
      return { kind: "refused", category: res.stop_details?.category ?? "unspecified", input, output };
    }
    if (res.stop_reason === "max_tokens" && r.schema) return { kind: "cut_off", input, output };
    const text = res.content.flatMap((b) => (b.type === "text" ? [b.text] : [])).join("");
    return { kind: "answer", text, input, output };
  } catch (e) {
    // No status means no HTTP answer: a timeout or a dropped connection after the request went out.
    if (e instanceof Anthropic.APIError && e.status !== undefined) {
      const status = e.status;
      if (status === 400 || status === 413 || status === 422) return { kind: "bad_request" };
      if (status === 429) return { kind: "rate_limited" };
      return { kind: "down", status };
    }
    return { kind: "lost" };
  }
}
