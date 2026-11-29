const LOOPBACK = new Set(["localhost", "127.0.0.1", "[::1]"]);
const DNS_NAME = /^(?=.{1,253}$)[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?(\.[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)*$/;
const IPV6 = /^\[[0-9a-f:]+\]$/;
const PORT = /^\d{1,5}$/;

// Turns an image address into a scheme://host[:port] source, or null when it
// is not one the person may allow.
export function allowedSource(url: string): string | null {
  let u: URL;
  try {
    u = new URL(url);
  } catch {
    return null;
  }
  if (u.username || u.password) return null;
  const host = u.hostname;
  if (!DNS_NAME.test(host) && !IPV6.test(host)) return null;
  if (u.protocol === "http:") {
    if (!LOOPBACK.has(host)) return null;
  } else if (u.protocol !== "https:") {
    return null;
  }
  if (u.port && !PORT.test(u.port)) return null;
  return `${u.protocol}//${host}${u.port ? ":" + u.port : ""}`;
}

function imageSources(allowed: readonly string[]): string {
  const seen = new Set<string>();
  for (const s of allowed) {
    if (allowedSource(s) === s) seen.add(s);
  }
  return [...seen].map((s) => " " + s).join("");
}

// The policy of an email's own frame.
export function framePolicy(allowed: readonly string[] = []): string {
  return `default-src 'none'; img-src cid: data:${imageSources(allowed)}; style-src 'unsafe-inline'`;
}

// The viewer page's policy. A srcdoc frame inherits it and a meta policy
// cannot loosen it later, so the host serves it as a response header.
export function viewerPolicy(allowed: readonly string[] = []): string {
  return `default-src 'none'; script-src 'self'; frame-src about:; img-src cid: data:${imageSources(allowed)}; style-src 'unsafe-inline'`;
}

export function editorPolicy(): string {
  return "default-src 'none'; script-src 'self'; img-src data:; style-src 'unsafe-inline'";
}
