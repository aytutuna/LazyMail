// A scheme with //, or a //host address in a string or attribute, which the
// browser fills in with the page's own scheme.
const REMOTE = /\b(https?|wss?|ftp):\/\/|["'`(=]\s*\/\/[\w[]/i;

export function holdsRemoteAddress(text: string): boolean {
  return REMOTE.test(text);
}
