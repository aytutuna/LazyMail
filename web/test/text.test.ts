import assert from "node:assert/strict";
import { test } from "node:test";
import { fromFlowed, htmlToText, plainToHtml, toFlowed } from "../src/text.ts";

test("paragraphs and line breaks", () => {
  assert.equal(htmlToText("<p>One</p><p>Two<br>three</p>"), "One\n\nTwo\nthree");
});

test("whitespace collapses and entities decode", () => {
  assert.equal(htmlToText("<p>a \n  b &amp; c&nbsp;d &#x41; &#66;</p>"), "a b & c d A B");
});

test("style, script and comments leave no text", () => {
  const html = "<style>p{color:red}</style><!-- x --><script>alert(1)</script><p>hi</p>";
  assert.equal(htmlToText(html), "hi");
});

test("lists are marked", () => {
  assert.equal(htmlToText("<ul><li>a</li><li>b</li></ul><ol><li>x</li><li>y</li></ol>"), "- a\n- b\n\n1. x\n2. y");
});

test("quotes are prefixed, nested ones twice", () => {
  assert.equal(htmlToText("<p>Hi</p><blockquote><p>old</p><blockquote>older</blockquote></blockquote>"), "Hi\n\n> old\n>\n>> older");
});

test("a link whose text differs keeps its address", () => {
  assert.equal(htmlToText('<a href="https://example.com/x">the site</a>'), "the site <https://example.com/x>");
  assert.equal(htmlToText('<a href="https://example.com">example.com</a>'), "example.com");
});

test("a script address is not written out", () => {
  assert.equal(htmlToText('<a href="javascript:alert(1)">click</a>'), "click");
});

test("image alt text stays", () => {
  assert.equal(htmlToText('<p>See <img src="cid:a" alt="the chart"></p>'), "See [the chart]");
});

test("preformatted text keeps its lines", () => {
  assert.equal(htmlToText("<pre>a\n  b</pre>"), "a\n  b");
});

test("plain text keeps line breaks and links addresses", () => {
  const html = plainToHtml("Hi <you>\nsee https://example.com/a?b=1&c=2, or mail me@example.com.");
  assert.ok(html.startsWith('<div style="white-space:pre-wrap'));
  assert.ok(html.includes("Hi &lt;you&gt;\nsee "));
  assert.ok(html.includes('<a href="https://example.com/a?b=1&amp;c=2">https://example.com/a?b=1&amp;c=2</a>,'));
  assert.ok(html.includes('<a href="mailto:me@example.com">me@example.com</a>.'));
});

test("plain text cannot inject markup", () => {
  const html = plainToHtml(`<img src=x onerror=alert(1)> "quoted"`);
  assert.ok(!html.includes("<img"));
});

test("table cells are kept apart and rows break the line", () => {
  assert.equal(htmlToText("<table><tr><td>Total</td><td>$40</td></tr><tr><th>Tax</th><td>$5</td></tr></table>"), "Total $40\nTax $5");
});

test("a very long unbroken token links in linear time", () => {
  const start = Date.now();
  plainToHtml("a".repeat(1_000_000));
  assert.ok(Date.now() - start < 1000);
});

test("a div is one line break and an empty div line is a blank line", () => {
  assert.equal(htmlToText("a<div>b</div><div><br></div><div>c</div>"), "a\nb\n\nc");
  assert.equal(htmlToText("Hi<div>How are you</div><div>Thanks</div><div><br></div><div>Ana</div>"), "Hi\nHow are you\nThanks\n\nAna");
  assert.equal(htmlToText("<p>a</p><p>b</p>"), "a\n\nb");
});

test("a list item that wraps its text in a paragraph keeps the marker on the line", () => {
  assert.equal(htmlToText("<ul><li><p>a</p></li></ul>"), "- a");
  assert.equal(htmlToText("<ul><li><p>a</p></li><li><p>b</p></li></ul>"), "- a\n- b");
});

