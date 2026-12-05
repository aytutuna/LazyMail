import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { inflateSync } from "node:zlib";
import { pathToFileURL } from "node:url";
import { test } from "node:test";
import { build } from "esbuild";

const candidates = [
  process.env.CHROME,
  "/usr/bin/google-chrome",
  "/usr/bin/chromium",
  "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
  "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
];
const chrome = candidates.find((p) => p && existsSync(p));

// Runs the page script in headless Chrome and returns what it wrote to the body.
async function inChrome(script: string): Promise<string> {
  const dir = mkdtempSync(join(tmpdir(), "quote-dom-"));
  try {
    const entry = join(dir, "entry.ts");
    writeFileSync(entry, script);
    const out = await build({
      entryPoints: [entry],
      bundle: true,
      write: false,
      format: "iife",
      absWorkingDir: process.cwd(),
    });
    const page = join(dir, "page.html");
    writeFileSync(page, `<body></body><script>${out.outputFiles[0].text.replace(/<\/script/gi, "<\\/script")}</script>`);
    const dom = execFileSync(
      chrome!,
      ["--headless", "--disable-gpu", "--no-sandbox", `--user-data-dir=${join(dir, "profile")}`, "--dump-dom", pathToFileURL(page).href],
      { encoding: "utf8", timeout: 60000 },
    );
    return /<body[^>]*>([\s\S]*)<\/body>/.exec(dom)![1];
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const quote = (html: string) => `
  import { appendQuote, buildQuote, unwrapQuoteBoxes } from ${JSON.stringify(join(process.cwd(), "src/quote.ts"))};
  const src = { from: "a", to: [], cc: [], date: "d", subject: "s", html: ${JSON.stringify(html)} };
`;

test("stray closing tags in quoted mail stay inside the box", { skip: !chrome }, async () => {
  const out = await inChrome(
    quote(`<p>x</p></div></blockquote><div style=position:fixed>y</div>`) +
      `const body = document.createElement("div");
       document.body.append(body);
       appendQuote(body, buildQuote("reply", src));
       const box = body.querySelector("div[data-quote-box]")!;
       const y = [...body.querySelectorAll("div")].find((d) => d.textContent === "y")!;
       document.body.textContent = JSON.stringify({ inside: box.contains(y), top: body.children.length });`,
  );
  assert.deepEqual(JSON.parse(out), { inside: true, top: 4 });
});

test("a forward ends with an empty line after the box and sending drops the box", { skip: !chrome }, async () => {
  const out = await inChrome(
    quote("<p>hi</p>") +
      `const body = document.createElement("div");
       document.body.append(body);
       appendQuote(body, buildQuote("forward", src));
       const last = body.lastElementChild!;
       const after = { empty: last.textContent === "" && last.previousElementSibling!.tagName === "DIV" };
       const copy = body.cloneNode(true) as HTMLElement;
       unwrapQuoteBoxes(copy);
       document.body.textContent = JSON.stringify({ ...after, boxes: copy.innerHTML.includes("data-quote-box") });`,
  );
  assert.deepEqual(JSON.parse(out), { empty: true, boxes: false });
});

const restore = (...names: string[]) => `import { ${names.join(", ")} } from ${JSON.stringify(join(process.cwd(), "src/quote.ts"))};`;

const reopen = `
  const reopen = (kind: "reply" | "forward", html: string) => {
    const first = document.createElement("div");
    document.body.append(first);
    appendQuote(first, buildQuote(kind, { from: "a", to: ["b"], cc: [], date: "d", subject: "s", html }));
    first.firstElementChild!.textContent = "my words";
    const saved = first.cloneNode(true) as HTMLElement;
    unwrapQuoteBoxes(saved);
    trimTrailingLines(saved);
    const again = document.createElement("div");
    again.innerHTML = saved.innerHTML;
    document.body.append(again);
    restoreQuoteBoxes(again);
    return { saved, again };
  };
`;
const names = ["appendQuote", "buildQuote", "unwrapQuoteBoxes", "restoreQuoteBoxes", "trimTrailingLines"];

test("a reopened reply gets its box back and the caret a line after it", { skip: !chrome }, async () => {
  const out = await inChrome(
    restore(...names) + reopen + `
      const { saved, again } = reopen("reply", "<p>earlier</p>");
      const box = again.querySelector("div[data-quote-box]")!;
      document.body.textContent = JSON.stringify({
        marks: saved.innerHTML.includes("data-quote"),
        boxed: box.firstElementChild!.tagName,
        earlier: box.textContent,
        last: again.lastElementChild!.tagName + again.lastElementChild!.textContent,
      });`,
  );
  assert.deepEqual(JSON.parse(out), { marks: false, boxed: "BLOCKQUOTE", earlier: "earlier", last: "P" });
});

test("a reopened reply counts its introduction as quote, not as typed", { skip: !chrome }, async () => {
  const out = await inChrome(
    restore(...names, "ownText") + reopen + `
      const { again } = reopen("reply", "<p>earlier</p>");
      document.body.textContent = JSON.stringify({ own: ownText(again), heads: again.querySelectorAll("div[data-quote-head]").length });`,
  );
  assert.deepEqual(JSON.parse(out), { own: "my words", heads: 1 });
});

test("a reopened forward boxes what follows its header", { skip: !chrome }, async () => {
  const out = await inChrome(
    restore(...names) + reopen + `
      const { again } = reopen("forward", "<p>one</p><p>two</p>");
      const box = again.querySelector("div[data-quote-box]")!;
      document.body.textContent = JSON.stringify({
        boxes: again.querySelectorAll("div[data-quote-box]").length,
        inside: box.textContent,
      });`,
  );
  assert.deepEqual(JSON.parse(out), { boxes: 1, inside: "onetwo" });
});

test("the person's own text leaves out the quote and its head", { skip: !chrome }, async () => {
  const out = await inChrome(
    restore("appendQuote", "buildQuote", "ownText") + `
      const src = { from: "Ann", to: [], cc: [], date: "d", subject: "see attached", html: "<p>please find attached</p>" };
      const body = document.createElement("div");
      document.body.append(body);
      appendQuote(body, buildQuote("forward", src));
      body.firstElementChild!.textContent = "hello";
      document.body.textContent = JSON.stringify(ownText(body));`,
  );
  assert.equal(JSON.parse(out), "hello");
});

test("empty lines at the end go and a picture stays", { skip: !chrome }, async () => {
  const out = await inChrome(
    restore("trimTrailingLines") + `
      const a = document.createElement("div");
      a.innerHTML = "<p>x</p><p><br></p><div></div> ";
      trimTrailingLines(a);
      const b = document.createElement("div");
      b.innerHTML = '<p>x</p><p><img src="data:image/gif;base64,R0lGODlhAQABAAAAACw="></p>';
      trimTrailingLines(b);
      const c = document.createElement("div");
      c.innerHTML = '<p>x</p><img src="data:image/gif;base64,R0lGODlhAQABAAAAACw="><hr>';
      trimTrailingLines(c);
      document.body.textContent = JSON.stringify([a.children.length, a.textContent, b.children.length, c.children.length]);`,
  );
  assert.deepEqual(JSON.parse(out), [1, "x", 2, 3]);
});

// Decodes an 8-bit RGB or RGBA PNG into a function that tells whether a row is all white.
function rowsOf(png: Buffer): { width: number; height: number; white: (y: number) => boolean } {
  const width = png.readUInt32BE(16);
  const height = png.readUInt32BE(20);
  const depth = png[24];
  const type = png[25];
  assert.ok(depth === 8 && (type === 2 || type === 6), `png ${depth}/${type}`);
  const bpp = type === 6 ? 4 : 3;
  const parts: Buffer[] = [];
  for (let at = 8; at < png.length; ) {
    const len = png.readUInt32BE(at);
    if (png.toString("latin1", at + 4, at + 8) === "IDAT") parts.push(png.subarray(at + 8, at + 8 + len));
    at += 12 + len;
  }
  const raw = inflateSync(Buffer.concat(parts));
  const stride = width * bpp;
  const rows: Buffer[] = [];
  let prev = Buffer.alloc(stride);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    const row = Buffer.from(raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1)));
    for (let i = 0; i < stride; i++) {
      const a = i >= bpp ? row[i - bpp] : 0;
      const b = prev[i];
      const c = i >= bpp ? prev[i - bpp] : 0;
      const p = a + b - c;
      const pa = Math.abs(p - a);
      const pb = Math.abs(p - b);
      const pc = Math.abs(p - c);
      const paeth = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      row[i] = (row[i] + [0, a, b, (a + b) >> 1, paeth][filter]) & 255;
    }
    rows.push(row);
    prev = row;
  }
  return {
    width,
    height,
    white: (y) => {
      for (let x = 0; x < width; x++) {
        for (let k = 0; k < 3; k++) if (rows[y][x * bpp + k] < 250) return false;
      }
      return true;
    },
  };
}

