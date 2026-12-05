import assert from "node:assert/strict";
import { test } from "node:test";
import { MAX_TEXT, parseToHost, parseToPage } from "../src/host.ts";

test("unknown types are ignored, not refused", () => {
  assert.deepEqual(parseToPage({ type: "navigate", url: "x" }), { ok: false, reason: "unknown" });
  assert.deepEqual(parseToPage({}), { ok: false, reason: "unknown" });
});

test("a message for the other direction is unknown", () => {
  assert.deepEqual(parseToPage({ type: "content", id: "1", format: "rich", html: "", text: "" }), { ok: false, reason: "unknown" });
  assert.deepEqual(parseToHost({ type: "set-content", html: "" }), { ok: false, reason: "unknown" });
});

test("wrong shapes are refused", () => {
  for (const bad of [
    { type: "set-content", format: "markdown" },
    { type: "set-content", quote: { kind: "bounce" } },
    { type: "get-content" },
    { type: "insert-html", html: 3 },
    { type: "paste-as-text", on: "yes" },
  ]) {
    assert.deepEqual(parseToPage(bad), { ok: false, reason: "invalid" }, JSON.stringify(bad).slice(0, 60));
  }
});

test("the paste setting arrives as a flag", () => {
  assert.deepEqual(parseToPage({ type: "paste-as-text", on: true }), { ok: true, msg: { type: "paste-as-text", on: true } });
});

test("not an object, not JSON, not an object in JSON", () => {
  for (const bad of [null, undefined, 4, [], "plain words", "[1]", "null"]) {
    assert.equal(parseToPage(bad).ok, false);
    assert.equal(parseToHost(bad).ok, false);
  }
});

test("oversized content is refused", () => {
  const big = "x".repeat(MAX_TEXT + 1);
  assert.deepEqual(parseToPage({ type: "insert-html", html: big }), { ok: false, reason: "too-large" });
  assert.deepEqual(parseToPage({ type: "set-content", html: big }), { ok: false, reason: "too-large" });
  assert.deepEqual(parseToHost({ type: "paste-html", html: big }), { ok: false, reason: "too-large" });
});

test("set-content defaults to empty rich text", () => {
  const r = parseToPage({ type: "set-content" });
  assert.ok(r.ok && r.msg.type === "set-content");
  assert.deepEqual([r.msg.format, r.msg.html, r.msg.text, r.msg.signature, r.msg.pasteAsText], ["rich", "", "", "", false]);
  assert.equal(r.msg.flowed, false);
});

test("set-content takes a quote", () => {
  const quote = { kind: "reply", from: "a", to: ["b"], cc: [], date: "d", subject: "s", html: "<p>x</p>" };
  const r = parseToPage({ type: "set-content", format: "plain", quote });
  assert.ok(r.ok && r.msg.type === "set-content");
  assert.deepEqual(r.msg.quote, quote);
});

test("messages to the host", () => {
  assert.ok(parseToHost({ type: "changed" }).ok);
  assert.ok(parseToHost({ type: "content", id: "1", format: "plain", html: "", text: "" }).ok);
  assert.equal(parseToHost({ type: "content", id: "1", format: "rtf", html: "", text: "" }).ok, false);
  assert.equal(parseToHost({ type: "loaded", id: "1" }).ok, false);
});

test("content carries what the person typed, and an image paste has no payload", () => {
  const r = parseToHost({ type: "content", id: "1", format: "rich", html: "<p>a</p>", text: "a", typed: "a" });
  assert.ok(r.ok && r.msg.type === "content" && r.msg.typed === "a");
  assert.equal(parseToHost({ type: "content", id: "1", format: "rich", html: "", text: "", typed: 3 }).ok, false);
  assert.deepEqual(parseToHost({ type: "paste-image" }), { ok: true, msg: { type: "paste-image" } });
  assert.deepEqual(parseToHost({ type: "drop-files" }), { ok: true, msg: { type: "drop-files" } });
  assert.deepEqual(parseToHost({ type: "shortcut", name: "send" }), { ok: true, msg: { type: "shortcut", name: "send" } });
  assert.equal(parseToHost({ type: "shortcut", name: "quit" }).ok, false);
});

test("set-content takes a null quote", () => {
  const r = parseToPage({ type: "set-content", format: "rich", html: "<p>x</p>", quote: null });
  assert.equal(r.ok, true);
});
