import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { editorPolicy } from "../src/policy.ts";

test("the editor page takes scripts from itself and images only as data", () => {
  const policy = editorPolicy();
  assert.ok(policy.includes("script-src 'self'"));
  assert.ok(policy.includes("img-src data:;"));
  assert.ok(!/https?:|\*|cid:/.test(policy));
});

test("editor.html carries exactly the editor policy", () => {
  const html = readFileSync(new URL("../editor.html", import.meta.url), "utf8");
  assert.ok(html.includes(`<meta http-equiv="Content-Security-Policy" content="${editorPolicy()}">`));
});
