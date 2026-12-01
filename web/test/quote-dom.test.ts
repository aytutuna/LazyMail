import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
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
  assert.deepEqual(JSON.parse(out), { inside: true, top: 3 });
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
