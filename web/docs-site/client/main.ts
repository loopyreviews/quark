// The docs' one script, deferred: the theme switch, search, code tabs, copy buttons, the phone
// drawer and "On this page". The pages are complete without it; this adds behaviour only, and
// never writes a style attribute into the markup (custom properties are set through the CSSOM).
import { rank, type Hit, type IndexPage } from "./rank.ts";

const KEY = "quark-theme";
const root = document.documentElement;
const darkQuery = window.matchMedia("(prefers-color-scheme: dark)");
const isMac = /Mac|iPhone|iPad/.test(navigator.platform);

// ------------------------------------------------------------------ Theme

function storedTheme(): string | null {
  try {
    const v = localStorage.getItem(KEY);
    return v === "light" || v === "dark" ? v : null;
  } catch {
    return null;
  }
}

function effectiveTheme(): "light" | "dark" {
  const t = root.dataset.theme;
  if (t === "light" || t === "dark") {
    return t;
  }
  return darkQuery.matches ? "dark" : "light";
}

function applyTheme(theme: string | null) {
  if (theme === "light" || theme === "dark") {
    root.dataset.theme = theme;
  } else {
    delete root.dataset.theme;
  }
  const media = theme === "dark" ? "all" : theme === "light" ? "not all" : "(prefers-color-scheme: dark)";
  document.querySelectorAll<HTMLSourceElement>("source[data-dark]").forEach((s) => {
    s.media = media;
  });
  const label = effectiveTheme() === "dark" ? "Light mode" : "Dark mode";
  document.querySelectorAll<HTMLElement>("[data-theme-toggle]").forEach((b) => b.setAttribute("aria-label", label));
}

document.querySelectorAll<HTMLElement>("[data-theme-toggle]").forEach((b) =>
  b.addEventListener("click", () => {
    const next = effectiveTheme() === "dark" ? "light" : "dark";
    try {
      localStorage.setItem(KEY, next);
    } catch {
      // Private mode: the switch still works for this page.
    }
    applyTheme(next);
  }),
);
// The dashboard in another tab may switch it too.
window.addEventListener("storage", (e) => {
  if (e.key === KEY) {
    applyTheme(storedTheme());
  }
});
darkQuery.addEventListener("change", () => applyTheme(storedTheme()));
applyTheme(storedTheme());

// ------------------------------------------------------------------ Scroll lock

let locks = 0;
function lockScroll(): () => void {
  locks++;
  root.dataset.locked = "";
  return () => {
    locks--;
    if (locks === 0) {
      delete root.dataset.locked;
    }
  };
}

// ------------------------------------------------------------------ Drawer (phones)

const menu = document.querySelector<HTMLButtonElement>("[data-menu]");
const sidebar = document.getElementById("sidebar");
const scrim = document.querySelector<HTMLElement>("[data-scrim]");
let unlockDrawer: (() => void) | null = null;

function setDrawer(open: boolean) {
  if (!menu || !sidebar || !scrim) {
    return;
  }
  menu.setAttribute("aria-expanded", String(open));
  menu.setAttribute("aria-label", open ? "Close menu" : "Menu");
  sidebar.toggleAttribute("data-open", open);
  scrim.hidden = !open;
  if (open && !unlockDrawer) {
    unlockDrawer = lockScroll();
    sidebar.querySelector<HTMLElement>('[aria-current="page"], a')?.focus({ preventScroll: true });
  } else if (!open && unlockDrawer) {
    unlockDrawer();
    unlockDrawer = null;
  }
}

menu?.addEventListener("click", () => setDrawer(menu.getAttribute("aria-expanded") !== "true"));
scrim?.addEventListener("click", () => setDrawer(false));
sidebar?.addEventListener("click", (e) => {
  if ((e.target as Element).closest("a")) {
    setDrawer(false);
  }
});
window.matchMedia("(min-width: 861px)").addEventListener("change", (e) => e.matches && setDrawer(false));

