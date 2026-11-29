import { env, exports } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import worker, { AppData, complete } from "../src/index";
import type { Meter } from "../src/meter";
import { FREE_MICRO, costMicro } from "../src/prices";
import { NOW, call, fakeAccount, fakeAnthropic, message, newAccount } from "./fake";

const ctx = { waitUntil: (_: Promise<unknown>) => {} };
const withAccount = (port: ReturnType<typeof fakeAccount>) => ({ ...env, ACCOUNT: port }) as unknown as Env;
const run = (account: string, opts: Parameters<typeof fakeAccount>[1] = {}, req = call(), now = NOW) => complete(req, withAccount(fakeAccount(account, opts)), ctx, now);
const stub = (account: string) => (env.METER as DurableObjectNamespace<Meter>).get(env.METER.idFromName(account));
const heldReservations = (m: ReturnType<typeof stub>) => runInDurableObject(m, (_, ctx) => [...ctx.storage.kv.list({ prefix: "r:" })]);

afterEach(() => vi.restoreAllMocks());

describe("signing in", () => {
  it("refuses a request with no valid session and never calls Anthropic", async () => {
    const up = fakeAnthropic(() => message("x", 1, 1));
    const a = newAccount();
    const res = await run(a, { signedOut: true });
    expect(res.status).toBe(401);
    expect((await res.json<any>()).error.code).toBe("signed_out");
    expect(up.bodies).toHaveLength(0);
    expect(await stub(a).export()).toEqual({});
  });

  it("refuses a request with no Authorization header", async () => {
    const up = fakeAnthropic(() => message("x", 1, 1));
    const res = await run(newAccount(), {}, call({}, null));
    expect(res.status).toBe(401);
    expect(up.bodies).toHaveLength(0);
  });

  it("refuses a session made for another app", async () => {
    const up = fakeAnthropic(() => message("x", 1, 1));
    const res = await run(newAccount(), { app: "lazyscan" });
    expect(res.status).toBe(401);
    expect(up.bodies).toHaveLength(0);
  });

  it("refuses a session that is no longer alive", async () => {
    fakeAnthropic(() => message("x", 1, 1));
    const res = await run(newAccount(), { alive: false });
    expect(res.status).toBe(401);
  });

  it("answers 503 when the account service is down", async () => {
    const port = fakeAccount("a");
    port.session = async () => {
      throw new Error("down");
    };
    const res = await complete(call(), withAccount(port), ctx, NOW);
    expect(res.status).toBe(503);
    expect((await res.json<any>()).error.code).toBe("engine_down");
  });
});

