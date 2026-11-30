import assert from "node:assert/strict";
import { test } from "node:test";
import { linkTarget, normaliseLink } from "../src/links.ts";

test("the real host comes from the address", () => {
  const link = normaliseLink("https://Click.Example.com/a?b=1", "Read more");
  assert.equal(link?.host, "click.example.com");
  assert.equal(link?.mismatch, false);
});

test("a lookalike display text shows the real host", () => {
  const link = normaliseLink("https://paypa1-login.example.net/verify", "https://www.paypal.com/verify");
  assert.equal(link?.host, "paypa1-login.example.net");
  assert.equal(link?.mismatch, true);
});

test("a shown name that only ends the same is a mismatch", () => {
  assert.equal(normaliseLink("https://notpaypal.com/", "paypal.com")?.mismatch, true);
  assert.equal(normaliseLink("https://paypal.com.evil.example/", "paypal.com")?.mismatch, true);
});

test("the same site with www or a subdomain is not a mismatch", () => {
  assert.equal(normaliseLink("https://example.com/", "www.example.com")?.mismatch, false);
  assert.equal(normaliseLink("https://news.example.com/x", "example.com")?.mismatch, false);
});

test("an international name shows as the address the browser will use", () => {
  const link = normaliseLink("https://xn--pypal-4ve.com/", "paypal.com");
  assert.equal(link?.host, "xn--pypal-4ve.com");
  assert.equal(link?.mismatch, true);
});

test("text that is not an address is never a mismatch", () => {
  assert.equal(normaliseLink("https://example.com/", "Read more")?.mismatch, false);
  assert.equal(normaliseLink("https://example.com/", "")?.mismatch, false);
});

test("mail addresses are compared", () => {
  assert.equal(normaliseLink("mailto:help@example.com", "help@example.com")?.mismatch, false);
  const link = normaliseLink("mailto:phish@example.net", "help@example.com");
  assert.equal(link?.host, "example.net");
  assert.equal(link?.mismatch, true);
});

test("other kinds of address are dropped", () => {
  for (const href of ["javascript:alert(1)", "data:text/html,x", "file:///c:/x", "not a link", "cid:abc"]) {
    assert.equal(normaliseLink(href, "x"), null, href);
  }
});

test("the editor's link button takes web and mail addresses", () => {
  assert.equal(linkTarget("example.com/a"), "https://example.com/a");
  assert.equal(linkTarget("http://example.com"), "http://example.com/");
  assert.equal(linkTarget("me@example.com"), "mailto:me@example.com");
  assert.equal(linkTarget("javascript:alert(1)"), null);
  assert.equal(linkTarget("  "), null);
});

test("a malformed percent escape in a mail address does not throw", () => {
  const link = normaliseLink("mailto:%E0%A4%A", "x");
  assert.equal(link?.host, "%E0%A4%A");
  assert.equal(normaliseLink("mailto:50%off@sale.example", "")?.host, "sale.example");
  assert.equal(linkTarget("a%zz@b.com"), "mailto:a%zz@b.com");
});

test("a lookalike letter in the shown address is a mismatch", () => {
  assert.equal(normaliseLink("https://evil.example/", "https://www.pаypal.com/login")?.mismatch, true);
  assert.equal(normaliseLink("https://evil.example/", "pаypal.com")?.mismatch, true);
  assert.equal(normaliseLink("https://example.com/", "Read the full story")?.mismatch, false);
});

test("a plain text address with a percent sign still lists", async () => {
  const { textLinks } = await import("../src/text.ts");
  for (const l of textLinks("write to 50%off@sale.example today")) assert.ok(normaliseLink(l.href, l.text));
});

test("a host with a port is not taken for a scheme", () => {
  assert.equal(linkTarget("localhost:3000/a"), "https://localhost:3000/a");
  assert.equal(linkTarget("example.com:8080"), "https://example.com:8080/");
});

test("file names as link text are not site names", () => {
  for (const name of ["invoice.pdf", "Q3-report.xlsx", "Download.zip", "node.js"]) {
    assert.equal(normaliseLink("https://drive.example.com/f/1", name)?.mismatch, false, name);
  }
  assert.equal(normaliseLink("https://drive.example.com/f/1", "paypal.com")?.mismatch, true);
  assert.equal(normaliseLink("https://drive.example.com/f/1", "www.paypal.example")?.mismatch, true);
  assert.equal(normaliseLink("https://drive.example.com/f/1", "paypal.example/login")?.mismatch, true);
});