// Bring the current page into the sidebar's view: it may be far down.
const current = sidebar?.querySelector<HTMLElement>('[aria-current="page"]');
if (sidebar && current) {
  const top = current.offsetTop;
  if (top + current.offsetHeight > sidebar.clientHeight - 24) {
    sidebar.scrollTop = top - sidebar.clientHeight / 2;
  }
}

// ------------------------------------------------------------------ Copy

async function copy(text: string | Promise<string>): Promise<void> {
  if (typeof text !== "string" && typeof ClipboardItem !== "undefined") {
    // Safari drops the click's permission across an await; a ClipboardItem holding the promise
    // keeps it.
    const blob = text.then((t) => new Blob([t], { type: "text/plain" }));
    await navigator.clipboard.write([new ClipboardItem({ "text/plain": blob })]);
    return;
  }
  await navigator.clipboard.writeText(await text);
}

function flash(button: HTMLElement) {
  button.dataset.copied = "";
  const label = button.getAttribute("aria-label");
  button.setAttribute("aria-label", "Copied");
  window.setTimeout(() => {
    delete button.dataset.copied;
    if (label) {
      button.setAttribute("aria-label", label);
    }
  }, 1500);
}

document.addEventListener("click", (e) => {
  const target = e.target as Element;
  const codeBtn = target.closest<HTMLElement>("[data-copy]");
  if (codeBtn) {
    const pre = codeBtn.closest(".code")?.querySelector("pre");
    if (pre) {
      copy(pre.textContent ?? "").then(() => flash(codeBtn), () => undefined);
    }
    return;
  }
  const pageBtn = target.closest<HTMLElement>("[data-copy-page]");
  if (pageBtn) {
    const href = pageBtn.dataset.copyPage ?? "";
    const text = fetch(href, { headers: { Accept: "text/markdown" } }).then((r) => {
      if (!r.ok) {
        throw new Error(String(r.status));
      }
      return r.text();
    });
    copy(text).then(() => flash(pageBtn), () => undefined);
  }
});

// ------------------------------------------------------------------ Code tabs

document.querySelectorAll<HTMLElement>("[data-tabs]").forEach((group) => {
  const list = group.querySelector<HTMLElement>("[role=tablist]");
  const tabs = [...group.querySelectorAll<HTMLButtonElement>("[role=tab]")];
  const panels = [...group.querySelectorAll<HTMLElement>("[role=tabpanel]")];
  if (!list || tabs.length === 0) {
    return;
  }
  let active = 0;
  const place = () => {
    const tab = tabs[active];
    list.style.setProperty("--pill-x", `${tab.offsetLeft}px`);
    list.style.setProperty("--pill-w", `${tab.offsetWidth}px`);
    if (list.dataset.ready === undefined) {
      // Lay the pill out where it belongs before its slide switches on.
      void list.offsetWidth;
      list.dataset.ready = "";
    }
  };
  const select = (i: number, focus = false) => {
    active = i;
    tabs.forEach((t, j) => {
      t.setAttribute("aria-selected", String(j === i));
      t.tabIndex = j === i ? 0 : -1;
    });
    panels.forEach((p, j) => {
      p.hidden = j !== i;
    });
    place();
    if (focus) {
      tabs[i].focus();
    }
  };
  tabs.forEach((t, i) => t.addEventListener("click", () => select(i)));
  list.addEventListener("keydown", (e) => {
    const step = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
    if (step) {
      e.preventDefault();
      select((active + step + tabs.length) % tabs.length, true);
    }
  });
  // The web font can land after this runs and change the tabs' widths.
  new ResizeObserver(place).observe(list);
  place();
});

// ------------------------------------------------------------------ On this page

