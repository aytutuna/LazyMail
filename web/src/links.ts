export type ShownLink = {
  href: string;
  host: string;
  text: string;
  // The text shown to the reader names a different place than the link goes to.
  mismatch: boolean;
};

const DEFAULT_SCHEME = "https";
const SHOWN_HOST = /^(?:https?:\/\/)?((?:[a-z0-9-]+\.)+[a-z0-9-]+)(?:[\/:?#]|$)/i;
const SHOWN_ADDRESS = /^[^\s@]+@[^\s@]+$/;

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
    const m = SHOWN_HOST.exec(shown);
    const mismatch = m !== null && !related(bare(m[1]), bare(host));
    return { href: url.href, host, text: shown, mismatch };
  }
  if (url.protocol === "mailto:") {
    const address = decodeURIComponent(url.pathname);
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
  if (!/^[a-z][a-z0-9+.-]*:/i.test(value)) full = /^[^\s@]+@[^\s@]+$/.test(value) ? "mailto:" + value : `${DEFAULT_SCHEME}://${value}`;
  return normaliseLink(full, "")?.href ?? null;
}
