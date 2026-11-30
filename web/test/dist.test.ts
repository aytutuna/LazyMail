import assert from "node:assert/strict";
import { test } from "node:test";
import { holdsRemoteAddress } from "../scripts/remote.ts";

test("schemed addresses are found", () => {
  assert.ok(holdsRemoteAddress('<img src="https://cdn.example.com/a.png">'));
  assert.ok(holdsRemoteAddress("fetch('http://x.test')"));
  assert.ok(holdsRemoteAddress("new WebSocket(`wss://x.test`)"));
});

test("protocol-relative addresses are found", () => {
  assert.ok(holdsRemoteAddress('<script src="//cdn.example.com/a.js"></script>'));
  assert.ok(holdsRemoteAddress("a.src = '//cdn.example.com/a.js'"));
  assert.ok(holdsRemoteAddress('url( //cdn.example.com/a.png)'));
});

test("comments and local paths are not", () => {
  assert.ok(!holdsRemoteAddress("const a = 1; // a note\n// another\n"));
  assert.ok(!holdsRemoteAddress('<script type="module" src="editor.js"></script>'));
  assert.ok(!holdsRemoteAddress('a = "/path/to"'));
});
