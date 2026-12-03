import { type Attr, decodeEntities, escapeHtml, serialiseTag, tokenize } from "./markup.ts";
import { htmlToText } from "./text.ts";

export type QuoteKind = "reply" | "reply-all" | "forward";

export type QuoteSource = {
  from: string;
  to: string[];
  cc: string[];
  date: string;
  subject: string;
  html: string;
};

export type QuoteLabels = {
  wrote: (date: string, from: string) => string;
  forwarded: string;
  from: string;
  date: string;
  subject: string;
  to: string;
  cc: string;
};

export const englishLabels: QuoteLabels = {
  wrote: (date, from) => `On ${date}, ${from} wrote:`,
  forwarded: "Forwarded message",
  from: "From",
  date: "Date",
  subject: "Subject",
  to: "To",
  cc: "Cc",
};

const DROP_WITH_CONTENT = new Set(["script", "style", "textarea", "title", "xmp", "noscript", "noembed", "noframes", "plaintext"]);
// Foreign content and templates nest, so they are dropped by depth.
const DROP_NESTED = new Set(["template", "svg", "math"]);
const DROP_TAG = new Set([
  "html", "head", "body", "link", "meta", "base", "iframe", "frame", "frameset", "object", "embed",
  "applet", "form", "input", "button", "select",
]);
const URL_ATTRS = new Set(["href", "src", "xlink:href", "action", "background", "poster", "data"]);
const LINK_ATTRS = new Set(["href", "xlink:href", "action"]);
const DROP_ATTRS = new Set(["srcdoc", "formaction", "srcset", "ping", "name", "id", "form"]);
const SAFE_URL = /^(https?:|mailto:|cid:|#|data:image\/)/i;
const SAFE_LINK = /^(https?:|mailto:|#)/i;
const URL_ENTITIES: Record<string, string> = { tab: "\t", newline: "\n", colon: ":" };

// Mail HTML that is about to go into the editor. The core cleans it first;
// this keeps the editor safe on its own: no style blocks (the editor allows
// inline styles, so an email's rules could restyle the compose UI), no
// scripts, no event handlers, no script addresses. Style attributes stay.
export function stripActive(html: string): string {
  let out = "";
  let nested = 0;
  for (const tok of tokenize(html)) {
    if (tok.kind === "tag" && DROP_NESTED.has(tok.name)) {
      if (tok.selfClosing && !tok.closing) continue;
      nested = Math.max(0, nested + (tok.closing ? -1 : 1));
      continue;
    }
    if (nested > 0) continue;
    if (tok.kind === "text") {
      out += tok.text;
    } else if (tok.kind === "tag") {
      if (DROP_WITH_CONTENT.has(tok.name) || DROP_TAG.has(tok.name)) continue;
      out += serialiseTag(tok.name, tok.closing, tok.closing ? [] : tok.attrs.filter(keepAttr));
    }
  }
  return out;
}

function keepAttr(a: Attr): boolean {
  if (a.name.startsWith("on") || DROP_ATTRS.has(a.name)) return false;
  if (a.value !== null && URL_ATTRS.has(a.name)) return (LINK_ATTRS.has(a.name) ? SAFE_LINK : SAFE_URL).test(flatUrl(a.value));
  return true;
}

// Reads an address the way a browser does before it looks at the scheme:
// character references resolve with or without the semicolon, and tabs,
// newlines and control characters inside it are ignored.
function flatUrl(value: string): string {
  const decoded = value
    .replace(/&#(x[0-9a-f]+|\d+);?/gi, (_, n: string) => {
      const code = n[0].toLowerCase() === "x" ? parseInt(n.slice(1), 16) : parseInt(n, 10);
      return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "";
    })
    .replace(/&(tab|newline|colon);?/gi, (_, name: string) => URL_ENTITIES[name.toLowerCase()]);
  return decodeEntities(decoded).replace(/[\u0000- ]/g, "");
}

function header(src: QuoteSource, l: QuoteLabels): [string, string][] {
  const rows: [string, string][] = [
    [l.from, src.from],
    [l.date, src.date],
    [l.subject, src.subject],
    [l.to, src.to.join(", ")],
  ];
  if (src.cc.length > 0) rows.push([l.cc, src.cc.join(", ")]);
  return rows;
}

// Quoted mail sits in its own box that clips everything drawn inside it, as a mail
// client's message view does: marks, transforms, negative margins, fixed or sticky
// positions, outlines and shadows cannot paint over the person's text or the app.
// Wide content scrolls inside the box.
export const QUOTE_BOX_STYLE = "contain:paint;overflow:auto;isolation:isolate;position:relative";

// The attribution or forward header, which stays outside the box, and the quoted
// mail for the inside of it. The box itself is an element the body is parsed
// into, so stray closing tags in the mail cannot end it early.
export type QuoteParts = { head: string; body: string };

export function buildQuote(kind: QuoteKind, src: QuoteSource, l: QuoteLabels = englishLabels): QuoteParts {
  const body = stripActive(src.html);
  if (kind === "forward") {
    const rows = header(src, l)
      .map(([k, v]) => `${escapeHtml(k)}: ${escapeHtml(v)}`)
      .join("<br>");
    return { head: `<div>---------- ${escapeHtml(l.forwarded)} ----------<br>${rows}</div><br>`, body };
  }
  const attribution = escapeHtml(l.wrote(src.date, src.from));
  return {
    head: `<p>${attribution}</p>`,
    body: `<blockquote style="margin:0 0 0 0.5em;padding-left:1em;border-left:2px solid #c7c7cc">${body}</blockquote>`,
  };
}

// An empty line to type in before the quote and another after it, so the
// caret can leave the box at its end.
export function appendQuote(body: HTMLElement, quote: QuoteParts): void {
  const head = document.createElement("div");
  head.innerHTML = quote.head;
  const box = document.createElement("div");
  box.setAttribute("style", QUOTE_BOX_STYLE);
  box.dataset.quoteBox = "";
  box.innerHTML = quote.body;
  const line = () => {
    const p = document.createElement("p");
    p.append(document.createElement("br"));
    return p;
  };
  body.append(line(), ...head.childNodes, box, line());
}

// The box only contains the quote while editing; it must not go out.
export function unwrapQuoteBoxes(root: HTMLElement): void {
  for (const box of root.querySelectorAll("div[data-quote-box]")) box.replaceWith(...box.childNodes);
}

export function buildQuotePlain(kind: QuoteKind, src: QuoteSource, l: QuoteLabels = englishLabels): string {
  const text = htmlToText(src.html);
  if (kind === "forward") {
    const rows = header(src, l).map(([k, v]) => `${k}: ${v}`);
    return `\n\n---------- ${l.forwarded} ----------\n${rows.join("\n")}\n\n${text}`;
  }
  const quoted = text
    .split("\n")
    .map((line) => (line === "" ? ">" : line.startsWith(">") ? ">" + line : "> " + line))
    .join("\n");
  return `\n\n${l.wrote(src.date, src.from)}\n${quoted}`;
}

