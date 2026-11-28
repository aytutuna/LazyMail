import { DurableObject } from "cloudflare:workers";
import { costMicro } from "./prices";
import { monthKey } from "./month";

// One per account. Keeps token counts and money per month, and nothing about what was asked.
export interface Month {
  input: number;
  output: number;
  micro: number;
  requests: number;
  tasks: Record<string, { input: number; output: number; requests: number }>;
}

interface Reservation {
  micro: number;
  at: number;
  month: string;
}

export type Reserved = { ok: true; spent: number } | { ok: false; why: "rate" | "allowance" };

const RATE_MAX = 20;
const RATE_WINDOW = 60_000;
// A request that never settled (the Worker died) stops holding allowance after this.
const RESERVATION_MS = 5 * 60_000;
const MAX_TASKS = 32;

const empty = (): Month => ({ input: 0, output: 0, micro: 0, requests: 0, tasks: {} });

export class Meter extends DurableObject<Env> {
  private recent: number[] = [];

  // Takes a request's worst-case cost before it is sent. A free account is let in while its spent
  // plus reserved money is under the cap, so parallel requests overshoot by at most the last one.
  reserve(id: string, now: number, micro: number, cap: number | null): Reserved {
    this.recent = this.recent.filter((t) => now - t < RATE_WINDOW);
    if (this.recent.length >= RATE_MAX) return { ok: false, why: "rate" };

    const month = monthKey(now);
    let held = 0;
    for (const [key, r] of this.ctx.storage.kv.list<Reservation>({ prefix: "r:" })) {
      if (now - r.at > RESERVATION_MS) {
        // A request that never settled was probably still billed, so it counts at its reserved cost.
        const m = this.month(r.month);
        m.micro += r.micro;
        this.ctx.storage.kv.put(`m:${r.month}`, m);
        this.ctx.storage.kv.delete(key);
      } else if (r.month === month) held += r.micro;
    }
    const spent = this.month(month).micro;
    if (cap !== null && spent + held >= cap) return { ok: false, why: "allowance" };

    this.recent.push(now);
    this.ctx.storage.kv.put<Reservation>(`r:${id}`, { micro, at: now, month });
    return { ok: true, spent };
  }

  // Replaces the reservation with what Anthropic reported. Returns the month's money spent. A
  // reservation that is gone (erased, or already charged when it expired) is not charged again.
  settle(id: string, task: string, input: number, output: number): number {
    return this.charge(id, task, input, output, costMicro(input, output));
  }

  // For a request that may have been billed with no answer coming back (a timeout, a dropped
  // connection): charges the reserved worst case.
  settleLost(id: string, task: string): number {
    const r = this.ctx.storage.kv.get<Reservation>(`r:${id}`);
    return this.charge(id, task, 0, 0, r?.micro ?? 0);
  }

  private charge(id: string, task: string, input: number, output: number, micro: number): number {
    const r = this.ctx.storage.kv.get<Reservation>(`r:${id}`);
    if (!r) return this.month(monthKey(Date.now())).micro;
    this.ctx.storage.kv.delete(`r:${id}`);
    const key = r.month;
    const m = this.month(key);
    m.input += input;
    m.output += output;
    m.micro += micro;
    m.requests += 1;
    const known = Object.hasOwn(m.tasks, task) || Object.keys(m.tasks).length < MAX_TASKS;
    const name = known ? task : "other";
    if (!Object.hasOwn(m.tasks, name)) m.tasks[name] = { input: 0, output: 0, requests: 0 };
    const t = m.tasks[name];
    t.input += input;
    t.output += output;
    t.requests += 1;
    this.ctx.storage.kv.put(`m:${key}`, m);
    return m.micro;
  }

  // For a request Anthropic refused with an HTTP error, so nothing was generated.
  release(id: string): void {
    this.ctx.storage.kv.delete(`r:${id}`);
  }

  spent(now: number): number {
    return this.month(monthKey(now)).micro;
  }

  export(): Record<string, Month> {
    const out: Record<string, Month> = {};
    for (const [key, m] of this.ctx.storage.kv.list<Month>({ prefix: "m:" })) out[key.slice(2)] = m;
    return out;
  }

  async erase(): Promise<void> {
    this.recent = [];
    await this.ctx.storage.deleteAll();
  }

  private month(key: string): Month {
    return this.ctx.storage.kv.get<Month>(`m:${key}`) ?? empty();
  }
}