test("nested lists stay tight and indented", () => {
  assert.equal(htmlToText("<ul><li>a<ul><li>b</li></ul></li><li>c</li></ul>"), "- a\n  - b\n- c");
});

test("a signature separator keeps its trailing space", () => {
  assert.equal(htmlToText("<div>Thanks</div><div>-- </div><div>Ann</div>"), "Thanks\n-- \nAnn");
});

test("a link around a block puts its address after the block's text", () => {
  assert.equal(htmlToText('<a href="https://x.example/a"><p>Read it</p></a>'), "Read it <https://x.example/a>");
  assert.equal(htmlToText('<a href="https://x.example/a"><div>x.example/a</div></a>'), "x.example/a");
});

test("preformatted indentation and blank lines survive", () => {
  assert.equal(htmlToText("<pre>    code()</pre>"), "    code()");
  assert.equal(htmlToText("<pre>a<br><br>b</pre>"), "a\n\nb");
});

test("an address ending in a balanced parenthesis keeps it", () => {
  assert.ok(plainToHtml("see https://a.test/(x) now").includes('href="https://a.test/(x)"'));
  assert.ok(plainToHtml("(see https://a.test/x)").includes('href="https://a.test/x"'));
});

test("an address with an unmatched opening parenthesis keeps the closing one", () => {
  const html = plainToHtml("read https://en.wikipedia.org/wiki/Foo_(bar) today, or (https://en.wikipedia.org/wiki/Foo_(bar)).");
  assert.equal(html.split('href="https://en.wikipedia.org/wiki/Foo_(bar)"').length, 3);
  assert.ok(html.includes("Foo_(bar)</a> today"));
  assert.ok(html.includes("Foo_(bar)</a>)."));
});

test("a long run of closing parentheses after an address is trimmed in linear time", () => {
  const start = Date.now();
  const html = plainToHtml("https://a.test/" + ")".repeat(100_000));
  assert.ok(html.includes('href="https://a.test/"'));
  assert.ok(Date.now() - start < 1000);
});

test("flowed text breaks long lines after a space and stuffs risky starts", () => {
  const long = "word ".repeat(30).trim();
  const lines = toFlowed(long).split("\n");
  assert.ok(lines.length > 1);
  assert.ok(lines.slice(0, -1).every((l) => l.endsWith(" ") && l.length <= 76));
  assert.equal(lines.join(""), long);
  assert.equal(toFlowed(" indented\nFrom me\nplain"), "  indented\n From me\nplain");
});

test("flowed text keeps quotes and the signature separator", () => {
  assert.equal(toFlowed("> a\n>> b\n-- \nme"), "> a\n>> b\n-- \nme");
  const quoted = toFlowed("> " + "word ".repeat(30).trim()).split("\n");
  assert.ok(quoted.length > 1 && quoted.every((l) => l.startsWith("> ") && l.length <= 76));
});

test("flowed text stuffs a wrapped line that starts with >", () => {
  const lines = toFlowed("x".repeat(74) + " > quoted-looking continuation").split("\n");
  assert.equal(lines[1], " > quoted-looking continuation");
});

test("flowed text read back is the text that was written", () => {
  const long = "word ".repeat(80).trim();
  const quoted = "> " + "quoted ".repeat(30).trim();
  const text = [long, " From here", "From me", " > not a quote", quoted, ">> deeper", "", "-- ", "me"].join("\n");
  const flowed = toFlowed(text);
  assert.ok(flowed.split("\n").length > text.split("\n").length);
  assert.equal(fromFlowed(flowed), text);
  assert.equal(toFlowed(fromFlowed(flowed)), flowed);
});

test("flowed text does not join across a signature separator or a change of quote depth", () => {
  assert.equal(fromFlowed("end \n-- \nme"), "end \n-- \nme");
  assert.equal(fromFlowed("> a \nb"), "> a \nb");
});
