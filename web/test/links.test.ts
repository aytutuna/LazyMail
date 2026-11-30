import assert from "node:assert/strict";
import { test } from "node:test";
import { linkTarget } from "../src/links.ts";

test("the editor's link button takes web and mail addresses", () => {
  assert.equal(linkTarget("example.com/a"), "https://example.com/a");
  assert.equal(linkTarget("http://example.com"), "http://example.com/");
  assert.equal(linkTarget("me@example.com"), "mailto:me@example.com");
  assert.equal(linkTarget("  "), null);
});

test("other kinds of address are refused", () => {
  for (const href of ["javascript:alert(1)", "data:text/html,x", "file:///c:/x", "cid:abc"]) {
    assert.equal(linkTarget(href), null, href);
  }
});

test("a malformed percent escape in a mail address does not throw", () => {
  assert.equal(linkTarget("a%zz@b.com"), "mailto:a%zz@b.com");
});

test("a host with a port is not taken for a scheme", () => {
  assert.equal(linkTarget("localhost:3000/a"), "https://localhost:3000/a");
  assert.equal(linkTarget("example.com:8080"), "https://example.com:8080/");
});

test("a known scheme is a scheme even before a digit", () => {
  assert.equal(linkTarget("mailto:123@x.com"), "mailto:123@x.com");
  assert.equal(linkTarget("https://example.com"), "https://example.com/");
});
