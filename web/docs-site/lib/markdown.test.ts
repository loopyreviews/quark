// @vitest-environment node
// The Markdown conventions: what each one becomes, and what the build refuses.
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Element, Root as HastRoot, RootContent } from "hast";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { Assets } from "./assets.ts";
import { compile, type Context, type PageInfo } from "./markdown.ts";

let root: string;
let ctx: Context;

// The smallest valid PNG header: 1×1.
const PNG = Uint8Array.from([
  0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0,
]);

function info(file: string, slug: string, title: string): PageInfo {
  return { file, slug, href: slug ? `/docs/${slug}` : "/docs", title, label: title, icon: "briefcase", description: `About ${title.toLowerCase()}.`, group: "Work" };
}

beforeAll(() => {
  root = mkdtempSync(join(tmpdir(), "quark-docs-test-"));
  mkdirSync(join(root, "docs/guide"), { recursive: true });
  mkdirSync(join(root, "docs/images/screens"), { recursive: true });
  mkdirSync(join(root, "examples"), { recursive: true });
  writeFileSync(join(root, "docs/images/screens/jobs-light.png"), PNG);
  writeFileSync(join(root, "docs/images/screens/jobs-dark.png"), PNG);
  writeFileSync(join(root, "examples/train.yaml"), "kind: job\n");
  const pages = new Map<string, PageInfo>([
    ["docs/guide/jobs.md", info("docs/guide/jobs.md", "jobs", "Jobs")],
    ["docs/guide/queue.md", info("docs/guide/queue.md", "queue", "The queue")],
  ]);
  ctx = { root, nav: { repository: "https://github.com/example/quark", branch: "main", groups: [] }, pages, assets: new Assets() };
});

afterAll(() => rmSync(root, { recursive: true, force: true }));

const jobs = () => ctx.pages.get("docs/guide/jobs.md")!;

function find(node: HastRoot | RootContent, tag: string): Element[] {
  const out: Element[] = [];
  const walk = (n: HastRoot | RootContent) => {
    if (n.type === "element" && n.tagName === tag) {
      out.push(n);
    }
    if ("children" in n) {
      n.children.forEach((c) => walk(c as RootContent));
    }
  };
  walk(node);
  return out;
}

