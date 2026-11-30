import assert from "node:assert/strict";
import { test } from "node:test";
import { frameDocument } from "../src/frame.ts";

const csp = `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src cid: data:; style-src 'unsafe-inline'">`;

test("the policy meta is exact", () => {
  assert.ok(frameDocument("hi").includes(csp));
});

test("the policy meta is in head", () => {
  const doc = frameDocument("hi");
  const head = doc.slice(doc.indexOf("<head>"), doc.indexOf("</head>"));
  assert.ok(head.includes(csp));
});

test("the email comes after the policy", () => {
  const email = `<meta http-equiv="Content-Security-Policy" content="default-src *"><p>hi</p>`;
  const doc = frameDocument(email);
  assert.ok(doc.indexOf(csp) < doc.indexOf(email));
});

test("the html passes through unchanged", () => {
  const email = `<p class="a">5 &lt; 6 & "q" '</p><script>x</script>`;
  assert.ok(frameDocument(email).includes(email));
});

test("allowed sources reach the frame policy", () => {
  const doc = frameDocument("hi", { allowed: ["https://img.example.com"] });
  assert.ok(doc.includes("img-src cid: data: https://img.example.com;"));
});

test("dark mode recolours an email that sets no colours", () => {
  const doc = frameDocument("<p>hi</p>", { dark: true });
  assert.ok(doc.includes("background:#1c1c1e"));
});

test("dark mode leaves an email with its own colours on a light page", () => {
  const doc = frameDocument(`<p style="color:#333">hi</p>`, { dark: true });
  assert.ok(doc.includes("background:#fff"));
  assert.ok(!doc.includes("#1c1c1e"));
});

test("light mode adds no style", () => {
  assert.ok(!frameDocument("<p>hi</p>").includes("<style>"));
});

test("the word colour in the body text does not count as own colours", () => {
  const doc = frameDocument("<p>My favourite color: blue, background: grey</p>", { dark: true });
  assert.ok(doc.includes("background:#1c1c1e"));
});

test("colours in a style block, a style attribute or bgcolor count", () => {
  for (const html of ["<style>p{color:red}</style><p>x</p>", '<td style="background-color:#eee">x</td>', '<table bgcolor="#eee"><tr><td>x</td></tr></table>', '<font color="red">x</font>']) {
    assert.ok(frameDocument(html, { dark: true }).includes("background:#fff"), html);
  }
});