const toc = document.querySelector<HTMLElement>("[data-toc]");
if (toc) {
  const links = [...toc.querySelectorAll<HTMLAnchorElement>("a[href^='#']")];
  const headings = links.map((a) => document.getElementById(decodeURIComponent(a.hash.slice(1)))).filter((h): h is HTMLElement => h !== null);
  let shown = "";
  const update = () => {
    const line = 120;
    let id = headings[0]?.id ?? "";
    for (const h of headings) {
      if (h.getBoundingClientRect().top <= line) {
        id = h.id;
      } else {
        break;
      }
    }
    // At the very bottom, the last heading may never reach the line.
    if (window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 2 && headings.length) {
      id = headings[headings.length - 1].id;
    }
    if (id === shown) {
      return;
    }
    shown = id;
    for (const a of links) {
      if (a.hash === `#${id}`) {
        a.setAttribute("aria-current", "location");
      } else {
        a.removeAttribute("aria-current");
      }
    }
  };
  let frame = 0;
  const schedule = () => {
    if (!frame) {
      frame = requestAnimationFrame(() => {
        frame = 0;
        update();
      });
    }
  };
  window.addEventListener("scroll", schedule, { passive: true });
  window.addEventListener("resize", schedule);
  update();
}

// ------------------------------------------------------------------ Search

const trigger = document.querySelector<HTMLButtonElement>("[data-search]");
document.querySelectorAll<HTMLElement>("[data-kbd]").forEach((k) => {
  k.textContent = isMac ? "⌘K" : "Ctrl K";
});

let index: Promise<IndexPage[]> | null = null;
function loadIndex(): Promise<IndexPage[]> {
  index ??= fetch(trigger?.dataset.search ?? "")
    .then((r) => {
      if (!r.ok) {
        throw new Error(String(r.status));
      }
      return r.json() as Promise<IndexPage[]>;
    })
    .catch((e: unknown) => {
      index = null;
      throw e;
    });
  return index;
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, text?: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (cls) {
    node.className = cls;
  }
  if (text !== undefined) {
    node.textContent = text;
  }
  return node;
}

function icon(name: "page" | "section"): Node {
  const tpl = document.getElementById("docs-icons") as HTMLTemplateElement | null;
  const svg = tpl?.content.querySelector(`.i-${name}`);
  return svg ? svg.cloneNode(true) : document.createTextNode("");
}

/** Text with the query's words marked, each to the end of its word ("priorit" marks "priorities"). */
function marked(text: string, ws: string[]): DocumentFragment {
  const frag = document.createDocumentFragment();
  if (ws.length === 0) {
    frag.append(text);
    return frag;
  }
  const re = new RegExp(`(${ws.map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|")})\\w*`, "gi");
  let last = 0;
  for (const m of text.matchAll(re)) {
    const at = m.index ?? 0;
    frag.append(text.slice(last, at), el("mark", undefined, m[0]));
    last = at + m[0].length;
  }
  frag.append(text.slice(last));
  return frag;
}

let layer: HTMLElement | null = null;
let restoreFocus: HTMLElement | null = null;
let unlockSearch: (() => void) | null = null;

function closeSearch() {
  if (!layer) {
    return;
  }
  layer.remove();
  layer = null;
  unlockSearch?.();
  unlockSearch = null;
  restoreFocus?.focus({ preventScroll: true });
}

