export type Attr = { name: string; value: string | null };

export type Token =
  | { kind: "text"; text: string }
  | { kind: "comment" }
  | { kind: "raw"; name: string; text: string }
  | { kind: "tag"; name: string; closing: boolean; attrs: Attr[]; selfClosing: boolean };

const RAW_TEXT = new Set(["script", "style", "textarea", "title", "xmp", "noscript", "noembed", "noframes", "plaintext"]);
const TAG_START = /<(\/?)([a-zA-Z][^\s\/>]*)/y;
const ATTR_NAME = /[^\s"'<>\/=]+/y;
const UNQUOTED = /[^\s>]*/y;

const NAMED: Record<string, string> = {
  amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " ", copy: "©", reg: "®",
  hellip: "…", mdash: "—", ndash: "–", lsquo: "‘", rsquo: "’",
  ldquo: "“", rdquo: "”", bull: "•", euro: "€", trade: "™",
};

export function decodeEntities(s: string): string {
  return s.replace(/&(#x[0-9a-f]+|#\d+|[a-z]+);/gi, (whole, body: string) => {
    if (body[0] === "#") {
      const code = body[1].toLowerCase() === "x" ? parseInt(body.slice(2), 16) : parseInt(body.slice(1), 10);
      return code > 0 && code <= 0x10ffff && !(code >= 0xd800 && code <= 0xdfff) ? String.fromCodePoint(code) : "�";
    }
    return NAMED[body.toLowerCase()] ?? whole;
  });
}

export function escapeHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

export function escapeAttr(s: string): string {
  return escapeHtml(s).replace(/"/g, "&quot;");
}

// Reads the attributes of a tag starting at `i`; returns them and the index
// after the closing ">".
function readAttrs(html: string, start: number): { attrs: Attr[]; end: number } {
  const attrs: Attr[] = [];
  let i = start;
  while (i < html.length) {
    const c = html[i];
    if (c === ">") return { attrs, end: i + 1 };
    if (/[\s\/]/.test(c)) {
      i++;
      continue;
    }
    ATTR_NAME.lastIndex = i;
    const m = ATTR_NAME.exec(html);
    if (!m) {
      i++;
      continue;
    }
    const name = m[0].toLowerCase();
    i += m[0].length;
    let j = i;
    while (j < html.length && /\s/.test(html[j])) j++;
    if (html[j] !== "=") {
      attrs.push({ name, value: null });
      continue;
    }
    j++;
    while (j < html.length && /\s/.test(html[j])) j++;
    const q = html[j];
    if (q === '"' || q === "'") {
      const close = html.indexOf(q, j + 1);
      const stop = close < 0 ? html.length : close;
      attrs.push({ name, value: html.slice(j + 1, stop) });
      i = close < 0 ? html.length : close + 1;
    } else {
      UNQUOTED.lastIndex = j;
      const v = UNQUOTED.exec(html)![0];
      attrs.push({ name, value: v });
      i = j + v.length;
    }
  }
  return { attrs, end: html.length };
}

export function tokenize(html: string): Token[] {
  const out: Token[] = [];
  let i = 0;
  while (i < html.length) {
    const lt = html.indexOf("<", i);
    if (lt < 0) {
      out.push({ kind: "text", text: html.slice(i) });
      break;
    }
    if (lt > i) out.push({ kind: "text", text: html.slice(i, lt) });
    if (html.startsWith("<!--", lt)) {
      // "<!-->" and "<!--->" end at their own ">"
      const abrupt = /^<!---?>/.exec(html.slice(lt, lt + 6));
      const end = abrupt ? lt + abrupt[0].length - 3 : html.indexOf("-->", lt + 4);
      i = end < 0 ? html.length : end + 3;
      out.push({ kind: "comment" });
      continue;
    }
    TAG_START.lastIndex = lt;
    const m = TAG_START.exec(html);
    if (!m) {
      if (html[lt + 1] === "!" || html[lt + 1] === "?") {
        const end = html.indexOf(">", lt);
        i = end < 0 ? html.length : end + 1;
        out.push({ kind: "comment" });
      } else {
        out.push({ kind: "text", text: "&lt;" });
        i = lt + 1;
      }
      continue;
    }
    const closing = m[1] === "/";
    const name = m[2].toLowerCase();
    const { attrs, end } = readAttrs(html, lt + m[0].length);
    out.push({ kind: "tag", name, closing, attrs, selfClosing: html[end - 2] === "/" });
    i = end;
    if (!closing && RAW_TEXT.has(name)) {
      const closeTag = new RegExp(`</${name}(?=[\\s/>]|$)`, "gi");
      closeTag.lastIndex = i;
      const stop = closeTag.exec(html)?.index ?? html.length;
      out.push({ kind: "raw", name, text: html.slice(i, stop) });
      i = stop;
    }
  }
  return out;
}

export function serialiseTag(name: string, closing: boolean, attrs: Attr[]): string {
  if (closing) return `</${name}>`;
  // < and > stay out of values so a raw-text element cannot see a tag in one.
  const list = attrs.map((a) =>
    a.value === null ? ` ${a.name}` : ` ${a.name}="${a.value.replace(/"/g, "&quot;").replace(/</g, "&lt;").replace(/>/g, "&gt;")}"`,
  );
  return `<${name}${list.join("")}>`;
}