describe("forwarding", () => {
  it("always asks Haiku 5.5, without sampling settings, prefill or a thinking budget", async () => {
    const up = fakeAnthropic(() => message('{"a":1}', 700, 20));
    const req = call({ model: "claude-opus-5-5", temperature: 0, top_p: 0.5, top_k: 3, thinking: { type: "enabled", budget_tokens: 4000 }, schema: { type: "object" } });
    const res = await run(newAccount(), {}, req);
    expect(res.status).toBe(200);
    const sent = up.bodies[0];
    expect(sent.model).toBe("claude-haiku-5-5");
    expect(sent.thinking).toEqual({ type: "disabled" });
    expect(sent.output_config).toEqual({ format: { type: "json_schema", schema: { type: "object" } } });
    for (const k of ["temperature", "top_p", "top_k"]) expect(sent).not.toHaveProperty(k);
    expect(sent.messages.at(-1).role).toBe("user");
    expect(up.headers[0].get("authorization")).toBe("Bearer sk-ant-test-key");
  });

  it("answers with the text, token counts and the allowance left", async () => {
    fakeAnthropic(() => message("done", 700, 20));
    const res = await run(newAccount());
    const body = await res.json<any>();
    expect(body.text).toBe("done");
    expect(body.usage).toEqual({ input_tokens: 700, output_tokens: 20 });
    expect(body.allowance.remaining_microusd).toBe(FREE_MICRO - costMicro(700, 20));
    expect(body.allowance.resets_at).toBe(Date.UTC(2026, 11, 1) / 1000);
  });

  it("maps a refusal to 422 and still counts the tokens", async () => {
    fakeAnthropic(() => message("", 50, 0, { stop_reason: "refusal", content: [], stop_details: { type: "refusal", category: "cyber", explanation: null } }));
    const a = newAccount();
    const res = await run(a);
    expect(res.status).toBe(422);
    expect(await res.json<any>()).toEqual({ error: { code: "refused", message: "cyber" } });
    expect((await stub(a).export())["2026-11"].input).toBe(50);
  });

  it("maps upstream failures and releases the reservation", async () => {
    const a = newAccount();
    const cases = [
      [500, "api_error", 502],
      [401, "authentication_error", 502],
      [429, "rate_limit_error", 429],
      [400, "invalid_request_error", 400],
    ] as const;
    for (const [status, type, want] of cases) {
      fakeAnthropic(() => Response.json({ type: "error", error: { type, message: "SECRET-ECHO" } }, { status }));
      const res = await run(a);
      expect(res.status).toBe(want);
      expect(JSON.stringify(await res.json())).not.toContain("SECRET-ECHO");
      vi.restoreAllMocks();
    }
    expect(await stub(a).export()).toEqual({});
    expect(await heldReservations(stub(a))).toEqual([]);
  });
});

describe("the free allowance", () => {
  it("stops a free account once it is used up and starts again next month", async () => {
    fakeAnthropic(() => message("x", 3_000_000, 0));
    const a = newAccount();
    expect((await run(a)).status).toBe(200);
    const res = await run(a);
    expect(res.status).toBe(402);
    expect((await res.json<any>()).error.code).toBe("allowance_used");
    expect((await run(a, {}, call(), Date.UTC(2026, 11, 2))).status).toBe(200);
  });

  it("is lifted by an active plan, which reports no cap", async () => {
    fakeAnthropic(() => message("x", 3_000_000, 0));
    const a = newAccount();
    await run(a);
    expect((await run(a)).status).toBe(402);
    const res = await run(a, { entitlements: { alazy: NOW + 86_400_000 } });
    expect(res.status).toBe(200);
    expect((await res.json<any>()).allowance).toEqual({ remaining_microusd: null, resets_at: null });
  });

  it("falls back to the free allowance when the plan has ended", async () => {
    fakeAnthropic(() => message("x", 3_000_000, 0));
    const a = newAccount();
    await run(a);
    const res = await run(a, { entitlements: { alazy: NOW - 1000 } });
    expect(res.status).toBe(402);
    expect((await res.json<any>()).error.code).toBe("allowance_used");
  });

  it("lets in parallel requests only while spent plus reserved money is under the cap", async () => {
    const m = stub(newAccount());
    const results = await Promise.all(Array.from({ length: 10 }, (_, i) => m.reserve(`r${i}`, NOW, 100_000, FREE_MICRO)));
    // The fifth would start at 400k with the cap at 360k.
    expect(results.filter((r) => r.ok)).toHaveLength(4);
  });

  it("settles a reservation with the real cost", async () => {
    const m = stub(newAccount());
    await m.reserve("a", NOW, 50_000, FREE_MICRO);
    await m.settle("a", "sort", 1000, 100);
    expect(await m.spent(NOW)).toBe(costMicro(1000, 100));
    expect(await heldReservations(m)).toEqual([]);
  });

  it("drops a reservation that never settled after five minutes", async () => {
    const m = stub(newAccount());
    await m.reserve("lost", NOW, FREE_MICRO, FREE_MICRO);
    expect((await m.reserve("b", NOW, 1, FREE_MICRO)).ok).toBe(false);
    // It is charged at its reserved cost, so the lost request still counts against the month.
    expect((await m.reserve("c", NOW + 6 * 60_000, 1, FREE_MICRO)).ok).toBe(false);
    expect(await m.spent(NOW)).toBe(FREE_MICRO);
    expect((await m.reserve("d", Date.UTC(2026, 11, 2), 1, FREE_MICRO)).ok).toBe(true);
  });
});

