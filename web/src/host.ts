export type Link = { href: string; text: string };
export type Format = "rich" | "plain";

export type QuoteMessage = {
  kind: "reply" | "reply-all" | "forward";
  from: string;
  to: string[];
  cc: string[];
  date: string;
  subject: string;
  html: string;
};

// What the host tells a page.
export type ToPage =
  | { type: "show"; id: string; html?: string; text?: string; links: Link[]; blocked: number; allowed: string[]; dark: boolean }
  | { type: "set-content"; format: Format; html: string; text: string; quote?: QuoteMessage; signature: string; pasteAsText: boolean }
  | { type: "get-content"; id: string }
  | { type: "insert-html"; html: string }
  | { type: "focus" };

// What a page tells the host.
export type ToHost =
  | { type: "loaded"; id: string }
  | { type: "allow-images"; id: string }
  | { type: "content"; id: string; format: Format; html: string; text: string }
  | { type: "paste-html"; html: string }
  | { type: "changed" };

export const MAX_TEXT = 16 * 1024 * 1024;
const MAX_LINKS = 2000;
const MAX_ALLOWED = 64;
const MAX_ID = 64;

export type Parsed<T> = { ok: true; msg: T } | { ok: false; reason: "unknown" | "invalid" | "too-large" };

type Obj = Record<string, unknown>;

const invalid: Parsed<never> = { ok: false, reason: "invalid" };

function str(v: unknown, max = MAX_TEXT): string | null {
  return typeof v === "string" && v.length <= max ? v : null;
}

// A field that failed: too large when it was a string over the limit.
function refuse(v: unknown): Parsed<never> {
  return typeof v === "string" && v.length > MAX_TEXT ? { ok: false, reason: "too-large" } : invalid;
}

function strList(v: unknown, maxItems: number, maxLen: number): string[] | null {
  if (!Array.isArray(v) || v.length > maxItems) return null;
  const out: string[] = [];
  for (const item of v) {
    const s = str(item, maxLen);
    if (s === null) return null;
    out.push(s);
  }
  return out;
}

function links(v: unknown): Link[] | null {
  if (!Array.isArray(v) || v.length > MAX_LINKS) return null;
  const out: Link[] = [];
  for (const item of v) {
    if (typeof item !== "object" || item === null) return null;
    const href = str((item as Obj).href, 8192);
    const text = str((item as Obj).text, 8192);
    if (href === null || text === null) return null;
    out.push({ href, text });
  }
  return out;
}

function format(v: unknown): Format | null {
  return v === "rich" || v === "plain" ? v : null;
}

function quote(v: unknown): QuoteMessage | null {
  if (typeof v !== "object" || v === null) return null;
  const o = v as Obj;
  const kind = o.kind;
  if (kind !== "reply" && kind !== "reply-all" && kind !== "forward") return null;
  const from = str(o.from, 1024);
  const date = str(o.date, 256);
  const subject = str(o.subject, 4096);
  const to = strList(o.to, 1000, 1024);
  const cc = strList(o.cc, 1000, 1024);
  const html = str(o.html);
  if (from === null || date === null || subject === null || to === null || cc === null || html === null) return null;
  return { kind, from, to, cc, date, subject, html };
}

function parseShow(o: Obj): Parsed<ToPage> {
  const id = str(o.id, MAX_ID);
  const html = o.html === undefined ? undefined : str(o.html);
  const text = o.text === undefined ? undefined : str(o.text);
  const l = links(o.links ?? []);
  const allowed = strList(o.allowed ?? [], MAX_ALLOWED, 300);
  const blocked = o.blocked ?? 0;
  const dark = o.dark ?? false;
  if (html === null) return refuse(o.html);
  if (text === null) return refuse(o.text);
  if (id === null || l === null || allowed === null) return invalid;
  if ((html === undefined) === (text === undefined)) return invalid;
  if (typeof blocked !== "number" || !Number.isInteger(blocked) || blocked < 0) return invalid;
  if (typeof dark !== "boolean") return invalid;
  return { ok: true, msg: { type: "show", id, html, text, links: l, blocked, allowed, dark } };
}

function parseSetContent(o: Obj): Parsed<ToPage> {
  const f = format(o.format ?? "rich");
  const html = str(o.html ?? "");
  const text = str(o.text ?? "");
  const signature = str(o.signature ?? "");
  const q = o.quote === undefined ? undefined : quote(o.quote);
  const pasteAsText = o.pasteAsText ?? false;
  if (html === null) return refuse(o.html);
  if (text === null) return refuse(o.text);
  if (signature === null) return refuse(o.signature);
  if (f === null || q === null || typeof pasteAsText !== "boolean") return invalid;
  return { ok: true, msg: { type: "set-content", format: f, html, text, quote: q, signature, pasteAsText } };
}

export function parseToPage(data: unknown): Parsed<ToPage> {
  const o = asObject(data);
  if (!o) return invalid;
  switch (o.type) {
    case "show":
      return parseShow(o);
    case "set-content":
      return parseSetContent(o);
    case "get-content": {
      const id = str(o.id, MAX_ID);
      return id === null ? invalid : { ok: true, msg: { type: "get-content", id } };
    }
    case "insert-html": {
      const html = str(o.html);
      return html === null ? refuse(o.html) : { ok: true, msg: { type: "insert-html", html } };
    }
    case "focus":
      return { ok: true, msg: { type: "focus" } };
    default:
      return { ok: false, reason: "unknown" };
  }
}

// The same rules for the other direction, used by the tests and by a host
// written in TypeScript; native hosts check these messages on their side.
export function parseToHost(data: unknown): Parsed<ToHost> {
  const o = asObject(data);
  if (!o) return invalid;
  switch (o.type) {
    case "loaded":
    case "allow-images": {
      const id = str(o.id, MAX_ID);
      return id === null ? invalid : { ok: true, msg: { type: o.type, id } };
    }
    case "content": {
      const id = str(o.id, MAX_ID);
      const f = format(o.format);
      const html = str(o.html);
      const text = str(o.text);
      if (id === null || f === null || html === null || text === null) return invalid;
      return { ok: true, msg: { type: "content", id, format: f, html, text } };
    }
    case "paste-html": {
      const html = str(o.html);
      return html === null ? refuse(o.html) : { ok: true, msg: { type: "paste-html", html } };
    }
    case "changed":
      return { ok: true, msg: { type: "changed" } };
    default:
      return { ok: false, reason: "unknown" };
  }
}

function asObject(data: unknown): Obj | null {
  let v = data;
  if (typeof v === "string") {
    if (v.length > MAX_TEXT + 1024) return null;
    try {
      v = JSON.parse(v);
    } catch {
      return null;
    }
  }
  return typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Obj) : null;
}

type WebView = {
  postMessage(message: unknown): void;
  addEventListener(type: "message", listener: (e: { data: unknown }) => void): void;
};

function webview(): WebView | undefined {
  return (window as unknown as { chrome?: { webview?: WebView } }).chrome?.webview;
}

export function send(msg: ToHost): void {
  webview()?.postMessage(msg);
}

// Messages that are unknown or fail validation are dropped.
export function listen(handler: (msg: ToPage) => void): void {
  webview()?.addEventListener("message", (e) => {
    const parsed = parseToPage(e.data);
    if (parsed.ok) handler(parsed.msg);
  });
}