function openSearch() {
  if (layer) {
    return;
  }
  restoreFocus = document.activeElement as HTMLElement | null;
  layer = el("div", "search-layer");
  const panel = el("div", "search-panel");
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-modal", "true");
  panel.setAttribute("aria-label", "Search the docs");
  const field = el("div", "search-field");
  const magnifier = trigger?.querySelector("svg")?.cloneNode(true);
  if (magnifier) {
    field.append(magnifier);
  }
  const input = el("input");
  input.type = "search";
  input.placeholder = "Search the docs";
  input.autocomplete = "off";
  input.spellcheck = false;
  input.setAttribute("aria-label", "Search the docs");
  input.setAttribute("aria-controls", "search-results");
  input.setAttribute("aria-autocomplete", "list");
  input.setAttribute("role", "combobox");
  input.setAttribute("aria-expanded", "false");
  const esc = el("kbd", "kbd search-esc", "esc");
  field.append(input, esc);
  const list = el("ul", "search-results");
  list.id = "search-results";
  list.setAttribute("role", "listbox");
  list.setAttribute("aria-label", "Results");
  panel.append(field, list);
  layer.append(panel);
  document.body.append(layer);
  unlockSearch = lockScroll();
  input.focus();

  let hits: Hit[] = [];
  let active = 0;
  const go = (hit: Hit | undefined) => {
    if (hit) {
      closeSearch();
      window.location.assign(hit.href);
    }
  };
  const paint = () => {
    list.replaceChildren();
    const q = input.value.trim();
    input.setAttribute("aria-expanded", String(q !== ""));
    if (q === "") {
      input.removeAttribute("aria-activedescendant");
      return;
    }
    if (hits.length === 0) {
      list.append(el("li", "search-empty", "No results"));
      input.removeAttribute("aria-activedescendant");
      return;
    }
    const ws = q.toLowerCase().split(/\s+/).filter(Boolean);
    hits.forEach((hit, i) => {
      const li = el("li", "search-hit");
      li.id = `search-hit-${i}`;
      li.setAttribute("role", "option");
      li.setAttribute("aria-selected", String(i === active));
      const text = el("span", "search-hit-text");
      const title = el("span", "search-hit-title");
      title.append(marked(hit.title, ws));
      const context = el("span", "search-hit-context", hit.context);
      text.append(title, context);
      if (hit.snippet) {
        const snip = el("span", "search-hit-snippet");
        snip.append(marked(hit.snippet, ws));
        text.append(snip);
      }
      li.append(icon(hit.section ? "section" : "page"), text);
      li.addEventListener("mousemove", () => {
        if (active !== i) {
          active = i;
          mark();
        }
      });
      li.addEventListener("click", () => go(hit));
      list.append(li);
    });
    mark();
  };
  const mark = () => {
    list.querySelectorAll<HTMLElement>(".search-hit").forEach((li, i) => li.setAttribute("aria-selected", String(i === active)));
    input.setAttribute("aria-activedescendant", `search-hit-${active}`);
    list.querySelector<HTMLElement>(`#search-hit-${active}`)?.scrollIntoView({ block: "nearest" });
  };
  const run = () => {
    const q = input.value;
    loadIndex().then(
      (idx) => {
        if (input.value !== q) {
          return;
        }
        hits = rank(idx, q);
        active = 0;
        paint();
      },
      () => {
        list.replaceChildren(el("li", "search-empty", "Search isn’t available right now."));
      },
    );
  };
  input.addEventListener("input", run);
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" && hits.length) {
      e.preventDefault();
      active = Math.min(active + 1, hits.length - 1);
      mark();
    } else if (e.key === "ArrowUp" && hits.length) {
      e.preventDefault();
      active = Math.max(active - 1, 0);
      mark();
    } else if (e.key === "Enter") {
      e.preventDefault();
      go(hits[active]);
    } else if (e.key === "Escape") {
      e.preventDefault();
      closeSearch();
    } else if (e.key === "Tab") {
      // The dialog holds one field; keep focus in it.
      e.preventDefault();
    }
  });
  layer.addEventListener("mousedown", (e) => {
    if (e.target === layer) {
      closeSearch();
    }
  });
  void loadIndex().catch(() => undefined);
}

trigger?.addEventListener("click", openSearch);
document.addEventListener("keydown", (e) => {
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
    e.preventDefault();
    if (layer) {
      closeSearch();
    } else {
      openSearch();
    }
    return;
  }
  const t = e.target as HTMLElement;
  const typing = t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement || t.isContentEditable;
  if (e.key === "/" && !layer && !typing && !e.metaKey && !e.ctrlKey && !e.altKey) {
    e.preventDefault();
    openSearch();
  } else if (e.key === "Escape" && !layer && menu?.getAttribute("aria-expanded") === "true") {
    setDrawer(false);
    menu.focus();
  }
});
