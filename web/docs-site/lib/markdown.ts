// Turns one Markdown file from docs/ into a page: a hast tree for the renderer, the table of
// contents, the search sections and a Markdown copy for agents. The files are written for GitHub
// first, so the rich parts come from conventions GitHub renders sensibly (see ../README.md):
//
// - GitHub alerts (`> [!NOTE]` and the rest) become callouts.
// - A `<picture>` with a dark `<source>` and a light `<img>`, or an image whose file has a `-dark`
//   sibling, becomes one themed picture.
// - `<!-- tabs -->` before consecutive titled fences makes a code group; `<!-- steps -->` before
//   an ordered list makes steps; `<!-- cards -->` before a list of links makes cards.
// - ```` ```sh title="Install" ```` gives a code block a title.
// - Relative links to Markdown files in docs/nav.yaml become links to their pages; links to any
//   other file in the repository go to the repository.
//
// Anything else that GitHub would show but this site can't (other raw HTML) fails the build
// rather than vanish.
import { existsSync, statSync } from "node:fs";
import { dirname, join, posix } from "node:path";
import GithubSlugger from "github-slugger";
import type { ElementContent, Root as HastRoot } from "hast";
import type { Blockquote, Code, Heading, Image, List, ListItem, Nodes, Paragraph, Parent, PhrasingContent, Root, RootContent } from "mdast";
import { toString } from "mdast-util-to-string";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import remarkRehype from "remark-rehype";
import remarkStringify from "remark-stringify";
import { unified } from "unified";
import { visit } from "unist-util-visit";
import type { Asset, Assets } from "./assets.ts";
import { highlight, knownLanguage } from "./highlight.ts";
import { href, type Nav } from "./nav.ts";

export interface PageInfo {
  file: string;
  slug: string;
  href: string;
  title: string;
  label: string;
  icon: string;
  description: string;
  group: string;
}

export interface Context {
  /** The repository root. */
  root: string;
  nav: Nav;
  /** Pages by their file, relative to the root. */
  pages: Map<string, PageInfo>;
  assets: Assets;
  /**
   * Whether a link to a repository file that is not a page must exist. The image build turns this
   * off (QUARK_DOCS_REPO_LINKS=unchecked), since its context holds only what it builds from; CI
   * checks every link.
   */
  checkRepoLinks?: boolean;
}

export interface TocItem {
  id: string;
  text: string;
  depth: 2 | 3;
}

export interface Section {
  /** The heading's id; "" for the text before the first heading. */
  id: string;
  heading: string;
  text: string;
}

export interface Picture {
  light: Asset;
  dark?: Asset;
  alt: string;
  kind: "shot" | "render" | "plain";
}

/** A link to check once every page is built: a page address, maybe with an anchor. */
export interface InternalLink {
  href: string;
  line: number;
}

export interface Compiled {
  title: string;
  hast: HastRoot;
  toc: TocItem[];
  sections: Section[];
  ids: Set<string>;
  links: InternalLink[];
  markdown: string;
  /** The first picture, for the home page's hero. */
  hero?: Picture;
  /** The paragraph right after the title, when there is one. */
  hasLede: boolean;
}

export class DocsError extends Error {}

const parser = unified().use(remarkParse).use(remarkGfm);
const printer = unified().use(remarkGfm, { tablePipeAlign: false }).use(remarkStringify, {
  bullet: "-",
  emphasis: "_",
  fences: true,
  rule: "-",
  listItemIndent: "one",
});
const toHast = unified().use(remarkRehype);

const ALERTS: Record<string, string> = { NOTE: "note", TIP: "tip", IMPORTANT: "important", WARNING: "warning", CAUTION: "caution" };
const MARKER = /^<!--\s*(tabs|steps|cards)\s*-->$/;
const COMMENT = /^<!--[\s\S]*-->$/;
const PICTURE = /^<picture>\s*<source\s+([^>]*)>\s*<img\s+([^>]*?)\/?>\s*<\/picture>$/;

/** A node of our own, which remark-rehype turns into the element `name`. */
function custom(type: string, name: string, props: Record<string, unknown>, children: unknown[] = [], extra: Record<string, unknown> = {}): RootContent {
  return { type, children, data: { hName: name, hProperties: props }, ...extra } as unknown as RootContent;
}

function attrs(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const m of text.matchAll(/([a-zA-Z-]+)\s*=\s*"([^"]*)"/g)) {
    out[m[1].toLowerCase()] = m[2];
  }
  return out;
}