describe("requests that may be billed without an answer", () => {
  const timeout = () => vi.spyOn(globalThis, "fetch").mockRejectedValue(new TypeError("network"));

  it("charges the reserved cost when the connection fails and does not retry", async () => {
    const a = newAccount();
    timeout();
    const res = await run(a);
    expect(res.status).toBe(502);
    expect(globalThis.fetch).toHaveBeenCalledTimes(1);
    const month = (await stub(a).export())["2026-11"];
    expect(month.micro).toBe(costMicro(8 + 64 + new TextEncoder().encode("Sort the mail.hello").length, 200));
    expect(await heldReservations(stub(a))).toEqual([]);
  });

  it("finishes the metering after the device hangs up", async () => {
    const a = newAccount();
    fakeAnthropic(() => message("done", 700, 20));
    const pending: Promise<unknown>[] = [];
    const res = await complete(call(), withAccount(fakeAccount(a)), { waitUntil: (p) => void pending.push(p) }, NOW);
    expect(pending).toHaveLength(1);
    await Promise.all(pending);
    expect(res.status).toBe(200);
    expect((await stub(a).export())["2026-11"].input).toBe(700);
  });

  it("does not charge a settle for a reservation that was erased", async () => {
    const m = stub(newAccount());
    await m.reserve("x", NOW, 5000, FREE_MICRO);
    await m.erase();
    await m.settle("x", "sort", 1000, 100);
    expect(await m.export()).toEqual({});
  });

  it("returns a cut off answer to a schema request as 422 cut_off and counts the tokens", async () => {
    fakeAnthropic(() => message('{"a":', 50, 200, { stop_reason: "max_tokens" }));
    const a = newAccount();
    const res = await run(a, {}, call({ schema: { type: "object" } }));
    expect(res.status).toBe(422);
    expect((await res.json<any>()).error.code).toBe("cut_off");
    expect((await stub(a).export())["2026-11"].output).toBe(200);
  });

  it("reads a chunked body only up to the limit", async () => {
    const up = fakeAnthropic(() => message("x", 1, 1));
    const big = new ReadableStream({
      pull(c) {
        c.enqueue(new Uint8Array(100 * 1024));
      },
    });
    const req = new Request("https://alazy.ai/api/ai/complete", { method: "POST", headers: { Authorization: "Bearer x" }, body: big, duplex: "half" } as RequestInit);
    expect((await run(newAccount(), {}, req)).status).toBe(413);
    expect(up.bodies).toHaveLength(0);
  });
});

describe("prices", () => {
  it("steps up for prompts over 100K tokens", () => {
    expect(costMicro(100_000, 0)).toBe(10_000);
    expect(costMicro(100_001, 0)).toBe(50_001);
    expect(costMicro(1000, 1000)).toBe(600);
    expect(costMicro(150_000, 1000)).toBe(77_500);
  });

  it("charges the long-prompt rate on a long prompt's real input", async () => {
    fakeAnthropic(() => message("x", 150_000, 0));
    const res = await run(newAccount());
    expect((await res.json<any>()).allowance.remaining_microusd).toBe(FREE_MICRO - 75_000);
  });
});

