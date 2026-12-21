// Builds the docs site into web/dist/docs (or --out DIR): one HTML file per page in
// docs/nav.yaml, each page's Markdown copy, llms.txt and llms-full.txt, the 404 page, and the
// hashed assets: one stylesheet, one deferred script, the head's theme script, fonts, images and
// the search index. Every link and image is checked; a broken one fails the build.
//
// Run through `node docs-site/run.mjs` (npm run build does), which compiles this file first.
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import * as esbuild from "esbuild";
import { toString } from "mdast-util-to-string";
import { renderToStaticMarkup } from "react-dom/server";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import { unified } from "unified";
import type { Root } from "mdast";
import { DocPage, HomePage, NotFoundPage, type Shared } from "./components/site.tsx";
import { resetIds } from "./components/prose.tsx";
import { Assets } from "./lib/assets.ts";
import { iconExists } from "./lib/icons.ts";
import { compile, DocsError, type Compiled, type Context, type PageInfo } from "./lib/markdown.ts";
import { href, loadNav } from "./lib/nav.ts";
import { ROOT, SITE, WEB } from "./lib/paths.ts";
import { buildIndex } from "./lib/search.ts";

const titleParser = unified().use(remarkParse).use(remarkGfm);

function titleOf(file: string, source: string): string {
  const tree = titleParser.parse(source) as Root;
  const h1 = tree.children.find((n) => n.type === "heading" && n.depth === 1);
  if (!h1) {
    throw new DocsError(`${file}: the page needs a "# Title" heading.`);
  }
  return toString(h1);
}

/** Brand artwork, inlined: it fills with currentColor and is announced by its link instead. */
function silent(svg: string): string {
  return svg.replace(/\srole="img"/, ' aria-hidden="true" focusable="false"').replace(/\saria-label="[^"]*"/, "");
}

function write(path: string, data: string | Uint8Array) {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, data);
}

async function bundle(out: string) {
  const assets = join(out, "_assets");
  const result = await esbuild.build({
    entryPoints: { site: join(SITE, "styles/index.css"), app: join(SITE, "client/main.ts"), theme: join(SITE, "client/theme.ts") },
    bundle: true,
    minify: true,
    format: "iife",
    target: ["es2020", "chrome100", "safari15", "firefox100"],
    outdir: assets,
    entryNames: "[name]-[hash]",
    assetNames: "[name]-[hash]",
    publicPath: "/docs/_assets",
    loader: { ".woff2": "file", ".woff": "file" },
    metafile: true,
    legalComments: "none",
    logLevel: "warning",
    absWorkingDir: WEB,
  });
  const outputs = Object.keys(result.metafile.outputs).map((p) => `/docs/_assets/${relative(assets, join(WEB, p))}`);
  const find = (re: RegExp) => {
    const hit = outputs.find((o) => re.test(o));
    if (!hit) {
      throw new Error(`The bundle has no output matching ${re}.`);
    }
    return hit;
  };
  return {
    css: find(/\/site-[^/]+\.css$/),
    js: find(/\/app-[^/]+\.js$/),
    theme: find(/\/theme-[^/]+\.js$/),
    font: outputs.find((o) => /\/geist-latin-wght-normal-[^/]+\.woff2$/.test(o)),
    files: outputs,
  };
}

/** Every address under /docs that the built site answers. */
function siteFiles(out: string, files: string[]): Set<string> {
  return new Set(files.map((f) => `/docs/${relative(out, f).split("\\").join("/")}`));
}

