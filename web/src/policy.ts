export function editorPolicy(): string {
  return "default-src 'none'; script-src 'self'; img-src data:; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'";
}