describe("compile", () => {
  it("takes the title from the heading and marks the first paragraph as the lede", async () => {
    const page = await compile(ctx, jobs(), "# Jobs\n\nA job runs once.\n\n## Submit\n\nText.\n");
    expect(page.title).toBe("Jobs");
    expect(page.hasLede).toBe(true);
    expect(find(page.hast, "h1")).toHaveLength(0);
    expect(page.toc).toEqual([{ id: "submit", text: "Submit", depth: 2 }]);
  });

  it("turns GitHub alerts into callouts", async () => {
    const page = await compile(ctx, jobs(), "# Jobs\n\n> [!WARNING]\n> Careful.\n\n> A plain quote.\n");
    const [callout] = find(page.hast, "x-callout");
    expect(callout.properties.kind).toBe("warning");
    expect(find(page.hast, "blockquote")).toHaveLength(1);
  });

  it("pairs a -light image with its -dark sibling", async () => {
    const page = await compile(ctx, jobs(), "# Jobs\n\n![The jobs list](../images/screens/jobs-light.png)\n");
    const [pic] = find(page.hast, "x-picture");
    const parsed = JSON.parse(String(pic.properties.pic));
    expect(parsed.kind).toBe("shot");
    expect(parsed.light.url).toMatch(/^\/docs\/_assets\/jobs-light-[0-9a-f]{10}\.png$/);
    expect(parsed.dark.url).toMatch(/^\/docs\/_assets\/jobs-dark-[0-9a-f]{10}\.png$/);
    expect(parsed.light).toMatchObject({ width: 1, height: 1 });
  });

  it("reads a themed <picture>", async () => {
    const md =
      '# Jobs\n\n<picture>\n  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/jobs-dark.png">\n  <img src="../images/screens/jobs-light.png" alt="Jobs">\n</picture>\n';
    const page = await compile(ctx, jobs(), md);
    expect(find(page.hast, "x-picture")).toHaveLength(1);
    expect(page.markdown).toContain("![Jobs](/docs/_assets/jobs-light-");
  });

  it("builds steps, cards and code groups from their markers", async () => {
    const md = [
      "# Jobs",
      "",
      "<!-- steps -->",
      "1. **Install.** Get the command.",
      "2. **Sign in.**",
      "",
      "<!-- cards -->",
      "- [The queue](queue.md)",
      "- [Jobs](jobs.md#submit): submit one",
      "",
      "<!-- tabs -->",
      '```sh title="macOS"',
      "brew install quark",
      "```",
      '```sh title="Linux"',
      "cargo install quark",
      "```",
      "",
      "## Submit",
    ].join("\n");
    const page = await compile(ctx, jobs(), md);
    const ol = find(page.hast, "ol")[0];
    expect(ol.properties.className).toEqual(["steps"]);
    expect(find(ol, "li")).toHaveLength(2);
    const cards = find(page.hast, "x-card");
    expect(cards.map((c) => c.properties.to)).toEqual(["/docs/queue", "/docs/jobs#submit"]);
    // A card without its own line takes the page's description; its own line starts with a capital.
    expect(JSON.stringify(cards[0])).toContain("About the queue.");
    expect(JSON.stringify(cards[1])).toContain("Submit one");
    const [tabs] = find(page.hast, "x-tabs");
    expect(find(tabs, "x-code").map((c) => c.properties.label)).toEqual(["macOS", "Linux"]);
  });

  it("points page links at the site and other files at the repository", async () => {
    const page = await compile(ctx, jobs(), "# Jobs\n\n[queue](queue.md#priorities), [example](../../examples/train.yaml), [dir](../../examples/).\n");
    const hrefs = find(page.hast, "a").map((a) => a.properties.href);
    expect(hrefs).toEqual([
      "/docs/queue#priorities",
      "https://github.com/example/quark/blob/main/examples/train.yaml",
      "https://github.com/example/quark/tree/main/examples",
    ]);
    expect(page.links.map((l) => l.href)).toEqual(["/docs/queue#priorities"]);
    expect(page.markdown).toContain("(/docs/queue#priorities)");
  });

  it("keeps table cells apart in the search text", async () => {
    const page = await compile(ctx, jobs(), "# Jobs\n\n## Routes\n\n| Route | What |\n|---|---|\n| `POST /jobs` | Submit |\n");
    expect(page.sections.find((s) => s.id === "routes")?.text).toBe("Route What POST /jobs Submit");
  });

  it.each([
    ["a broken link", "# Jobs\n\n[gone](missing.md)\n", "missing.md does not exist"],
    ["a root-relative link", "# Jobs\n\n[x](/docs/queue)\n", "write links relative to the file"],
    ["an outside image", "# Jobs\n\n![x](https://example.com/x.png)\n", "the site makes no outside requests"],
    ["an image without alt text", "# Jobs\n\n![](../images/screens/jobs-light.png)\n", "give it alt text"],
    ["raw HTML", "# Jobs\n\n<div>hi</div>\n", "raw HTML"],
    ["a second title", "# Jobs\n\n# Again\n", "one title per page"],
    ["an unknown language", "# Jobs\n\n```cobol\nx\n```\n", "unknown language"],
    ["a lone tab", '# Jobs\n\n<!-- tabs -->\n```sh title="A"\nx\n```\n', "two or more fenced code blocks"],
    ["a step without a title", "# Jobs\n\n<!-- steps -->\n1. Just text.\n", "bold title"],
  ])("refuses %s", async (_, md, message) => {
    await expect(compile(ctx, jobs(), md)).rejects.toThrow(message);
  });

  it("needs a title", async () => {
    await expect(compile(ctx, jobs(), "Text only.\n")).rejects.toThrow('needs a "# Title" heading');
  });
});

describe("compile without the rest of the repository", () => {
  it("links to repository files it can't see, but still checks pages and images", async () => {
    const loose = { ...ctx, checkRepoLinks: false };
    const page = await compile(loose, jobs(), "# Jobs\n\n[a](../../deploy/chart/values.yaml), [b](../../deploy/examples/).\n");
    expect(find(page.hast, "a").map((a) => a.properties.href)).toEqual([
      "https://github.com/example/quark/blob/main/deploy/chart/values.yaml",
      "https://github.com/example/quark/tree/main/deploy/examples",
    ]);
    await expect(compile(loose, jobs(), "# Jobs\n\n![x](../images/screens/gone.png)\n")).rejects.toThrow("does not exist");
  });
});