export async function main(argv: string[]) {
  const outArg = argv.indexOf("--out");
  const out = outArg >= 0 ? argv[outArg + 1] : join(WEB, "dist/docs");
  const started = Date.now();

  const nav = loadNav(ROOT, iconExists);
  const pages = new Map<string, PageInfo>();
  const order: PageInfo[] = [];
  const sources = new Map<string, string>();
  for (const group of nav.groups) {
    for (const p of group.pages) {
      const source = readFileSync(join(ROOT, p.file), "utf8");
      const title = titleOf(p.file, source);
      const info: PageInfo = {
        file: p.file,
        slug: p.slug,
        href: href(p.slug),
        title,
        label: p.label ?? title,
        icon: p.icon,
        description: p.description.trim(),
        group: group.title,
      };
      pages.set(p.file, info);
      order.push(info);
      sources.set(p.file, source);
    }
  }

  const assets = new Assets();
  const ctx: Context = { root: ROOT, nav, pages, assets, checkRepoLinks: process.env.QUARK_DOCS_REPO_LINKS !== "unchecked" };
  const compiled = new Map<string, Compiled>();
  const problems: string[] = [];
  for (const page of order) {
    try {
      compiled.set(page.href, await compile(ctx, page, sources.get(page.file) ?? ""));
    } catch (e) {
      if (e instanceof DocsError) {
        problems.push(e.message);
      } else {
        throw e;
      }
    }
  }
  if (problems.length) {
    throw new DocsError(problems.join("\n"));
  }

  // Links between pages, now that every page's anchors are known.
  for (const page of order) {
    const doc = compiled.get(page.href);
    for (const link of doc?.links ?? []) {
      const [path, anchor] = link.href.split("#", 2) as [string, string | undefined];
      const target = compiled.get(path);
      if (!target) {
        problems.push(`${page.file}:${link.line}: link to ${link.href}: no such page.`);
      } else if (anchor !== undefined && anchor !== "" && !target.ids.has(anchor)) {
        problems.push(`${page.file}:${link.line}: link to ${link.href}: that page has no heading #${anchor}.`);
      }
    }
  }
  if (problems.length) {
    throw new DocsError(problems.join("\n"));
  }

  rmSync(out, { recursive: true, force: true });
  mkdirSync(out, { recursive: true });
  const built = await bundle(out);

  const brand = (name: string) => join(ROOT, "brand", name);
  const search = assets.emit("search.json", Buffer.from(JSON.stringify(buildIndex(order, compiled))));
  const shared: Shared = {
    css: built.css,
    js: built.js,
    theme: built.theme,
    font: built.font,
    favicon: assets.add(brand("favicon.svg")).url,
    touchIcon: assets.add(brand("apple-touch-icon.png")).url,
    social: assets.add(brand("renders/social.jpg")).url,
    search,
    lockup: silent(readFileSync(brand("quark-lockup.svg"), "utf8")),
    mark: silent(readFileSync(brand("quark-mark.svg"), "utf8")),
    repository: nav.repository,
    branch: nav.branch,
    groups: nav.groups.map((g) => ({ title: g.title, pages: g.pages.map((p) => pages.get(p.file) as PageInfo) })),
  };

  const html = (el: React.ReactElement) => `<!doctype html>\n${renderToStaticMarkup(el)}\n`;
  const written: string[] = [...built.files.map((f) => join(out, "_assets", f.replace("/docs/_assets/", "")))];
  const put = (rel: string, data: string | Uint8Array) => {
    const path = join(out, rel);
    write(path, data);
    written.push(path);
  };

  order.forEach((page, i) => {
    const doc = compiled.get(page.href) as Compiled;
    resetIds();
    const prev = order[i - 1];
    const next = order[i + 1];
    if (page.slug === "") {
      put("index.html", html(<HomePage shared={shared} page={page} doc={doc} next={next} />));
      put("index.md", doc.markdown);
    } else {
      put(`${page.slug}/index.html`, html(<DocPage shared={shared} page={page} doc={doc} prev={prev} next={next} />));
      put(`${page.slug}.md`, doc.markdown);
    }
  });
  put("404.html", html(<NotFoundPage shared={shared} />));

  // llms.txt: the map, as https://llmstxt.org describes it; llms-full.txt: every page.
  const home = order.find((p) => p.slug === "");
  const mdOf = (p: PageInfo) => `${p.slug === "" ? "/docs/index" : p.href}.md`;
  const llms = [
    "# Quark",
    "",
    `> ${home?.description ?? "A compute and job manager on Kubernetes."}`,
    "",
    "Every page below is also served as Markdown at the address listed. Addresses are relative to the Quark server that serves these docs.",
    "",
    ...nav.groups.flatMap((g) => [`## ${g.title}`, "", ...g.pages.map((p) => pages.get(p.file) as PageInfo).map((p) => `- [${p.title}](${mdOf(p)}): ${p.description}`), ""]),
  ].join("\n");
  put("llms.txt", `${llms.trim()}\n`);
  put("llms-full.txt", order.map((p) => `<!-- ${mdOf(p)} -->\n\n${(compiled.get(p.href) as Compiled).markdown}`).join("\n\n"));

  for (const [name, bytes] of assets.files) {
    put(`_assets/${name}`, bytes);
  }

  // The built pages' own links and images: the frame's as well as the Markdown's.
  const answered = siteFiles(out, written);
  for (const p of order) {
    answered.add(p.href);
  }
  const broken: string[] = [];
  for (const file of written.filter((f) => f.endsWith(".html"))) {
    const text = readFileSync(file, "utf8");
    for (const m of text.matchAll(/\s(?:href|src|srcset|content|data-search|data-copy-page)="(\/docs[^"#]*)(#[^"]*)?"/g)) {
      const path = m[1].replace(/\/$/, "");
      if (!answered.has(path)) {
        broken.push(`${relative(out, file)}: ${m[1]} is not part of the site.`);
      }
    }
  }
  if (broken.length) {
    throw new DocsError([...new Set(broken)].join("\n"));
  }

  const bytes = written.reduce((n, f) => n + readFileSync(f).length, 0);
  console.log(`docs: ${order.length} pages, ${written.length} files, ${(bytes / 1024 / 1024).toFixed(1)} MB in ${relative(process.cwd(), out) || "."} (${Date.now() - started} ms)`);
}
