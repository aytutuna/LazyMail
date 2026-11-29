import { showEmail } from "./frame.ts";
import { listen, send, type ToPage } from "./host.ts";
import { normaliseLink } from "./links.ts";
import { plainToHtml, textLinks } from "./text.ts";

type Show = Extract<ToPage, { type: "show" }>;

const MAX_SHOWN_LINKS = 200;

// Visible words; they move to the host's string files with the shell.
const words = {
  nothing: "Nothing selected.",
  blocked: (n: number) => (n === 1 ? "1 remote image is blocked." : `${n} remote images are blocked.`),
  showImages: "Show images",
  links: (n: number) => `Links (${n})`,
  shownAs: "Shown as",
  differs: "The text names a different site than the link goes to.",
};

function el<K extends keyof HTMLElementTagNameMap>(tag: K, text?: string, className?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (text !== undefined) e.textContent = text;
  if (className) e.className = className;
  return e;
}

function blockedNotice(msg: Show): HTMLElement | null {
  if (msg.blocked === 0 || msg.allowed.length > 0) return null;
  const notice = el("div", undefined, "notice");
  const button = el("button", words.showImages);
  button.type = "button";
  button.addEventListener("click", () => send({ type: "allow-images", id: msg.id }));
  notice.append(el("span", words.blocked(msg.blocked) + " "), button);
  return notice;
}

// The real address of every link comes first, not the text the sender chose.
function linkList(msg: Show): HTMLElement | null {
  const given = msg.text !== undefined ? textLinks(msg.text) : msg.links;
  const shown = given
    .slice(0, MAX_SHOWN_LINKS)
    .map((l) => {
      try {
        return normaliseLink(l.href, l.text);
      } catch {
        return null;
      }
    })
    .filter((l) => l !== null);
  if (shown.length === 0) return null;
  const details = el("details", undefined, "links");
  details.append(el("summary", words.links(shown.length)));
  for (const link of shown) {
    const row = el("div", undefined, link.mismatch ? "link warn" : "link");
    row.append(el("strong", link.host), el("span", " " + link.href));
    if (link.text && link.text !== link.href) row.append(el("div", `${words.shownAs}: ${link.text}`, "shown"));
    if (link.mismatch) row.append(el("div", words.differs, "differs"));
    details.append(row);
  }
  return details;
}

function show(root: HTMLElement, msg: Show): void {
  root.replaceChildren();
  const bar = blockedNotice(msg);
  const list = linkList(msg);
  if (bar) root.append(bar);
  if (list) root.append(list);
  const html = msg.html ?? plainToHtml(msg.text ?? "");
  const frame = showEmail(root, html, { allowed: msg.allowed, dark: msg.dark });
  frame.addEventListener("load", () => send({ type: "loaded", id: msg.id }));
}

const root = document.getElementById("email");
if (root) {
  root.append(el("p", words.nothing));
  listen((msg) => {
    if (msg.type === "show") show(root, msg);
  });
}
