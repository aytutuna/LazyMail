import { vi } from "vitest";
import type { AccountPort, Checked, Entitlements } from "../src/account";

export const NOW = Date.UTC(2026, 10, 28, 12);

let n = 0;
export const newAccount = () => `acct${++n}`;

export function fakeAccount(account: string, opts: { app?: string; alive?: boolean; entitlements?: Entitlements; signedOut?: boolean } = {}): AccountPort {
  const checked: Checked = { account, session: "s1", app: opts.app ?? "alazy", device: "d1", fresh: false };
  return {
    session: async (authorization) => (opts.signedOut || !authorization ? undefined : checked),
    alive: async () => opts.alive ?? true,
    // Like the real service, leave out a plan whose time has run out.
    entitlements: async () => Object.fromEntries(Object.entries(opts.entitlements ?? {}).filter(([, until]) => until > NOW)),
  };
}

export interface Upstream {
  bodies: Record<string, any>[];
  headers: Headers[];
}

// Stands in for api.anthropic.com; `reply` makes the answer for each call.
export function fakeAnthropic(reply: (body: Record<string, any>) => Response | Promise<Response>): Upstream {
  const seen: Upstream = { bodies: [], headers: [] };
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const req = new Request(input as RequestInfo, init);
    const body = (await req.json()) as Record<string, any>;
    seen.bodies.push(body);
    seen.headers.push(req.headers);
    return reply(body);
  });
  return seen;
}

export function message(text: string, input: number, output: number, extra: Record<string, unknown> = {}): Response {
  return Response.json({
    id: "msg_1",
    type: "message",
    role: "assistant",
    model: "claude-haiku-5-5",
    content: [{ type: "text", text }],
    stop_reason: "end_turn",
    stop_sequence: null,
    stop_details: null,
    usage: { input_tokens: input, output_tokens: output },
    ...extra,
  });
}

export function call(body: Record<string, unknown> = {}, auth: string | null = "Bearer x") {
  return new Request("https://alazy.ai/api/ai/complete", {
    method: "POST",
    headers: auth ? { Authorization: auth, "Content-Type": "application/json" } : { "Content-Type": "application/json" },
    body: JSON.stringify({
      task: "sort",
      system: "Sort the mail.",
      messages: [{ role: "user", text: "hello" }],
      max_output_tokens: 200,
      ...body,
    }),
  });
}
