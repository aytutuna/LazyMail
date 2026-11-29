import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { allowedSource, editorPolicy, framePolicy, viewerPolicy } from "../src/policy.ts";

test("https hosts become scheme://host", () => {
  assert.equal(allowedSource("https://images.example.com/a/b.png?x=1"), "https://images.example.com");
  assert.equal(allowedSource("https://Example.COM:8443/x"), "https://example.com:8443");
  assert.equal(allowedSource("https://203.0.113.7/p.gif"), "https://203.0.113.7");
  assert.equal(allowedSource("https://[2001:db8::1]:9000/p.gif"), "https://[2001:db8::1]:9000");
});

test("plain http is for loopback only", () => {
  assert.equal(allowedSource("http://127.0.0.1:5050/p.png"), "http://127.0.0.1:5050");
  assert.equal(allowedSource("http://localhost:8080/p.png"), "http://localhost:8080");
  assert.equal(allowedSource("http://[::1]:8080/p.png"), "http://[::1]:8080");
  assert.equal(allowedSource("http://example.com/p.png"), null);
  assert.equal(allowedSource("http://127.0.0.1.example.com/p.png"), null);
});

test("values that would widen the policy are refused", () => {
  for (const bad of [
    "https:",
    "http:",
    "data:image/png;base64,AAAA",
    "'self'",
    "*",
    "https://*.example.com/",
    "https://a.com; script-src *",
    "https://a.com' script-src *",
    "https://a.com;x/",
    "https://a b.com/",
    "https://user:pw@a.com/",
    "ftp://a.com/",
    "javascript:alert(1)",
    "",
  ]) {
    assert.equal(allowedSource(bad), null, bad);
  }
});

test("the policies list an allowed source once", () => {
  const src = "http://127.0.0.1:5050";
  for (const policy of [framePolicy([src, src]), viewerPolicy([src, src])]) {
    assert.equal(policy.split(src).length - 1, 1);
    assert.ok(policy.includes(`img-src cid: data: ${src};`));
  }
});

test("a source that is not already in canonical form is dropped", () => {
  const policy = viewerPolicy(["https:", "*", "'self'", "https://a.com/x", "https://ok.example"]);
  assert.ok(policy.includes("img-src cid: data: https://ok.example;"));
  assert.ok(!policy.includes("a.com"));
  assert.ok(!policy.includes("*"));
});

test("cid and data images are allowed with no allowed hosts", () => {
  for (const policy of [framePolicy(), viewerPolicy()]) {
    assert.ok(policy.includes("img-src cid: data:;"));
    assert.ok(policy.startsWith("default-src 'none';"));
  }
  assert.ok(viewerPolicy().includes("script-src 'self'; frame-src about:;"));
});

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

test("viewer.html has no meta policy of its own", () => {
  const html = readFileSync(new URL("../viewer.html", import.meta.url), "utf8");
  assert.ok(!/Content-Security-Policy/i.test(html));
});