/** The title in a fence's info string: ```sh title="Install". */
export function fenceTitle(meta: string | null | undefined): string | undefined {
  const m = /(?:^|\s)title="([^"]*)"/.exec(meta ?? "");
  return m ? m[1] : undefined;
}

// The words of a block for search, with a space between blocks, list items and table cells, which
// mdast-util-to-string would run together.
const INLINE = new Set(["paragraph", "heading", "emphasis", "strong", "delete", "link", "linkReference", "tableCell"]);
function plain(node: unknown): string {
  const n = node as { type: string; value?: string; children?: unknown[] };
  if (typeof n.value === "string") {
    return n.value;
  }
  return (n.children ?? []).map(plain).join(INLINE.has(n.type) ? "" : " ");
}

export async function compile(ctx: Context, page: PageInfo, source: string): Promise<Compiled> {
  const errors: string[] = [];
  const err = (node: { position?: { start: { line: number } } } | undefined, message: string) => {
    errors.push(`${page.file}:${node?.position?.start.line ?? "?"}: ${message}`);
  };
  const fileDir = dirname(page.file);
  const links: InternalLink[] = [];

  /** Where a link in this file goes on the site, or undefined when it is broken. */
  const resolveLink = (url: string, node: Nodes): string | undefined => {
    if (/^[a-z][a-z0-9+.-]*:/i.test(url)) {
      return url;
    }
    const line = node.position?.start.line ?? 0;
    if (url.startsWith("#")) {
      links.push({ href: `${page.href}${url}`, line });
      return url;
    }
    if (url.startsWith("/")) {
      err(node, `link to ${url}: write links relative to the file, as GitHub reads them.`);
      return undefined;
    }
    const [pathPart, hash] = url.split("#", 2) as [string, string | undefined];
    const target = posix.normalize(posix.join(fileDir, decodeURI(pathPart)));
    const anchor = hash !== undefined ? `#${hash}` : "";
    const known = ctx.pages.get(target);
    if (known) {
      const to = `${known.href}${anchor}`;
      links.push({ href: to, line });
      return to;
    }
    const abs = join(ctx.root, target);
    const exists = existsSync(abs);
    if (target.startsWith("..") || (!exists && ctx.checkRepoLinks !== false)) {
      err(node, `link to ${url}: ${target} does not exist.`);
      return undefined;
    }
    const kind = (exists ? statSync(abs).isDirectory() : pathPart.endsWith("/")) ? "tree" : "blob";
    return `${ctx.nav.repository}/${kind}/${ctx.nav.branch}/${target.replace(/\/$/, "")}${anchor}`;
  };

  /** An image file next to this page, copied into the assets. */
  const resolveImage = (url: string, alt: string, node: Nodes, dark?: string): Picture | undefined => {
    if (/^[a-z][a-z0-9+.-]*:/i.test(url) || url.startsWith("/")) {
      err(node, `image ${url}: images must be files in the repository, linked relatively; the site makes no outside requests.`);
      return undefined;
    }
    const target = posix.normalize(posix.join(fileDir, decodeURI(url)));
    const abs = join(ctx.root, target);
    if (!existsSync(abs)) {
      err(node, `image ${url}: ${target} does not exist.`);
      return undefined;
    }
    if (!alt.trim()) {
      err(node, `image ${url}: give it alt text.`);
    }
    let darkPath = dark ? posix.normalize(posix.join(fileDir, decodeURI(dark))) : undefined;
    if (!darkPath) {
      const sibling = target.replace(/-light(\.[a-z]+)$/, "-dark$1");
      if (sibling !== target && existsSync(join(ctx.root, sibling))) {
        darkPath = sibling;
      }
    }
    if (darkPath && !existsSync(join(ctx.root, darkPath))) {
      err(node, `image ${dark}: ${darkPath} does not exist.`);
      darkPath = undefined;
    }
    const kind = target.includes("images/screens/") ? "shot" : target.includes("images/renders/") ? "render" : "plain";
    return { light: ctx.assets.add(abs), dark: darkPath ? ctx.assets.add(join(ctx.root, darkPath)) : undefined, alt, kind };
  };

  const tree = parser.parse(source) as Root;
  const copy = structuredClone(tree);

  // The title: the first level-one heading.
  const h1 = tree.children.findIndex((n) => n.type === "heading" && n.depth === 1);
  if (h1 < 0) {
    throw new DocsError(`${page.file}: the page needs a "# Title" heading.`);
  }
  const title = toString(tree.children[h1]);
  let hero: Picture | undefined;
  // Anything before the title (the home page's hero) moves after it.
  const before = tree.children.slice(0, h1);
  tree.children = tree.children.slice(h1 + 1);
  let hasLede = false;
  if (tree.children[0]?.type === "paragraph") {
    const p = tree.children[0] as Paragraph;
    p.data = { ...p.data, hProperties: { className: ["lede"] } };
    hasLede = true;
  }

  const pictureNode = (pic: Picture) => custom("xpicture", "x-picture", { pic: JSON.stringify(pic) });

  // Block-level conventions, in every container.
  const transform = (parent: Parent) => {
    const kids = parent.children as RootContent[];
    const out: RootContent[] = [];
    for (let i = 0; i < kids.length; i++) {
      const node = kids[i];
      if (node.type === "html") {
        const value = node.value.trim();
        const marker = MARKER.exec(value);
        if (marker) {
          const kind = marker[1];
          if (kind === "tabs") {
            const codes: Code[] = [];
            while (kids[i + 1]?.type === "code") {
              codes.push(kids[i + 1] as Code);
              i++;
            }
            if (codes.length < 2) {
              err(node, "<!-- tabs --> must be followed by two or more fenced code blocks.");
            }
            for (const c of codes) {
              if (!fenceTitle(c.meta)) {
                err(c, 'every fence in a code group needs a title: ```sh title="Name".');
              }
            }
            out.push(custom("xtabs", "x-tabs", {}, codes));
            continue;
          }
          const next = kids[i + 1];
          if (kind === "steps") {
            if (next?.type !== "list" || !next.ordered) {
              err(node, "<!-- steps --> must be followed by an ordered list.");
              continue;
            }
            i++;
            out.push(steps(next));
            continue;
          }
          if (kind === "cards") {
            if (next?.type !== "list" || next.ordered) {
              err(node, "<!-- cards --> must be followed by a bulleted list of links.");
              continue;
            }
            i++;
            out.push(cards(next));
            continue;
          }
        }
        const pic = PICTURE.exec(value);
        if (pic) {
          const source = attrs(pic[1]);
          const img = attrs(pic[2]);
          if (source.media !== "(prefers-color-scheme: dark)" || !source.srcset || !img.src) {
            err(node, '<picture> takes one <source media="(prefers-color-scheme: dark)" srcset="…"> and one <img src="…" alt="…">.');
            continue;
          }
          const p = resolveImage(img.src, img.alt ?? "", node, source.srcset);
          if (p) {
            out.push(pictureNode(p));
          }
          continue;
        }
        if (COMMENT.test(value)) {
          continue;
        }
        err(node, `raw HTML the site can't show: ${value.slice(0, 60)}`);
        continue;
      }
      if (node.type === "blockquote") {
        const alert = callout(node);
        if (alert) {
          out.push(alert);
          continue;
        }
      }
      if (node.type === "paragraph") {
        const only = node.children.filter((c) => !(c.type === "text" && c.value.trim() === ""));
        if (only.length === 1 && only[0].type === "image") {
          const img = only[0] as Image;
          const p = resolveImage(img.url, img.alt ?? "", img);
          if (p) {
            out.push(pictureNode(p));
          }
          continue;
        }
      }
      out.push(node);
    }
    parent.children = out as typeof parent.children;
    for (const n of out) {
      if ("children" in n && n.type !== "paragraph" && n.type !== "heading") {
        transform(n as Parent);
      }
    }
  };

  const callout = (node: Blockquote): RootContent | undefined => {
    const first = node.children[0];
    if (first?.type !== "paragraph") {
      return undefined;
    }
    const lead = first.children[0];
    if (lead?.type !== "text") {
      return undefined;
    }
    const m = /^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\][ \t]*\n?/.exec(lead.value);
    if (!m) {
      return undefined;
    }
    lead.value = lead.value.slice(m[0].length);
    if (lead.value === "") {
      first.children.shift();
    }
    const children = first.children.length === 0 ? node.children.slice(1) : node.children;
    return custom("xcallout", "x-callout", { kind: ALERTS[m[1]] }, children);
  };

  const steps = (list: List): RootContent => {
    const items = list.children.map((item: ListItem) => {
      const [first, ...rest] = item.children;
      if (first?.type !== "paragraph" || first.children[0]?.type !== "strong") {
        err(item, "every step starts with a bold title: 1. **Install the command.** …");
        return custom("xstep", "li", { className: ["step"] }, item.children);
      }
      const strong = first.children[0];
      const remainder = first.children.slice(1) as PhrasingContent[];
      if (remainder[0]?.type === "text") {
        remainder[0] = { ...remainder[0], value: remainder[0].value.replace(/^\s+/, "") };
      }
      const body = [...(remainder.some((c) => !(c.type === "text" && c.value.trim() === "")) ? [{ ...first, children: remainder }] : []), ...rest];
      return custom("xstep", "li", { className: ["step"] }, [
        custom("xsteptitle", "p", { className: ["step-title"] }, (strong as Parent).children),
        custom("xstepbody", "div", { className: ["step-body"] }, body),
      ]);
    });
    return custom("xsteps", "ol", { className: ["steps"] }, items);
  };

  const cards = (list: List): RootContent => {
    const items = list.children.map((item: ListItem) => {
      const first = item.children[0];
      const link = first?.type === "paragraph" ? first.children.find((c) => !(c.type === "text" && c.value.trim() === "")) : undefined;
      if (first?.type !== "paragraph" || link?.type !== "link") {
        err(item, "every card is a link to a page: - [Jobs](guide/jobs.md): one line.");
        return custom("xcard", "x-card", { to: "#", icon: "file-text" }, []);
      }
      const url = link.url;
      const [pathPart] = url.split("#");
      const target = ctx.pages.get(posix.normalize(posix.join(fileDir, decodeURI(pathPart))));
      const to = resolveLink(url, link) ?? "#";
      const after = first.children.slice(first.children.indexOf(link) + 1) as PhrasingContent[];
      if (after[0]?.type === "text") {
        // "[Jobs](jobs.md): size and submit…" reads as one line on GitHub; under a card's title
        // the line stands alone, so it starts with a capital.
        const text = after[0].value.replace(/^\s*[:—–-]\s*/, "");
        after[0] = { ...after[0], value: text.charAt(0).toUpperCase() + text.slice(1) };
      }
      const hasText = after.some((c) => !(c.type === "text" && c.value.trim() === ""));
      const desc: PhrasingContent[] = hasText ? after : target ? [{ type: "text", value: target.description }] : [];
      return custom("xcard", "x-card", { to, icon: target?.icon ?? "file-text" }, [
        custom("xcardtitle", "span", { className: ["card-title"] }, link.children),
        ...(desc.length ? [custom("xcarddesc", "span", { className: ["card-desc"] }, desc)] : []),
      ]);
    });
    return custom("xcards", "div", { className: ["cards"] }, items);
  };

  // Anything above the title: the home page puts its hero there.
  for (const node of before) {
    if (node.type === "html" && PICTURE.exec(node.value.trim())) {
      const holder = { type: "root", children: [node] } as Root;
      transform(holder);
      const pic = holder.children[0] as unknown as { data: { hProperties: { pic: string } } } | undefined;
      if (pic) {
        hero = JSON.parse(pic.data.hProperties.pic) as Picture;
      }
    } else if (!(node.type === "html" && COMMENT.test(node.value.trim()))) {
      err(node, "only a <picture> may come before the page's title.");
    }
  }

  transform(tree);

  // Code blocks: highlighted here, so the page carries no highlighter.
  const codes: { node: Code; parent: Parent; index: number }[] = [];
  visit(tree, "code", (node, index, parent) => {
    if (parent && index !== undefined) {
      codes.push({ node, parent: parent as Parent, index });
    }
  });
  for (const { node, parent, index } of codes) {
    const lang = (node.lang ?? "").toLowerCase();
    if (!knownLanguage(lang)) {
      err(node, `code in an unknown language ${JSON.stringify(lang)}; add it to lib/highlight.ts or fence it as text.`);
    }
    const lines = await highlight(node.value, lang);
    const title = fenceTitle(node.meta);
    (parent.children as RootContent[])[index] = custom(
      "xcode",
      "x-code",
      { lang: lang || "text", label: title ?? "", code: node.value, lines: node.value.split("\n").length },
      [],
      { value: node.value },
    );
    const replaced = (parent.children as RootContent[])[index] as unknown as { data: { hChildren: ElementContent[] } };
    replaced.data.hChildren = lines;
  }

  // Links and inline images.
  visit(tree, (node) => {
    if (node.type === "link") {
      const to = resolveLink(node.url, node);
      if (to) {
        node.url = to;
      }
    }
    if (node.type === "image") {
      const pic = resolveImage(node.url, node.alt ?? "", node);
      if (pic) {
        node.url = pic.light.url;
      }
    }
    if (node.type === "html" && !COMMENT.test(node.value.trim())) {
      err(node, `raw HTML the site can't show: ${node.value.slice(0, 60)}`);
    }
  });

  // Headings: GitHub's ids, so anchors written for GitHub work here too.
  const slugger = new GithubSlugger();
  const toc: TocItem[] = [];
  const ids = new Set<string>();
  visit(tree, "heading", (node: Heading) => {
    const text = toString(node);
    const id = slugger.slug(text);
    ids.add(id);
    node.data = { ...node.data, hProperties: { id } };
    if (node.depth === 2 || node.depth === 3) {
      toc.push({ id, text, depth: node.depth });
    }
    if (node.depth === 1) {
      err(node, "one title per page: use ## for sections.");
    }
  });

  // Search: the page cut at its h2 and h3 headings.
  const sections: Section[] = [{ id: "", heading: "", text: "" }];
  for (const node of tree.children) {
    if (node.type === "heading" && (node.depth === 2 || node.depth === 3)) {
      sections.push({ id: String((node.data?.hProperties as { id: string }).id), heading: toString(node), text: "" });
    } else {
      const s = sections[sections.length - 1];
      if (s.text.length < 1500) {
        s.text = `${s.text} ${plain(node)}`.replace(/\s+/g, " ").trim().slice(0, 1500);
      }
    }
  }

  const hast = (await toHast.run(tree as Root)) as HastRoot;

  // The Markdown copy: the source, with links and images pointing at the site.
  visit(copy, (node, index, parent) => {
    if (node.type === "html" && parent && index !== undefined) {
      const pic = PICTURE.exec(node.value.trim());
      if (pic) {
        const img = attrs(pic[2]);
        const p = resolveImageQuiet(img.src);
        const replacement: Paragraph = { type: "paragraph", children: [{ type: "image", url: p ?? img.src, alt: img.alt ?? "" }] };
        (parent.children as RootContent[]).splice(index, 1, replacement);
        return index;
      }
      (parent.children as RootContent[]).splice(index, 1);
      return index;
    }
    if (node.type === "link") {
      node.url = quietLink(node.url);
    }
    if (node.type === "image") {
      node.url = resolveImageQuiet(node.url) ?? node.url;
    }
    if (node.type === "code" && node.meta) {
      node.meta = null;
    }
    return undefined;
  });
  function resolveImageQuiet(url: string): string | undefined {
    if (/^[a-z][a-z0-9+.-]*:/i.test(url) || url.startsWith("/")) {
      return undefined;
    }
    const abs = join(ctx.root, posix.normalize(posix.join(fileDir, decodeURI(url))));
    return existsSync(abs) ? ctx.assets.add(abs).url : undefined;
  }
  function quietLink(url: string): string {
    if (/^[a-z][a-z0-9+.-]*:/i.test(url) || url.startsWith("#") || url.startsWith("/")) {
      return url;
    }
    const [pathPart, hash] = url.split("#", 2) as [string, string | undefined];
    const target = posix.normalize(posix.join(fileDir, decodeURI(pathPart)));
    const anchor = hash !== undefined ? `#${hash}` : "";
    const known = ctx.pages.get(target);
    if (known) {
      return `${known.href}${anchor}`;
    }
    const abs = join(ctx.root, target);
    const kind = (existsSync(abs) ? statSync(abs).isDirectory() : pathPart.endsWith("/")) ? "tree" : "blob";
    return `${ctx.nav.repository}/${kind}/${ctx.nav.branch}/${target.replace(/\/$/, "")}${anchor}`;
  }
  const markdown = `${printer
    .stringify(copy as Root)
    .replace(/^> \\\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]/gm, "> [!$1]")
    .trim()}\n`;

  if (errors.length) {
    throw new DocsError(errors.join("\n"));
  }
  return { title, hast, toc, sections: sections.filter((s) => s.id !== "" || s.text !== ""), ids, links, markdown, hero, hasLede };
}

export { href };
