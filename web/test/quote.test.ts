import assert from "node:assert/strict";
import { test } from "node:test";
import { buildQuote, buildQuotePlain, stripActive, type QuoteSource } from "../src/quote.ts";

const src: QuoteSource = {
  from: "Ana <ana@example.com>",
  to: ["me@example.org", "Bo <bo@example.org>"],
  cc: ["cy@example.org"],
  date: "Mon, 2 Nov 2026 09:30",
  subject: "Plans & dates",
  html: "<p>See you at nine.</p>",
};

test("a reply quotes below an empty line with an attribution", () => {
  const html = buildQuote("reply", src);
  assert.ok(html.startsWith("<p><br></p>"));
  assert.ok(html.includes("On Mon, 2 Nov 2026 09:30, Ana &lt;ana@example.com&gt; wrote:"));
  assert.ok(html.indexOf("wrote:") < html.indexOf("<blockquote"));
  assert.ok(html.includes("<blockquote"));
  assert.ok(html.includes("<p>See you at nine.</p></blockquote>"));
});

test("a reply to all quotes the same way", () => {
  assert.equal(buildQuote("reply-all", src), buildQuote("reply", src));
});

test("a forward starts with the message header", () => {
  const html = buildQuote("forward", src);
  assert.ok(html.includes("---------- Forwarded message ----------<br>From: Ana &lt;ana@example.com&gt;<br>Date: Mon, 2 Nov 2026 09:30<br>Subject: Plans &amp; dates<br>To: me@example.org, Bo &lt;bo@example.org&gt;<br>Cc: cy@example.org</div>"));
  assert.ok(!html.includes("<blockquote"));
  assert.ok(html.endsWith("<p>See you at nine.</p>"));
});

test("a forward without Cc has no Cc line", () => {
  assert.ok(!buildQuote("forward", { ...src, cc: [] }).includes("Cc:"));
});

test("labels can be replaced", () => {
  const html = buildQuote("reply", src, {
    wrote: (d, f) => `${f} schrieb am ${d}:`,
    forwarded: "",
    from: "",
    date: "",
    subject: "",
    to: "",
    cc: "",
  });
  assert.ok(html.includes("schrieb am Mon"));
});

test("an onerror handler in quoted mail never reaches the editor", () => {
  const html = buildQuote("reply", { ...src, html: `<p>x</p><img src="data:image/gif;base64,R0lG" onerror="alert(1)" ONLOAD=alert(2)>` });
  assert.ok(!/onerror|onload/i.test(html));
  assert.ok(html.includes('<img src="data:image/gif;base64,R0lG">'));
});

test("a style block in quoted mail is removed, style attributes stay", () => {
  const html = buildQuote("forward", { ...src, html: `<style>.compose{display:none}</style><p style="color:#333">hi</p>` });
  assert.ok(!/<style|display:none/i.test(html));
  assert.ok(html.includes('<p style="color:#333">hi</p>'));
});

test("scripts, frames and script addresses are removed", () => {
  const html = stripActive(
    `<script>alert(1)</script><iframe src="x"></iframe><a href="  JaVa&#x09;script:alert(1)">a</a><a href="https://example.com/">b</a><meta http-equiv="refresh" content="0">`,
  );
  assert.ok(!/script|iframe|meta|javascript/i.test(html));
  assert.ok(html.includes('<a href="https://example.com/">b</a>'));
});

test("html, head and body tags are dropped, their content kept", () => {
  assert.equal(stripActive("<html><head><title>t</title></head><body><p>a</p></body></html>"), "<p>a</p>");
});

test("a plain reply prefixes every line", () => {
  const text = buildQuotePlain("reply", { ...src, html: "<p>one</p><p>two</p><blockquote>earlier</blockquote>" });
  assert.equal(text, "\n\nOn Mon, 2 Nov 2026 09:30, Ana <ana@example.com> wrote:\n> one\n>\n> two\n>\n>> earlier");
});

test("a plain forward carries the header and the body unquoted", () => {
  const text = buildQuotePlain("forward", src);
  assert.ok(text.startsWith("\n\n---------- Forwarded message ----------\nFrom: Ana <ana@example.com>\n"));
  assert.ok(text.endsWith("\n\nSee you at nine."));
});

test("a lone angle bracket cannot rebuild a dropped tag", () => {
  assert.equal(stripActive("<<html>style>*{display:none}</style>"), "&lt;style>*{display:none}");
  assert.equal(stripActive("<<!---->style>.t{}</style>"), "&lt;style>.t{}");
  assert.equal(stripActive("<<html>base href=https://evil.example/>"), "&lt;base href=https://evil.example/>");
});

test("a style block ends only at a real end tag", () => {
  const out = stripActive('<style>x</stylex><<html>meta http-equiv=refresh content="0;url=https://evil.example/"></style>ok');
  assert.ok(!out.includes("<meta"));
  assert.ok(out.endsWith("ok"));
});
