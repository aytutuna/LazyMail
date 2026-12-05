import { decodeEntities, escapeAttr, escapeHtml, tokenize } from "./markup.ts";

const LINKABLE = /https?:\/\/[^\s<>"']+|(?<![A-Za-z0-9._%+-])[A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+/g;

// Trailing punctuation is not part of an address; a ")" is, when it closes a "(" inside it.
function trimAddress(text: string): string {
  let open = 0;
  let close = 0;
  for (const ch of text) {
    if (ch === "(") open++;
    else if (ch === ")") close++;
  }
  let end = text.length;
  while (end > 0 && /[.,;:!?)\]]/.test(text[end - 1])) {
    if (text[end - 1] === ")") {
      if (close <= open) break;
      close--;
    }
    end--;
  }
  return text.slice(0, end);
}

type Piece = { text: string; href?: string };

function pieces(text: string): Piece[] {
  const out: Piece[] = [];
  let at = 0;
  for (const m of text.matchAll(LINKABLE)) {
    const found = trimAddress(m[0]);
    if (m.index > at) out.push({ text: text.slice(at, m.index) });
    out.push({ text: found, href: found.includes("://") ? found : "mailto:" + found });
    at = m.index + found.length;
  }
  if (at < text.length) out.push({ text: text.slice(at) });
  return out;
}

// Plain text with its line breaks kept and web and email addresses linked.
export function plainToHtml(text: string): string {
  const body = pieces(text.replace(/\r\n?/g, "\n"))
    .map((p) => (p.href ? `<a href="${escapeAttr(p.href)}">${escapeHtml(p.text)}</a>` : escapeHtml(p.text)))
    .join("");
  return `<div style="white-space:pre-wrap;word-wrap:break-word">${body}</div>`;
}

const FLOWED_WIDTH = 76;

function softWrap(text: string, width: number): string[] {
  const out: string[] = [];
  let rest = text;
  while (rest.length > width) {
    let at = rest.lastIndexOf(" ", width - 1);
    if (at <= 0) at = rest.indexOf(" ", width);
    if (at <= 0) break;
    out.push(rest.slice(0, at + 1));
    rest = rest.slice(at + 1);
  }
  out.push(rest);
  return out;
}

// Plain text as a format=flowed body (RFC 3676): long lines break after a space,
// lines the reader could take for quoting or "From " envelopes are space-stuffed.
export function toFlowed(text: string): string {
  return text
    .split("\n")
    .flatMap((line) => {
      if (line === "-- " || line === "") return [line];
      const quoted = /^(>+) ?(.*)$/.exec(line);
      if (quoted) return softWrap(quoted[2], FLOWED_WIDTH - quoted[1].length - 1).map((part) => `${quoted[1]} ${part}`);
      return softWrap(line, FLOWED_WIDTH).map((part) => (/^( |From |>)/.test(part) ? " " + part : part));
    })
    .join("\n");
}

// The text of a format=flowed body as the person wrote it (delsp=no): the space stuffing is taken
// off and lines that were broken after a space are joined again.
export function fromFlowed(text: string): string {
  const out: string[] = [];
  let softDepth = -1;
  for (const raw of text.replace(/\r\n?/g, "\n").split("\n")) {
    const depth = /^>*/.exec(raw)![0].length;
    const line = depth === 0 && raw.startsWith(" ") ? raw.slice(1) : raw;
    if (softDepth === depth && out.length > 0 && raw !== "-- ") out[out.length - 1] += depth > 0 ? raw.slice(depth).replace(/^ /, "") : line;
    else out.push(line);
    softDepth = line.endsWith(" ") && line !== "-- " && line.replace(/^>+/, "").trim() !== "" ? depth : -1;
  }
  return out.join("\n");
}

const BLOCKS = new Set([
  "p", "div", "h1", "h2", "h3", "h4", "h5", "h6", "table", "tr", "ul", "ol", "li",
  "blockquote", "pre", "hr", "section", "article", "header", "footer", "address", "dl", "dt", "dd",
]);

// A div is one line break, as an editor or Gmail writes a line; a paragraph is a blank line.
const TIGHT = new Set(["li", "tr", "dt", "dd", "div", "section", "article", "header", "footer"]);

