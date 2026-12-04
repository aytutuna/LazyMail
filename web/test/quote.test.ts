import assert from "node:assert/strict";
import { test } from "node:test";
import { buildQuote as parts, buildQuotePlain, QUOTE_BOX_STYLE, stripActive, type QuoteSource } from "../src/quote.ts";

const buildQuote = (...args: Parameters<typeof parts>) => {
  const q = parts(...args);
  return q.head + q.body;
};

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
  assert.ok(html.includes("On Mon, 2 Nov 2026 09:30, Ana &lt;ana@example.com&gt; wrote:"));
  assert.ok(html.indexOf("wrote:") < html.indexOf("See you"));
  // The indent is an element the editor builds, so the mail cannot close it early.
  const reply = parts("reply", src);
  assert.equal(reply.indent, true);
  assert.equal(reply.body, "<p>See you at nine.</p>");
  assert.ok(!html.includes("<blockquote"));
});

test("the box clips everything drawn inside it", () => {
  assert.ok(QUOTE_BOX_STYLE.includes("overflow:auto"));
  assert.ok(QUOTE_BOX_STYLE.includes("contain:paint"));
});

test("the attribution and forward header are not part of the boxed body", () => {
  const reply = parts("reply", src);
  assert.ok(reply.head.includes("wrote:") && !reply.body.includes("wrote:"));
  const fwd = parts("forward", src);
  assert.ok(fwd.head.includes("From:") && !fwd.body.includes("From:"));
});

test("a reply to all quotes the same way", () => {
  assert.equal(buildQuote("reply-all", src), buildQuote("reply", src));
});

test("a forward starts with the message header", () => {
  const html = buildQuote("forward", src);
  assert.ok(html.includes("---------- Forwarded message ----------<br>From: Ana &lt;ana@example.com&gt;<br>Date: Mon, 2 Nov 2026 09:30<br>Subject: Plans &amp; dates<br>To: me@example.org, Bo &lt;bo@example.org&gt;<br>Cc: cy@example.org</div>"));
  assert.ok(!html.includes("<blockquote"));
  assert.equal(parts("forward", src).indent, false);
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

test("an attribute value cannot close a raw-text element", () => {
  for (const tag of ["xmp", "noscript"]) {
    const out = stripActive(`<${tag}><p title="</${tag}><style>*{display:none}</style>"></${tag}>after`);
    assert.ok(!/<style/i.test(out), out);
    assert.ok(out.endsWith("after"));
  }
});

test("raw-text and foreign elements go with their content", () => {
  const html = "a<noembed>x</noembed><noframes>y</noframes><template><b>t</b></template><svg><a href=\"https://x.test\">s</a></svg><math>m</math>b";
  assert.equal(stripActive(html), "ab");
});

test("angle brackets in attribute values are escaped", () => {
  assert.equal(stripActive('<p title="a<b>c">x</p>'), '<p title="a&lt;b&gt;c">x</p>');
});

test("script addresses written with character references are dropped", () => {
  for (const href of ["java&Tab;script:alert(1)", "&#106avascript:alert(1)", "&#x6A;avascript&colon;alert(1)", "java&NewLine;script:alert(1)", " \tjavascript:alert(1)"]) {
    assert.equal(stripActive(`<a href="${href}">x</a>`), "<a>x</a>", href);
  }
});

test("only web, mail, cid, anchor and image addresses are kept", () => {
  for (const href of ["https://a.test/x", "HTTP://a.test", "mailto:a@b.test", "#top"]) {
    assert.equal(stripActive(`<a href="${href}">x</a>`), `<a href="${href}">x</a>`);
  }
  assert.ok(stripActive('<img src="cid:logo"><img src="data:image/png;base64,AAAA">').includes("data:image/png"));
  for (const href of ["file:///c:/x", "data:text/html,<b>", "ftp://a.test", "//a.test/x", "x.html"]) {
    assert.equal(stripActive(`<a href="${href}">x</a>`), "<a>x</a>", href);
  }
});

test("an abrupt comment ends at its own bracket", () => {
  assert.equal(stripActive("<p>a</p><!--><p>after</p>"), "<p>a</p><p>after</p>");
  assert.equal(stripActive("<p>a</p><!---><p>after</p>"), "<p>a</p><p>after</p>");
});

test("a self-closed foreign element keeps what follows", () => {
  assert.equal(stripActive("<svg/><p>after svg</p>"), "<p>after svg</p>");
  assert.equal(stripActive("<template/><math/><p>x</p>"), "<p>x</p>");
});

test("a quote of div lines has no blank lines between them", () => {
  const text = buildQuotePlain("reply", { ...src, html: '<div dir="ltr">Line one<div>Line two</div></div>' });
  assert.equal(text, "\n\nOn Mon, 2 Nov 2026 09:30, Ana <ana@example.com> wrote:\n> Line one\n> Line two");
});

test("name, id and form attributes are dropped so content cannot shadow document methods", () => {
  assert.equal(stripActive('<img name="execCommand" id="x" form="f" src="cid:a">'), '<img src="cid:a">');
});

test("links keep only web, mail and anchor addresses, images may also use cid and data", () => {
  for (const href of ["data:image/svg+xml,<svg>", "cid:logo"]) {
    assert.equal(stripActive(`<a href="${href}">x</a>`), "<a>x</a>", href);
  }
  assert.ok(stripActive('<img src="cid:logo">').includes("cid:logo"));
  assert.ok(stripActive('<td background="data:image/png;base64,AAAA">').includes("background="));
});
