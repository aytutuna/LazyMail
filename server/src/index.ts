import { WorkerEntrypoint } from "cloudflare:workers";
import { APP, type AccountPort } from "./account";
import { forward } from "./forward";
import { Meter } from "./meter";
import { nextMonthSeconds } from "./month";
import { FREE_MICRO, costMicro } from "./prices";
import { estimateInput, parse, readBody, type Complete } from "./request";

export { Meter };

const headers = {
  "Content-Type": "application/json",
  "Cache-Control": "no-store",
  "Content-Security-Policy": "default-src 'none'; frame-ancestors 'none'",
  "Referrer-Policy": "no-referrer",
  "X-Content-Type-Options": "nosniff",
  "Strict-Transport-Security": "max-age=31536000",
};

function fail(status: number, code: string, message: string, extra: Record<string, string> = {}): Response {
  return new Response(JSON.stringify({ error: { code, message } }), { status, headers: { ...headers, ...extra } });
}

const meter = (env: Env, account: string) => (env.METER as DurableObjectNamespace<Meter>).get(env.METER.idFromName(account));

export async function complete(request: Request, env: Env, ctx: Pick<ExecutionContext, "waitUntil">, now = Date.now()): Promise<Response> {
  const accounts = env.ACCOUNT as unknown as AccountPort;
  let paid: boolean;
  let account: string;
  try {
    const checked = await accounts.session(request.headers.get("Authorization"));
    if (!checked || checked.app !== APP) return fail(401, "signed_out", "sign in to your Alazy account");
    if (!(await accounts.alive(checked.account, checked.session))) return fail(401, "signed_out", "sign in to your Alazy account");
    // The account service leaves out a plan that has ended, so that case reads as the free allowance.
    paid = ((await accounts.entitlements(checked.account)).alazy ?? 0) > now;
    account = checked.account;
  } catch {
    return fail(503, "engine_down", "the account service is not reachable");
  }

  const raw = await readBody(request);
  if (raw === null) return fail(413, "too_large", "the request is too large");
  const parsed = parse(raw);
  if (typeof parsed === "string") return fail(400, "bad_request", parsed);

  const stub = meter(env, account);
  const id = crypto.randomUUID();
  const cap = paid ? null : FREE_MICRO;
  const taken = await stub.reserve(id, now, costMicro(estimateInput(parsed), parsed.maxOutput), cap);
  if (!taken.ok) {
    if (taken.why === "rate") return fail(429, "rate_limited", "too many requests, try again in a minute", { "Retry-After": "60" });
    // TODO: a paid plan has no fair-use limit yet.
    return fail(402, "allowance_used", "the free allowance for this month is used up");
  }

  // Runs to the end even if the device hangs up, so what Anthropic billed is always metered.
  const work = finish(env, stub, id, parsed, paid, taken.spent, now);
  ctx.waitUntil(work);
  return work;
}

async function finish(env: Env, stub: ReturnType<typeof meter>, id: string, parsed: Complete, paid: boolean, before: number, now: number): Promise<Response> {
  const answer = await forward(env.ANTHROPIC_API_KEY, parsed);
  if (answer.kind === "answer" || answer.kind === "refused" || answer.kind === "cut_off") {
    let spent = before;
    try {
      spent = await stub.settle(id, parsed.task, answer.input, answer.output);
    } catch {
      // The reservation stays and counts at its reserved cost when it expires.
      console.error("settle failed");
    }
    if (answer.kind === "refused") return fail(422, "refused", answer.category);
    if (answer.kind === "cut_off") return fail(422, "cut_off", "the answer was cut off at the output limit");
    return new Response(
      JSON.stringify({
        text: answer.text,
        usage: { input_tokens: answer.input, output_tokens: answer.output },
        allowance: paid
          ? { remaining_microusd: null, resets_at: null }
          : { remaining_microusd: Math.max(0, FREE_MICRO - spent), resets_at: nextMonthSeconds(now) },
      }),
      { headers },
    );
  }
  if (answer.kind === "lost") {
    try {
      await stub.settleLost(id, parsed.task);
    } catch {
      console.error("settle failed");
    }
    console.error("upstream gave no answer");
    return fail(502, "engine_down", "the engine is not available");
  }
  try {
    await stub.release(id);
  } catch {
    console.error("release failed");
  }
  if (answer.kind === "bad_request") return fail(400, "bad_request", "the request was not accepted");
  if (answer.kind === "rate_limited") return fail(429, "rate_limited", "too many requests, try again in a minute", { "Retry-After": "60" });
  // Status only: the body of an upstream error may echo the request.
  console.error(`upstream status ${answer.status}`);
  return fail(502, "engine_down", "the engine is not available");
}

export default {
  async fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    const path = new URL(request.url).pathname;
    if (path !== "/api/ai/complete") return fail(404, "not_found", "not found");
    if (request.method !== "POST") return fail(405, "method_not_allowed", "use POST", { Allow: "POST" });
    return complete(request, env, ctx);
  },
};

// Bound by the account service as APPDATA_ALAZY: what this Worker keeps about an account, and its erasure.
// erase is retried after a failed delete and a throw blocks the delete for good, so it never throws:
// an id that cannot be an account has nothing here.
// TODO: the account service erases app data before it signs the account out, so a request from another
// device in that window can write a usage row after this runs.
export class AppData extends WorkerEntrypoint<Env> {
  async export(account: string) {
    return { app: APP, months: valid(account) ? await meter(this.env, account).export() : {} };
  }

  async erase(account: string) {
    if (valid(account)) await meter(this.env, account).erase();
  }
}

const valid = (account: unknown): account is string => typeof account === "string" && account.length > 0 && account.length <= 64;