export function htmlToText(html: string): string {
  const lines: string[] = [];
  let line = "";
  let depth = 0;
  let pre = 0;
  let blank = false;
  let lastDepth = 0;
  const lists: { ordered: boolean; n: number }[] = [];
  const anchors: { href: string; from: number }[] = [];

  const prefix = () => (depth > 0 ? ">".repeat(depth) + " " : "");
  const push = (text: string) => {
    if (blank && lines.length > 0) {
      const shared = Math.min(depth, lastDepth);
      lines.push(shared > 0 ? ">".repeat(shared) : "");
    }
    blank = false;
    lastDepth = depth;
    lines.push(prefix() + text);
  };
  const flush = () => {
    const text = line === "-- " ? line : line.replace(/[ 	]+$/, "");
    line = "";
    if (text !== "") push(text);
  };
  const newline = () => {
    if (/^\s*(- |\d+\. )$/.test(line) && pre === 0) return;
    if (line.trim() === "" && pre === 0) {
      line = "";
      return;
    }
    flush();
  };
  const addText = (raw: string) => {
    const t = decodeEntities(raw);
    if (pre > 0) {
      const parts = t.split(/\r?\n/);
      parts.forEach((part, i) => {
        if (i > 0) {
          push(line);
          line = "";
        }
        line += part;
      });
      return;
    }
    const squashed = t.replace(/[ \t\r\n\f]+/g, " ");
    line += line === "" || line.endsWith(" ") ? squashed.replace(/^ /, "") : squashed;
  };

  for (const tok of tokenize(html)) {
    if (tok.kind === "text") {
      addText(tok.text);
    } else if (tok.kind === "tag") {
      const { name, closing } = tok;
      if (name === "br") {
        if (pre > 0) {
          push(line);
          line = "";
        } else if (line.trim() === "") blank = true;
        else flush();
      } else if (name === "img" && !closing) {
        const alt = tok.attrs.find((a) => a.name === "alt")?.value;
        if (alt) addText(`[${alt}]`);
      } else if (name === "a") {
        if (closing) {
          const a = anchors.pop();
          if (a?.href) {
            // A block inside the link has already ended its line; the address then follows that line.
            const ended = line === "" && lines.length > 0;
            const shown = ended ? lines[lines.length - 1].replace(/^>+ ?/, "").trim() : line.slice(Math.min(a.from, line.length)).trim();
            const bare = a.href.replace(/^(https?:\/\/|mailto:)/i, "").replace(/\/$/, "");
            if (shown.replace(/^(https?:\/\/)/i, "").replace(/\/$/, "") !== bare) {
              if (ended) lines[lines.length - 1] += ` <${a.href}>`;
              else line += ` <${a.href}>`;
            }
          }
        } else {
          const href = decodeEntities(tok.attrs.find((a) => a.name === "href")?.value ?? "");
          anchors.push({ href: /^(https?:|mailto:)/i.test(href) ? href : "", from: line.length });
        }
      } else if ((name === "td" || name === "th") && !closing) {
        if (line !== "" && !line.endsWith(" ")) line += " ";
      } else if (BLOCKS.has(name)) {
        newline();
        if (!TIGHT.has(name) && !(lists.length > 0 && (name === "p" || name === "ul" || name === "ol"))) blank = true;
        if (name === "blockquote") depth += closing ? -1 : 1;
        if (depth < 0) depth = 0;
        if (name === "pre") pre += closing ? -1 : 1;
        if (pre < 0) pre = 0;
        if (name === "ul" || name === "ol") {
          if (closing) lists.pop();
          else lists.push({ ordered: name === "ol", n: 0 });
        }
        if (name === "li" && !closing) {
          const list = lists[lists.length - 1];
          line = "  ".repeat(Math.max(lists.length - 1, 0)) + (list?.ordered ? `${++list.n}. ` : "- ");
        }
        if (name === "hr" && !closing) {
          line = "---";
          flush();
        }
      }
    }
  }
  newline();
  return lines.join("\n").replace(/ /g, " ").replace(/\n{3,}/g, "\n\n").replace(/^\n+|\n+$/g, "");
}
