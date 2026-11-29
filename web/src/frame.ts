import { framePolicy } from "./policy.ts";

export type FrameOptions = { allowed?: readonly string[]; dark?: boolean };

// An email that sets its own colours keeps them on a light page; one that sets
// none follows the dark theme.
const OWN_COLOURS = /\b(color|bgcolor|background(-color|-image)?)\b/i;
const DARK = "body{background:#1c1c1e;color:#f2f2f7}a{color:#6ea8fe}";
const LIGHT = "body{background:#fff;color:#000}";

function theme(html: string, dark: boolean): string {
  if (!dark) return "";
  return `<style>${OWN_COLOURS.test(html) ? LIGHT : DARK}</style>`;
}

// The policy goes first so a meta tag inside the email cannot come before it.
export function frameDocument(html: string, options: FrameOptions = {}): string {
  const csp = framePolicy(options.allowed);
  return `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${csp}">${theme(html, options.dark ?? false)}</head><body>${html}</body></html>`;
}

export function showEmail(host: HTMLElement, html: string, options: FrameOptions = {}): HTMLIFrameElement {
  const frame = document.createElement("iframe");
  frame.setAttribute("sandbox", "");
  frame.srcdoc = frameDocument(html, options);
  host.appendChild(frame);
  return frame;
}
