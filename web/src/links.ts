const DEFAULT_SCHEME = "https";

// What the editor's link button accepts: web and mail addresses only.
export function linkTarget(input: string): string | null {
  const value = input.trim();
  if (value === "") return null;
  let full = value;
  if (!/^(https?|mailto):/i.test(value) && !/^[a-z][a-z0-9+.-]*:(?!\d)/i.test(value)) full = /^[^\s@]+@[^\s@]+$/.test(value) ? "mailto:" + value : `${DEFAULT_SCHEME}://${value}`;
  try {
    const url = new URL(full);
    return ["http:", "https:", "mailto:"].includes(url.protocol) ? url.href : null;
  } catch {
    return null;
  }
}
