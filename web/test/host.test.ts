import assert from "node:assert/strict";
import { test } from "node:test";
import { MAX_TEXT, parseToHost, parseToPage } from "../src/host.ts";

const show = { type: "show", id: "7", html: "<p>hi</p>", links: [{ href: "https://a.example/", text: "a" }], blocked: 2, allowed: ["https://img.example"], dark: true };

test("a show message passes", () => {
  const r = parseToPage(show);
  assert.ok(r.ok);
  assert.equal(r.msg.type, "show");
});

test("a show message may arrive as a JSON string", () => {
  assert.ok(parseToPage(JSON.stringify(show)).ok);
});

test("show takes defaults for what the host leaves out", () => {
  const r = parseToPage({ type: "show", id: "1", text: "hi" });
  assert.ok(r.ok && r.msg.type === "show");
  assert.deepEqual([r.msg.links, r.msg.blocked, r.msg.allowed, r.msg.dark], [[], 0, [], false]);
});

test("show needs exactly one of html and text", () => {
  assert.equal(parseToPage({ type: "show", id: "1" }).ok, false);
  assert.equal(parseToPage({ type: "show", id: "1", html: "a", text: "b" }).ok, false);
});

test("unknown types are ignored, not refused", () => {
  assert.deepEqual(parseToPage({ type: "navigate", url: "x" }), { ok: false, reason: "unknown" });
  assert.deepEqual(parseToPage({}), { ok: false, reason: "unknown" });
});

test("a message for the other direction is unknown", () => {
  assert.deepEqual(parseToPage({ type: "content", id: "1", format: "rich", html: "", text: "" }), { ok: false, reason: "unknown" });
  assert.deepEqual(parseToHost({ type: "show", id: "1", html: "" }), { ok: false, reason: "unknown" });
});

test("wrong shapes are refused", () => {
  for (const bad of [
    { ...show, id: 7 },
    { ...show, blocked: -1 },
    { ...show, blocked: 1.5 },
    { ...show, links: [{ href: 1, text: "a" }] },
    { ...show, links: "x" },
    { ...show, allowed: [1] },
    { ...show, dark: "yes" },
    { type: "set-content", format: "markdown" },
    { type: "set-content", quote: { kind: "bounce" } },
    { type: "get-content" },
    { type: "insert-html", html: 3 },
  ]) {
    assert.deepEqual(parseToPage(bad), { ok: false, reason: "invalid" }, JSON.stringify(bad).slice(0, 60));
  }
});

test("not an object, not JSON, not an object in JSON", () => {
  for (const bad of [null, undefined, 4, [], "plain words", "[1]", "null"]) {
    assert.equal(parseToPage(bad).ok, false);
    assert.equal(parseToHost(bad).ok, false);
  }
});

test("oversized content is refused", () => {
  const big = "x".repeat(MAX_TEXT + 1);
  assert.deepEqual(parseToPage({ type: "show", id: "1", html: big }), { ok: false, reason: "too-large" });
  assert.deepEqual(parseToPage({ type: "insert-html", html: big }), { ok: false, reason: "too-large" });
  assert.deepEqual(parseToPage({ type: "set-content", html: big }), { ok: false, reason: "too-large" });
  assert.deepEqual(parseToHost({ type: "paste-html", html: big }), { ok: false, reason: "too-large" });
});

test("too many links or allowed sources are refused", () => {
  const many = Array.from({ length: 2001 }, () => ({ href: "https://a.example/", text: "a" }));
  assert.equal(parseToPage({ ...show, links: many }).ok, false);
  assert.equal(parseToPage({ ...show, allowed: Array.from({ length: 65 }, () => "https://a.example") }).ok, false);
});

test("set-content defaults to empty rich text", () => {
  const r = parseToPage({ type: "set-content" });
  assert.ok(r.ok && r.msg.type === "set-content");
  assert.deepEqual([r.msg.format, r.msg.html, r.msg.text, r.msg.signature, r.msg.pasteAsText], ["rich", "", "", "", false]);
});

test("set-content takes a quote", () => {
  const quote = { kind: "reply", from: "a", to: ["b"], cc: [], date: "d", subject: "s", html: "<p>x</p>" };
  const r = parseToPage({ type: "set-content", format: "plain", quote });
  assert.ok(r.ok && r.msg.type === "set-content");
  assert.deepEqual(r.msg.quote, quote);
});

test("messages to the host", () => {
  assert.ok(parseToHost({ type: "loaded", id: "1" }).ok);
  assert.ok(parseToHost({ type: "allow-images", id: "1" }).ok);
  assert.ok(parseToHost({ type: "changed" }).ok);
  assert.ok(parseToHost({ type: "content", id: "1", format: "plain", html: "", text: "" }).ok);
  assert.equal(parseToHost({ type: "content", id: "1", format: "rtf", html: "", text: "" }).ok, false);
  assert.equal(parseToHost({ type: "loaded" }).ok, false);
});
