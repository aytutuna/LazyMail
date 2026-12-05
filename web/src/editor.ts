import { listen, MAX_TEXT, send, sendFiles, type Format, type ToPage } from "./host.ts";
import { escapeAttr, escapeHtml } from "./markup.ts";
import { linkTarget } from "./links.ts";
import { appendQuote, buildQuote, buildQuotePlain, ownText, restoreQuoteBoxes, stripActive, trimTrailingLines, unwrapQuoteBoxes } from "./quote.ts";
import { fromFlowed, htmlToText, plainToHtml, toFlowed } from "./text.ts";

type SetContent = Extract<ToPage, { type: "set-content" }>;

// Visible words; they move to the host's string files with the shell.
const words = {
  bold: "Bold",
  italic: "Italic",
  underline: "Underline",
  bullets: "Bulleted list",
  numbers: "Numbered list",
  link: "Link",
  address: "Link address",
};

const commands: [string, string, string][] = [
  ["B", words.bold, "bold"],
  ["I", words.italic, "italic"],
  ["U", words.underline, "underline"],
  ["•", words.bullets, "insertUnorderedList"],
  ["1.", words.numbers, "insertOrderedList"],
];

function start(root: HTMLElement): void {
  // Taken once, so an <img name=...> in the content cannot shadow them later.
  const exec = document.execCommand.bind(document);
  const getSelection = document.getSelection.bind(document);
  let format: Format = "rich";
  let pasteAsText = false;
  let dirty = false;
  let saved: Range | null = null;
  // Where the last paste or drop was made, for the cleaned HTML that comes back.
  let landing: Range | null = null;
  let draggingInside = false;

  const toolbar = document.createElement("div");
  toolbar.className = "toolbar";
  const body = document.createElement("div");
  body.id = "body";
  body.spellcheck = true;
  body.contentEditable = "true";
  body.setAttribute("role", "textbox");
  body.setAttribute("aria-multiline", "true");
  const signature = document.createElement("div");
  signature.id = "signature";
  signature.hidden = true;
  signature.contentEditable = "false";
  root.append(toolbar, body, signature);

  for (const [label, name, command] of commands) {
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = label;
    b.title = name;
    b.setAttribute("aria-label", name);
    b.addEventListener("mousedown", (e) => e.preventDefault());
    b.addEventListener("click", () => exec(command));
    toolbar.append(b);
  }

  const address = document.createElement("input");
  address.type = "text";
  address.setAttribute("aria-label", words.address);
  const link = document.createElement("button");
  link.type = "button";
  link.textContent = words.link;
  const applyLink = () => {
    const href = linkTarget(address.value);
    address.setAttribute("aria-invalid", String(href === null));
    if (href === null) return;
    body.focus();
    const sel = getSelection();
    if (saved && sel) {
      sel.removeAllRanges();
      sel.addRange(saved);
    }
    if (saved?.collapsed) exec("insertHTML", false, `<a href="${escapeAttr(href)}">${escapeHtml(address.value.trim())}</a>`);
    else exec("createLink", false, href);
    address.value = "";
  };
  link.addEventListener("click", applyLink);
  address.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      applyLink();
    }
  });
  toolbar.append(address, link);

  document.addEventListener("selectionchange", () => {
    const sel = getSelection();
    if (sel && sel.rangeCount > 0 && body.contains(sel.anchorNode)) saved = sel.getRangeAt(0).cloneRange();
  });

  // Key presses stay in the page while it has focus, so the host's shortcuts are passed on.
  document.addEventListener("keydown", (e) => {
    if (!e.ctrlKey || e.altKey || e.shiftKey) return;
    const name = e.key === "Enter" ? "send" : e.key.toLowerCase() === "s" ? "save" : null;
    if (!name) return;
    e.preventDefault();
    send({ type: "shortcut", name });
  });

  body.addEventListener("input", () => {
    if (dirty) return;
    dirty = true;
    send({ type: "changed" });
  });

  // Pasted and dropped HTML goes to the host to be cleaned, never in as it is.
  const take = (data: DataTransfer | null) => {
    if (!data) return;
    const html = data.getData("text/html");
    if (html && html.length <= MAX_TEXT && format === "rich" && !pasteAsText) {
      send({ type: "paste-html", html });
      return;
    }
    const text = data.getData("text/plain");
    if (text) exec("insertText", false, text);
    // A picture on its own is an attachment; the host reads it from the clipboard.
    else if (!html && [...data.items].some((i) => i.kind === "file" && i.type.startsWith("image/"))) send({ type: "paste-image" });
  };
  const markLanding = () => {
    const sel = getSelection();
    landing = sel && sel.rangeCount > 0 ? sel.getRangeAt(0).cloneRange() : null;
  };
  body.addEventListener("paste", (e) => {
    e.preventDefault();
    markLanding();
    take(e.clipboardData);
  });
  body.addEventListener("dragstart", () => (draggingInside = true));
  body.addEventListener("dragend", () => (draggingInside = false));
  body.addEventListener("drop", (e) => {
    if (draggingInside) return;
    e.preventDefault();
    if (e.dataTransfer && e.dataTransfer.files.length > 0) {
      sendFiles({ type: "drop-files" }, e.dataTransfer.files);
      return;
    }
    const at = document.caretRangeFromPoint(e.clientX, e.clientY);
    const sel = getSelection();
    if (at && sel && body.contains(at.startContainer)) {
      sel.removeAllRanges();
      sel.addRange(at);
    }
    markLanding();
    take(e.dataTransfer);
  });

  const setContent = (msg: SetContent) => {
    format = msg.format;
    pasteAsText = msg.pasteAsText;
    const plain = format === "plain";
    toolbar.hidden = plain;
    body.contentEditable = plain ? "plaintext-only" : "true";
    body.classList.toggle("plain", plain);
    if (plain) {
      const text = msg.flowed ? fromFlowed(msg.text) : msg.text !== "" ? msg.text : htmlToText(msg.html);
      body.textContent = text + (msg.quote ? buildQuotePlain(msg.quote.kind, msg.quote) : "");
    } else {
      body.innerHTML = stripActive(msg.html);
      if (msg.quote) appendQuote(body, buildQuote(msg.quote.kind, msg.quote));
      else restoreQuoteBoxes(body);
    }
    signature.innerHTML = stripActive(msg.signature);
    signature.hidden = msg.signature === "";
    dirty = false;
    const sel = getSelection();
    if (sel) {
      sel.removeAllRanges();
      const start = document.createRange();
      start.setStart(body, 0);
      start.collapse(true);
      sel.addRange(start);
    }
  };

  // The lines the person wrote: quoted lines and a forwarded message are left out.
  const typedPlain = (text: string) => {
    const lines = text.split("\n");
    const forwarded = lines.findIndex((l) => /^-{5,} .+ -{5,}$/.test(l));
    return (forwarded < 0 ? lines : lines.slice(0, forwarded)).filter((l) => !l.startsWith(">")).join("\n");
  };

  const content = (id: string) => {
    dirty = false;
    const sig = signature.hidden ? "" : stripActive(signature.innerHTML);
    if (format === "plain") {
      const text = body.innerText.replace(/\r\n?/g, "\n").replace(/ /g, " ").replace(/ +$/gm, "");
      const withSig = sig ? `${text}\n-- \n${htmlToText(sig)}` : text;
      send({ type: "content", id, format, html: plainToHtml(withSig), text: toFlowed(withSig), typed: typedPlain(text) });
    } else {
      const copy = body.cloneNode(true) as HTMLElement;
      const typed = ownText(copy);
      unwrapQuoteBoxes(copy);
      trimTrailingLines(copy);
      const html = stripActive(copy.innerHTML) + sig;
      send({ type: "content", id, format, html, text: htmlToText(html), typed });
    }
  };

  listen((msg) => {
    switch (msg.type) {
      case "set-content":
        setContent(msg);
        break;
      case "get-content":
        content(msg.id);
        break;
      case "insert-html":
        body.focus();
        if (landing) {
          const sel = getSelection();
          sel?.removeAllRanges();
          sel?.addRange(landing);
          landing = null;
        }
        if (format === "plain") exec("insertText", false, htmlToText(msg.html));
        else exec("insertHTML", false, stripActive(msg.html));
        break;
      case "paste-as-text":
        pasteAsText = msg.on;
        break;
      case "focus":
        body.focus();
        break;
    }
  });
}

const root = document.getElementById("editor");
if (root) start(root);