async function drawn(script: string): Promise<ReturnType<typeof rowsOf>> {
  const dir = mkdtempSync(join(tmpdir(), "quote-shot-"));
  try {
    const entry = join(dir, "entry.ts");
    writeFileSync(entry, script);
    const out = await build({ entryPoints: [entry], bundle: true, write: false, format: "iife", absWorkingDir: process.cwd() });
    const page = join(dir, "page.html");
    writeFileSync(page, `<body style="margin:0"></body><script>${out.outputFiles[0].text.replace(/<\/script/gi, "<\/script")}</script>`);
    const shot = join(dir, "shot.png");
    execFileSync(
      chrome!,
      ["--headless", "--disable-gpu", "--no-sandbox", "--hide-scrollbars", "--window-size=800,900", `--user-data-dir=${join(dir, "profile")}`, `--screenshot=${shot}`, pathToFileURL(page).href],
      { timeout: 60000, stdio: "ignore" },
    );
    return rowsOf(readFileSync(shot));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

// A white page, 400 px of nothing, then the quote. Anything black above the quote's own
// first row came out of the box.
const hostile = (box: boolean) => `
  import { appendQuote, buildQuote } from ${JSON.stringify(join(process.cwd(), "src/quote.ts"))};
  const html = ${JSON.stringify(
    `<p style="margin:0;font:48px/48px sans-serif">W${"́".repeat(30)}</p>` +
      `<div style="position:fixed;top:0;left:0;width:100%;height:60px;background:#000"></div>` +
      `<div style="margin-top:-300px;height:60px;background:#000"></div>` +
      `<div style="position:sticky;top:0;height:20px;background:#000;transform:translateY(-350px)"></div>` +
      `<div style="height:5px;outline:40px solid #000;box-shadow:0 -200px 0 #000"></div>`,
  )};
  const spacer = document.createElement("div");
  spacer.style.height = "400px";
  document.body.append(spacer);
  const body = document.createElement("div");
  document.body.append(body);
  if (${box}) {
    appendQuote(body, buildQuote("reply", { from: "", to: [], cc: [], date: "", subject: "", html }));
    const first = body.querySelector("div[data-quote-box]")!.previousElementSibling as HTMLElement;
    first.style.display = "none";
  } else {
    body.innerHTML = html;
  }
`;

test("a hostile quote draws nothing above its box", { skip: !chrome }, async () => {
  const without = await drawn(hostile(false));
  let inked = 0;
  for (let y = 0; y < 395; y++) if (!without.white(y)) inked++;
  assert.ok(inked > 0, "the control shows what the box has to stop");
  const boxed = await drawn(hostile(true));
  for (let y = 0; y < 395; y++) assert.ok(boxed.white(y), `row ${y} has ink outside the box`);
});

test("a wide quote scrolls to its end inside the box", { skip: !chrome }, async () => {
  const wide =
    `<pre style="white-space:pre">${"x".repeat(1500)}</pre>` +
    `<table width="2000"><tr><td>cell</td></tr></table>` +
    `<img width="3000" height="10" src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">`;
  const out = await inChrome(
    quote(wide) +
      `const body = document.createElement("div");
       body.style.width = "400px";
       document.body.append(body);
       appendQuote(body, buildQuote("reply", src));
       const box = body.querySelector("div[data-quote-box]") as HTMLElement;
       const before = box.scrollWidth > box.clientWidth;
       box.scrollLeft = 1e6;
       document.body.textContent = JSON.stringify({ before, end: box.scrollLeft + box.clientWidth >= box.scrollWidth - 1, moved: box.scrollLeft > 0 });`,
  );
  assert.deepEqual(JSON.parse(out), { before: true, end: true, moved: true });
});

// The attribution is 100 px of white text from 400 px down; nothing may be drawn on it or above it.
const hostileHead = (box: boolean) => `
  import { appendQuote, buildQuote } from ${JSON.stringify(join(process.cwd(), "src/quote.ts"))};
  const html = ${JSON.stringify(
    `<p style="margin:0;font:48px/48px sans-serif">W${"́".repeat(30)}</p>` +
      `<div style="position:fixed;top:0;left:0;width:100%;height:60px;background:#000"></div>` +
      `<div style="margin-top:-300px;height:60px;background:#000"></div>` +
      `<div style="position:sticky;top:0;height:20px;background:#000;transform:translateY(-350px)"></div>`,
  )};
  const spacer = document.createElement("div");
  spacer.style.height = "400px";
  document.body.append(spacer);
  const body = document.createElement("div");
  document.body.append(body);
  const src = { from: "a", to: [], cc: [], date: "d", subject: "s", html };
  const parts = buildQuote("reply", src);
  if (${box}) {
    appendQuote(body, parts);
    const [line, head] = [body.children[0] as HTMLElement, body.children[1] as HTMLElement];
    line.style.display = "none";
    head.style.cssText = "margin:0;height:100px;color:#fff";
  } else {
    body.innerHTML = '<p style="margin:0;height:100px;color:#fff">x</p>' + parts.body;
  }
`;

test("a hostile quote leaves the attribution unpainted", { skip: !chrome }, async () => {
  const without = await drawn(hostileHead(false));
  let inked = 0;
  for (let y = 0; y < 500; y++) if (!without.white(y)) inked++;
  assert.ok(inked > 0, "the control shows what the box has to stop");
  const boxed = await drawn(hostileHead(true));
  for (let y = 0; y < 500; y++) assert.ok(boxed.white(y), `row ${y} has ink over the attribution`);
});
