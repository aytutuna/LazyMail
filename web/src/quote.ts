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

const DROP_WITH_CONTENT = new Set(["script", "style", "textarea", "title"]);
const DROP_TAG = new Set([
  "html", "head", "body", "link", "meta", "base", "iframe", "frame", "frameset", "object", "embed",
  "applet", "form", "input", "button", "select",
]);
const URL_ATTRS = new Set(["href", "src", "xlink:href", "action", "background", "poster", "data"]);
const SCRIPT_URL = /^(javascript|vbscript|data:text\/html)/i;

// Mail HTML that is about to go into the editor. The core cleans it first;
// this keeps the editor safe on its own: no style blocks (the editor allows
// inline styles, so an email's rules could restyle the compose UI), no
// scripts, no event handlers, no script addresses. Style attributes stay.
export function stripActive(html: string): string {
  let out = "";
  for (const tok of tokenize(html)) {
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
  if (a.name.startsWith("on") || a.name === "srcdoc" || a.name === "formaction") return false;
  if (a.value !== null && URL_ATTRS.has(a.name)) {
    // Browsers ignore tabs, newlines and control characters inside the scheme.
    const flat = decodeEntities(a.value).replace(/[\u0000- ]/g, "");
    return !SCRIPT_URL.test(flat);
  }
  return true;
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

// Starts a reply or forward below an empty line for the person to type in.
export function buildQuote(kind: QuoteKind, src: QuoteSource, l: QuoteLabels = englishLabels): string {
  const body = stripActive(src.html);
  if (kind === "forward") {
    const rows = header(src, l)
      .map(([k, v]) => `${escapeHtml(k)}: ${escapeHtml(v)}`)
      .join("<br>");
    return `<p><br></p><div>---------- ${escapeHtml(l.forwarded)} ----------<br>${rows}</div><br>${body}`;
  }
  const attribution = escapeHtml(l.wrote(src.date, src.from));
  return `<p><br></p><div><p>${attribution}</p><blockquote style="margin:0 0 0 0.5em;padding-left:1em;border-left:2px solid #c7c7cc">${body}</blockquote></div>`;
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

