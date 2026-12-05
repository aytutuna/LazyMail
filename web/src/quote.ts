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
// mail for the inside of it. The box, and for a reply the indented blockquote
// inside it, are elements the body is parsed into, so stray closing tags in the
// mail cannot end them early.
export type QuoteParts = { head: string; body: string; indent: boolean };

const REPLY_INDENT_STYLE = "margin:0 0 0 0.5em;padding-left:1em;border-left:2px solid #c7c7cc";

export function buildQuote(kind: QuoteKind, src: QuoteSource, l: QuoteLabels = englishLabels): QuoteParts {
  const body = stripActive(src.html);
  if (kind === "forward") {
    const rows = header(src, l)
      .map(([k, v]) => `${escapeHtml(k)}: ${escapeHtml(v)}`)
      .join("<br>");
    return { head: `<div>---------- ${escapeHtml(l.forwarded)} ----------<br>${rows}</div><br>`, body, indent: false };
  }
  const attribution = escapeHtml(l.wrote(src.date, src.from));
  return { head: `<p>${attribution}</p>`, body, indent: true };
}

function emptyLine(): HTMLElement {
  const p = document.createElement("p");
  p.append(document.createElement("br"));
  return p;
}

function newBox(): HTMLElement {
  const box = document.createElement("div");
  box.setAttribute("style", QUOTE_BOX_STYLE);
  box.dataset.quoteBox = "";
  return box;
}

// An empty line to type in before the quote and another after it, so the
// caret can leave the box at its end. The head is marked so the person's own
// words can be told from it.
export function appendQuote(body: HTMLElement, quote: QuoteParts): void {
  const head = document.createElement("div");
  head.dataset.quoteHead = "";
  head.innerHTML = quote.head;
  const box = newBox();
  if (quote.indent) {
    const indented = document.createElement("blockquote");
    indented.setAttribute("style", REPLY_INDENT_STYLE);
    indented.innerHTML = quote.body;
    box.append(indented);
  } else {
    box.innerHTML = quote.body;
  }
  body.append(emptyLine(), head, box, emptyLine());
}

// A draft that is opened again has lost its boxes, since they never go out. A reply
// is found by its blockquote and a forward by the dashed line of its header, and
// everything after that up to the closing empty line is the quoted mail.
export function restoreQuoteBoxes(body: HTMLElement): void {
  boxQuotedParts(body);
  // The caret needs a line to stand on after a quote at the very end.
  if (body.lastElementChild?.matches("div[data-quote-box]")) body.append(emptyLine());
}

function boxQuotedParts(body: HTMLElement): void {
  const forward = [...body.children].find((c) => c.tagName === "DIV" && /^-{5,} .+ -{5,}/.test(c.textContent ?? ""));
  if (forward) {
    forward.setAttribute("data-quote-head", "");
    const rest: ChildNode[] = [];
    for (let n = forward.nextSibling; n; n = n.nextSibling) rest.push(n);
    while (rest.length > 0 && isEmptyLine(rest[rest.length - 1])) rest.pop();
    // The line break that ends the header belongs to it.
    while (rest.length > 0 && rest[0].nodeName === "BR") rest.shift();
    if (rest.length === 0) return;
    const box = newBox();
    rest[0].before(box);
    box.append(...rest);
    return;
  }
  for (const child of [...body.children]) {
    if (child.tagName !== "BLOCKQUOTE") continue;
    // The line that introduces the reply, "On <date>, <name> wrote:", is the paragraph just before.
    const intro = child.previousElementSibling;
    if (intro?.tagName === "P" && (intro.textContent ?? "").trimEnd().endsWith(":")) {
      const head = document.createElement("div");
      head.dataset.quoteHead = "";
      intro.replaceWith(head);
      head.append(intro);
    }
    const box = newBox();
    child.replaceWith(box);
    box.append(child);
  }
}

function isEmptyLine(n: ChildNode): boolean {
  return n.nodeType === Node.TEXT_NODE ? (n.textContent ?? "").trim() === "" : n instanceof HTMLElement && n.textContent === "" && !n.matches("img, hr, table") && !n.querySelector("img, hr, table");
}

// Empty lines the person left at the end go out as nothing, apart from the one
// the editor keeps for typing.
export function trimTrailingLines(root: HTMLElement): void {
  while (root.lastChild && isEmptyLine(root.lastChild)) root.lastChild.remove();
}

// The box only contains the quote while editing, and the head mark is only for
// the editor; neither goes out.
export function unwrapQuoteBoxes(root: HTMLElement): void {
  for (const box of root.querySelectorAll("div[data-quote-box]")) box.replaceWith(...box.childNodes);
  for (const head of root.querySelectorAll("div[data-quote-head]")) head.replaceWith(...head.childNodes);
}

// What the person wrote, without the quoted mail or the line that introduces it.
export function ownText(body: HTMLElement): string {
  const copy = body.cloneNode(true) as HTMLElement;
  for (const part of copy.querySelectorAll("div[data-quote-box], div[data-quote-head]")) part.remove();
  return copy.textContent ?? "";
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

