export type ShownLink = {
  href: string;
  host: string;
  text: string;
  // The text shown to the reader names a different place than the link goes to.
  mismatch: boolean;
};

const DEFAULT_SCHEME = "https";
const SHOWN_ADDRESS = /^[^\s@]+@[^\s@]+$/;
// Bare names that end in one of these are read as addresses; "report.pdf" or "node.js" are not.
const TLDS = new Set(["com", "net", "org", "edu", "gov", "io", "co", "app", "dev", "ai", "ca", "uk", "us", "de", "fr", "es", "it", "nl", "eu", "info", "biz", "me", "ly", "tr"]);

// The host a link text names, as the browser would read it, or null when the
// text is not an address.
function shownHost(text: string): string | null {
  if (/\s/.test(text)) return null;
  const explicit = /^(https?:\/\/|www\.)/i.test(text) || /[a-z0-9]\//i.test(text);
  if (!explicit && !TLDS.has(text.slice(text.lastIndexOf(".") + 1).toLowerCase())) return null;
  try {
    const host = new URL(/^https?:\/\//i.test(text) ? text : `${DEFAULT_SCHEME}://${text}`).hostname;
    return host.includes(".") ? host : null;
  } catch {
    return null;
  }
}

function bare(host: string): string {
  return host.toLowerCase().replace(/^www\./, "");
}

function related(a: string, b: string): boolean {
  return a === b || a.endsWith("." + b) || b.endsWith("." + a);
}

// Returns null for anything but web and mail addresses.
export function normaliseLink(href: string, text: string): ShownLink | null {
  let url: URL;
  try {
    url = new URL(href);
  } catch {
    return null;
  }
  const shown = text.trim();
  if (url.protocol === "http:" || url.protocol === "https:") {
    const host = url.hostname;
    const named = shownHost(shown);
    const mismatch = named !== null && !related(bare(named), bare(host));
    return { href: url.href, host, text: shown, mismatch };
  }
  if (url.protocol === "mailto:") {
    let address = url.pathname;
    try {
      address = decodeURIComponent(address);
    } catch {
      // A stray percent sign in the address: show it as written.
    }
    const host = address.slice(address.lastIndexOf("@") + 1);
    const mismatch = SHOWN_ADDRESS.test(shown) && shown.toLowerCase() !== address.toLowerCase();
    return { href: url.href, host, text: shown, mismatch };
  }
  return null;
}

// What the editor's link button accepts: web and mail addresses only.
export function linkTarget(input: string): string | null {
  const value = input.trim();
  if (value === "") return null;
  let full = value;
  if (!/^[a-z][a-z0-9+.-]*:(?!\d)/i.test(value)) full = /^[^\s@]+@[^\s@]+$/.test(value) ? "mailto:" + value : `${DEFAULT_SCHEME}://${value}`;
  return normaliseLink(full, "")?.href ?? null;
}
