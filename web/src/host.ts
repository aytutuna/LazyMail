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
  | { type: "set-content"; format: Format; html: string; text: string; quote?: QuoteMessage; signature: string; pasteAsText: boolean; flowed: boolean }
  | { type: "get-content"; id: string }
  | { type: "insert-html"; html: string }
  | { type: "paste-as-text"; on: boolean }
  | { type: "focus" };

// What a page tells the host.
export type ToHost =
  | { type: "content"; id: string; format: Format; html: string; text: string; typed: string }
  | { type: "paste-html"; html: string }
  | { type: "paste-image" }
  | { type: "drop-files" }
  | { type: "shortcut"; name: "send" | "save" }
  | { type: "changed" };

export const MAX_TEXT = 16 * 1024 * 1024;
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

function parseSetContent(o: Obj): Parsed<ToPage> {
  const f = format(o.format ?? "rich");
  const html = str(o.html ?? "");
  const text = str(o.text ?? "");
  const signature = str(o.signature ?? "");
  const q = o.quote == null ? undefined : quote(o.quote);
  const pasteAsText = o.pasteAsText ?? false;
  const flowed = o.flowed ?? false;
  if (html === null) return refuse(o.html);
  if (text === null) return refuse(o.text);
  if (signature === null) return refuse(o.signature);
  if (f === null || q === null || typeof pasteAsText !== "boolean" || typeof flowed !== "boolean") return invalid;
  return { ok: true, msg: { type: "set-content", format: f, html, text, quote: q, signature, pasteAsText, flowed } };
}

export function parseToPage(data: unknown): Parsed<ToPage> {
  const o = asObject(data);
  if (!o) return invalid;
  switch (o.type) {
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
    case "paste-as-text":
      return typeof o.on === "boolean" ? { ok: true, msg: { type: "paste-as-text", on: o.on } } : invalid;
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
    case "content": {
      const id = str(o.id, MAX_ID);
      const f = format(o.format);
      const html = str(o.html);
      const text = str(o.text);
      const typed = str(o.typed ?? "");
      if (id === null || f === null || html === null || text === null || typed === null) return invalid;
      return { ok: true, msg: { type: "content", id, format: f, html, text, typed } };
    }
    case "paste-html": {
      const html = str(o.html);
      return html === null ? refuse(o.html) : { ok: true, msg: { type: "paste-html", html } };
    }
    case "paste-image":
      return { ok: true, msg: { type: "paste-image" } };
    case "drop-files":
      return { ok: true, msg: { type: "drop-files" } };
    case "shortcut":
      return o.name === "send" || o.name === "save" ? { ok: true, msg: { type: "shortcut", name: o.name } } : invalid;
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
  postMessageWithAdditionalObjects(message: unknown, objects: ArrayLike<unknown>): void;
  addEventListener(type: "message", listener: (e: { data: unknown }) => void): void;
};

function webview(): WebView | undefined {
  return (window as unknown as { chrome?: { webview?: WebView } }).chrome?.webview;
}

export function send(msg: ToHost): void {
  webview()?.postMessage(msg);
}

// Dropped files cannot be read here, so the host gets the files themselves and takes their paths.
export function sendFiles(msg: ToHost, files: FileList): void {
  webview()?.postMessageWithAdditionalObjects(msg, files);
}

// Messages that are unknown or fail validation are dropped.
export function listen(handler: (msg: ToPage) => void): void {
  webview()?.addEventListener("message", (e) => {
    const parsed = parseToPage(e.data);
    if (parsed.ok) handler(parsed.msg);
  });
}
