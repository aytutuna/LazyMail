import Anthropic from "@anthropic-ai/sdk";
import { MODEL } from "./prices";
import type { Complete } from "./request";

export type Forwarded =
  | { kind: "answer"; text: string; input: number; output: number }
  | { kind: "refused"; category: string; input: number; output: number }
  | { kind: "bad_request" }
  | { kind: "rate_limited" }
  | { kind: "down"; status: number };

// The model is always Haiku 5.5, whatever the device asked for. No temperature, top_p, top_k, token
// budget or prefill: Haiku 5.5 rejects them. Thinking is off, as the core's own Anthropic engine does,
// so the output limit goes to the answer. Nothing here logs the request, the answer or the error body.
export async function forward(key: string, r: Complete): Promise<Forwarded> {
  const client = new Anthropic({ apiKey: key, maxRetries: 1, timeout: 60_000 });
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
    const text = res.content.flatMap((b) => (b.type === "text" ? [b.text] : [])).join("");
    return { kind: "answer", text, input, output };
  } catch (e) {
    if (e instanceof Anthropic.APIError) {
      const status = e.status ?? 0;
      if (status === 400 || status === 413 || status === 422) return { kind: "bad_request" };
      if (status === 429) return { kind: "rate_limited" };
      return { kind: "down", status };
    }
    return { kind: "down", status: 0 };
  }
}