describe("limits", () => {
  it("refuses a bad request without calling Anthropic", async () => {
    const up = fakeAnthropic(() => message("x", 1, 1));
    const a = newAccount();
    const bad = [{ messages: [] }, { max_output_tokens: 0 }, { max_output_tokens: 1e6 }, { task: "Bad Task" }, { messages: [{ role: "assistant", text: "prefill" }] }];
    for (const body of bad) expect((await run(a, {}, call(body))).status).toBe(400);
    expect(up.bodies).toHaveLength(0);
  });

  it("refuses a request over 256 KB", async () => {
    const up = fakeAnthropic(() => message("x", 1, 1));
    const res = await run(newAccount(), {}, call({ system: "a".repeat(300 * 1024) }));
    expect(res.status).toBe(413);
    expect(up.bodies).toHaveLength(0);
  });

  it("limits an account to 20 requests a minute", async () => {
    fakeAnthropic(() => message("x", 1, 1));
    const a = newAccount();
    for (let i = 0; i < 20; i++) expect((await run(a)).status).toBe(200);
    const res = await run(a);
    expect(res.status).toBe(429);
    expect(res.headers.get("Retry-After")).toBe("60");
    expect((await run(a, {}, call(), NOW + 61_000)).status).toBe(200);
  });

  it("only knows the one path and method", async () => {
    const e = withAccount(fakeAccount("a"));
    expect((await worker.fetch(new Request("https://alazy.ai/api/other", { method: "POST" }), e, ctx as ExecutionContext)).status).toBe(404);
    expect((await worker.fetch(new Request("https://alazy.ai/api/ai/complete"), e, ctx as ExecutionContext)).status).toBe(405);
  });
});

describe("what is kept", () => {
  it("keeps token counts and nothing of the text, the key or the header", async () => {
    const logs = [vi.spyOn(console, "log"), vi.spyOn(console, "error"), vi.spyOn(console, "warn"), vi.spyOn(console, "info")];
    const a = newAccount();
    const secret = { system: "SYS-SENTINEL", messages: [{ role: "user", text: "MAIL-SENTINEL" }] };
    fakeAnthropic(() => message("ANSWER-SENTINEL", 40, 5));
    await run(a, {}, call(secret, "Bearer AUTH-SENTINEL"));
    fakeAnthropic(() => Response.json({ type: "error", error: { type: "api_error", message: "MAIL-SENTINEL" } }, { status: 500 }));
    await run(a, {}, call(secret, "Bearer AUTH-SENTINEL"));

    const stored = await runInDurableObject(stub(a), (_, ctx) => JSON.stringify([...ctx.storage.kv.list()]));
    const logged = JSON.stringify(logs.map((l) => l.mock.calls));
    for (const s of ["SYS-SENTINEL", "MAIL-SENTINEL", "ANSWER-SENTINEL", "AUTH-SENTINEL", "sk-ant-test-key"]) {
      expect(stored).not.toContain(s);
      expect(logged).not.toContain(s);
    }
    const month = (await stub(a).export())["2026-11"];
    expect(month).toEqual({ input: 40, output: 5, micro: costMicro(40, 5), requests: 1, tasks: { sort: { input: 40, output: 5, requests: 1 } } });
  });
});

describe("export and erase for the account service", () => {
  it("exports the counts and erases them", async () => {
    fakeAnthropic(() => message("x", 40, 5));
    const a = newAccount();
    await run(a);
    const data = (exports as any).AppData;
    const out = await data.export(a);
    expect(out.app).toBe("alazy");
    expect(out.months["2026-11"].input).toBe(40);
    await data.erase(a);
    expect((await data.export(a)).months).toEqual({});
    expect(await stub(a).spent(NOW)).toBe(0);
  });

  it("erases twice and for an account it never knew without throwing", async () => {
    const data = (exports as any).AppData;
    const a = newAccount();
    await data.erase(a);
    await data.erase(a);
    expect(await data.export(a)).toEqual({ app: "alazy", months: {} });
  });

  it("treats an id that cannot be an account as holding nothing", async () => {
    const data = new AppData({} as ExecutionContext, env);
    await expect(data.erase("")).resolves.toBeUndefined();
    await expect(data.erase(null as any)).resolves.toBeUndefined();
    expect(await data.export("x".repeat(65))).toEqual({ app: "alazy", months: {} });
  });
});
